//! The End: eyes of ender made, thrown to find the stronghold (two throws, their lines crossed),
//! its portal room dug to, the frames filled, the dragon fought (its crystals shot first) and the
//! exit portal taken.

use acacia_bot::interact::Face;
use acacia_bot::pathfind::Goal;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::short;
use crate::memory::Place;
use crate::nether::{self, END, OVERWORLD};
use crate::planner::{self, count};
use crate::skills::{self, hold};

/// Eyes made before the stronghold: twelve frames at most, and throws that break.
pub const EYES: u32 = 16;
const EYE_KIND: &str = "minecraft:eye_of_ender_signal";

/// What a thrown eye did: the way (x, z) it flew, and whether it went down (the stronghold is
/// right below, within a few chunks).
#[derive(Debug, Clone, Copy)]
struct Flight {
    dir: (f32, f32),
    down: bool,
}

/// Throws an eye and watches it fly.
async fn throw_eye(ctx: &mut Ctx) -> SkillResult<Option<Flight>> {
    hold(ctx, "ender_eye").await?;
    let me = ctx.bot.state().player.position.clone();
    crate::ctx::bounded(ctx.bot.look_at([me.x, me.y + 10.0, me.z + 1.0])).await?;
    ctx.bot.use_item();
    let mut track: Vec<(f32, f32, f32)> = Vec::new();
    for _ in 0..60 {
        ctx.step().await?;
        if let Some(e) = ctx.bot.state().entities.nearest(&me, |e| e.kind == EYE_KIND) {
            track.push((e.position.x, e.position.y, e.position.z));
        }
    }
    // The eye drops (most of the time) where it ends: picked up again.
    if let Some(&(x, y, z)) = track.last() {
        let _ = skills::collect(ctx, [x.floor() as i32, y.floor() as i32, z.floor() as i32]).await;
    }
    let (Some(&(x0, y0, z0)), Some(&(x1, y1, z1))) = (track.first(), track.last()) else {
        ctx.say("eye of ender not seen in flight");
        return Ok(None);
    };
    let d = (x1 - x0).hypot(z1 - z0);
    if d < 1.0 {
        ctx.say(&format!("eye of ender barely moved ({} samples)", track.len()));
        return Ok(None);
    }
    // It rises, then sinks only over the stronghold.
    let peak = track.iter().map(|t| t.1).fold(f32::MIN, f32::max);
    let down = y1 < y0 - 0.5 || (peak - y1 > 1.5 && d < 6.0);
    Ok(Some(Flight { dir: ((x1 - x0) / d, (z1 - z0) / d), down }))
}

/// The stronghold's portal room: eyes followed (thrown, followed 160 blocks, thrown again) until one
/// goes down or turns back, then dug down to and found in the block index.
pub async fn find_stronghold(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    if let Some(s) = ctx.memory.stronghold {
        return Ok(s.at);
    }
    nether::to_overworld(ctx).await?;
    let mut last: Option<(f32, f32)> = None;
    for throw in 0..14 {
        if let Some(p) = known_frames(ctx) {
            return Ok(p);
        }
        if count(&ctx.bot, "ender_eye") == 0 {
            return Err(SkillError::NotFound("no ender_eye in the bag".into()));
        }
        ctx.doing = format!("follow eyes to the stronghold (throw {throw})");
        let Some(flight) = throw_eye(ctx).await? else { continue };
        let turned = last.is_some_and(|l| l.0 * flight.dir.0 + l.1 * flight.dir.1 < 0.0);
        let here = ctx.feet();
        if flight.down || turned {
            ctx.say(&format!("eye of ender {} at {} {}: the stronghold is close", if flight.down { "went down" } else { "turned back" }, here[0], here[2]));
            // Down to where strongholds lie, then round about in the index.
            let target_y = 20.min(here[1] - 10);
            match ctx.walk(Goal::Y(target_y)).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            if let Some(p) = known_frames(ctx) {
                return Ok(p);
            }
            // Not in reach yet: a little further the way the eye went.
            let step = if turned { -24.0 } else { 24.0 };
            let goal = Goal::XZ(here[0] + (flight.dir.0 * step) as i32, here[2] + (flight.dir.1 * step) as i32);
            match ctx.walk(goal).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            if let Some(p) = known_frames(ctx) {
                return Ok(p);
            }
        } else {
            let (x, z) = (here[0] + (flight.dir.0 * 160.0) as i32, here[2] + (flight.dir.1 * 160.0) as i32);
            ctx.say(&format!("eye of ender flew towards {x} {z}"));
            match skills::travel(ctx, x, z).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
        last = Some(flight.dir);
    }
    Err(SkillError::NotFound("no stronghold after following fourteen eyes".into()))
}

/// The portal room's frames, once a loaded chunk holds them.
fn known_frames(ctx: &mut Ctx) -> Option<[i32; 3]> {
    ctx.scan.poll(&ctx.bot);
    let (p, _) = *ctx.scan.nearest(ctx.feet(), 192, |b| short(b) == "end_portal_frame", |_| false).first()?;
    ctx.memory.stronghold = Some(Place { at: p, dimension: OVERWORLD });
    ctx.say(&format!("stronghold portal room at {} {} {}", p[0], p[1], p[2]));
    Some(p)
}

/// Puts an eye in every frame that has none; true once the portal is open.
pub async fn fill_frames(ctx: &mut Ctx, near: [i32; 3]) -> SkillResult<bool> {
    let frames: Vec<[i32; 3]> = ctx.scan.nearest(near, 16, |b| short(b) == "end_portal_frame", |_| false).into_iter().map(|(p, _)| p).collect();
    let filled = |ctx: &Ctx, f: [i32; 3]| ctx.bot.block_state(f).is_some_and(|s| s.properties.contains("end_portal_eye_bit=1"));
    let before = frames.iter().filter(|f| filled(ctx, **f)).count();
    for round in 0..3 {
        for &frame in &frames {
            if filled(ctx, frame) {
                continue;
            }
            ctx.doing = format!("eye into the frame at {} {} {}", frame[0], frame[1], frame[2]);
            // Stand beside it, above the room's floor: close, and the frame's top in sight.
            let radius = if round == 0 { 3.0 } else { 1.8 };
            match ctx.walk(Goal::Near([frame[0], frame[1] + 1, frame[2]], radius)).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            hold(ctx, "ender_eye").await?;
            if let Err(e) = crate::ctx::bounded(ctx.bot.use_item_on_block(frame, Face::Up)).await {
                ctx.note_error(&SkillError::Failed(format!("eye into the frame at {frame:?}: {e}")));
            }
            ctx.wait(3).await?;
        }
        if frames.iter().all(|f| filled(ctx, *f)) {
            break;
        }
    }
    let after = frames.iter().filter(|f| filled(ctx, **f)).count();
    ctx.say(&format!("end portal frames: {} found, {before} filled before, {after} now", frames.len()));
    ctx.wait(10).await?;
    ctx.scan.poll(&ctx.bot);
    Ok(!ctx.scan.nearest(near, 16, |b| short(b) == "end_portal", |_| false).is_empty())
}

/// Into the End: eyes, the stronghold, the frames, the portal.
pub async fn to_end(ctx: &mut Ctx) -> SkillResult {
    if ctx.dimension() == END {
        return Ok(());
    }
    let frames = find_stronghold(ctx).await?;
    if !fill_frames(ctx, frames).await? {
        return Err(SkillError::Failed(format!("the end portal did not open ({} eyes left)", count(&ctx.bot, "ender_eye"))));
    }
    let portal = ctx.scan.nearest(frames, 16, |b| short(b) == "end_portal", |_| false).first().map(|(p, _)| *p).ok_or_else(|| SkillError::NotFound("no end portal".into()))?;
    // Up to its rim, then a step in (the pathfinder will not walk into a portal).
    ctx.doing = format!("into the end portal at {} {} {}", portal[0], portal[1], portal[2]);
    match ctx.walk(Goal::Near(portal, 2.5)).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    for _ in 0..200 {
        if ctx.dimension() == END && ctx.bot.movement().is_some_and(|m| m.is_started()) {
            ctx.wait(20).await?;
            ctx.say("through the end portal");
            return Ok(());
        }
        let eye = ctx.bot.eye_position();
        let (dx, dz) = (portal[0] as f32 + 0.5 - eye[0], portal[2] as f32 + 0.5 - eye[2]);
        if let Some(c) = ctx.bot.controls() {
            c.yaw = (-dx).atan2(dz).to_degrees();
            c.forward = 1.0;
            c.jump = dx.hypot(dz) < 1.5;
        }
        ctx.bot.wait_ticks(1).await?;
        ctx.housekeeping();
        ctx.alive()?;
    }
    if let Some(c) = ctx.bot.controls() {
        c.forward = 0.0;
        c.jump = false;
    }
    Err(SkillError::Failed("could not step into the end portal".into()))
}

/// The dragon's health left (0..1), from its health attribute, else its boss bar.
fn dragon_bar(ctx: &Ctx) -> Option<f32> {
    let me = ctx.bot.state().player.position.clone();
    let health = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").and_then(|e| e.health()).map(|h| h / 200.0);
    health.or_else(|| ctx.bot.state().environment.boss_bars.values().find(|b| b.title.to_lowercase().contains("dragon")).map(|b| b.progress))
}

pub fn dragon_dead(ctx: &Ctx) -> bool {
    ctx.memory.reached("end") || ctx.dragon_killed
}

/// Fights the dragon: shoots the crystals it can see, then the dragon, meleeing it when it comes
/// down to the fountain.
pub async fn fight_dragon(ctx: &mut Ctx) -> SkillResult {
    to_end(ctx).await?;
    ctx.wait(40).await?;
    let mut seen_bar = false;
    let mut quiet = 0;
    // Shots per crystal: one that will not break (caged, out of sight) is left after a few.
    let mut shots: std::collections::HashMap<u64, u32> = Default::default();
    for _ in 0..4000 {
        ctx.alive()?;
        if ctx.bot.state().player.health < 14.0 {
            skills::eat(ctx).await?;
        }
        // Out of the dragon's breath and fireballs.
        let me_now = ctx.bot.state().player.position.clone();
        let breath = ctx
            .bot
            .state()
            .entities
            .nearest(&me_now, |e| matches!(short(&e.kind), "area_effect_cloud" | "dragon_fireball") && e.distance_sq(&me_now) < 7.0 * 7.0)
            .map(|e| e.feet());
        if let Some(b) = breath {
            let tick = ctx.tick();
            ctx.log.collapsed(tick, "breath", "reflex dragon breath (step away)");
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(60);
            match ctx.walk_with(Goal::Away([b.x as i32, b.y as i32, b.z as i32], 9.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            continue;
        }
        let bar = dragon_bar(ctx);
        seen_bar |= bar.is_some();
        let me = ctx.bot.state().player.position.clone();
        let dragon = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").map(|e| (e.runtime_id, e.distance_sq(&me)));
        if seen_bar && bar.is_none() && dragon.is_none() {
            quiet += 1;
            if quiet > 40 {
                ctx.dragon_killed = true;
                ctx.say("the dragon is dead");
                return Ok(());
            }
        } else {
            quiet = 0;
        }
        if ctx.tick() % 600 == 0 {
            let crystals = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "ender_crystal").count();
            let line = format!(
                "dragon fight: dragon {} ({}), {crystals} crystals seen, {} arrows, hp {:.0}",
                bar.map_or("unseen".to_owned(), |b| format!("{:.0}%", b * 100.0)),
                dragon.map_or("-".to_owned(), |(_, d2)| format!("{:.0} blocks off", d2.sqrt())),
                count(&ctx.bot, "arrow"),
                ctx.bot.state().player.health
            );
            ctx.say(&line);
        }
        let crystal = ctx
            .bot
            .state()
            .entities
            .nearest(&me, |e| short(&e.kind) == "ender_crystal" && e.distance_sq(&me) < 64.0 * 64.0 && shots.get(&e.runtime_id).is_none_or(|n| *n < 5))
            .map(|e| e.runtime_id);
        if let Some(target) = ctx.threat() {
            ctx.fight(target).await?;
        } else if let Some(c) = crystal.filter(|_| count(&ctx.bot, "arrow") > 0) {
            let n = shots.entry(c).or_insert(0);
            *n += 1;
            ctx.doing = format!("shoot a crystal (shot {n})");
            nether::shoot(ctx, c).await?;
            if ctx.bot.state().entities.get(c).is_none() {
                let tick = ctx.tick();
                ctx.log.collapsed(tick, "crystal", &format!("crystal destroyed ({} arrows left)", count(&ctx.bot, "arrow")));
            }
        } else if let Some((d, dist2)) = dragon {
            ctx.doing = format!("fight the dragon ({:.0}% left)", bar.unwrap_or(1.0) * 100.0);
            // Landed on the fountain (or swooping low): the sword, at its head.
            let low = ctx.entity(d).is_some_and(|e| e.position.y < 75.0 && e.position.x.hypot(e.position.z) < 12.0);
            if dist2 < 36.0 || low {
                skills::equip_best(ctx, "sword").await;
                for _ in 0..40 {
                    let Some(e) = ctx.entity(d) else { break };
                    let p = e.position.clone();
                    if crate::ctx::bounded(ctx.bot.attack(d)).await.is_err() {
                        let mut opts = crate::ctx::walk_opts();
                        opts.give_up_ticks = Some(20);
                        let _ = ctx.walk_with(Goal::Near([p.x as i32, 64, p.z as i32], 3.0), opts).await;
                    }
                    ctx.step().await?;
                    if ctx.bot.state().player.health < 8.0 {
                        break;
                    }
                }
            } else if count(&ctx.bot, "arrow") > 0 && dist2 < 32.0 * 32.0 {
                nether::shoot(ctx, d).await?;
            } else if ctx.feet()[0].abs().max(ctx.feet()[2].abs()) > 9 {
                match ctx.walk(Goal::Near([0, 64, 6], 2.0)).await {
                    Err(e) if e.fatal() => return Err(e),
                    _ => {}
                }
            } else {
                // Beside the fountain, waiting for it to land.
                ctx.wait(10).await?;
            }
        } else {
            // Near the fountain, not on it (the dragon's breath lies there).
            match ctx.walk(Goal::Near([0, 64, 12], 4.0)).await {
                Err(e) if e.fatal() => return Err(e),
                _ => ctx.wait(20).await?,
            }
        }
    }
    Err(SkillError::Failed(format!("the dragon still lives ({:.0}%)", dragon_bar(ctx).unwrap_or(1.0) * 100.0)))
}

/// Eyes of ender: blaze powder and pearls, crafted.
pub async fn make_eyes(ctx: &mut Ctx, n: u32) -> SkillResult {
    planner::obtain(ctx, "ender_eye", n).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_count_covers_the_frames() {
        assert!(EYES >= 12);
    }
}
