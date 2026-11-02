//! Does a spawner spawn under lockstep? Puts a bot by a known blaze spawner (seed and position as
//! arguments), lets ticks pass and asks the server's console what is about.
//!
//! ```text
//! cargo run --release -p acacia-survival --example spawner_probe -- <seed> <x> <y> <z> [ticks]
//! ```

use std::time::Duration;

use acacia_bot::client::Client;
use acacia_bot::state::Trackers;
use acacia_bot::{Bot, BotConfig, LockstepState};
use acacia_survival::server::{Instance, ServerOptions};

type Error = Box<dyn std::error::Error>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = args.first().and_then(|a| a.parse().ok()).ok_or("seed")?;
    let at: Vec<i32> = args.iter().skip(1).take(3).filter_map(|a| a.parse().ok()).collect();
    let ticks: u32 = args.get(4).and_then(|a| a.parse().ok()).unwrap_or(1500);
    let mut server = Instance::start(&ServerOptions::from_env("spawner-probe", seed)?).await?;
    let builder = Client::builder(server.address()).offline("Probe").chunk_radius(6);
    let config = BotConfig { physics: true, lockstep: true, trackers: Trackers { entities: true, ..Trackers::default() }, ..BotConfig::default() };
    let mut bot = Bot::connect(builder, config).await?;
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) {
        bot.wait_ticks(1).await?;
    }
    for c in ["gamerule domobspawning", "difficulty normal", "effect @s resistance 9999 4", "effect @s fire_resistance 9999 0"] {
        bot.client().command(c);
        bot.wait_ticks(3).await?;
    }
    let by_portal = std::env::var("PROBE_PORTAL").is_ok();
    if by_portal {
        // A lit portal beside the player, walked into, as a session goes.
        let p = bot.block_position().ok_or("no position")?;
        let o = [p[0] + 2, p[1], p[2]];
        bot.client().command(&format!("fill {} {} {} {} {} {} obsidian", o[0], o[1] - 1, o[2], o[0] + 3, o[1] + 3, o[2]));
        bot.wait_ticks(3).await?;
        bot.client().command(&format!("fill {} {} {} {} {} {} air", o[0] + 1, o[1], o[2], o[0] + 2, o[1] + 2, o[2]));
        bot.wait_ticks(3).await?;
        bot.client().command(&format!("setblock {} {} {} fire", o[0] + 1, o[1], o[2]));
        bot.wait_ticks(10).await?;
        println!("portal block: {:?}", bot.block_name([o[0] + 1, o[1], o[2]]));
        let log = acacia_survival::ctx::Log::new("probe", std::path::PathBuf::from("target/survival-o/probe"));
        let mut ctx = acacia_survival::ctx::Ctx::new(bot, log, Default::default());
        acacia_survival::nether::through(&mut ctx, [o[0] + 1, o[1], o[2]], 1).await.map_err(|e| e.to_string())?;
        bot = ctx.bot;
        bot.client().command(&format!("tp @s {} {} {}", at[0], at[1] - 3, at[2]));
        bot.wait_ticks(40).await?;
    } else {
        bot.client().command(&format!("execute in nether run tp @s {} {} {}", at[0], at[1] - 3, at[2]));
    }
    for _ in 0..600 {
        if bot.state().player.dimension == 1 && bot.movement().is_some_and(|m| m.is_started()) {
            break;
        }
        bot.wait_ticks(1).await?;
    }
    println!("in the nether at {:?}; block at the spawner: {:?}", bot.block_position(), bot.block_name([at[0], at[1], at[2]]));
    for round in 0..(ticks / 300) {
        bot.wait_ticks(300).await?;
        let me = bot.state().player.position.clone();
        let mut kinds: Vec<String> = bot.state().entities.iter().filter(|e| e.distance_sq(&me) < 48.0 * 48.0).map(|e| e.kind.clone()).collect();
        kinds.sort();
        println!("after {} ticks: {} entities about: {:?}", (round + 1) * 300, kinds.len(), kinds);
    }
    for c in ["testfor @e[type=blaze]", "gamerule"] {
        if let Ok(Some(l)) = server.ask(c, |l| l.contains("blaze") || l.contains("domobspawning") || l.contains("No targets") || l.contains("Found"), Duration::from_secs(5)).await {
            println!("console {c}: {l}");
        }
    }
    bot.disconnect().await;
    server.stop().await;
    Ok(())
}
