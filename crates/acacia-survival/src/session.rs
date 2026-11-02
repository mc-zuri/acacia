//! One session: a lockstep server with a fresh world, a player given its stage's kit, and play
//! until the stage's milestone, out of ticks or stuck for good.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use acacia_bot::client::Client;
use acacia_bot::state::Trackers;
use acacia_bot::survival::AutoEat;
use acacia_bot::{Bot, BotConfig, LockstepState};
use serde::Serialize;

use crate::ctx::{Ctx, Log};
use crate::memory::Memory;
use crate::runner::{Outcome, Run};
use crate::server::{Instance, ServerOptions};
use crate::stages::Stage;

pub struct SessionOptions {
    pub stage: &'static Stage,
    pub seed: i64,
    pub until: String,
    pub max_ticks: u64,
    pub difficulty: String,
}

#[derive(Debug, Serialize)]
pub struct SessionResult {
    pub stage: String,
    pub seed: i64,
    pub until: String,
    pub outcome: Outcome,
    pub milestones: Vec<(String, u64, f64)>,
    pub deaths: u32,
    pub ticks: u64,
    pub wall_secs: f64,
    pub dir: PathBuf,
    pub error: Option<String>,
}

impl SessionResult {
    pub fn passed(&self) -> bool {
        self.outcome == Outcome::Reached
    }
}

pub async fn run(options: SessionOptions) -> SessionResult {
    let name = format!("{}-{}", options.stage.id, options.seed);
    let started = Instant::now();
    let mut result = SessionResult {
        stage: options.stage.id.to_owned(),
        seed: options.seed,
        until: options.until.clone(),
        outcome: Outcome::Disconnected,
        milestones: Vec::new(),
        deaths: 0,
        ticks: 0,
        wall_secs: 0.0,
        dir: PathBuf::new(),
        error: None,
    };
    let mut server_options = match ServerOptions::from_env(&name, options.seed) {
        Ok(o) => o,
        Err(e) => {
            result.error = Some(e.to_string());
            return result;
        }
    };
    server_options.difficulty = options.difficulty.clone();
    let mut server = match Instance::start(&server_options).await {
        Ok(s) => s,
        Err(e) => {
            result.error = Some(format!("server: {e}"));
            return result;
        }
    };
    let dir = server.dir.join("run");
    result.dir = dir.clone();
    match play(&mut server, &options, &name, dir.clone(), &mut result).await {
        Ok(()) => {}
        Err(e) => result.error = Some(e),
    }
    result.wall_secs = started.elapsed().as_secs_f64();
    let _ = std::fs::write(dir.join("result.json"), serde_json::to_string_pretty(&result).unwrap_or_default());
    server.stop().await;
    result
}

async fn play(server: &mut Instance, options: &SessionOptions, name: &str, dir: PathBuf, result: &mut SessionResult) -> Result<(), String> {
    let mut log = Log::new(name, dir.clone());
    log.line(0, &format!("seed {}, stage {}, until {}, {} difficulty, server {}", options.seed, options.stage.id, options.until, options.difficulty, server.address()));
    let builder = Client::builder(server.address()).offline("Survivor").chunk_radius(6);
    let config = BotConfig {
        physics: true,
        lockstep: true,
        trackers: Trackers { entities: true, ..Trackers::default() },
        events: acacia_bot::Events::CHAT,
        auto_eat: Some(AutoEat { below: 18.0, ..AutoEat::default() }),
        ..BotConfig::default()
    };
    let mut bot = Bot::connect(builder, config).await.map_err(|e| format!("connect: {e}"))?;
    let joined = Instant::now();
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) {
        if joined.elapsed() > Duration::from_secs(60) {
            return Err(format!("not in the world 60 s after joining (lockstep {:?})", bot.lockstep()));
        }
        bot.wait_ticks(1).await.map_err(|e| e.to_string())?;
    }
    bot.wait_ticks(20).await.map_err(|e| e.to_string())?;
    for command in options.stage.kit {
        bot.client().command(command);
        bot.wait_ticks(3).await.map_err(|e| e.to_string())?;
        // A teleport into another dimension: the next commands (effects) wait until it has arrived.
        if command.contains(" in the_end ") {
            for _ in 0..600 {
                if bot.state().player.dimension == 2 && bot.movement().is_some_and(|m| m.is_started()) {
                    break;
                }
                bot.wait_ticks(1).await.map_err(|e| e.to_string())?;
            }
        }
    }
    bot.wait_ticks(20).await.map_err(|e| e.to_string())?;
    let memory = Memory { reached: options.stage.reached.iter().map(|s| s.to_string()).collect(), ..Memory::default() };
    let mut ctx = Ctx::new(bot, log, memory);
    // The late stages play their own step: a death gives the kit again (into the End for the dragon).
    if matches!(options.stage.id, "nether" | "eyes" | "dragon") {
        ctx.after_death = options.stage.kit.iter().map(|c| c.to_string()).collect();
    }
    ctx.scan.poll(&ctx.bot);
    if !options.stage.kit.is_empty() {
        let line = format!("kit: {}", crate::milestones::stock(&ctx));
        ctx.say(&line);
    }
    let mut run = Run::new(&options.until, options.max_ticks);
    let memory_path = dir.join("memory.json");
    result.outcome = run.play(&mut ctx, &memory_path).await;
    ctx.memory.save(&memory_path);
    result.milestones = run.milestone_ticks.clone();
    result.deaths = run.deaths;
    result.ticks = ctx.tick();
    let summary = format!("play stopped: {:?}; milestones {:?}; {} deaths", result.outcome, result.milestones.iter().map(|(m, t, _)| format!("{m}@{t}")).collect::<Vec<_>>(), result.deaths);
    ctx.say(&summary);
    ctx.bot.disconnect().await;
    Ok(())
}
