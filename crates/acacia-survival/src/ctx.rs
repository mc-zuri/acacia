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

/// Ticks in place with nothing new before the work is given up as stuck.
pub const STUCK_TICKS: u64 = 6000;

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
    /// Neither a new thing nor a dozen blocks of way for long: the work is given up, a failure of its
    /// milestone, rather than left to spin.
    Stuck(String),
}

impl SkillError {
    /// The work cannot go on here: the player died, is gone, or has something more urgent to do.
    pub fn fatal(&self) -> bool {
        matches!(self, SkillError::Died | SkillError::Disconnected | SkillError::Interrupted(_) | SkillError::Stuck(_))
    }

    pub fn code(&self) -> &'static str {
        match self {
            SkillError::Died => "DIED",
            SkillError::NotFound(_) => "NOT_FOUND",
            SkillError::NoPath(_) => "NO_PATH",
            SkillError::Failed(_) => "FAILED",
            SkillError::Disconnected => "DISCONNECTED",
            SkillError::Interrupted(_) => "INTERRUPTED",
            SkillError::Stuck(_) => "STUCK",
        }
    }
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkillError::Died | SkillError::Disconnected => write!(f, "{}", self.code()),
            SkillError::Interrupted(why) => write!(f, "{}: {why}", self.code()),
            SkillError::NotFound(m) | SkillError::NoPath(m) | SkillError::Failed(m) | SkillError::Stuck(m) => write!(f, "{}: {m}", self.code()),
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
    /// Where the player was when it last got a dozen blocks from the spot before, and when.
    pub stuck_anchor: ([i32; 3], i32, u64),
    /// Set when the player is stuck; every step fails with it until the runner clears it.
    pub stuck: Option<String>,
    /// Mobs a fight gave up on (no way to them, no clear shot), left alone until the tick.
    pub left_alone: HashMap<u64, u64>,
    /// Out for food: the starving check does not stop it.
    pub foraging: bool,
    /// Torches set down in tunnels.
    pub torches: Vec<[i32; 3]>,
    /// Fights nested in each other now.
    pub fight_depth: u32,
    /// Only what is near is sought: no spiral search off across the map (a bed's sheep).
    pub near_only: bool,
    /// Kinds of mob kept out of the world by command, every 40 ticks whatever the player is doing
    /// (`ACACIA_SURVIVAL_NO_MOBS=zombie,witch`; `ACACIA_SURVIVAL_NO_ZOMBIES=1` is every kind of zombie): no game
    /// rule spares one kind of mob.
    pub kept_out: Vec<String>,
    pub kept_out_at: u64,
    /// Mine trips nested in each other (a mine's torches need coal, coal is mined): only the outer one
    /// fetches torches, and no more than two deep.
    pub mine_depth: u32,
    /// No torch is made before this tick (the last craft was refused).
    pub torch_retry_at: u64,
    /// What is being gathered for stock (`#logs`): not taken out of the storage it is meant to fill.
    pub gathering: Option<String>,
    /// Fights begun with each mob, and its health when the first began.
    pub fight_starts: HashMap<u64, (u32, Option<f32>)>,
    /// The last housekeeping (wall time, tick, what it was doing), for the wall-clock watchdog.
    heartbeat: std::sync::Arc<std::sync::Mutex<(Instant, u64, String)>>,
    /// Commands that put the player back where its stage starts after a death (the dragon stage's
    /// way back into the End).
    pub after_death: Vec<String>,
    /// Aim corrections learnt per target (blocks added to the aim's height), from where its arrows went.
    pub aim_bias: HashMap<u64, f32>,
    /// In a fight with several: a draw of the bow is given up the moment something comes at the player.
    pub guarded_draw: bool,
    /// Arrows loosed per target (crystals left alone after a few).
    pub shots: HashMap<u64, u32>,
    /// The crystal being taken, kept until it is gone or left.
    pub crystal_target: Option<u64>,
    /// Where each crystal was found shootable from with a clear arc.
    pub shot_spots: std::collections::HashMap<u64, [i32; 3]>,
    /// Shot spots the walk did not reach, and how many each crystal had.
    pub bad_spots: Vec<[i32; 3]>,
    pub spot_misses: HashMap<u64, u32>,
    /// Targets shot with the lob (from above, over an edge the flat arc meets).
    pub lob: std::collections::HashSet<u64>,
    /// How far the last arrow passed from what it was shot at (above, to the right), when seen.
    pub last_miss: Option<(f32, f32)>,
    /// A learnt correction across the line of the shot, per target.
    pub aim_side: HashMap<u64, f32>,
    /// Caged crystals (their block) a tower has been put up beside already.
    pub uncaged: Vec<[i32; 3]>,
    /// Caged crystals put off until this tick (the dragon was about).
    pub cage_later: HashMap<u64, u64>,
    /// When the crystals given up on are tried again, at the soonest.
    pub crystal_retry_at: u64,
    /// The death (its tick) whose drops a trip back has gone for already.
    pub drops_fetched: Option<u64>,
    /// The dragon died in this run.
    pub dragon_killed: bool,
    /// The server's last death message for the player (`death.attack.zombie`).
    pub death_message: Option<String>,
    /// The height at the last look, for the fall reflex.
    last_height: f32,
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
/// Mobs that shoot are fought this near.
const RANGED_RANGE: f32 = 14.0;
/// Hostiles this near are fought.
const FIGHT_RANGE: f32 = 4.0;

impl Ctx {
    pub fn new(bot: Bot, log: Log, memory: Memory) -> Self {
        let deaths_seen = bot.state().player.deaths;
        let log_name = log.name.clone();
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
            last_height: 0.0,
            death_message: None,
            dragon_killed: false,
            aim_bias: HashMap::new(),
            guarded_draw: false,
            shots: HashMap::new(),
            crystal_target: None,
            shot_spots: Default::default(),
            bad_spots: Vec::new(),
            spot_misses: HashMap::new(),
            lob: Default::default(),
            last_miss: None,
            aim_side: HashMap::new(),
            uncaged: Vec::new(),
            cage_later: HashMap::new(),
            crystal_retry_at: 0,
            drops_fetched: None,
            after_death: Vec::new(),
            heartbeat: wall_watchdog(&log_name),
            stuck_anchor: ([0; 3], 0, 0),
            stuck: None,
            left_alone: HashMap::new(),
            foraging: false,
            torches: Vec::new(),
            fight_depth: 0,
            near_only: false,
            kept_out: kept_out(),
            kept_out_at: 0,
            mine_depth: 0,
            torch_retry_at: 0,
            gathering: None,
            fight_starts: HashMap::new(),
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
        let cell = if let Some(p) = self.bot.block_position() {
            p
        } else {
            let p = &self.bot.state().player.position;
            // The player's position is its eyes.
            [p.x.floor() as i32, (p.y - 1.62).floor() as i32, p.z.floor() as i32]
        };
        // On a block lower than a full one (soul sand, mud, a slab), the floor of the feet's height is
        // that block's own cell: the feet are in the one above it, where a path starts.
        // (As the pathfinder takes it: the feet half a block or more up the cell; a carpet's or a
        // snow layer's player is still in its cell.)
        let height = self.bot.movement().and_then(|m| m.position()).map_or(self.bot.state().player.position.y - 1.62, |p| p[1]);
        if height - cell[1] as f32 >= 0.5 && crate::skills::solid(self, cell) { [cell[0], cell[1] + 1, cell[2]] } else { cell }
    }

    /// Where the player's eyes are: the simulation's position (the tracked one follows the server, which
    /// for a player walking by itself is only its last teleport or correction).
    pub fn me(&self) -> acacia_client::proto::types::Vec3f {
        match self.bot.movement().and_then(|m| m.position()) {
            Some(p) => acacia_client::proto::types::Vec3f { x: p[0], y: p[1] + 1.62, z: p[2] },
            None => self.bot.state().player.position.clone(),
        }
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

    /// Full iron armor or better worn: the night's mobs are no reason to stop.
    pub fn armored(&self) -> bool {
        let inv = &self.bot.state().inventory;
        // Every piece on, three of them iron or better (golden boots for the piglins count).
        let tiers: Vec<Option<u8>> = (0..4).map(|i| inv.armor.get(i).and_then(|s| self.bot.state().item_name(s)).and_then(crate::knowledge::armor).map(|(_, t)| t as u8)).collect();
        tiers.iter().all(Option::is_some) && tiers.iter().filter(|t| t.is_some_and(|t| t >= crate::knowledge::IRON as u8)).count() >= 3
    }

    /// `Err(Interrupted)` when the night has come and the player is out under it (not sheltered,
    /// not deep underground), so the work stops for a shelter.
    pub fn night_check(&self) -> SkillResult {
        // Starving with nothing to eat: the work stops for the food hunt (the runner's), a long mining at 1
        // food and 3 hp went on otherwise until it died.
        if !self.sheltering
            && !self.foraging
            && self.dimension() == 0
            && self.bot.state().player.hunger <= 6.0
            && crate::milestones::food_in_bag(self) == 0
            && self.memory.reached("food")
        {
            return Err(SkillError::Interrupted("hungry"));
        }
        // At dusk with a bed, wherever it is: to bed as soon as the bed may be slept in, before the night's
        // mobs come (one near and the bed is "not safe").
        let dusk = (12_000..12_800).contains(&self.time_of_day());
        let home_bed = crate::base::built(self, crate::base::Room::Living) && crate::base::near_home(self, crate::skills::HOME_NIGHTS);
        if !self.sheltering && self.dimension() == 0 && dusk && (home_bed || crate::skills::bed_item(self).is_some_and(|b| crate::skills::owns(self, &b))) {
            return Err(SkillError::Interrupted("night"));
        }
        // A house near: every night in it, armor or not (in iron, out at night, the mobs of a mountain
        // killed it twice in a row).
        // (Not from the mine shut behind it: the walk home through the dark from its mouth met a spider.)
        let below = self.memory.mine.as_ref().is_some_and(|m| m.sealed && crate::mine::inside(m, self.feet()) && self.feet()[1] < m.stairs[0][1] - 3);
        if !self.sheltering && self.dimension() == 0 && self.is_night() && home_bed && !below {
            return Err(SkillError::Interrupted("night"));
        }
        if below {
            return Ok(());
        }
        if self.sheltering || self.dimension() != 0 || !self.is_night() || self.armored() {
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
        if let Some(why) = &self.stuck {
            return Err(SkillError::Stuck(why.clone()));
        }
        if self.falling_fast() {
            self.clutch().await?;
        }
        if self.short_of_air() {
            self.breathe().await?;
        }
        Ok(())
    }

    /// The simulation's height, and how far it fell since the last look.
    fn height(&self) -> f32 {
        self.bot.movement().and_then(|m| m.position()).map_or(self.bot.state().player.position.y - 1.62, |p| p[1])
    }

    /// Falling faster than a jump comes down, with a water bucket to land in.
    pub fn falling_fast(&mut self) -> bool {
        let y = self.height();
        let fell = self.last_height - y;
        self.last_height = y;
        if fell <= 0.6 || crate::planner::count(&self.bot, "water_bucket") == 0 {
            return false;
        }
        // A fall worth the bucket: the ground four blocks or more below (a jump's way down is not).
        let feet = self.feet();
        !(1..=4).any(|d| crate::skills::solid(self, [feet[0], feet[1] - d, feet[2]]))
    }

    /// A water bucket's landing: the bucket in hand, the water poured on the ground just before it is
    /// hit, taken up again after.
    pub async fn clutch(&mut self) -> SkillResult {
        let tick = self.tick();
        self.log.collapsed(tick, "fall", "reflex fall (water bucket)");
        // A refused swap (the slot changed under it) is no failure of what it was doing.
        if crate::skills::hold(self, "water_bucket").await.is_err() {
            self.last_height = self.height();
            return Ok(());
        }
        for _ in 0..80 {
            let feet = self.feet();
            let ground = (1..40).map(|d| [feet[0], feet[1] - d, feet[2]]).find(|p| crate::skills::solid(self, *p));
            let Some(ground) = ground else { break };
            let above = self.height() - (ground[1] + 1) as f32;
            if above <= 0.1 {
                break;
            }
            if above < 4.5 {
                if let Some(c) = self.bot.controls() {
                    c.pitch = 89.0;
                }
                if bounded(self.bot.use_item_on_block(ground, acacia_bot::interact::Face::Up)).await.is_ok() {
                    self.bot.wait_ticks(4).await?;
                    // Up again with the bucket, already in hand (the poured one emptied in place).
                    let water = [ground[0], ground[1] + 1, ground[2]];
                    let _ = bounded(self.bot.use_item_on_liquid(water)).await;
                    break;
                }
            }
            self.bot.wait_ticks(1).await?;
            self.alive()?;
        }
        if let Some(c) = self.bot.controls() {
            c.pitch = 0.0;
        }
        self.last_height = self.height();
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
        let mut last_y = self.feet()[1];
        for i in 0..200 {
            if let Some(c) = self.bot.controls() {
                c.jump = true;
                c.forward = if (i / 20) % 2 == 1 { 1.0 } else { 0.0 };
                c.pitch = -60.0;
            }
            self.bot.wait_ticks(1).await?;
            self.housekeeping();
            self.alive()?;
            let (air, max) = self.bot.state().player.air;
            if air >= max {
                break;
            }
            // Not rising (a block over the water: ice, a ledge, the cave's roof): what is over the head is
            // dug out, else it swims on to where the water is open (it drowned held under for a whole day).
            if i % 20 == 19 {
                let f = self.feet();
                if f[1] <= last_y {
                    let head = [f[0], f[1] + 2, f[2]];
                    let solid = self.bot.block_state(head).is_some_and(|b| !b.is_air() && !b.is_liquid() && !b.boxes.is_empty());
                    if solid {
                        let dig: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(crate::skills::dig(self, head));
                        let _ = dig.await;
                    }
                }
                last_y = self.feet()[1];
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
        if let Ok(mut beat) = self.heartbeat.lock() {
            *beat = (Instant::now(), tick, self.doing.clone());
        }
        // Not once a death is waiting for the runner: the respawn is not where it died.
        if self.bot.state().player.alive && self.bot.state().player.deaths == self.deaths_seen {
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
        // Due by time, not on a tick's number (a tick that is skipped would skip it).
        if !self.kept_out.is_empty() && tick >= self.kept_out_at {
            self.kept_out_at = tick + 40;
            for kind in &self.kept_out {
                self.bot.client().command(&format!("kill @e[type={kind}]"));
            }
        }
        if tick >= self.last_status + STATUS_EVERY {
            self.status();
        }
        if tick % 100 == 0 {
            // Junk the digging brings in (deepslate, dirt, netherrack) is no progress: a player mining
            // round and round in one spot would never be seen stuck.
            let owned: Vec<(String, u32)> =
                crate::planner::owned_all(&self.bot).into_iter().filter(|(n, _)| !crate::skills::is_junk(n) && !matches!(crate::knowledge::short(n), "cobblestone" | "cobbled_deepslate" | "stone")).collect();
            if let Some((kind, diagnosis)) = self.progress.check(tick, &owned) {
                let body = self.report_body();
                self.log.report(tick, kind, &format!("{diagnosis}; doing {}", self.doing), body);
            }
            self.stuck_check(tick);
        }
    }

    /// Fail fast: no new thing and no dozen blocks of way for [`STUCK_TICKS`] (a night in shelter apart).
    fn stuck_check(&mut self, tick: u64) {
        let (feet, dimension) = (self.feet(), self.dimension());
        let (at, dim, since) = self.stuck_anchor;
        if dim != dimension || crate::scan::dist2(at, feet) > 12 * 12 || since == 0 {
            self.stuck_anchor = (feet, dimension, tick);
            return;
        }
        if self.sheltering || self.stuck.is_some() || !self.bot.state().player.alive {
            self.stuck_anchor.2 = tick;
            return;
        }
        let idle = self.progress.idle(tick);
        if tick - since >= STUCK_TICKS && idle >= STUCK_TICKS {
            let why = format!("{} ticks in place at {} {} {} with nothing new; doing {}", tick - since, feet[0], feet[1], feet[2], self.doing);
            self.say(&format!("stuck: {why}"));
            self.stuck = Some(why);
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
            "around": self.around(),
        })
    }

    /// The blocks round the feet (3 by 3, from one under to two over), each `dx,dy,dz name`: what holds
    /// a stuck player where it is.
    fn around(&self) -> Vec<String> {
        let f = self.feet();
        let mut out = Vec::new();
        for dy in -1..=2 {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let name = self.bot.block_name([f[0] + dx, f[1] + dy, f[2] + dz]).map_or("?".to_owned(), |b| crate::knowledge::short(b).to_owned());
                    out.push(format!("{dx},{dy},{dz} {name}"));
                }
            }
        }
        out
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

    pub async fn walk_with(&mut self, goal: Goal, mut opts: GotoOpts) -> SkillResult {
        // From in the mine to somewhere out of it: up its staircase first, never a way dug of the walk's own.
        if let Some(m) = &self.memory.mine
            && crate::mine::inside(m, self.feet())
            && !goal_in_mine(&goal, &m.dug)
            && self.dimension() == 0
        {
            Box::pin(crate::mine::leave(self)).await?;
        }
        // In the End a bridge leads out over the void: no bridging there.
        if self.dimension() == 2 {
            opts.search.allow_bridge = false;
        }
        // The house's walls and roof, its bed, chests, stations and torches never broken or built into by a
        // walk (its bed went once a day, dug through by the paths in and out).
        if self.dimension() == 0 && opts.search.keep.is_none() {
            let keep = crate::base::kept_cells(self);
            if !keep.is_empty() {
                opts.search.keep = Some(std::sync::Arc::new(keep));
            }
        }
        let mut nav = Navigator::new(goal.clone(), opts.clone());
        let mut fights = 0;
        // Progress: the nearest it has come, and when; a walk that gets no nearer for long gives up.
        let (mut best, mut best_at) = (goal_distance(&goal, self.feet()), self.tick());
        loop {
            let now = self.tick();
            let d = goal_distance(&goal, self.feet());
            if d + 1.5 < best {
                (best, best_at) = (d, now);
            } else if now - best_at > NO_NEARER_TICKS {
                self.bot.stop_pathing();
                return Err(SkillError::NoPath(format!("{goal:?}: no nearer than {best:.0} for {NO_NEARER_TICKS} ticks")));
            }
            if now % 40 == 0 && self.bot.state().player.hunger < 14.0 && self.threat().is_none() {
                self.bot.stop_pathing();
                crate::skills::eat(self).await?;
                nav = Navigator::new(goal.clone(), opts.clone());
            }
            self.alive()?;
            self.night_check()?;
            // Stuck meanwhile: the walk ends with it (a walk ticks by itself, not by `step`).
            if let Some(why) = &self.stuck {
                self.bot.stop_pathing();
                return Err(SkillError::Stuck(why.clone()));
            }
            if self.short_of_air() {
                self.breathe().await?;
                nav = Navigator::new(goal.clone(), opts.clone());
                continue;
            }
            if self.falling_fast() {
                self.bot.stop_pathing();
                self.clutch().await?;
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
        let me = &self.me();
        let near = self
            .bot
            .state()
            .entities
            .nearest(me, |e| {
                !self.is_left_alone(e.runtime_id)
                    // Not one dying (its health gone, still shown a moment): a fight with it ends before it
                    // begins, and the reflex picked it again and again.
                    && e.health().is_none_or(|h| h > 0.0)
                    && is_hostile(&e.kind)
                    && e.distance_sq(me) < FIGHT_RANGE * FIGHT_RANGE * 2.0
                    // An enderman leaves a player be until it is looked at or hit; one that came up
                    // to the player is angry.
                    && (short(&e.kind) != "enderman" || e.distance_sq(me) < 3.0 * 3.0)
                    // In the End under a pumpkin, none comes for the player: a blow at one that wandered
                    // near only set them on it, and the fights drew it about under the dragon's breath.
                    && !(short(&e.kind) == "enderman" && self.dimension() == 2)
                    // A drowned is no fight for a player in the water (it swims, the player cannot strike
                    // well): the way out is to the land, not at it.
                    && short(&e.kind) != "drowned"
            })
            .filter(|e| e.distance_sq(me) < (FIGHT_RANGE + 1.62).powi(2))
            .map(|e| e.runtime_id);
        // Those that shoot are met before they wear the player down from afar; but not by a player in poor
        // gear: chasing a skeleton about the trees in no armor wore it down to a zombie's blow.
        if near.is_none() && !self.armored() {
            return None;
        }
        near.or_else(|| {
            self.bot
                .state()
                .entities
                .nearest(me, |e| {
                    !self.is_left_alone(e.runtime_id)
                        && e.health().is_none_or(|h| h > 0.0)
                        && matches!(short(&e.kind), "skeleton" | "stray" | "bogged" | "pillager" | "blaze" | "wither_skeleton")
                        && e.distance_sq(me) < RANGED_RANGE * RANGED_RANGE
                })
                .map(|e| e.runtime_id)
        })
    }

    /// Fights a mob until it is gone, or runs when hurt badly. A fight inside a fight inside a fight (a heal's
    /// hole fighting what comes, a brawl's wall, the heal again) is not begun: the stack overflowed at 1 hp.
    pub async fn fight(&mut self, target: u64) -> SkillResult {
        if self.fight_depth >= 3 {
            return self.wait(1).await;
        }
        self.fight_depth += 1;
        let result = Box::pin(self.fight_inner(target)).await;
        self.fight_depth -= 1;
        result
    }

    async fn fight_inner(&mut self, target: u64) -> SkillResult {
        // In the overworld with a shield: several mobs, or one that shoots or blows up, fought all together
        // (crate::combat), the shield turned where the harm comes from.
        if self.dimension() == 0 && !self.sheltering && self.shield_in_hand() {
            let foes = crate::combat::foes(self);
            let near: Vec<&crate::combat::Foe> = foes.iter().filter(|f| f.dist < 16.0).collect();
            if near.len() >= 2 || near.iter().any(|f| matches!(f.kind.as_str(), "creeper" | "skeleton" | "stray" | "bogged" | "witch")) {
                let tick = self.tick();
                let kinds: Vec<&str> = near.iter().map(|f| f.kind.as_str()).collect();
                self.log.collapsed(tick, "brawl", &format!("reflex hostiles (brawl: {})", kinds.join(", ")));
                return Box::pin(crate::combat::brawl(self, 1200)).await;
            }
        }
        // Without one (the first days): no fight with several, nor with what shoots or blows up; the
        // fight's own way is to dig in (crate::combat, bare).
        if self.dimension() == 0 && !self.sheltering && !self.shield_in_hand() {
            let foes = crate::combat::foes(self);
            let many = foes.iter().filter(|f| f.dist < 8.0).count() >= 2;
            let deadly = foes.iter().any(|f| (f.kind == "creeper" && f.dist < 6.0) || (matches!(f.kind.as_str(), "skeleton" | "stray" | "bogged" | "witch") && f.dist < 12.0));
            if many || deadly {
                let tick = self.tick();
                self.log.collapsed(tick, "dig in", "reflex hostiles (several or deadly, no shield: dig in)");
                return Box::pin(crate::combat::brawl(self, 2400)).await;
            }
        }
        let kind = self.entity(target).map(|e| short(&e.kind).to_owned()).unwrap_or_default();
        let tick = self.tick();
        self.log.collapsed(tick, &format!("fight {kind}"), &format!("reflex hostiles (fight {kind})"));
        crate::skills::equip_best(self, "sword").await;
        // A fight that gets nowhere (the mob behind a wall, out of reach and out of a clear shot) is
        // given up and the mob left alone a while, never fought on for good.
        let (start_tick, start_health) = (self.tick(), self.entity(target).and_then(|e| e.health()));
        // Fights begun with the same mob time after time, each ending short (out of reach, under water):
        // after eight with it unhurt, it is left alone (a drowned fought four thousand times over).
        let starts = self.fight_starts.entry(target).or_insert((0, start_health));
        starts.0 += 1;
        // Never a creeper: backing off it is no fight it is hurt by, and one left alone walked into the house
        // and blew up there.
        if kind != "creeper" && starts.0 >= 8 && start_health.zip(starts.1).is_none_or(|(now, then)| now >= then) {
            let n = starts.0;
            self.fight_starts.remove(&target);
            self.left_alone.insert(target, self.tick() + 2400);
            self.say(&format!("left the {kind} alone: {n} fights and unhurt"));
            return Ok(());
        }
        let mut closest = f32::MAX;
        let mut closer_at = start_tick;
        for _ in 0..400 {
            self.alive()?;
            let Some(e) = self.entity(target) else { return Ok(()) };
            let pos = e.feet();
            let d2 = e.distance_sq(&self.me());
            if d2 < closest - 1.0 {
                closest = d2;
                closer_at = self.tick();
            }
            let hurt = e.health().zip(start_health).is_some_and(|(now, then)| now < then);
            if !self.sheltering && !hurt && self.tick() - closer_at > 300 && self.tick() - start_tick > 300 {
                self.left_alone.insert(target, self.tick() + 1200);
                self.say(&format!("left the {kind} alone: no nearer and unhurt in {} ticks", self.tick() - start_tick));
                return Ok(());
            }
            // In a shelter: hit what reaches in, never step out after it.
            if self.sheltering {
                if crate::ctx::bounded(self.bot.attack(target)).await.is_err() {
                    return Ok(());
                }
                self.step().await?;
                continue;
            }
            // Those that hit hard up close or shoot back (wither skeletons, skeletons, blazes) are shot
            // while they are still off; the sword once they are near.
            // (Not blazes: they hover off and dodge about, and an arrow at one mostly misses where the
            // sword kills it when it comes near; the farm shoots those high above.)
            let shooter = matches!(kind.as_str(), "wither_skeleton" | "skeleton" | "stray" | "bogged");
            if shooter
                && e.distance_sq(&self.me()) > 4.5 * 4.5
                && crate::planner::count(&self.bot, "bow") > 0
                && crate::planner::count(&self.bot, "arrow") > 0
                && crate::nether::clear_shot(self, target)
            {
                Box::pin(crate::nether::shoot(self, target)).await?;
                crate::skills::equip_best(self, "sword").await;
                continue;
            }
            // A creeper is not met with a sword: shot from afar, else left behind. Nor a witch (its
            // harming potions from range, its own healing: nine deaths at one witch's hut by the spawn).
            if kind == "creeper" || kind == "witch" {
                let me = self.me();
                let far = e.distance_sq(&me) > 5.0 * 5.0;
                if far && crate::planner::count(&self.bot, "bow") > 0 && crate::planner::count(&self.bot, "arrow") > 0 && crate::nether::clear_shot(self, target) {
                    crate::nether::shoot(self, target).await?;
                    continue;
                }
                self.log.collapsed(tick, &kind, &format!("reflex {kind} (back away)"));
                let away = if kind == "witch" { 24.0 } else { 10.0 };
                let mut nav = Navigator::new(Goal::Away([pos.x as i32, pos.y as i32, pos.z as i32], away), walk_opts());
                for _ in 0..80 {
                    match nav.tick(&mut self.bot).await {
                        Ok(NavStatus::Arrived) | Err(_) => break,
                        Ok(_) => self.housekeeping(),
                    }
                }
                self.bot.stop_pathing();
                return Ok(());
            }
            // Hurt: walled in to heal where it stands (a mob cannot follow into the gap), when there are
            // blocks for it; else away.
            // (Not in the End: walls round the player there are a trap the dragon's breath fills; the
            // fight with the dragon heals in its own way, away from the breath.)
            if self.bot.state().player.health < 10.0 && !self.sheltering && self.dimension() != 2 && crate::skills::has_building_block(self) {
                Box::pin(crate::skills::hide_and_heal(self, 18.0)).await?;
                return Ok(());
            }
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
            // A critical blow: a jump, and the swing on the way down (half again the damage), when the
            // mob is in reach and the player stands on the ground; then the mob's guard after a hit
            // waited out. Swinging every tick wasted most blows on that guard.
            let in_reach = self.entity(target).is_some_and(|e| e.distance_sq(&self.me()) < 3.0 * 3.0);
            let grounded = self.bot.movement().is_some_and(|m| m.on_ground());
            if in_reach && grounded && !self.sheltering {
                if let Some(c) = self.bot.controls() {
                    c.jump = true;
                }
                self.step().await?;
                self.step().await?;
                if let Some(c) = self.bot.controls() {
                    c.jump = false;
                }
                for _ in 0..4 {
                    self.step().await?;
                }
            }
            match crate::ctx::bounded(self.bot.attack(target)).await {
                Ok(()) => {
                    self.step().await?;
                    if in_reach {
                        for _ in 0..3 {
                            self.step().await?;
                        }
                    }
                }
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

    /// Whether a shield is in the off hand (where a sneak raises it).
    pub fn shield_in_hand(&self) -> bool {
        let state = self.bot.state();
        state.item_name(&state.inventory.offhand).is_some_and(|n| short(n) == "shield")
    }

    /// A mob a fight gave up on a little while ago.
    /// An entity let be a while (a sheep sheared: its wool grows back).
    pub fn leave_alone(&mut self, id: u64) {
        let until = self.tick() + 6000;
        self.left_alone.insert(id, until);
    }

    pub fn is_left_alone(&self, id: u64) -> bool {
        self.left_alone.get(&id).is_some_and(|until| *until > self.tick())
    }

    /// Water at the feet or the head.
    pub fn in_water(&self) -> bool {
        let f = self.feet();
        [f, [f[0], f[1] + 1, f[2]]].iter().any(|p| self.bot.block_name(*p).is_some_and(|b| b.contains("water")))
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
        self.avoid.get(&p).is_some_and(|until| *until > self.tick()) || (self.dimension() == 0 && crate::base::part_of_base(self, p))
    }

    pub fn avoid_for(&mut self, p: [i32; 3], ticks: u64) {
        let until = self.tick() + ticks;
        self.avoid.insert(p, until);
    }
}

/// The wall time one bot action may take: past it the action counts as timed out, so nothing
/// waits forever on an answer that will not come.
const ACT_WALL: std::time::Duration = std::time::Duration::from_secs(20);

pub async fn bounded<T>(action: impl std::future::Future<Output = Result<T, ActionError>>) -> Result<T, ActionError> {
    tokio::time::timeout(ACT_WALL, action).await.unwrap_or_else(|_| {
        tracing::warn!("a bot action took over {} s of wall time", ACT_WALL.as_secs());
        Err(ActionError::Timeout)
    })
}

/// Ticks a walk may go without getting nearer to its goal.
const NO_NEARER_TICKS: u64 = 1500;

/// How far a position is from a goal (blocks).
pub fn goal_distance(goal: &Goal, p: [i32; 3]) -> f32 {
    let d = |q: &[i32; 3]| (((p[0] - q[0]).pow(2) + (p[1] - q[1]).pow(2) + (p[2] - q[2]).pow(2)) as f32).sqrt();
    match goal {
        Goal::Block(q) => d(q),
        Goal::Near(q, r) => (d(q) - r).max(0.0),
        Goal::XZ(x, z) => (((p[0] - x).pow(2) + (p[2] - z).pow(2)) as f32).sqrt(),
        Goal::Y(y) => (p[1] - y).abs() as f32,
        Goal::Or(goals) => goals.iter().map(|g| goal_distance(g, p)).fold(f32::MAX, f32::min),
        Goal::Away(q, r) => (r - d(q)).max(0.0),
    }
}

/// A thread that says so when the play loop has been quiet for a minute of wall time (a wait
/// that never ends inside an action).
fn wall_watchdog(name: &str) -> std::sync::Arc<std::sync::Mutex<(Instant, u64, String)>> {
    let beat = std::sync::Arc::new(std::sync::Mutex::new((Instant::now(), 0, String::new())));
    let (weak, name) = (std::sync::Arc::downgrade(&beat), name.to_owned());
    std::thread::spawn(move || {
        let mut reported = 0u64;
        while let Some(beat) = weak.upgrade() {
            let (at, tick, doing) = beat.lock().map(|b| b.clone()).unwrap_or((Instant::now(), 0, String::new()));
            drop(beat);
            let quiet = at.elapsed().as_secs();
            if quiet >= 60 && quiet / 60 > reported {
                reported = quiet / 60;
                println!("[{name}] t{tick} wall stall: the play loop has been quiet for {quiet} s; doing {doing}");
            } else if quiet < 60 {
                reported = 0;
            }
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });
    beat
}

/// Walking that digs and bridges with what the bag has.
/// Whether a goal lies in the mine's own cells (a walk there stays inside it).
fn goal_in_mine(goal: &Goal, dug: &std::collections::HashSet<[i32; 3]>) -> bool {
    match goal {
        Goal::Block(p) => dug.contains(p),
        Goal::Near(p, r) => *r <= 3.0 && (dug.contains(p) || dug.contains(&[p[0], p[1] - 1, p[2]]) || dug.contains(&[p[0], p[1] + 1, p[2]])),
        _ => false,
    }
}

pub fn walk_opts() -> GotoOpts {
    let mut opts = GotoOpts::default();
    opts.search.allow_dig = true;
    opts.search.allow_bridge = true;
    // A search that cannot find a way gives up soon: it holds the gated ticks while it runs.
    opts.search.budget = std::time::Duration::from_millis(500);
    // Still water is crossed by boat when the bag has one.
    opts.search.boats = true;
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

/// The kinds of mob kept out of the world (see `Ctx::kept_out`).
fn kept_out() -> Vec<String> {
    let mut kinds: Vec<String> = std::env::var("ACACIA_SURVIVAL_NO_MOBS").map(|v| v.split(',').map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()).collect()).unwrap_or_default();
    if std::env::var("ACACIA_SURVIVAL_NO_ZOMBIES").is_ok_and(|v| v == "1") {
        kinds.extend(["zombie", "zombie_villager_v2", "zombie_villager", "husk", "drowned"].map(String::from));
    }
    kinds
}
