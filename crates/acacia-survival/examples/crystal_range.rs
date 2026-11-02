//! The End's crystals as a shooting range: how often an arrow aimed the way the survival player aims
//! one destroys a crystal. In the End with the dragon gone and no mobs (peaceful), the island is
//! recorded (every crystal, each pillar's top and cage, and the ground's height round the fountain)
//! to `end-layout.json`; then each crystal is shot at from the spot the player would choose, with
//! the arc it would choose (flat or lob), until it breaks, and put back and shot again for each round.
//!
//! ```text
//! cargo run --release -p acacia-survival --example crystal_range -- [seed] [rounds]
//! ```

use std::collections::BTreeMap;

use acacia_bot::client::Client;
use acacia_bot::pathfind::Goal;
use acacia_bot::state::Trackers;
use acacia_bot::{Bot, BotConfig, LockstepState};
use acacia_survival::ctx::{Ctx, Log};
use acacia_survival::server::{Instance, ServerOptions};
use acacia_survival::{end, nether, skills};

type Error = Box<dyn std::error::Error>;

const CRYSTAL: &str = "minecraft:ender_crystal";

/// One crystal shot at until it broke (or the shots ran out).
struct Trial {
    crystal: [f32; 3],
    spot: Option<[i32; 3]>,
    lob: bool,
    distance: f32,
    shots: u32,
    broke: bool,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(818);
    let rounds: u32 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(3);
    let out = std::path::PathBuf::from("target/survival-o/crystal-range");
    std::fs::create_dir_all(&out)?;
    let mut server = Instance::start(&ServerOptions::from_env("crystal-range", seed)?).await?;
    let builder = Client::builder(server.address()).offline("Range").chunk_radius(6);
    let config = BotConfig { physics: true, lockstep: true, trackers: Trackers { entities: true, ..Trackers::default() }, ..BotConfig::default() };
    let mut bot = Bot::connect(builder, config).await?;
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) {
        bot.wait_ticks(1).await?;
    }
    for c in [
        "difficulty peaceful",
        "replaceitem entity @s slot.hotbar 0 bow",
        "give @s arrow 64",
        "give @s arrow 64",
        "give @s arrow 64",
        "give @s arrow 64",
        "give @s cobblestone 64",
        "give @s diamond_pickaxe",
        "effect @s resistance 99999 4",
        "effect @s slow_falling 90 0",
        "execute in the_end run tp @s 0 100 30",
    ] {
        bot.client().command(c);
        bot.wait_ticks(5).await?;
    }
    for _ in 0..1200 {
        if bot.state().player.dimension == 2 && bot.movement().is_some_and(|m| m.is_started()) {
            break;
        }
        bot.wait_ticks(1).await?;
    }
    // The dragon away; the crystals stay on their pillars.
    bot.wait_ticks(100).await?;
    bot.client().command("kill @e[type=ender_dragon]");
    bot.wait_ticks(400).await?;
    let log = Log::new("range", out.clone());
    let mut ctx = Ctx::new(bot, log, Default::default());
    // Down on the island, by the fountain, where every pillar is in sight.
    let _ = ctx.walk(Goal::Near([0, 64, 20], 3.0)).await;
    ctx.wait(100).await.map_err(|e| e.to_string())?;
    let mut crystals: Vec<[f32; 3]> = ctx.bot.state().entities.iter().filter(|e| e.kind == CRYSTAL).map(|e| [e.position.x, e.position.y, e.position.z]).collect();
    crystals.sort_by(|a, b| a[2].atan2(a[0]).total_cmp(&b[2].atan2(b[0])));
    println!("{} crystals: {:?}", crystals.len(), crystals.iter().map(|c| format!("{:.1} {:.1} {:.1}", c[0], c[1], c[2])).collect::<Vec<_>>());
    record(&ctx, &crystals, &out.join("end-layout.json"))?;
    let mut trials: Vec<Trial> = Vec::new();
    for round in 0..rounds {
        for at in &crystals {
            // Put back if the last round broke it.
            if nearest_crystal(&ctx, *at).is_none() {
                ctx.bot.client().command(&format!("summon ender_crystal {} {} {}", at[0], at[1], at[2]));
                ctx.wait(20).await.map_err(|e| e.to_string())?;
            }
            let trial = shoot_until_broken(&mut ctx, *at).await.map_err(|e| e.to_string())?;
            println!(
                "round {round} crystal {:.0} {:.0} {:.0}: {} after {} shot(s) from {:?} ({}, {:.0} blocks)",
                at[0],
                at[1],
                at[2],
                if trial.broke { "broke" } else { "stood" },
                trial.shots,
                trial.spot,
                if trial.lob { "lob" } else { "flat" },
                trial.distance
            );
            trials.push(trial);
        }
    }
    report(&trials);
    ctx.bot.disconnect().await;
    server.stop().await;
    Ok(())
}

fn nearest_crystal(ctx: &Ctx, at: [f32; 3]) -> Option<u64> {
    ctx.bot
        .state()
        .entities
        .iter()
        .filter(|e| e.kind == CRYSTAL && (e.position.x - at[0]).abs() < 1.5 && (e.position.z - at[2]).abs() < 1.5 && (e.position.y - at[1]).abs() < 2.0)
        .map(|e| e.runtime_id)
        .next()
}

async fn shoot_until_broken(ctx: &mut Ctx, at: [f32; 3]) -> Result<Trial, acacia_survival::ctx::SkillError> {
    let target = [at[0], at[1] + nether::aim_height("ender_crystal"), at[2]];
    let mut trial = Trial { crystal: at, spot: None, lob: false, distance: 0.0, shots: 0, broke: false };
    // A cage: the player's way with it (a tower up beside it, the bars broken), then shot as any.
    if end::caged(ctx, at) {
        if let Some(c) = nearest_crystal(ctx, at) {
            let _ = end::far_shots_for(ctx, c).await;
        }
        if end::caged(ctx, at) {
            println!("    the cage stands");
            return Ok(trial);
        }
    }
    let Some(spot) = end::shot_spot(ctx, target, ctx.feet()) else { return Ok(trial) };
    trial.spot = Some(spot);
    let mut opts = acacia_survival::ctx::walk_opts();
    opts.give_up_ticks = Some(600);
    opts.tolerance = 0.3;
    if ctx.walk_with(Goal::Block(spot), opts).await.is_err() {
        return Ok(trial);
    }
    trial.lob = end::clear_arc(ctx, ctx.feet(), target) == Some(true);
    trial.distance = {
        let me = ctx.me();
        (me.x - at[0]).hypot(me.z - at[2])
    };
    for _ in 0..8 {
        let Some(c) = nearest_crystal(ctx, at) else {
            trial.broke = true;
            break;
        };
        if trial.lob {
            ctx.lob.insert(c);
        }
        trial.shots += 1;
        let entity_y = ctx.entity(c).map(|e| e.position.y);
        nether::shoot(ctx, c).await?;
        ctx.wait(10).await?;
        println!("    shot {}: crystal reported at y {:?}; arrow passed {}", trial.shots, entity_y, ctx.last_miss.map_or("unseen (hit, or stopped short)".into(), |(up, right)| format!("{up:+.2} above, {right:+.2} right")));
        if nearest_crystal(ctx, at).is_none() {
            trial.broke = true;
            break;
        }
    }
    Ok(trial)
}

fn report(trials: &[Trial]) {
    let shot: Vec<&Trial> = trials.iter().filter(|t| t.shots > 0).collect();
    let shots: u32 = shot.iter().map(|t| t.shots).sum();
    let broke = shot.iter().filter(|t| t.broke).count();
    let first = shot.iter().filter(|t| t.broke && t.shots == 1).count();
    println!("\n{} trials, {} with a spot and shot at; {} broke ({} with the first arrow); {} arrows in all: {:.0}% of arrows hit",
        trials.len(), shot.len(), broke, first, shots, 100.0 * broke as f32 / shots.max(1) as f32);
    for (name, lob) in [("flat", false), ("lob", true)] {
        let set: Vec<&&Trial> = shot.iter().filter(|t| t.lob == lob).collect();
        let s: u32 = set.iter().map(|t| t.shots).sum();
        let b = set.iter().filter(|t| t.broke).count();
        println!("  {name}: {} trials, {b} broke, {s} arrows: {:.0}% of arrows hit", set.len(), 100.0 * b as f32 / s.max(1) as f32);
    }
    let mut by: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    for t in trials {
        let e = by.entry(format!("{:.0} {:.0} {:.0}", t.crystal[0], t.crystal[1], t.crystal[2])).or_default();
        e.0 += 1;
        e.1 += u32::from(t.broke);
        e.2 += t.shots;
    }
    for (c, (n, b, s)) in by {
        println!("  crystal {c}: broke {b} of {n}, {s} arrows");
    }
}

/// The island as found: each crystal with its pillar's top and whether bars cage it, and the
/// ground's height (the highest solid block) on every column within 100 of the fountain.
fn record(ctx: &Ctx, crystals: &[[f32; 3]], path: &std::path::Path) -> Result<(), Error> {
    let mut pillars = Vec::new();
    for c in crystals {
        let (x, z) = (c[0].floor() as i32, c[2].floor() as i32);
        let top = (40..=130).rev().find(|y| skills::solid(ctx, [x, *y, z]));
        let caged = (-2..=2).any(|dx| (-2..=2).any(|dz| (0..=4).any(|dy| ctx.bot.block_name([x + dx, c[1].floor() as i32 + dy, z + dz]).is_some_and(|b| b.ends_with("iron_bars")))));
        pillars.push(serde_json::json!({ "crystal": c, "top": top, "caged": caged, "under": ctx.bot.block_name([x, c[1].floor() as i32 - 1, z]) }));
    }
    let mut rows = Vec::new();
    for z in -100..=100 {
        let row: Vec<i32> = (-100..=100).map(|x| (0..=130).rev().find(|y| skills::solid(ctx, [x, *y, z])).unwrap_or(-1)).collect();
        rows.push(row);
    }
    let doc = serde_json::json!({ "pillars": pillars, "heightmap": { "x0": -100, "z0": -100, "rows": rows } });
    std::fs::write(path, serde_json::to_string(&doc)?)?;
    println!("island recorded to {}", path.display());
    Ok(())
}
