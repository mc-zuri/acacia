//! The way home after the dragon: in the End with the dragon killed by command, the exit portal waited
//! for, then walked into as the survival player does after its fight; says whether it got home.
//!
//! ```text
//! cargo run --release -p acacia-survival --example exit_portal -- [seed]
//! ```

use acacia_bot::client::Client;
use acacia_bot::state::Trackers;
use acacia_bot::{Bot, BotConfig, LockstepState};
use acacia_survival::ctx::{Ctx, Log};
use acacia_survival::end;
use acacia_survival::server::{Instance, ServerOptions};

type Error = Box<dyn std::error::Error>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let seed: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(818);
    let out = std::path::PathBuf::from("target/survival-o/exit-portal");
    std::fs::create_dir_all(&out)?;
    let mut server = Instance::start(&ServerOptions::from_env("exit-portal", seed)?).await?;
    let builder = Client::builder(server.address()).offline("Home").chunk_radius(6);
    let config = BotConfig { physics: true, lockstep: true, trackers: Trackers { entities: true, ..Trackers::default() }, ..BotConfig::default() };
    let mut bot = Bot::connect(builder, config).await?;
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) {
        bot.wait_ticks(1).await?;
    }
    for c in ["difficulty peaceful", "effect @s resistance 99999 4", "execute in the_end run tp @s 0 100 30"] {
        bot.client().command(c);
        bot.wait_ticks(5).await?;
    }
    for _ in 0..1200 {
        if bot.state().player.dimension == 2 && bot.movement().is_some_and(|m| m.is_started()) {
            break;
        }
        bot.wait_ticks(1).await?;
    }
    // Where the fight leaves the player: on the island by the fountain.
    bot.client().command("tp @s 0 66 9");
    bot.wait_ticks(100).await?;
    bot.client().command("kill @e[type=ender_dragon]");
    let mut ctx = Ctx::new(bot, Log::new("home", out), Default::default());
    let mut portal = None;
    for _ in 0..120 {
        ctx.wait(20).await.map_err(|e| e.to_string())?;
        portal = end::exit_portal(&ctx);
        if portal.is_some() {
            break;
        }
    }
    let Some(portal) = portal else { return Err("no exit portal opened".into()) };
    println!("exit portal at {portal:?}; the player at {:?}", ctx.feet());
    let result = end::into_exit_portal(&mut ctx, portal).await;
    println!("into the exit portal: {result:?}; dimension {} at {:?}", ctx.dimension(), ctx.feet());
    ctx.bot.disconnect().await;
    server.stop().await;
    Ok(())
}
