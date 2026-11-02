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
            let outcome = crate::ctx::bounded(ctx.bot.use_item_on_block(frame, Face::Up)).await;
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
    // Shots per crystal (kept across deaths in ctx): one that will not break is left after a few.
    let mut lowest = 1.0f32;
    for _ in 0..4000 {
        ctx.alive()?;
        if let Some(b) = dragon_bar(ctx).filter(|b| *b < lowest - 0.01) {
            lowest = b;
            ctx.progress.progressed(ctx.tick());
        }
        if ctx.bot.state().player.health < 14.0 {
            skills::eat(ctx).await?;
        }
        // Hurt: off the island's middle (breath, the dragon's swoops) until healed.
        if ctx.bot.state().player.health < 10.0 {
            ctx.doing = "back off from the dragon to heal".into();
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(200);
            match ctx.walk_with(Goal::Near([0, 64, 26], 3.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            for _ in 0..30 {
                if ctx.bot.state().player.health >= 16.0 {
                    break;
                }
                skills::eat(ctx).await?;
                ctx.wait(20).await?;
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
        let kept = ctx.crystal_target.filter(|c| ctx.entity(*c).is_some() && ctx.shots.get(c).is_none_or(|n| *n < 10));
        let crystal = kept.or_else(|| ctx
            .bot
            .state()
            .entities
            .nearest(&me, |e| short(&e.kind) == "ender_crystal" && e.distance_sq(&me) < 64.0 * 64.0 && ctx.shots.get(&e.runtime_id).is_none_or(|n| *n < 10))
            .map(|e| e.runtime_id));
        ctx.crystal_target = crystal;
        if let Some(target) = ctx.threat() {
            ctx.fight(target).await?;
        } else if let Some(c) = crystal.filter(|_| count(&ctx.bot, "arrow") > 0) {
            take_crystal(ctx, c).await?;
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
    let spot = [(p.x - p.x / r * 5.5).floor() as i32, p.y.floor() as i32, (p.z - p.z / r * 5.5).floor() as i32];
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
