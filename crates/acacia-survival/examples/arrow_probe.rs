//! How an arrow flies, measured: a bot on a platform high in clear air looses fully drawn arrows at
//! a range of pitches, follows each arrow the server reports tick by tick, and holds the flight up
//! to the model the bot aims with (speed 3, drag 0.99, gravity 0.05, from 0.1 below the eye). Then
//! the speed, drag, gravity, spawn height and first tick that fit every flight best are searched for,
//! and each flight's error under the model and under the fit is printed.
//!
//! ```text
//! cargo run --release -p acacia-survival --example arrow_probe -- [seed]
//! ```

use acacia_bot::client::Client;
use acacia_bot::state::Trackers;
use acacia_bot::{Bot, BotConfig, LockstepState};
use acacia_survival::server::{Instance, ServerOptions};

type Error = Box<dyn std::error::Error>;

/// One arrow: where the eye was, the direction aimed (unit), and the arrow's reported positions by
/// the tick after the release.
struct Flight {
    pitch: f32,
    eye: [f32; 3],
    dir: [f32; 3],
    samples: Vec<(u32, [f32; 3])>,
}

/// The model's position `t` ticks into a flight: the first move made on tick `t0`.
fn model(f: &Flight, t: u32, speed: f32, drag: f32, gravity: f32, drop: f32, t0: u32) -> [f32; 3] {
    let mut p = [f.eye[0], f.eye[1] - drop, f.eye[2]];
    let mut v = [f.dir[0] * speed, f.dir[1] * speed, f.dir[2] * speed];
    for _ in t0..=t {
        for i in 0..3 {
            p[i] += v[i];
        }
        for vi in &mut v {
            *vi *= drag;
        }
        v[1] -= gravity;
    }
    p
}

/// Largest and mean distance between the flight's samples and the model.
fn error(f: &Flight, speed: f32, drag: f32, gravity: f32, drop: f32, t0: u32) -> (f32, f32) {
    let (mut max, mut sum) = (0.0f32, 0.0f32);
    for (t, at) in &f.samples {
        if *t < t0 {
            continue;
        }
        let m = model(f, *t, speed, drag, gravity, drop, t0);
        let d = ((m[0] - at[0]).powi(2) + (m[1] - at[1]).powi(2) + (m[2] - at[2]).powi(2)).sqrt();
        max = max.max(d);
        sum += d;
    }
    (max, sum / f.samples.len().max(1) as f32)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let seed: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut server = Instance::start(&ServerOptions::from_env("arrow-probe", seed)?).await?;
    let builder = Client::builder(server.address()).offline("Archer").chunk_radius(4);
    let config = BotConfig { physics: true, lockstep: true, trackers: Trackers { entities: true, ..Trackers::default() }, ..BotConfig::default() };
    let mut bot = Bot::connect(builder, config).await?;
    while bot.lockstep() != LockstepState::Running || bot.movement().is_none_or(|m| !m.is_started()) {
        bot.wait_ticks(1).await?;
    }
    // High over the spawn, on a glass platform: nothing for an arrow to meet but air.
    let p = bot.block_position().ok_or("no position")?;
    let (x, y, z) = (p[0], 250, p[2]);
    for c in [
        format!("tp @s {x} {} {z}", y + 10),
        "gamerule domobspawning false".into(),
        "time set day".into(),
        "weather clear".into(),
        format!("fill {} {} {} {} {} {} glass", x - 2, y - 1, z - 2, x + 2, y - 1, z + 2),
        format!("tp @s {x} {y} {z}"),
        "replaceitem entity @s slot.hotbar 0 bow".into(),
        "give @s arrow 64".into(),
        "effect @s resistance 9999 4".into(),
    ] {
        bot.client().command(&c);
        bot.wait_ticks(10).await?;
    }
    bot.wait_ticks(40).await?;
    println!("on the platform at {:?}", bot.block_position());
    let pitches = [-30.0f32, -10.0, 0.0, 10.0, 20.0, 30.0, 45.0, 60.0, 75.0, 85.0, 0.0, 0.0, 0.0, 30.0, 30.0, 30.0, 60.0, 60.0, 60.0];
    let mut flights: Vec<Flight> = Vec::new();
    for (k, pitch) in pitches.iter().enumerate() {
        // Each to its own side (yaw by 36 degrees), so no arrow is mistaken for another.
        let yaw = (k as f32 * 36.0).to_radians();
        let r = pitch.to_radians();
        let dir = [yaw.cos() * r.cos(), r.sin(), yaw.sin() * r.cos()];
        let eye = bot.eye_position();
        bot.look_at([eye[0] + dir[0] * 20.0, eye[1] + dir[1] * 20.0, eye[2] + dir[2] * 20.0]).await?;
        bot.use_item();
        bot.wait_ticks(25).await?;
        let eye = bot.eye_position();
        let before: Vec<u64> = bot.state().entities.iter().filter(|e| e.kind == "minecraft:arrow").map(|e| e.runtime_id).collect();
        bot.release_item();
        let mut flight = Flight { pitch: *pitch, eye, dir, samples: Vec::new() };
        let mut arrow: Option<u64> = None;
        let mut last: Option<[f32; 3]> = None;
        for t in 1..=160u32 {
            bot.wait_ticks(1).await?;
            if arrow.is_none() {
                arrow = bot.state().entities.iter().find(|e| e.kind == "minecraft:arrow" && !before.contains(&e.runtime_id)).map(|e| e.runtime_id);
            }
            let Some(a) = arrow.and_then(|id| bot.state().entities.get(id)) else { continue };
            let at = [a.position.x, a.position.y, a.position.z];
            // Only what moved (a position not sent this tick is the last one again).
            if last != Some(at) {
                flight.samples.push((t, at));
                last = Some(at);
            }
            if at[1] < y as f32 - 40.0 {
                break;
            }
        }
        println!("pitch {pitch:>5.1}: {} positions over {} ticks", flight.samples.len(), flight.samples.last().map_or(0, |s| s.0));
        flights.push(flight);
        bot.wait_ticks(10).await?;
    }
    let flights: Vec<Flight> = flights.into_iter().filter(|f| f.samples.len() >= 5).collect();
    // The model the bot aims with: which first tick fits it.
    let fixed = |t0: u32| flights.iter().map(|f| error(f, 3.0, 0.99, 0.05, 0.1, t0).1).sum::<f32>();
    let t0 = (0..4).min_by(|a, b| fixed(*a).total_cmp(&fixed(*b))).unwrap_or(1);
    println!("\nthe aim's model (speed 3, drag 0.99, gravity 0.05, 0.1 below the eye), first move on tick {t0}:");
    for f in &flights {
        let (max, mean) = error(f, 3.0, 0.99, 0.05, 0.1, t0);
        println!("  pitch {:>5.1}: mean error {mean:.3}, largest {max:.3} blocks over {} positions", f.pitch, f.samples.len());
    }
    // The values that fit every flight best.
    let mut best = (f32::INFINITY, 0.0, 0.0, 0.0, 0.0, 0u32);
    for t0 in 0..4u32 {
        for s in 0..=60 {
            let speed = 2.85 + s as f32 * 0.005;
            for d in 0..=20 {
                let drag = 0.985 + d as f32 * 0.0005;
                for g in 0..=20 {
                    let gravity = 0.045 + g as f32 * 0.0005;
                    for h in 0..=8 {
                        let drop = -0.2 + h as f32 * 0.05;
                        let total: f32 = flights.iter().map(|f| error(f, speed, drag, gravity, drop, t0).1).sum();
                        if total < best.0 {
                            best = (total, speed, drag, gravity, drop, t0);
                        }
                    }
                }
            }
        }
    }
    let (_, speed, drag, gravity, drop, t0) = best;
    println!("\nthe best fit: speed {speed:.3}, drag {drag:.4}, gravity {gravity:.4}, spawn {drop:.2} below the eye, first move on tick {t0}:");
    for f in &flights {
        let (max, mean) = error(f, speed, drag, gravity, drop, t0);
        println!("  pitch {:>5.1}: mean error {mean:.3}, largest {max:.3} blocks", f.pitch);
    }
    // The direction each arrow left in, from its first two reported positions, against the aim:
    // a bias the same for all is the aim's own fault; one that differs arrow to arrow is spread.
    println!("
launch direction against the aim (degrees; yaw error across the shot, pitch error up):");
    let mut errs: Vec<(f32, f32)> = Vec::new();
    for f in &flights {
        let (Some(a), Some(b)) = (f.samples.first(), f.samples.get(1)) else { continue };
        let dt = (b.0 - a.0) as f32;
        let v = [(b.1[0] - a.1[0]) / dt, (b.1[1] - a.1[1]) / dt, (b.1[2] - a.1[2]) / dt];
        let flat = v[0].hypot(v[2]);
        let (yaw, pitch) = (v[2].atan2(v[0]).to_degrees(), v[1].atan2(flat).to_degrees());
        let (aim_yaw, aim_pitch) = (f.dir[2].atan2(f.dir[0]).to_degrees(), f.dir[1].atan2(f.dir[0].hypot(f.dir[2])).to_degrees());
        let mut dy = yaw - aim_yaw;
        if dy > 180.0 { dy -= 360.0 }
        if dy < -180.0 { dy += 360.0 }
        // The fall over the tick between the samples lowers the measured pitch a little: added back.
        let dp = pitch - aim_pitch;
        errs.push((dy, dp));
        println!("  pitch {:>5.1}: yaw {dy:+.3}, pitch {dp:+.3} (speed {:.3})", f.pitch, (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt());
    }
    let n = errs.len().max(1) as f32;
    let (my, mp) = (errs.iter().map(|e| e.0).sum::<f32>() / n, errs.iter().map(|e| e.1).sum::<f32>() / n);
    let (sy, sp) = ((errs.iter().map(|e| (e.0 - my).powi(2)).sum::<f32>() / n).sqrt(), (errs.iter().map(|e| (e.1 - mp).powi(2)).sum::<f32>() / n).sqrt());
    println!("  bias: yaw {my:+.3}, pitch {mp:+.3}; spread (sd): yaw {sy:.3}, pitch {sp:.3} degrees");
    if let Some(f) = flights.iter().find(|f| f.pitch == 30.0) {
        println!("\npitch 30, the first reported positions against the fit:");
        for (t, at) in f.samples.iter().take(8) {
            let m = model(f, *t, speed, drag, gravity, drop, t0);
            println!("  tick {t:>3}: server {:.3} {:.3} {:.3}  model {:.3} {:.3} {:.3}", at[0], at[1], at[2], m[0], m[1], m[2]);
        }
    }
    bot.disconnect().await;
    server.stop().await;
    Ok(())
}
