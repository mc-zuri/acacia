//! Lockstep against a real server: starts a lockstep BDS instance (`ACACIA_LOCKSTEP_BDS`), joins a
//! physics bot and checks
//!
//! - the bot ticks gated, one server tick per bot tick, faster than real time;
//! - a long walk gets no movement corrections;
//! - the server's gate turned off and on again takes the bot to real time and back.
//!
//! ```text
//! ACACIA_LOCKSTEP_BDS=<dir> cargo run --release -p acacia-survival --example lockstep [ticks]
//! ```

use std::time::{Duration, Instant};

use acacia_bot::client::Client;
use acacia_bot::pathfind::Goal;
use acacia_bot::{Bot, BotConfig, LockstepState};
use acacia_survival::server::{Instance, ServerOptions};

type Error = Box<dyn std::error::Error>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let ticks: u64 = std::env::args().nth(1).and_then(|t| t.parse().ok()).unwrap_or(2000);
    let mut options = ServerOptions::from_env("lockstep-check", 1)?;
    options.level_type = "FLAT".into();
    let started = Instant::now();
    let mut server = Instance::start(&options).await?;
    println!("server up on {} in {:.1} s ({})", server.address(), started.elapsed().as_secs_f64(), server.dir.display());
    let result = check(&mut server, ticks).await;
    server.stop().await;
    result
}

async fn check(server: &mut Instance, ticks: u64) -> Result<(), Error> {
    let builder = Client::builder(server.address()).offline("Lockstep").chunk_radius(6);
    let mut bot = Bot::connect(builder, BotConfig { physics: true, lockstep: true, ..BotConfig::default() }).await?;
    let joined = Instant::now();
    // Gated, moving, and the first `ended` in (it carries the level tick the count starts from).
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) || bot.lockstep_ticks().0 == 0 {
        if joined.elapsed() > Duration::from_secs(30) {
            return Err(format!("not gated 30 s after joining: {:?}", bot.lockstep()).into());
        }
        bot.wait_ticks(1).await?;
    }
    println!("gated {:.1} s after joining", joined.elapsed().as_secs_f64());
    let mut failed = 0;

    // One server tick a bot tick, faster than real time.
    let server_before = server_ticks(server).await;
    let (bot_before, level_before) = (bot.ticks(), bot.lockstep_ticks().0);
    let t = Instant::now();
    bot.wait_ticks(ticks as u32).await?;
    let wall = t.elapsed().as_secs_f64();
    let (bot_ran, level_ran) = (bot.ticks() - bot_before, bot.lockstep_ticks().0 - level_before);
    let server_ran = server_ticks(server).await.zip(server_before).map(|(a, b)| a - b);
    let rate = bot_ran as f64 / wall;
    println!("{bot_ran} bot ticks in {wall:.1} s ({rate:.0} a second); the server's level ticked {level_ran}, its gate counted {server_ran:?}");
    let (bot_part, server_part) = bot.lockstep_timing();
    let gated = bot.lockstep_ticks().1.max(1) as u32;
    println!("per tick: the bot's part {:?}, the server's and the wire's {:?}", bot_part / gated, server_part / gated);
    failed += verdict("one server tick a bot tick", level_ran == bot_ran);
    failed += verdict("faster than real time", rate > 20.0);

    // A long walk with no corrections.
    let start = bot.block_position().ok_or("no position")?;
    let corrections = bot.movement().map_or(0, |m| m.corrections);
    let t = Instant::now();
    let walk = bot.goto(Goal::XZ(start[0] + 200, start[2])).await;
    let corrected = bot.movement().map_or(0, |m| m.corrections) - corrections;
    println!("walked 200 blocks in {:.1} s: {walk:?}, {corrected} corrections, now at {:?}", t.elapsed().as_secs_f64(), bot.block_position());
    failed += verdict("the walk arrived", walk.is_ok());
    failed += verdict("no corrections on the walk", corrected == 0);

    // The server's gate off and on.
    server.console("lockstep off").await?;
    failed += verdict("gate off: real time", wait_state(&mut bot, LockstepState::RealTime).await);
    server.console("lockstep on").await?;
    failed += verdict("gate on: gated again", wait_state(&mut bot, LockstepState::Running).await);

    if let Ok(Some(status)) = server.lockstep_status().await {
        println!("server: {status}");
    }
    bot.disconnect().await;
    if failed > 0 { Err(format!("{failed} checks failed").into()) } else { Ok(()) }
}

fn verdict(what: &str, ok: bool) -> u32 {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    u32::from(!ok)
}

async fn wait_state(bot: &mut Bot, want: LockstepState) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if bot.lockstep() == want {
            return true;
        }
        if bot.wait_ticks(1).await.is_err() {
            return false;
        }
    }
    false
}

/// The gate's tick count from `lockstep status` (`... ticks N, ...`).
async fn server_ticks(server: &mut Instance) -> Option<u64> {
    let line = server.lockstep_status().await.ok()??;
    let at = line.find(" ticks ")? + " ticks ".len();
    line[at..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}
