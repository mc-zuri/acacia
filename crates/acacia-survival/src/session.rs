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
use crate::server::{Server, ServerOptions};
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
    let mut server = match Server::start(&server_options).await {
        Ok(s) => s,
        Err(e) => {
            result.error = Some(format!("server: {e}"));
            return result;
        }
    };
    let dir = server.dir().join("run");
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

async fn play(server: &mut Server, options: &SessionOptions, name: &str, dir: PathBuf, result: &mut SessionResult) -> Result<(), String> {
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
    let memory = Memory { reached: options.stage.reached.iter().map(|s| s.to_string()).collect(), ..Memory::default() };
    let mut ctx = Ctx::new(bot, log, memory);
    ctx.scan.poll(&ctx.bot);
    for command in kit_commands(options.stage.kit) {
        kit_step(&mut ctx, &command).await.map_err(|e| e.to_string())?;
    }
    ctx.bot.wait_ticks(20).await.map_err(|e| e.to_string())?;
    // The late stages play their own step: a death gives the kit again (into the End for the dragon).
    if matches!(options.stage.id, "nether" | "eyes" | "dragon") {
        ctx.after_death = kit_commands(options.stage.kit).into_iter().filter(|c| !c.starts_with("@base")).collect();
    }
    ctx.scan.poll(&ctx.bot);
    if !options.stage.kit.is_empty() {
        let line = format!("kit: {}", crate::milestones::stock(&ctx));
        ctx.say(&line);
        let line = format!("worn: {}", crate::skills::gear_line(&ctx));
        ctx.say(&line);
    }
    let mut run = Run::new(&options.until, options.max_ticks);
    let memory_path = dir.join("memory.json");
    result.outcome = if crate::combat::trial_foes(options.stage.id).is_some() || options.stage.id == "combat-arc" { crate::combat::trial(&mut ctx, options.stage.id).await } else { run.play(&mut ctx, &memory_path).await };
    ctx.memory.save(&memory_path);
    result.milestones = run.milestone_ticks.clone();
    result.deaths = run.deaths;
    result.ticks = ctx.tick();
    let summary = format!("play stopped: {:?}; milestones {:?}; {} deaths", result.outcome, result.milestones.iter().map(|(m, t, _)| format!("{m}@{t}")).collect::<Vec<_>>(), result.deaths);
    ctx.say(&summary);
    ctx.bot.disconnect().await;
    Ok(())
}

/// One step of a stage's kit: a command, or one the bot does itself: `@wear <item> <head|chest|
/// legs|feet>` (the piece put on), `@enchant` (its plain gear enchanted at a table it sets up).
/// A command into the End waits there until the player has arrived.
pub async fn kit_step(ctx: &mut Ctx, command: &str) -> Result<(), crate::ctx::SkillError> {
    use acacia_bot::survival::Destination;
    if let Some(rest) = command.strip_prefix("@wear ") {
        let (item, slot) = rest.split_once(' ').unwrap_or((rest, "chest"));
        let to = match slot {
            "head" => Destination::Head,
            "legs" => Destination::Legs,
            "feet" => Destination::Feet,
            _ => Destination::Chest,
        };
        if let Some(from) = ctx.bot.find_item(item)
            && let Err(e) = ctx.bot.equip(from, to).await
        {
            tracing::warn!(item, error = %e, "kit: could not wear");
        }
    } else if let Some(slot) = command.strip_prefix("@select ") {
        if let Ok(slot) = slot.trim().parse::<u8>()
            && let Err(e) = ctx.bot.select_hotbar(slot)
        {
            tracing::warn!(slot, error = %e, "kit: could not select the slot");
        }
    } else if let Some(level) = command.strip_prefix("@base ") {
        match crate::base::base_kit(ctx, level.trim()).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("kit: no base: {e}")),
            Ok(()) => {}
        }
    } else if command == "@enchant" {
        match crate::skills::enchant_gear(ctx).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("kit: enchanting failed: {e}")),
            Ok(()) => {}
        }
    } else {
        ctx.bot.client().command(command);
    }
    ctx.bot.wait_ticks(3).await?;
    if command.contains(" in the_end ") {
        for _ in 0..600 {
            if ctx.bot.state().player.dimension == 2 && ctx.bot.movement().is_some_and(|m| m.is_started()) {
                break;
            }
            ctx.bot.wait_ticks(1).await?;
        }
    }
    Ok(())
}

/// A stage's kit with its `@gear <tier>` written out (stages::best_gear).
fn kit_commands(kit: &[&str]) -> Vec<String> {
    kit.iter().flat_map(|c| match c.strip_prefix("@gear ") {
        Some(tier) => crate::stages::best_gear(tier),
        None => vec![c.to_string()],
    }).collect()
}
