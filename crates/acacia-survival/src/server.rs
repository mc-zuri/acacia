//! BDS instances with the lockstep plugin, one world each.
//!
//! A template folder (`ACACIA_LOCKSTEP_BDS`: a BDS with LeviLamina's loader and the `lockstep` plugin)
//! is copied once into the work folder's `template/`, and each instance is made from that copy: its
//! large read-only files (the server, the loader, the packs) as hard links, its settings and world its
//! own. The instance writes its own `server.properties` (a free port, the seed, survival, operators)
//! and the plugin's config (the fastest gate), starts the server and keeps its console.
//!
//! Or a server lent from a pool of lockstep servers that run for good on another machine
//! (`ACACIA_LOCKSTEP_POOL=<ssh host>@<address>`): taken over ssh with a new world of the seed, its lease
//! renewed while the session plays, given back at the end ([`Remote`]).

use std::collections::VecDeque;
use std::io;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::broadcast;

/// The server executable the loader patched (falls back to the vanilla one).
const EXECUTABLES: [&str; 2] = ["bedrock_server_mod.exe", "bedrock_server.exe"];
/// Template entries an instance never needs: old logs and worlds, backups and development plugins'
/// output.
const SKIPPED: [&str; 8] = ["logs", "worlds", "bedrock_server.exe.bak", "bdsdown.exe", "PeEditor.exe", "plugins/symdump", "plugins/lockstep/trace", "plugins/lockstep/probe"];
/// Files at least this large are hard links into the template copy; the rest are copied (settings the
/// server or the loader may write).
const LINK_FROM: u64 = 256 * 1024;
/// How long a server may take to start (the loader reads its symbol records first).
const START_TIMEOUT: Duration = Duration::from_secs(180);
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// Console lines kept for [`Instance::tail`].
const TAIL: usize = 400;

/// What an instance is made of.
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// The lockstep BDS folder (`ACACIA_LOCKSTEP_BDS`).
    pub template: PathBuf,
    /// Where the template copy and the instances go.
    pub work: PathBuf,
    /// The instance's folder name.
    pub name: String,
    /// The world seed.
    pub seed: i64,
    pub difficulty: String,
    /// `DEFAULT` or `FLAT`.
    pub level_type: String,
    pub view_distance: u32,
    /// Ask the plugin to gate (lockstep on).
    pub lockstep: bool,
}

impl ServerOptions {
    /// Options from the environment: `ACACIA_LOCKSTEP_BDS` (required without a pool) and `ACACIA_SURVIVAL_WORK`
    /// (default `target/survival`).
    pub fn from_env(name: &str, seed: i64) -> io::Result<Self> {
        // (Not needed for a pool's server.)
        let template = match std::env::var_os("ACACIA_LOCKSTEP_BDS") {
            Some(t) => PathBuf::from(t),
            None if Remote::pool_from_env().is_some() => PathBuf::new(),
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "set ACACIA_LOCKSTEP_BDS to a BDS folder with the lockstep plugin, or ACACIA_LOCKSTEP_POOL to a pool")),
        };
        let work = std::env::var_os("ACACIA_SURVIVAL_WORK").map_or_else(|| PathBuf::from("target/survival"), PathBuf::from);
        Ok(Self { template, work, name: name.to_owned(), seed, difficulty: "normal".into(), level_type: "DEFAULT".into(), view_distance: 6, lockstep: true })
    }
}

/// A running server.
pub struct Instance {
    pub dir: PathBuf,
    pub port: u16,
    pub seed: i64,
    child: Child,
    stdin: ChildStdin,
    lines: broadcast::Sender<String>,
    tail: Arc<Mutex<VecDeque<String>>>,
}

impl Instance {
    /// Makes the instance's folder and starts its server; returns once it is up.
    pub async fn start(options: &ServerOptions) -> io::Result<Instance> {
        let template = cached_template(&options.template, &options.work)?;
        let instances = std::path::absolute(options.work.join("instances"))?;
        // Earlier instances of the same name go (best effort: a file still held keeps one), and this one
        // gets a folder of its own.
        if let Ok(entries) = std::fs::read_dir(&instances) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(&format!("{}.", options.name)) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let dir = instances.join(format!("{}.{stamp}", options.name));
        replicate(&template, &dir, &template)?;
        let port = free_port_pair()?;
        write_properties(&dir, options, port)?;
        configure_plugins(&dir, options)?;
        let executable = EXECUTABLES.iter().map(|e| dir.join(e)).find(|e| e.exists()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no server executable in the template"))?;
        let mut child = Command::new(&executable)
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        // Gone with this process however it ends (a drop does not run when it is killed).
        tie_to_this_process(&child);
        let stdin = child.stdin.take().expect("piped stdin");
        let (lines, _) = broadcast::channel(1024);
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(TAIL)));
        let log = std::fs::File::create(dir.join("server.log"))?;
        let log = Arc::new(Mutex::new(io::LineWriter::new(log)));
        for out in [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as _)].into_iter().flatten() {
            let (lines, tail, log) = (lines.clone(), tail.clone(), log.clone());
            tokio::spawn(async move {
                let mut reader = BufReader::new(out).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let line = strip_colour(&line);
                    {
                        use io::Write;
                        let _ = writeln!(log.lock().expect("log lock"), "{line}");
                    }
                    let mut t = tail.lock().expect("tail lock");
                    if t.len() == TAIL {
                        t.pop_front();
                    }
                    t.push_back(line.clone());
                    drop(t);
                    let _ = lines.send(line);
                }
            });
        }
        let mut instance = Instance { dir, port, seed: options.seed, child, stdin, lines, tail };
        let started = instance.wait_for(|l| l.contains("Server started"), START_TIMEOUT).await;
        if started.is_none() {
            let tail = instance.tail().join("\n");
            instance.kill().await;
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("the server did not start; its last lines:\n{tail}")));
        }
        // Without immediate sends RakNet holds each tick's packets for its next cycle, about 10 ms: lockstep
        // then runs near 100 ticks a second instead of well over 1000.
        match instance.lockstep_status().await {
            Ok(Some(status)) if !status.contains("immediate sends") => {
                tracing::warn!(%status, "the lockstep plugin does not send immediately: about 100 ticks a second at most")
            }
            Ok(None) => tracing::warn!("the server has no lockstep plugin: it ticks in real time"),
            _ => {}
        }
        Ok(instance)
    }

    /// The address bots join.
    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Writes a console command.
    pub async fn console(&mut self, command: &str) -> io::Result<()> {
        self.stdin.write_all(format!("{command}\n").as_bytes()).await?;
        self.stdin.flush().await
    }

    /// Runs a console command and returns the lines that match `answer` within `timeout`.
    pub async fn ask(&mut self, command: &str, answer: impl Fn(&str) -> bool, timeout: Duration) -> io::Result<Option<String>> {
        let mut rx = self.lines.subscribe();
        self.console(command).await?;
        Ok(wait_on(&mut rx, answer, timeout).await)
    }

    /// The plugin's `lockstep status` summary line.
    pub async fn lockstep_status(&mut self) -> io::Result<Option<String>> {
        self.ask("lockstep status", |l| l.contains("lockstep: gate"), Duration::from_secs(5)).await
    }

    /// Waits for a console line.
    pub async fn wait_for(&self, line: impl Fn(&str) -> bool, timeout: Duration) -> Option<String> {
        if let Some(l) = self.tail.lock().expect("tail lock").iter().find(|l| line(l)) {
            return Some(l.clone());
        }
        wait_on(&mut self.lines.subscribe(), line, timeout).await
    }

    /// New console lines from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.lines.subscribe()
    }

    /// The last console lines.
    pub fn tail(&self) -> Vec<String> {
        self.tail.lock().expect("tail lock").iter().cloned().collect()
    }

    /// Stops the server (its own `stop`, killed if it hangs).
    pub async fn stop(mut self) {
        let _ = self.console("stop").await;
        if tokio::time::timeout(STOP_TIMEOUT, self.child.wait()).await.is_err() {
            self.kill().await;
        }
    }

    async fn kill(&mut self) {
        let _ = self.child.kill().await;
    }
}

async fn wait_on(rx: &mut broadcast::Receiver<String>, line: impl Fn(&str) -> bool, timeout: Duration) -> Option<String> {
    tokio::time::timeout(timeout, async {
        loop {
            match rx.recv().await {
                Ok(l) if line(&l) => return Some(l),
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// The template copied once into `work/template` (on the work folder's volume, so instances can link
/// to it), again when the template's server is newer.
fn cached_template(template: &Path, work: &Path) -> io::Result<PathBuf> {
    let cache = std::path::absolute(work.join("template"))?;
    let stamp = cache.join(".copied");
    let source_time = EXECUTABLES.iter().filter_map(|e| std::fs::metadata(template.join(e)).ok()?.modified().ok()).max();
    let fresh = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok().zip(source_time).is_some_and(|(copied, source)| copied >= source);
    if !fresh {
        if cache.exists() {
            std::fs::remove_dir_all(&cache)?;
        }
        tracing::info!(from = %template.display(), to = %cache.display(), "copying the server template");
        copy_tree(template, &cache, template)?;
        std::fs::write(&stamp, b"")?;
    }
    Ok(cache)
}

fn skipped(root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    SKIPPED.iter().any(|s| rel == *s) || rel == ".copied"
}

fn copy_tree(from: &Path, to: &Path, root: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        if skipped(root, &path) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&path, &target, root)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// An instance's folder from the template copy: large files linked, the rest copied.
fn replicate(from: &Path, to: &Path, root: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        if skipped(root, &path) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            replicate(&path, &target, root)?;
        } else if entry.metadata()?.len() >= LINK_FROM {
            std::fs::hard_link(&path, &target).or_else(|_| std::fs::copy(&path, &target).map(|_| ()))?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// A UDP port whose next one is free too (BDS also binds IPv6 there).
fn free_port_pair() -> io::Result<u16> {
    for _ in 0..64 {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let port = socket.local_addr()?.port();
        if port < u16::MAX && UdpSocket::bind(("127.0.0.1", port + 1)).is_ok() {
            return Ok(port);
        }
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "no free port pair"))
}

/// The keys an instance sets; everything else stays as the template has it.
fn properties(options: &ServerOptions, port: u16) -> Vec<(&'static str, String)> {
    vec![
        ("server-name", format!("acacia-survival {}", options.name)),
        ("server-port", port.to_string()),
        ("server-portv6", (port + 1).to_string()),
        ("transport", "raknet".into()),
        ("enable-lan-visibility", "false".into()),
        ("level-name", "survival".into()),
        ("level-seed", options.seed.to_string()),
        ("level-type", options.level_type.clone()),
        ("gamemode", "survival".into()),
        ("force-gamemode", "true".into()),
        ("difficulty", options.difficulty.clone()),
        ("allow-cheats", "true".into()),
        ("online-mode", "false".into()),
        ("allow-list", "false".into()),
        ("default-player-permission-level", "operator".into()),
        ("max-players", "4".into()),
        ("view-distance", options.view_distance.to_string()),
        ("tick-distance", "4".into()),
        ("player-idle-timeout", "0".into()),
        ("content-log-console-output-enabled", "true".into()),
        ("emit-server-telemetry", "false".into()),
    ]
}

fn write_properties(dir: &Path, options: &ServerOptions, port: u16) -> io::Result<()> {
    let path = dir.join("server.properties");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, set_properties(&text, &properties(options, port)))
}

/// `text` with each key set, appended when missing.
fn set_properties(text: &str, keys: &[(&str, String)]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut done = vec![false; keys.len()];
    for line in text.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim()).filter(|_| !line.trim_start().starts_with('#'));
        match key.and_then(|k| keys.iter().position(|(name, _)| *name == k)) {
            Some(i) => {
                out.push(format!("{}={}", keys[i].0, keys[i].1));
                done[i] = true;
            }
            None => out.push(line.to_owned()),
        }
    }
    out.extend(keys.iter().zip(done).filter(|(_, d)| !d).map(|((k, v), _)| format!("{k}={v}")));
    out.join("\n") + "\n"
}

/// The lockstep plugin at its fastest (the server loop spins while gated), the loader quiet: no colour,
/// no statistics or crash uploads, no check for other servers running.
fn configure_plugins(dir: &Path, options: &ServerOptions) -> io::Result<()> {
    edit_json(&dir.join("plugins/lockstep/config/config.json"), |c| {
        c["gate"] = options.lockstep.into();
        c["pollUs"] = 0.into();
        c["timeoutMs"] = 5000.into();
        c["trace"] = false.into();
        c["probe"] = false.into();
    })?;
    edit_json(&dir.join("PreLoaderConfig.json"), |c| c["colorLog"] = false.into())?;
    edit_json(&dir.join("plugins/LeviLamina/config/Config.json"), |c| {
        if let Some(t) = c.get_mut("targeted") {
            t["enableStatistics"] = false.into();
            t["checkRunningBDS"] = false.into();
        }
        if let Some(l) = c.pointer_mut("/modules/crashLogger") {
            l["uploadToSentry"] = false.into();
        }
    })
}

fn edit_json(path: &Path, edit: impl FnOnce(&mut serde_json::Value)) -> io::Result<()> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let mut value: serde_json::Value = serde_json::from_str(&text).map_err(io::Error::other)?;
    edit(&mut value);
    std::fs::write(path, serde_json::to_string_pretty(&value).map_err(io::Error::other)?)
}

/// A console line without its ANSI colours.
fn strip_colour(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_are_set_in_place_or_appended() {
        let text = "# comment\nserver-port=19132\nlevel-seed=\nother=1\n";
        let out = set_properties(text, &[("server-port", "4000".into()), ("level-seed", "7".into()), ("max-players", "4".into())]);
        assert_eq!(out, "# comment\nserver-port=4000\nlevel-seed=7\nother=1\nmax-players=4\n");
    }

    #[test]
    fn colours_are_stripped() {
        assert_eq!(strip_colour("\u{1b}[32mINFO\u{1b}[0m Server started."), "INFO Server started.");
    }

    #[test]
    fn development_leftovers_are_skipped() {
        let root = Path::new("t");
        assert!(skipped(root, Path::new("t/plugins/symdump")));
        assert!(skipped(root, Path::new("t/worlds")));
        assert!(!skipped(root, Path::new("t/plugins/lockstep")));
    }
}

/// Puts the server into a job that closes with this process and kills what is in it, so a session
/// killed outright takes its server with it.
#[cfg(windows)]
fn tie_to_this_process(child: &Child) {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    // The job's handle, kept open for this process's life (closed by the system at its end).
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
        job as usize
    });
    let Some(handle) = child.raw_handle() else { return };
    if job != 0 && unsafe { AssignProcessToJobObject(job as _, handle as _) } == 0 {
        tracing::warn!("the server could not be tied to this process; it may outlive a killed session");
    }
}

#[cfg(not(windows))]
fn tie_to_this_process(_child: &Child) {}

/// The pool's script on the machine that runs it.
const POOL_SCRIPT: &str = "/opt/lockstep/pool.sh";
/// How often a lease is renewed (the pool frees one left for ten minutes).
const RENEW_EVERY: Duration = Duration::from_secs(120);

/// A server lent from the pool: its own world of the seed, on another machine.
pub struct Remote {
    /// The local folder for the session's own files (its log, reports, memory).
    pub dir: PathBuf,
    pub port: u16,
    pub seed: i64,
    ssh: String,
    host: String,
    slot: u32,
    renew: tokio::task::JoinHandle<()>,
}

impl Remote {
    /// `ACACIA_LOCKSTEP_POOL` as `(ssh host, address)`, when set.
    pub fn pool_from_env() -> Option<(String, String)> {
        let v = std::env::var("ACACIA_LOCKSTEP_POOL").ok()?;
        let (ssh, host) = v.split_once('@')?;
        Some((ssh.to_owned(), host.to_owned()))
    }

    /// Takes a slot of the pool with a new world of the seed; returns once its server is up.
    pub async fn take(ssh: &str, host: &str, options: &ServerOptions) -> io::Result<Remote> {
        let out = Command::new("ssh")
            .args([ssh, POOL_SCRIPT, "take", &options.seed.to_string(), &options.difficulty, &options.name])
            .stdin(Stdio::null())
            .output()
            .await?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            return Err(io::Error::other(format!("pool take: {} {}", text.trim(), String::from_utf8_lossy(&out.stderr).trim())));
        }
        // "slot <n> port <port>"
        let words: Vec<&str> = text.split_whitespace().collect();
        let (slot, port): (u32, u16) = match words.as_slice() {
            ["slot", n, "port", p] => (n.parse().map_err(io::Error::other)?, p.parse().map_err(io::Error::other)?),
            _ => return Err(io::Error::other(format!("pool take: {}", text.trim()))),
        };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let dir = std::path::absolute(options.work.join("instances"))?.join(format!("{}.{stamp}", options.name));
        std::fs::create_dir_all(&dir)?;
        let (ssh_r, slot_r) = (ssh.to_owned(), slot);
        let renew = tokio::spawn(async move {
            loop {
                tokio::time::sleep(RENEW_EVERY).await;
                let _ = Command::new("ssh").args([&ssh_r, POOL_SCRIPT, "renew", &slot_r.to_string()]).stdin(Stdio::null()).output().await;
            }
        });
        Ok(Remote { dir, port, seed: options.seed, ssh: ssh.to_owned(), host: host.to_owned(), slot, renew })
    }

    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Gives the slot back (its server keeps running).
    pub async fn stop(self) {
        self.renew.abort();
        let _ = Command::new("ssh").args([&self.ssh, POOL_SCRIPT, "give", &self.slot.to_string()]).stdin(Stdio::null()).output().await;
    }
}

/// The session's server: one started here, or one lent from the pool.
pub enum Server {
    Local(Instance),
    Remote(Remote),
}

impl Server {
    /// A pool's server when `ACACIA_LOCKSTEP_POOL` is set, else one started here.
    pub async fn start(options: &ServerOptions) -> io::Result<Server> {
        match Remote::pool_from_env() {
            Some((ssh, host)) => Ok(Server::Remote(Remote::take(&ssh, &host, options).await?)),
            None => Ok(Server::Local(Instance::start(options).await?)),
        }
    }

    pub fn dir(&self) -> &Path {
        match self {
            Server::Local(i) => &i.dir,
            Server::Remote(r) => &r.dir,
        }
    }

    pub fn address(&self) -> String {
        match self {
            Server::Local(i) => i.address(),
            Server::Remote(r) => r.address(),
        }
    }

    pub async fn stop(self) {
        match self {
            Server::Local(i) => i.stop().await,
            Server::Remote(r) => r.stop().await,
        }
    }
}
