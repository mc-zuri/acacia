//! What every skill works with: the bot, its log, the block index and the run's memory, plus the
//! loops shared by all of them (walking with self-defence, waiting, noticing a death).

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use acacia_bot::pathfind::{Goal, GotoOpts, NavStatus, Navigator};
use acacia_bot::state::{Entity, ITEM_KIND};
use acacia_bot::{ActionError, Bot};

use crate::knowledge::{is_hostile, short};
use crate::memory::Memory;
use crate::scan::Scanner;

/// Why a skill stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum SkillError {
    /// The player died (its things are where it died).
    Died,
    /// Nothing to get it from in reach: no block, mob or recipe known.
    NotFound(String),
    /// No way there.
    NoPath(String),
    Failed(String),
    Disconnected,
    /// The work stopped for something more urgent (the night); it is taken up again after.
    Interrupted(&'static str),
}

impl SkillError {
    /// The work cannot go on here: the player died, is gone, or has something more urgent to do.
    pub fn fatal(&self) -> bool {
        matches!(self, SkillError::Died | SkillError::Disconnected | SkillError::Interrupted(_))
    }

    pub fn code(&self) -> &'static str {
        match self {
            SkillError::Died => "DIED",
            SkillError::NotFound(_) => "NOT_FOUND",
            SkillError::NoPath(_) => "NO_PATH",
            SkillError::Failed(_) => "FAILED",
            SkillError::Disconnected => "DISCONNECTED",
            SkillError::Interrupted(_) => "INTERRUPTED",
        }
    }
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkillError::Died | SkillError::Disconnected => write!(f, "{}", self.code()),
            SkillError::Interrupted(why) => write!(f, "{}: {why}", self.code()),
            SkillError::NotFound(m) | SkillError::NoPath(m) | SkillError::Failed(m) => write!(f, "{}: {m}", self.code()),
        }
    }
}

impl From<ActionError> for SkillError {
    fn from(e: ActionError) -> Self {
        match e {
            ActionError::Disconnected => SkillError::Disconnected,
            e => SkillError::Failed(e.to_string()),
        }
    }
}

pub type SkillResult<T = ()> = Result<T, SkillError>;

/// The session's log: `[name] t<tick> line` lines to stdout and `survival.log`.
pub struct Log {
    pub name: String,
    file: Option<std::io::LineWriter<std::fs::File>>,
    pub dir: PathBuf,
    pub started: Instant,
    /// Repeated lines (reflexes) collapsed: key → (first tick, repeats).
    collapsed: HashMap<String, (u64, u32)>,
}

/// Repeats of a collapsed line within this many ticks are counted, not written.
const COLLAPSE_TICKS: u64 = 200;

impl Log {
    pub fn new(name: &str, dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(dir.join("reports"));
        let file = std::fs::File::create(dir.join("survival.log")).ok().map(std::io::LineWriter::new);
        Self { name: name.to_owned(), file, dir, started: Instant::now(), collapsed: HashMap::new() }
    }

    pub fn line(&mut self, tick: u64, line: &str) {
        let text = format!("[{}] t{tick} {line}", self.name);
        println!("{text}");
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{text}");
        }
    }

    /// A line that repeats (a reflex firing again): written once, then counted for a while.
    pub fn collapsed(&mut self, tick: u64, key: &str, line: &str) {
        match self.collapsed.get_mut(key) {
            Some((first, n)) if tick < *first + COLLAPSE_TICKS => *n += 1,
            entry => {
                let repeats = entry.map_or(0, |(_, n)| *n);
                let line = if repeats > 0 { format!("{line} ({repeats} more before)") } else { line.to_owned() };
                self.collapsed.insert(key.to_owned(), (tick, 0));
                self.line(tick, &line);
            }
        }
    }

    /// Writes a JSON report and logs where it is.
    pub fn report(&mut self, tick: u64, kind: &str, diagnosis: &str, body: serde_json::Value) {
        let file = self.dir.join("reports").join(format!("{tick:08}-{kind}.json"));
        let mut body = body;
        body["kind"] = kind.into();
        body["tick"] = tick.into();
        body["diagnosis"] = diagnosis.into();
        let _ = std::fs::write(&file, serde_json::to_string_pretty(&body).unwrap_or_default());
        self.line(tick, &format!("{kind}: {diagnosis} ({})", file.file_name().unwrap_or_default().to_string_lossy()));
    }
}

pub struct Ctx {
    pub bot: Bot,
    pub log: Log,
    pub scan: Scanner,
    pub memory: Memory,
    /// Deaths handled so far: a higher count on the player means it died since.
    pub deaths_seen: u32,
    /// Blocks a step gave up on, until a tick.
    pub avoid: HashMap<[i32; 3], u64>,
    /// The step being worked on, for reports and the status line.
    pub doing: String,
    /// The last errors, for reports.
    pub errors: Vec<(u64, String)>,
    /// Ticks spent on the current milestone's work, for the watchdog.
    pub progress: crate::watchdog::Watchdog,
    /// The server's last death message for the player (`death.attack.zombie`).
    pub death_message: Option<String>,
    /// In a shelter waiting for the day (no night interruptions meanwhile).
    pub sheltering: bool,
    /// Where the player last stood alive, and in which dimension.
    pub last_alive: ([i32; 3], i32),
    last_status: u64,
    /// Lockstep timing at the last status line: the bot's part, the server's, gated ticks.
    status_timing: (std::time::Duration, std::time::Duration, u64),
    status_ticks: u64,
    status_wall: Instant,
}

/// How often the status line is written.
const STATUS_EVERY: u64 = 1200;
/// Hostiles this near are fought.
const FIGHT_RANGE: f32 = 4.0;

impl Ctx {
    pub fn new(bot: Bot, log: Log, memory: Memory) -> Self {
        let deaths_seen = bot.state().player.deaths;
        Self {
            bot,
            log,
            scan: Scanner::default(),
            memory,
            deaths_seen,
            avoid: HashMap::new(),
            doing: String::new(),
            errors: Vec::new(),
            progress: Default::default(),
            last_alive: ([0, 0, 0], 0),
            sheltering: false,
            death_message: None,
            last_status: 0,
            status_timing: Default::default(),
            status_ticks: 0,
            status_wall: Instant::now(),
        }
    }

    pub fn tick(&self) -> u64 {
        self.bot.ticks()
    }

    pub fn say(&mut self, line: &str) {
        let tick = self.tick();
        self.log.line(tick, line);
    }

    pub fn feet(&self) -> [i32; 3] {
        if let Some(p) = self.bot.block_position() {
            return p;
        }
        let p = &self.bot.state().player.position;
        // The player's position is its eyes.
        [p.x.floor() as i32, (p.y - 1.62).floor() as i32, p.z.floor() as i32]
    }

    pub fn dimension(&self) -> i32 {
        self.bot.state().player.dimension
    }

    /// `Err(Died)` once the player died since the last look.
    pub fn alive(&self) -> SkillResult {
        let p = &self.bot.state().player;
        if p.deaths > self.deaths_seen || !p.alive { Err(SkillError::Died) } else { Ok(()) }
    }

    /// The time of day, 0 to 24000 (13000 to 23000 is night).
    pub fn time_of_day(&self) -> i32 {
        self.bot.state().environment.time.rem_euclid(24000)
    }

    pub fn is_night(&self) -> bool {
        (12_800..23_200).contains(&self.time_of_day())
    }

    /// `Err(Interrupted)` when the night has come and the player is out under it (not sheltered,
    /// not deep underground), so the work stops for a shelter.
    pub fn night_check(&self) -> SkillResult {
        if self.sheltering || self.dimension() != 0 || !self.is_night() {
            return Ok(());
        }
        let feet = self.feet();
        let open_sky = (2..24).all(|dy| self.bot.block_state([feet[0], feet[1] + dy, feet[2]]).is_none_or(|s| s.is_air() || s.boxes.is_empty()));
        if open_sky { Err(SkillError::Interrupted("night")) } else { Ok(()) }
    }

    /// One tick, with the bookkeeping every loop needs: the block index, the status line, the
    /// watchdog, a death.
    pub async fn step(&mut self) -> SkillResult {
        self.bot.wait_ticks(1).await?;
        self.housekeeping();
        self.alive()?;
        if self.short_of_air() {
            self.breathe().await?;
        }
        Ok(())
    }

    /// Under water with half its breath gone.
    pub fn short_of_air(&self) -> bool {
        let (air, max) = self.bot.state().player.air;
        max > 0 && air < max / 2
    }

    /// Swims up (jump held, looking up) until it breathes again or the breath is back.
    pub async fn breathe(&mut self) -> SkillResult {
        self.bot.stop_pathing();
        let tick = self.tick();
        self.log.collapsed(tick, "drowning", "reflex drowning (swim up)");
        for _ in 0..200 {
            if let Some(c) = self.bot.controls() {
                c.jump = true;
                c.forward = 0.0;
                c.pitch = -60.0;
            }
            self.bot.wait_ticks(1).await?;
            self.housekeeping();
            self.alive()?;
            let (air, max) = self.bot.state().player.air;
            if air >= max {
                break;
            }
        }
        if let Some(c) = self.bot.controls() {
            c.jump = false;
            c.pitch = 0.0;
        }
        Ok(())
    }

    pub async fn wait(&mut self, ticks: u32) -> SkillResult {
        for _ in 0..ticks {
            self.step().await?;
        }
        Ok(())
    }

    pub fn housekeeping(&mut self) {
        let tick = self.tick();
        if self.bot.state().player.alive {
            self.last_alive = (self.feet(), self.dimension());
        }
        for event in self.bot.take_events() {
            if let acacia_bot::BotEvent::Chat(chat) = event
                && chat.message.contains("death.")
            {
                let cause = chat.message.split("death.").nth(1).unwrap_or(&chat.message).trim_end_matches(['%', '.']).to_owned();
                let by = chat.params.iter().skip(1).map(|p| p.trim_start_matches('%').trim_start_matches("entity.").trim_end_matches(".name")).collect::<Vec<_>>().join(" ");
                self.death_message = Some(if by.is_empty() { cause } else { format!("{cause} by {by}") });
            }
        }
        if tick % 5 == 0 {
            self.scan.poll(&self.bot);
        }
        if tick >= self.last_status + STATUS_EVERY {
            self.status();
        }
        if tick % 100 == 0 {
            let owned = crate::planner::owned_all(&self.bot);
            if let Some((kind, diagnosis)) = self.progress.check(tick, &owned) {
                let body = self.report_body();
                self.log.report(tick, kind, &format!("{diagnosis}; doing {}", self.doing), body);
            }
        }
    }

    fn status(&mut self) {
        let tick = self.tick();
        let rate = (tick - self.status_ticks) as f64 / self.status_wall.elapsed().as_secs_f64().max(1e-3);
        self.status_ticks = tick;
        self.status_wall = Instant::now();
        self.last_status = tick;
        let (bot_part, server_part) = self.bot.lockstep_timing();
        let gated = self.bot.lockstep_ticks().1;
        let (b0, s0, g0) = std::mem::replace(&mut self.status_timing, (bot_part, server_part, gated));
        let per = (gated - g0).max(1) as u32;
        let split = format!(" (bot {:.1} ms, server {:.1} ms a tick)", (bot_part - b0).as_secs_f64() * 1e3 / f64::from(per), (server_part - s0).as_secs_f64() * 1e3 / f64::from(per));
        let p = &self.bot.state().player;
        let [x, y, z] = self.feet();
        let line = format!(
            "status {} {x} {y} {z} hp {:.0} food {:.0} xp {} | {} | {:.0} ticks/s{split}",
            dimension_name(p.dimension),
            p.health,
            p.hunger,
            p.xp_level,
            if self.doing.is_empty() { "-" } else { &self.doing },
            rate
        );
        self.log.line(tick, &line);
    }

    /// The state a report carries.
    pub fn report_body(&self) -> serde_json::Value {
        let p = &self.bot.state().player;
        serde_json::json!({
            "doing": self.doing,
            "position": self.feet(),
            "dimension": dimension_name(p.dimension),
            "health": p.health,
            "food": p.hunger,
            "xp": p.xp_level,
            "inventory": self.bot.state().inventory_summary(),
            "errors": self.errors.iter().rev().take(20).collect::<Vec<_>>(),
            "memory": serde_json::to_value(&self.memory).unwrap_or_default(),
            "time_of_day": self.bot.state().environment.time,
        })
    }

    pub fn note_error(&mut self, e: &SkillError) {
        let tick = self.tick();
        self.errors.push((tick, format!("{}: {e}", self.doing)));
        if self.errors.len() > 50 {
            self.errors.remove(0);
        }
    }

    /// Walks to `goal`, digging and bridging as needed, fighting off hostiles that come close.
    pub async fn walk(&mut self, goal: Goal) -> SkillResult {
        self.walk_with(goal, walk_opts()).await
    }

    pub async fn walk_with(&mut self, goal: Goal, opts: GotoOpts) -> SkillResult {
        let mut nav = Navigator::new(goal.clone(), opts.clone());
        let mut fights = 0;
        loop {
            self.alive()?;
            self.night_check()?;
            if self.short_of_air() {
                self.breathe().await?;
                nav = Navigator::new(goal.clone(), opts.clone());
                continue;
            }
            if fights < 20
                && let Some(target) = self.threat()
            {
                self.bot.stop_pathing();
                fights += 1;
                self.fight(target).await?;
                nav = Navigator::new(goal.clone(), opts.clone());
                continue;
            }
            let status = nav.tick(&mut self.bot).await;
            self.housekeeping();
            match status {
                Ok(NavStatus::Arrived) => return Ok(()),
                Ok(_) => {}
                Err(ActionError::Disconnected) => return Err(SkillError::Disconnected),
                Err(e) => {
                    self.alive()?;
                    return Err(SkillError::NoPath(format!("{goal:?}: {e}")));
                }
            }
        }
    }

    /// The nearest hostile close enough to fight.
    pub fn threat(&self) -> Option<u64> {
        let me = &self.bot.state().player.position;
        self.bot
            .state()
            .entities
            .nearest(me, |e| is_hostile(&e.kind) && e.distance_sq(me) < FIGHT_RANGE * FIGHT_RANGE * 2.0)
            .filter(|e| e.distance_sq(me) < (FIGHT_RANGE + 1.62).powi(2))
            .map(|e| e.runtime_id)
    }

    /// Fights a mob until it is gone, or runs when hurt badly.
    pub async fn fight(&mut self, target: u64) -> SkillResult {
        let kind = self.entity(target).map(|e| short(&e.kind).to_owned()).unwrap_or_default();
        let tick = self.tick();
        self.log.collapsed(tick, &format!("fight {kind}"), &format!("reflex hostiles (fight {kind})"));
        crate::skills::equip_best(self, "sword").await;
        for _ in 0..400 {
            self.alive()?;
            let Some(e) = self.entity(target) else { return Ok(()) };
            let pos = e.feet();
            if self.bot.state().player.health < 6.0 {
                self.log.collapsed(tick, "flee", "reflex hostiles (flee, hurt)");
                let away = Goal::Away([pos.x as i32, pos.y as i32, pos.z as i32], 20.0);
                let mut nav = Navigator::new(away, walk_opts());
                for _ in 0..200 {
                    match nav.tick(&mut self.bot).await {
                        Ok(NavStatus::Arrived) | Err(_) => break,
                        Ok(_) => self.housekeeping(),
                    }
                }
                return Ok(());
            }
            match self.bot.attack(target).await {
                Ok(()) => self.step().await?,
                Err(ActionError::Disconnected) => return Err(SkillError::Disconnected),
                Err(_) => {
                    // Out of reach or out of sight: one tick closer.
                    let mut nav = Navigator::new(Goal::Near([pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32], 2.0), walk_opts());
                    for _ in 0..10 {
                        if matches!(nav.tick(&mut self.bot).await, Ok(NavStatus::Arrived) | Err(_)) {
                            break;
                        }
                        self.housekeeping();
                    }
                    self.bot.stop_pathing();
                }
            }
        }
        Ok(())
    }

    pub fn entity(&self, id: u64) -> Option<&Entity> {
        self.bot.state().entities.get(id).filter(|e| e.health().is_none_or(|h| h > 0.0))
    }

    /// Dropped items near a position, nearest first.
    pub fn drops_near(&self, at: [i32; 3], radius: f32) -> Vec<[i32; 3]> {
        let (cx, cy, cz) = (at[0] as f32 + 0.5, at[1] as f32, at[2] as f32 + 0.5);
        let mut drops: Vec<(f32, [i32; 3])> = self
            .bot
            .state()
            .entities
            .iter()
            .filter(|e| e.kind == ITEM_KIND)
            .map(|e| {
                let p = &e.position;
                ((p.x - cx).powi(2) + (p.y - cy).powi(2) + (p.z - cz).powi(2), [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32])
            })
            .filter(|(d, _)| *d <= radius * radius)
            .collect();
        drops.sort_by(|a, b| a.0.total_cmp(&b.0));
        drops.into_iter().map(|(_, p)| p).collect()
    }

    pub fn avoided(&self, p: [i32; 3]) -> bool {
        self.avoid.get(&p).is_some_and(|until| *until > self.tick())
    }

    pub fn avoid_for(&mut self, p: [i32; 3], ticks: u64) {
        let until = self.tick() + ticks;
        self.avoid.insert(p, until);
    }
}

/// Walking that digs and bridges with what the bag has.
pub fn walk_opts() -> GotoOpts {
    let mut opts = GotoOpts::default();
    opts.search.allow_dig = true;
    opts.search.allow_bridge = true;
    opts.give_up_ticks = Some(400);
    opts
}

pub fn dimension_name(d: i32) -> &'static str {
    match d {
        1 => "nether",
        2 => "end",
        _ => "overworld",
    }
}
