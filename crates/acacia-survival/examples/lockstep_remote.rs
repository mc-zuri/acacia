//! Lockstep against a server already running (one not started by this crate): joins it offline with
//! lockstep on, runs a number of ticks and says how lockstep went and how fast.
//!
//! ```text
//! cargo run --release -p acacia-survival --example lockstep_remote -- <host:port> [ticks] [name]
//! ```

use std::time::{Duration, Instant};

use acacia_bot::client::Client;
use acacia_bot::{Bot, BotConfig, LockstepState};

type Error = Box<dyn std::error::Error>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let mut args = std::env::args().skip(1);
    let server = args.next().ok_or("usage: lockstep_remote <host:port> [ticks] [name]")?;
    let ticks: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(2000);
    let name = args.next().unwrap_or_else(|| "Probe".to_owned());
    let config = BotConfig { physics: true, lockstep: true, ..BotConfig::default() };
    let mut bot = Bot::connect(Client::builder(&server).offline(&name).chunk_radius(6), config).await?;
    let joined = Instant::now();
    while bot.movement().is_none_or(|m| !m.is_started()) {
        if joined.elapsed() > Duration::from_secs(60) {
            return Err("not in the world 60 s after joining".into());
        }
        bot.wait_ticks(1).await?;
    }
    // The hello's answer, or the fallback to real time.
    let asked = Instant::now();
    while bot.lockstep() != LockstepState::Running && asked.elapsed() < Duration::from_secs(5) {
        bot.wait_ticks(1).await?;
    }
    println!("lockstep after the hello: {:?}", bot.lockstep());
    let (start, from) = (Instant::now(), bot.lockstep_ticks().1);
    bot.wait_ticks(ticks as u32).await?;
    let wall = start.elapsed().as_secs_f64();
    let gated = bot.lockstep_ticks().1 - from;
    println!("{ticks} ticks in {wall:.2} s ({:.0} ticks/s); {gated} of them gated; lockstep {:?}", ticks as f64 / wall, bot.lockstep());
    bot.disconnect().await;
    Ok(())
}
