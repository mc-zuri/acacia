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
pub const EYES: u32 = 20;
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
    let me = ctx.me();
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
        // Over the stronghold an eye hovers where it was thrown: it is right below.
        if track.len() > 10 {
            ctx.say("eye of ender hovered: the stronghold is below");
            return Ok(Some(Flight { dir: (0.0, 0.0), down: true }));
        }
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
    // A broken one known: towards the next of the ring's three (a third of a turn round the origin),
    // where the eyes lead to that one instead.
    if let Some(&bad) = ctx.memory.broken_strongholds.last() {
        let turn = 2.0 * std::f32::consts::PI / 3.0 * if ctx.memory.broken_strongholds.len() % 2 == 1 { 1.0 } else { -1.0 };
        let (s, c) = turn.sin_cos();
        let (x, z) = (bad[0] as f32 * c - bad[2] as f32 * s, bad[0] as f32 * s + bad[2] as f32 * c);
        let (x, z) = ((x * 0.8) as i32, (z * 0.8) as i32);
        ctx.say(&format!("towards another stronghold, about {x} {z}"));
        match skills::travel(ctx, x, z).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => {}
        }
    }
    let mut last: Option<(f32, f32)> = None;
    let mut thrown_at: Option<[i32; 3]> = None;
    for throw in 0..40 {
        if let Some(p) = known_frames(ctx) {
            return Ok(p);
        }
        if count(&ctx.bot, "ender_eye") == 0 {
            return Err(SkillError::NotFound("no ender_eye in the bag".into()));
        }
        ctx.doing = format!("follow eyes to the stronghold (throw {throw})");
        // Still where the last eye went up from (the way on was blocked): no new eye, a way round.
        if let (Some(at), Some(dir)) = (thrown_at, last)
            && crate::scan::dist2(at, ctx.feet()) < 24 * 24
        {
            ctx.say("blocked on the eyes' way: a way round");
            let side = (throw % 2) as f32 * 2.0 - 1.0;
            let here = ctx.feet();
            let goal = Goal::XZ(here[0] + ((dir.0 - side * dir.1) * 48.0) as i32, here[2] + ((dir.1 + side * dir.0) * 48.0) as i32);
            match ctx.walk(goal).await {
                Err(e) if e.fatal() => return Err(e),
                Err(_) => {
                    skills::explore(ctx).await?;
                }
                Ok(()) => {}
            }
            let (x, z) = (ctx.feet()[0] + (dir.0 * 120.0) as i32, ctx.feet()[2] + (dir.1 * 120.0) as i32);
            match skills::travel(ctx, x, z).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            if crate::scan::dist2(at, ctx.feet()) < 24 * 24 {
                continue;
            }
        }
        thrown_at = Some(ctx.feet());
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
    let broken = ctx.memory.broken_strongholds.clone();
    let (p, _) = *ctx.scan.nearest(ctx.feet(), 192, |b| short(b) == "end_portal_frame", |p| broken.iter().any(|b| crate::scan::dist2(*b, p) < 64 * 64)).first()?;
    ctx.memory.stronghold = Some(Place { at: p, dimension: OVERWORLD });
    ctx.say(&format!("stronghold portal room at {} {} {}", p[0], p[1], p[2]));
    Some(p)
}

/// Puts an eye in every frame that has none; true once the portal is open.
pub async fn fill_frames(ctx: &mut Ctx, near: [i32; 3]) -> SkillResult<bool> {
    let mut frames: Vec<[i32; 3]> = ctx.scan.nearest(near, 16, |b| short(b) == "end_portal_frame", |_| false).into_iter().map(|(p, _)| p).collect();
    // Not all twelve in the index yet (a chunk of the room not loaded): to their middle, and again.
    if (1..12).contains(&frames.len()) {
        let n = frames.len() as i32;
        let middle = [frames.iter().map(|f| f[0]).sum::<i32>() / n, frames[0][1] + 1, frames.iter().map(|f| f[2]).sum::<i32>() / n];
        ctx.doing = format!("to the middle of the portal room at {} {} {}", middle[0], middle[1], middle[2]);
        match ctx.walk(Goal::Near(middle, 3.0)).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        ctx.wait(20).await?;
        ctx.scan.poll(&ctx.bot);
        frames = ctx.scan.nearest(middle, 16, |b| short(b) == "end_portal_frame", |_| false).into_iter().map(|(p, _)| p).collect();
    }
    // The frames as the world has them round the ones the index gave (it may hold only some).
    if let Some(first) = frames.first().copied() {
        let n = frames.len() as i32;
        let (cx, cz) = (frames.iter().map(|f| f[0]).sum::<i32>() / n, frames.iter().map(|f| f[2]).sum::<i32>() / n);
        let mut direct = Vec::new();
        for dx in -4..=4 {
            for dz in -4..=4 {
                let p = [cx + dx, first[1], cz + dz];
                if ctx.bot.block_name(p).is_some_and(|b| short(b) == "end_portal_frame") {
                    direct.push(p);
                }
            }
        }
        if direct.len() > frames.len() {
            frames = direct;
        }
        if frames.len() < 12 {
            // What stands where the ring's missing frames would be.
            let (x0, x1) = (frames.iter().map(|f| f[0]).min().unwrap_or(0), frames.iter().map(|f| f[0]).max().unwrap_or(0));
            let (z0, z1) = (frames.iter().map(|f| f[2]).min().unwrap_or(0), frames.iter().map(|f| f[2]).max().unwrap_or(0));
            let mut seen = Vec::new();
            for x in (x0 - 4)..=(x1 + 4) {
                for z in (z0 - 4)..=(z1 + 4) {
                    for dy in -1..=1 {
                        let p = [x, first[1] + dy, z];
                        if let Some(b) = ctx.bot.block_name(p).map(short)
                            && (b.contains("portal") || b.contains("stone_brick") && dy == 0 && (x == x0 - 1 || x == x1 + 1 || z == z0 - 1 || z == z1 + 1))
                        {
                            seen.push(format!("{b}@{x},{},{z}", first[1] + dy));
                        }
                    }
                }
            }
            // The ring's cells with nothing to read or something else there.
            for x in (x0 - 1)..=(x1 + 1) {
                for z in (z0 - 1)..=(z1 + 1) {
                    let on_ring = (x == x0 - 1 || x == x1 + 1 || z == z0 - 1 || z == z1 + 1) || x == x0 || x == x1 || z == z0 || z == z1;
                    let p = [x, first[1], z];
                    if on_ring && !frames.contains(&p) && (x - x0).abs().min((x - x1).abs()) <= 1 {
                        seen.push(format!("{}@{x},{z}", ctx.bot.block_name(p).map_or("unknown", short)));
                    }
                }
            }
            seen.truncate(40);
            let line = format!("portal room near the frames: {}", seen.join(" "));
            ctx.say(&line);
            // Gone for good: this portal will not open. Another stronghold.
            ctx.say(&format!("the portal room at {first:?} has {} of its 12 frames: another stronghold", frames.len()));
            ctx.memory.broken_strongholds.push(first);
            ctx.memory.stronghold = None;
            return Ok(false);
        }
    }
    let filled = |ctx: &Ctx, f: [i32; 3]| ctx.bot.block_state(f).is_some_and(|s| s.properties.contains("end_portal_eye_bit=1"));
    let before = frames.iter().filter(|f| filled(ctx, **f)).count();
    // Far from the room: over it first, then straight down to its floor (short searches, not one
    // long one through the rock).
    if let Some(&first) = frames.first()
        && crate::scan::dist2(ctx.feet(), first) > 16 * 16
    {
        ctx.doing = format!("down to the portal room at {} {} {}", first[0], first[1], first[2]);
        match skills::travel(ctx, first[0] + 3, first[2] + 3).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => {}
        }
        // Down beside the room (its frames sit on a platform over lava): dug straight down.
        let top = ctx.feet();
        let dug = skills::dig_down(ctx, first[1] + 1).await;
        let recent: Vec<String> = ctx.errors.iter().rev().take(3).map(|(_, e)| e.chars().take(160).collect()).collect();
        let line = format!("dug down from {top:?} to {:?}: {} (last errors: {})", ctx.feet(), dug.as_ref().map_or_else(|e| e.to_string(), |_| "ok".into()), recent.join(" | "));
        ctx.say(&line);
        // The shaft may have come down off to one side: over to the frames, on the room's level.
        if crate::scan::dist2(ctx.feet(), first) > 8 * 8 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(600);
            match ctx.walk_with(Goal::Near([first[0], first[1] + 1, first[2]], 4.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
        match dug {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => {}
        }
    }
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
            let eye = ctx.bot.eye_position();
            let (dx, dy, dz) = (frame[0] as f32 + 0.5 - eye[0], frame[1] as f32 + 0.8 - eye[1], frame[2] as f32 + 0.5 - eye[2]);
            let distance = (dx * dx + dy * dy + dz * dz).sqrt();
            // The top first; a hidden top, any face in sight (the eye goes in from any).
            let mut outcome = crate::ctx::bounded(ctx.bot.use_item_on_block(frame, Face::Up)).await;
            if outcome.is_err() {
                for face in [Face::North, Face::South, Face::East, Face::West] {
                    if ctx.bot.sees_face(frame, face) {
                        outcome = crate::ctx::bounded(ctx.bot.use_item_on_block(frame, face)).await;
                        if outcome.is_ok() {
                            break;
                        }
                    }
                }
            }
            ctx.wait(3).await?;
            if !filled(ctx, frame) {
                let state = ctx.bot.block_state(frame).map_or("?".to_owned(), |s| format!("{}[{}]", short(s.name), s.properties));
                let held = ctx.bot.state().item_name(ctx.bot.state().held_item()).unwrap_or("-").to_owned();
                let why = match &outcome {
                    Err(e) => e.to_string(),
                    Ok(()) => "the click went out, the frame took nothing".to_owned(),
                };
                let tick = ctx.tick();
                ctx.log.collapsed(tick, "frame refused", &format!("frame at {frame:?} ({state}) refused the eye from {distance:.1} blocks holding {held}: {why}"));
            }
        }
        if frames.iter().all(|f| filled(ctx, *f)) {
            break;
        }
    }
    let after = frames.iter().filter(|f| filled(ctx, **f)).count();
    let at: Vec<String> = frames.iter().map(|f| format!("{} {} {}", f[0], f[1], f[2])).collect();
    ctx.say(&format!("end portal frames: {} found, {before} filled before, {after} now ({})", frames.len(), at.join(", ")));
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
    let feet = ctx.feet();
    let portal = ctx.scan.nearest(feet, 32, |b| short(b) == "end_portal", |_| false).first().map(|(p, _)| *p).ok_or_else(|| SkillError::NotFound("no end portal".into()))?;
    // Up to its rim, then a step in (the pathfinder will not walk into a portal).
    ctx.doing = format!("into the end portal at {} {} {}", portal[0], portal[1], portal[2]);
    match ctx.walk(Goal::Near(portal, 2.5)).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    // The cell over the portal block is the portal's inside: the pathfinder may take the player there.
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(100);
    opts.tolerance = 0.3;
    match ctx.walk_with(Goal::Block([portal[0], portal[1] + 1, portal[2]]), opts).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    for _ in 0..800 {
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
            // Over the frames' rim (taller than a step).
            c.jump = true;
        }
        ctx.bot.wait_ticks(1).await?;
        ctx.housekeeping();
        ctx.alive()?;
    }
    if let Some(c) = ctx.bot.controls() {
        c.forward = 0.0;
        c.jump = false;
    }
    let block = |p: [i32; 3]| ctx.bot.block_name(p).map_or("?".to_owned(), |b| short(b).to_owned());
    let here = ctx.feet();
    Err(SkillError::Failed(format!(
        "could not step into the end portal at {portal:?} from {here:?} (standing in {}, on {}; portal cell {}, over it {})",
        block(here),
        block([here[0], here[1] - 1, here[2]]),
        block(portal),
        block([portal[0], portal[1] + 1, portal[2]])
    )))
}

/// The dragon's health left (0..1), from its health attribute, else its boss bar.
fn dragon_bar(ctx: &Ctx) -> Option<f32> {
    let me = ctx.me();
    let health = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").and_then(|e| e.health()).map(|h| h / 200.0);
    // The boss bar first: the health attribute is sent when it spawns and seldom after.
    ctx.bot.state().environment.boss_bars.values().find(|b| b.title.to_lowercase().contains("dragon")).map(|b| b.progress).or(health)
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
    // Shots per crystal (kept across deaths in ctx): one that will not break is left after a few.
    let mut lowest = 1.0f32;
    let mut next_trace = 0u64;
    let mut turn_tick = u64::MAX;
    for _ in 0..4000 {
        // Each turn takes a tick at least: a turn that did nothing (a crystal put off, a target gone)
        // would otherwise spin on the bot's thread with no tick for the server, which drops a client
        // it hears nothing from.
        if ctx.tick() == turn_tick {
            ctx.step().await?;
        }
        turn_tick = ctx.tick();
        ctx.alive()?;
        // Still coming down (slow falling after the arrival, a knock into the air): nothing is
        // planned from mid-air.
        let f = ctx.feet();
        if !skills::solid(ctx, [f[0], f[1] - 1, f[2]]) && !skills::solid(ctx, [f[0], f[1] - 2, f[2]]) && !skills::solid(ctx, [f[0], f[1] - 3, f[2]]) {
            ctx.wait(5).await?;
            continue;
        }
        if let Some(b) = dragon_bar(ctx).filter(|b| *b < lowest - 0.01) {
            lowest = b;
            ctx.progress.progressed(ctx.tick());
        }
        if ctx.bot.state().player.health < 14.0 {
            skills::eat(ctx).await?;
        }
        // Hurt: off the island's middle (breath, the dragon's swoops) until healed.
        if ctx.bot.state().player.health < 10.0 {
            ctx.doing = "heal under the ground".into();
            match skills::hole_and_heal(ctx, 18.0).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
            continue;
        }
        // Out of the dragon's breath and fireballs.
        let me_now = ctx.me();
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
        let me = ctx.me();
        let dragon = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").map(|e| (e.runtime_id, e.distance_sq(&me)));
        // Dead: its bar empty or gone and no dragon about (BDS leaves the bar up at nothing).
        if seen_bar && bar.is_none_or(|b| b <= 0.001) && dragon.is_none() {
            quiet += 1;
            if quiet > 40 {
                ctx.dragon_killed = true;
                let portal = exit_portal(ctx);
                ctx.say(&format!(
                    "the dragon is dead; the exit portal {}",
                    portal.map_or("not seen at the fountain".to_owned(), |p| format!("is open at {} {} {}", p[0], p[1], p[2]))
                ));
                // Home through the exit portal (past the credits) to the overworld.
                if let Some(p) = portal {
                    match into_exit_portal(ctx, p).await {
                        Err(e) if e.fatal() => return Err(e),
                        Err(e) => ctx.say(&format!("not through the exit portal: {e}")),
                        Ok(()) => {
                            let at = ctx.feet();
                            ctx.say(&format!("back in the overworld at {} {} {}: the game is won", at[0], at[1], at[2]));
                        }
                    }
                }
                return Ok(());
            }
        } else {
            quiet = 0;
        }
        if ctx.tick() >= next_trace {
            next_trace = ctx.tick() + 200;
            let d = dragon.and_then(|(id, _)| ctx.entity(id)).map(|e| (e.position.clone(), e.health()));
            let bars: Vec<String> = ctx.bot.state().environment.boss_bars.values().map(|b| format!("{}={:.2}", b.title, b.progress)).collect();
            let line = format!(
                "dragon trace: dragon {} health {:?} bars [{}]; me {:?} hp {:.0}",
                d.as_ref().map_or("-".to_owned(), |(p, _)| format!("{:.0} {:.0} {:.0}", p.x, p.y, p.z)),
                d.and_then(|(_, h)| h),
                bars.join(" "),
                ctx.feet(),
                ctx.bot.state().player.health
            );
            tracing::info!(target: "acacia_survival::dragon", "{line}");
            ctx.say(&line);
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
        let now = ctx.tick();
        let later = |ctx: &Ctx, c: u64| ctx.cage_later.get(&c).is_some_and(|t| *t > now);
        let kept = ctx.crystal_target.filter(|c| ctx.entity(*c).is_some() && ctx.shots.get(c).is_none_or(|n| *n < 10) && !later(ctx, *c));
        // The open ones first (an arrow takes them); the caged ones, a tower each, once none is left.
        let wanted = |ctx: &Ctx, e: &acacia_bot::state::Entity| short(&e.kind) == "ender_crystal" && e.distance_sq(&me) < 64.0 * 64.0 && ctx.shots.get(&e.runtime_id).is_none_or(|n| *n < 10) && !later(ctx, e.runtime_id);
        let open = |ctx: &Ctx, e: &acacia_bot::state::Entity| !caged(ctx, [e.position.x, e.position.y, e.position.z]);
        let kept = kept.filter(|c| ctx.entity(*c).is_some_and(|e| open(ctx, e)) || !ctx.bot.state().entities.iter().any(|e| wanted(ctx, e) && open(ctx, e)));
        let crystal = kept.or_else(|| {
            let state = ctx.bot.state();
            state
                .entities
                .nearest(&me, |e| wanted(ctx, e) && open(ctx, e))
                .or_else(|| state.entities.nearest(&me, |e| wanted(ctx, e)))
                .map(|e| e.runtime_id)
        });
        // None left to shoot but some open ones stand (each given up after its misses, a shot cut
        // short by the breath counting as one): another round at them, now and then.
        let crystal = if crystal.is_none() && ctx.tick() >= ctx.crystal_retry_at {
            let state = ctx.bot.state();
            let open_left: Vec<u64> = state
                .entities
                .iter()
                .filter(|e| short(&e.kind) == "ender_crystal" && e.distance_sq(&me) < 64.0 * 64.0 && open(ctx, e) && ctx.shots.get(&e.runtime_id).is_some_and(|n| *n >= 10 && *n < 99))
                .map(|e| e.runtime_id)
                .collect();
            if open_left.is_empty() {
                crystal
            } else {
                for c in &open_left {
                    ctx.shots.insert(*c, 0);
                    ctx.spot_misses.remove(c);
                    ctx.shot_spots.remove(c);
                }
                ctx.crystal_retry_at = ctx.tick() + 2000;
                let line = format!("another round at the {} crystals left standing", open_left.len());
                ctx.say(&line);
                open_left.first().copied()
            }
        } else {
            crystal
        };
        ctx.crystal_target = crystal;
        // Landed: nothing comes before the sword.
        let perched = dragon.is_some_and(|(d, _)| ctx.entity(d).is_some_and(|e| e.position.y < 75.0 && e.position.x.hypot(e.position.z) < 12.0));
        let crystal = crystal.filter(|_| !perched);
        if let Some(target) = ctx.threat().filter(|_| !perched) {
            ctx.fight(target).await?;
        } else if let Some(c) = crystal.filter(|_| count(&ctx.bot, "arrow") > 0 && count(&ctx.bot, "bow") > 0 && SHOOT_CRYSTALS) {
            if CRYSTAL_TOWERS {
                take_crystal(ctx, c).await?;
            } else {
                far_shots(ctx, c).await?;
            }
        } else if let Some((d, dist2)) = dragon {
            ctx.doing = format!("fight the dragon ({:.0}% left)", bar.unwrap_or(1.0) * 100.0);
            // Landed on the fountain (or swooping low): the sword, at its head.
            let low = ctx.entity(d).is_some_and(|e| e.position.y < 75.0 && e.position.x.hypot(e.position.z) < 12.0);
            if dist2 < 36.0 || low {
                skills::equip_best(ctx, "sword").await;
                for _ in 0..60 {
                    let Some(e) = ctx.entity(d) else { break };
                    let p = e.position.clone();
                    if ctx.bot.state().player.health < 10.0 {
                        skills::eat(ctx).await?;
                    }
                    // Its breath on the ground here: out of the swing, to the loop's step away.
                    let me_now = ctx.me();
                    if ctx.bot.state().entities.nearest(&me_now, |e| matches!(short(&e.kind), "area_effect_cloud" | "dragon_fireball") && e.distance_sq(&me_now) < 5.0 * 5.0).is_some() {
                        break;
                    }
                    // A jump, and the blow on the way down (a critical hit); one blow each ten ticks,
                    // the dragon's own guard after a hit.
                    if let Some(c) = ctx.bot.controls() {
                        c.jump = true;
                    }
                    ctx.wait(2).await?;
                    if let Some(c) = ctx.bot.controls() {
                        c.jump = false;
                    }
                    ctx.wait(5).await?;
                    if crate::ctx::bounded(ctx.bot.attack(d)).await.is_err() {
                        // To the edge of its box (13 wide), on this side and away from its breath:
                        // six blocks from its middle, just inside the box's edge (its bottom is above
                        // the eye there, and the reach is 2.8 to the nearest point).
                        let me = ctx.me();
                        let cloud = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "area_effect_cloud" && e.distance_sq(&me) < 16.0 * 16.0).map(|e| e.feet());
                        let (mut ux, mut uz) = match cloud {
                            Some(c) => (p.x - c.x, p.z - c.z),
                            None => (me.x - p.x, me.z - p.z),
                        };
                        let len = ux.hypot(uz).max(0.01);
                        (ux, uz) = (ux / len, uz / len);
                        let edge = [(p.x + ux * 6.0).floor() as i32, 64, (p.z + uz * 6.0).floor() as i32];
                        let mut opts = crate::ctx::walk_opts();
                        opts.give_up_ticks = Some(40);
                        let _ = ctx.walk_with(Goal::Near(edge, 1.5), opts).await;
                    }
                    ctx.wait(3).await?;
                    if ctx.bot.state().player.health < 10.0 {
                        break;
                    }
                }
            } else if count(&ctx.bot, "arrow") > 0 && count(&ctx.bot, "bow") > 0 && dist2 < 32.0 * 32.0 {
                nether::shoot(ctx, d).await?;
            } else if ctx.feet()[0].abs().max(ctx.feet()[2].abs()) > 9 {
                match ctx.walk(Goal::Near([0, 64, 6], 2.0)).await {
                    Err(e) if e.fatal() => return Err(e),
                    _ => {}
                }
            } else {
                // Waiting for it to land, under the ground (its fireballs and swoops find a player
                // standing in the open); out when it perches.
                let perched_now = |ctx: &Ctx| {
                    let me = ctx.me();
                    ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").is_some_and(|e| e.position.y < 75.0 && e.position.x.hypot(e.position.z) < 12.0)
                };
                match skills::hole_until(ctx, "in a hole, waiting for the dragon to land", perched_now, 30).await {
                    Err(e) if e.fatal() => return Err(e),
                    Err(e) => ctx.note_error(&e),
                    Ok(()) => {}
                }
            }
        } else {
            // Near the fountain, not on it (the dragon's breath lies there), eight out: two from where a
            // blow reaches it when it perches.
            match ctx.walk(Goal::Near([0, 64, 8], 2.0)).await {
                Err(e) if e.fatal() => return Err(e),
                _ => ctx.wait(20).await?,
            }
        }
    }
    // A long round, no failure: the runner comes back to it (out of ticks ends it).
    let line = format!("dragon fight goes on ({:.0}% left)", dragon_bar(ctx).unwrap_or(1.0) * 100.0);
    ctx.say(&line);
    Err(SkillError::Interrupted("dragon"))
}

/// Where the crystals are shot from: a tower by the fountain, this high. From up there the tall
/// pillars' crystals are a little above the eye and the short ones below it, so every shot clears its
/// pillar's top (from the ground only the short pillars' do).
const SNIPER_SPOT: [i32; 3] = [0, 95, 14];

/// Every crystal in sight shot from a guarded tower by the fountain, a few arrows each; then down.
async fn snipe_crystals(ctx: &mut Ctx) -> SkillResult {
    let feet = ctx.feet();
    if (feet[0] - SNIPER_SPOT[0]).abs() + (feet[2] - SNIPER_SPOT[2]).abs() > 1 {
        if feet[1] > 70 {
            let _ = skills::dig_down(ctx, 64).await;
        }
        ctx.doing = "to the sniper tower's foot".into();
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(400);
        opts.tolerance = 0.3;
        match ctx.walk_with(Goal::XZ(SNIPER_SPOT[0], SNIPER_SPOT[2]), opts).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.note_error(&e);
                return Ok(());
            }
            Ok(()) => {}
        }
    }
    ctx.sheltering = true;
    let result = async {
        skills::pillar_up(ctx, SNIPER_SPOT[1]).await?;
        skills::guard_ring(ctx).await?;
        ctx.say(&format!("on the sniper tower at {:?}", ctx.feet()));
        for _ in 0..60 {
            let me = ctx.me();
            let target = ctx
                .bot
                .state()
                .entities
                .nearest(&me, |e| short(&e.kind) == "ender_crystal" && ctx.shots.get(&e.runtime_id).is_none_or(|n| *n < 8))
                .map(|e| e.runtime_id);
            let Some(c) = target else { break };
            if ctx.bot.state().player.health < 12.0 {
                skills::eat(ctx).await?;
            }
            *ctx.shots.entry(c).or_insert(0) += 1;
            ctx.doing = format!("shoot crystals from the tower ({} left)", ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "ender_crystal").count());
            nether::shoot(ctx, c).await?;
            let gone = ctx.bot.state().entities.get(c).is_none();
            crystal_done(ctx, c, gone);
            if gone {
                ctx.shots.insert(c, 99);
            }
        }
        Ok::<(), SkillError>(())
    }
    .await;
    ctx.sheltering = false;
    if let Err(e) = result {
        if e.fatal() {
            return Err(e);
        }
        ctx.note_error(&e);
    }
    // What is left after the tower (out of its sight) is let be.
    let left: Vec<u64> = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "ender_crystal").map(|e| e.runtime_id).collect();
    for c in left {
        ctx.shots.entry(c).and_modify(|n| *n = (*n).max(10)).or_insert(10);
    }
    ctx.doing = "down from the sniper tower".into();
    match skills::dig_down(ctx, 64).await {
        Err(e) if e.fatal() => Err(e),
        Err(e) => {
            ctx.note_error(&e);
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// A crystal shot from the ground across the island: from the far side of the fountain, some 60
/// blocks off, where the line to its upper part clears its pillar's edge; six arrows, then let be.
/// One round of [`far_shots`] at a crystal (for the range).
pub async fn far_shots_for(ctx: &mut Ctx, c: u64) -> SkillResult {
    far_shots(ctx, c).await
}

async fn far_shots(ctx: &mut Ctx, c: u64) -> SkillResult {
    let Some(p) = ctx.entity(c).map(|e| e.position.clone()) else { return Ok(()) };
    let target = [p.x, p.y + nether::aim_height("ender_crystal"), p.z];
    // In an iron cage: no arrow gets in (a lob meets its roof, a flat shot its sides). Once, up a
    // tower beside it to break the bars; then shot as any other.
    let cell = [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32];
    let tries = ctx.uncaged.iter().filter(|c| **c == cell).count();
    if caged(ctx, [p.x, p.y, p.z]) && tries < 3 {
        // Up a tower only while the dragon is not about to knock the player off it: perched on the
        // fountain, or far off.
        let me = ctx.me();
        let calm = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "ender_dragon").is_none_or(|d| {
            let perched = d.position.y < 75.0 && d.position.x.hypot(d.position.z) < 12.0;
            perched || d.distance_sq(&me) > 40.0 * 40.0
        });
        if !calm {
            // Later; the open ones meanwhile.
            let until = ctx.tick() + 600;
            ctx.cage_later.insert(c, until);
            ctx.crystal_target = None;
            return Ok(());
        }
        ctx.uncaged.push(cell);
        ctx.say(&format!("the crystal at {:.0} {:.0} {:.0} is caged: up beside it to break the bars", p.x, p.y, p.z));
        match uncage(ctx, [p.x, p.y, p.z]).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("the cage stays: {e}")),
            Ok(n) => ctx.say(&format!("{n} bars broken round the crystal at {:.0} {:.0} {:.0}", p.x, p.y, p.z)),
        }
        return Ok(());
    }
    if caged(ctx, [p.x, p.y, p.z]) {
        ctx.shots.insert(c, 10);
        return Ok(());
    }
    let feet = ctx.feet();
    let spot = match ctx.shot_spots.get(&c).copied().filter(|s| clear_from(ctx, *s, target)) {
        Some(s) => s,
        None => {
            let Some(s) = shot_spot(ctx, target, feet) else {
                ctx.say(&format!("no clear shot at the crystal at {:.0} {:.0} {:.0} from the ground", p.x, p.y, p.z));
                ctx.shots.insert(c, 10);
                return Ok(());
            };
            ctx.shot_spots.insert(c, s);
            s
        }
    };
    if feet != spot {
        ctx.doing = format!("to a clear shot at the crystal at {:.0} {:.0} {:.0} (from {:?})", p.x, p.y, p.z, spot);
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(300);
        opts.tolerance = 0.3;
        match ctx.walk_with(Goal::Block(spot), opts).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                // Not reached: another spot next time (this one avoided), and after four the crystal is let be.
                ctx.say(&format!("shot spot {spot:?} not reached ({e})"));
                ctx.shot_spots.remove(&c);
                ctx.bad_spots.push(spot);
                let misses = ctx.spot_misses.entry(c).or_insert(0);
                *misses += 1;
                if *misses >= 4 {
                    ctx.shots.insert(c, 10);
                }
                return Ok(());
            }
            Ok(()) => {}
        }
    }
    let n = {
        let n = ctx.shots.entry(c).or_insert(0);
        *n += 1;
        *n
    };
    let lob = clear_arc(ctx, ctx.feet(), target) == Some(true);
    if lob {
        ctx.lob.insert(c);
    } else {
        ctx.lob.remove(&c);
    }
    ctx.doing = format!("shoot a crystal from {:?} (shot {n}{})", ctx.feet(), if lob { ", a lob" } else { "" });
    nether::shoot(ctx, c).await?;
    // Out of the tracker is destroyed only near enough for it to be still tracked if it stood.
    let me = ctx.me();
    let near = ((me.x - p.x).powi(2) + (me.z - p.z).powi(2)).sqrt() < 56.0;
    let gone = near && ctx.bot.state().entities.get(c).is_none();
    crystal_done(ctx, c, gone);
    if gone {
        ctx.shots.insert(c, 99);
    }
    if !gone && n >= 6 {
        ctx.shots.insert(c, 10);
    }
    Ok(())
}

/// Up a tower beside a caged crystal's pillar (on the side towards the fountain, just off the
/// obsidian), the bars within reach broken (its roof over the crystal among them), and down again.
/// The bars broken.
async fn uncage(ctx: &mut Ctx, c: [f32; 3]) -> SkillResult<u32> {
    let (cx, cy, cz) = (c[0].floor() as i32, c[1].floor() as i32, c[2].floor() as i32);
    let r = c[0].hypot(c[2]).max(1.0);
    let (ux, uz) = (-c[0] / r, -c[2] / r);
    // Out from the crystal towards the fountain until the column under its height is off the pillar.
    let mut spot = None;
    for k in 2..10 {
        let col = [(c[0] + ux * k as f32).floor() as i32, (c[2] + uz * k as f32).floor() as i32];
        if !skills::solid(ctx, [col[0], cy - 2, col[1]]) && !ctx.bot.block_name([col[0], cy - 2, col[1]]).is_some_and(|b| b.ends_with("iron_bars")) {
            spot = Some([col[0], col[1]]);
            break;
        }
    }
    let Some([sx, sz]) = spot else { return Err(SkillError::NotFound("no column beside the pillar".into())) };
    ctx.doing = format!("to the foot of a tower by the caged crystal at {cx} {cy} {cz}");
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(400);
    opts.tolerance = 0.3;
    ctx.walk_with(Goal::XZ(sx, sz), opts).await?;
    ctx.sheltering = true;
    let result = async {
        skills::pillar_up(ctx, cy).await?;
        skills::guard_ring(ctx).await?;
        ctx.doing = format!("break the cage round the crystal at {cx} {cy} {cz}");
        let mut broken = 0;
        for _ in 0..3 {
            let eye = ctx.bot.eye_position();
            let mut bars: Vec<[i32; 3]> = Vec::new();
            for dx in -3..=3 {
                for dz in -3..=3 {
                    for dy in -1..=4 {
                        let b = [cx + dx, cy + dy, cz + dz];
                        let centre = [b[0] as f32 + 0.5, b[1] as f32 + 0.5, b[2] as f32 + 0.5];
                        let d = ((centre[0] - eye[0]).powi(2) + (centre[1] - eye[1]).powi(2) + (centre[2] - eye[2]).powi(2)).sqrt();
                        if d < 4.8 && ctx.bot.block_name(b).is_some_and(|n| n.ends_with("iron_bars")) {
                            bars.push(b);
                        }
                    }
                }
            }
            if bars.is_empty() {
                break;
            }
            for b in bars {
                if skills::dig(ctx, b).await.is_ok() {
                    broken += 1;
                }
            }
        }
        Ok::<u32, SkillError>(broken)
    }
    .await;
    ctx.sheltering = false;
    ctx.doing = "down from the tower by the cage".into();
    let down = skills::dig_down(ctx, 64).await;
    let broken = result?;
    if let Err(e) = down
        && e.fatal()
    {
        return Err(e);
    }
    Ok(broken)
}

/// Into the exit portal, as a player goes: up to the rim of the fountain's bedrock basin (nothing dug:
/// it is bedrock), then on over it into the portal, until the server has the player home (past the
/// credits, which the bot answers as soon as they start).
pub async fn into_exit_portal(ctx: &mut Ctx, portal: [i32; 3]) -> SkillResult {
    ctx.doing = format!("into the exit portal at {} {} {}", portal[0], portal[1], portal[2]);
    let mut opts = crate::ctx::walk_opts();
    opts.search.allow_dig = false;
    opts.give_up_ticks = Some(600);
    match ctx.walk_with(Goal::Near([portal[0], portal[1] + 1, portal[2]], 3.5), opts).await {
        Err(e) if e.fatal() => return Err(e),
        Err(e) => ctx.say(&format!("to the exit portal's rim: {e}; on from {:?}", ctx.feet())),
        Ok(()) => {}
    }
    for _ in 0..400 {
        if ctx.dimension() == 0 && ctx.bot.movement().is_some_and(|m| m.is_started()) {
            ctx.wait(20).await?;
            return Ok(());
        }
        if ctx.dimension() == 2 {
            let target = [portal[0] as f32 + 0.5, portal[1] as f32 + 0.5, portal[2] as f32 + 0.5];
            let _ = crate::ctx::bounded(ctx.bot.look_at([target[0], ctx.bot.eye_position()[1], target[2]])).await;
            if let Some(c) = ctx.bot.controls() {
                c.forward = 1.0;
                c.jump = true;
            }
        }
        ctx.bot.wait_ticks(1).await?;
        ctx.housekeeping();
        ctx.alive()?;
    }
    if let Some(c) = ctx.bot.controls() {
        c.forward = 0.0;
        c.jump = false;
    }
    Err(SkillError::Failed("the exit portal did not take the player home".into()))
}

/// An end portal block at the fountain: the exit portal, open once the dragon is dead.
pub fn exit_portal(ctx: &Ctx) -> Option<[i32; 3]> {
    (-4..=4).flat_map(|dx| (-4..=4).flat_map(move |dz| (50..=75).map(move |y| [dx, y, dz]))).find(|p| ctx.bot.block_name(*p).is_some_and(|b| b == "minecraft:end_portal"))
}

/// Iron bars round a crystal (two of the pillars have a cage).
pub fn caged(ctx: &Ctx, c: [f32; 3]) -> bool {
    let (x, y, z) = (c[0].floor() as i32, c[1].floor() as i32, c[2].floor() as i32);
    (-2..=2).any(|dx| (-2..=2).any(|dz| (0..=4).any(|dy| ctx.bot.block_name([x + dx, y + dy, z + dz]).is_some_and(|b| b.ends_with("iron_bars")))))
}

/// The arc an arrow from standing at `feet` reaches `target` by clear of the blocks: `Some(false)`
/// the flat one, `Some(true)` the lob.
pub fn clear_arc(ctx: &Ctx, feet: [i32; 3], target: [f32; 3]) -> Option<bool> {
    let eye = [feet[0] as f32 + 0.5, feet[1] as f32 + 1.62, feet[2] as f32 + 0.5];
    let (dx, dz) = (target[0] - eye[0], target[2] - eye[2]);
    let (flat, lob) = nether::ballistic_arcs(dx.hypot(dz), target[1] - (eye[1] - 0.1));
    let clear = |arc: Option<(f32, u32)>| arc.is_some_and(|(pitch, _)| nether::arc_clear(ctx, eye, target, pitch, 0.9));
    if clear(flat) {
        Some(false)
    } else if clear(lob) {
        Some(true)
    } else {
        None
    }
}

fn clear_from(ctx: &Ctx, feet: [i32; 3], target: [f32; 3]) -> bool {
    clear_arc(ctx, feet, target).is_some()
}

/// A cell on the island to shoot `target` from with a clear arc: rings round the pillar 10 to 40
/// blocks out, off the fountain, the nearest to `from` first among the clear ones.
pub fn shot_spot(ctx: &Ctx, target: [f32; 3], from: [i32; 3]) -> Option<[i32; 3]> {
    let mut best: Option<([i32; 3], i32)> = None;
    // Mid-range first: near the pillar a lob is all but straight up, where a slip of the aim
    // counts the most.
    for radius in [24.0f32, 18.0, 32.0, 12.0, 40.0] {
        for k in 0..24 {
            let a = k as f32 * std::f32::consts::TAU / 24.0;
            let (x, z) = ((target[0] + radius * a.cos()).floor() as i32, (target[2] + radius * a.sin()).floor() as i32);
            // Off the fountain, and on the island (its outer rings run past the edge of the main island).
            if x.abs().max(z.abs()) < 6 || x * x + z * z > 60 * 60 {
                continue;
            }
            // The ground: the highest solid block with room above it.
            let Some(y) = (45..=80).rev().find(|y| skills::solid(ctx, [x, *y, z])) else { continue };
            let feet = [x, y + 1, z];
            // Not by the island's edge: a knock from there is a fall into the void.
            let edge = (-3..=3).any(|dx| (-3..=3).any(|dz| !(40..=80).any(|yy| skills::solid(ctx, [x + dx, yy, z + dz]))));
            if edge || ctx.bad_spots.iter().any(|b| crate::scan::dist2(*b, feet) < 9) || !skills::air(ctx, feet) || !skills::air(ctx, [x, y + 2, z]) || !clear_from(ctx, feet, target) {
                continue;
            }
            let d = crate::scan::dist2(feet, from);
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((feet, d));
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(s, _)| s)
}

/// Towers beside the pillars for the crystals the ground cannot reach. Off: the knocks up there cost
/// more deaths than the crystals were worth; the dragon is fought where it lands.
const CRYSTAL_TOWERS: bool = false;
/// Crystals shot at all. Off: every way of reaching the tall pillars' crystals cost more deaths than
/// the dragon's healing from them; it is fought hard each time it lands instead.
const SHOOT_CRYSTALS: bool = true;

/// One crystal, to the end: two shots from the ground, then from a tower beside its pillar at its
/// height (the pillar's top hides it from below), held there like a shelter while shooting, then down.
async fn take_crystal(ctx: &mut Ctx, c: u64) -> SkillResult {
    let gone = |ctx: &Ctx| ctx.bot.state().entities.get(c).is_none();
    let Some(p) = ctx.entity(c).map(|e| e.position.clone()) else { return Ok(()) };
    let r = p.x.hypot(p.z).max(1.0);
    let shot = |ctx: &mut Ctx| {
        let n = ctx.shots.entry(c).or_insert(0);
        *n += 1;
        *n
    };
    let feet = ctx.feet();
    if ctx.shots.get(&c).copied().unwrap_or(0) < 2 {
        if ((feet[0] as f32 - p.x).powi(2) + (feet[2] as f32 - p.z).powi(2)).sqrt() > 40.0 {
            let spot = [(p.x - p.x / r * 30.0) as i32, 64, (p.z - p.z / r * 30.0) as i32];
            ctx.doing = format!("towards the crystal's pillar at {:.0} {:.0}", p.x, p.z);
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(300);
            match ctx.walk_with(Goal::Near(spot, 4.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
        let n = shot(ctx);
        ctx.doing = format!("shoot a crystal from the ground (shot {n})");
        nether::shoot(ctx, c).await?;
        return Ok(crystal_done(ctx, c, gone(ctx)));
    }
    if !CRYSTAL_TOWERS {
        // Two from the ground were all it gets: the fight is at the fountain.
        ctx.shots.insert(c, 10);
        return Ok(());
    }
    let spot = [(p.x - p.x / r * 8.5).floor() as i32, p.y.floor() as i32, (p.z - p.z / r * 8.5).floor() as i32];
    ctx.doing = format!("up a tower to the crystal at {:.0} {:.0} {:.0}", p.x, p.y, p.z);
    if (feet[0] - spot[0]).abs() + (feet[2] - spot[2]).abs() > 1 {
        if feet[1] > 70 {
            let _ = skills::dig_down(ctx, 64).await;
        }
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(400);
        opts.tolerance = 0.3;
        match ctx.walk_with(Goal::XZ(spot[0], spot[2]), opts).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.note_error(&e);
                shot(ctx);
                return Ok(());
            }
            Ok(()) => {}
        }
    }
    // Up and shooting: held in place, as in a shelter.
    ctx.sheltering = true;
    let result = async {
        skills::pillar_up(ctx, spot[1]).await?;
        skills::guard_ring(ctx).await?;
        ctx.say(&format!("on a tower at {:?} by the crystal at {:.0} {:.0} {:.0}", ctx.feet(), p.x, p.y, p.z));
        for _ in 0..6 {
            if gone(ctx) {
                break;
            }
            if ctx.bot.state().player.health < 10.0 {
                skills::eat(ctx).await?;
            }
            let n = shot(ctx);
            ctx.doing = format!("shoot a crystal from a tower (shot {n})");
            nether::shoot(ctx, c).await?;
        }
        Ok::<(), SkillError>(())
    }
    .await;
    ctx.sheltering = false;
    if let Err(e) = result {
        if e.fatal() {
            return Err(e);
        }
        ctx.note_error(&e);
    }
    let done = gone(ctx);
    crystal_done(ctx, c, done);
    if !done {
        ctx.shots.insert(c, 10);
    }
    ctx.doing = "down from the tower".into();
    match skills::dig_down(ctx, 64).await {
        Err(e) if e.fatal() => Err(e),
        Err(e) => {
            ctx.note_error(&e);
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

fn crystal_done(ctx: &mut Ctx, _c: u64, gone: bool) {
    if gone {
        let tick = ctx.tick();
        ctx.log.collapsed(tick, "crystal", &format!("crystal destroyed ({} arrows left)", count(&ctx.bot, "arrow")));
        ctx.progress.progressed(tick);
    }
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
