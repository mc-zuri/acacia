//! The Nether: a portal built and lit, the way through, a fortress found, blazes fought for their
//! rods, endermen hunted for pearls, and the way back.

use acacia_bot::interact::Face;
use acacia_bot::pathfind::Goal;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{id, short};
use crate::memory::Place;
use crate::planner::{self, count};
use crate::skills::{self, air, dig, hold, solid};

pub const OVERWORLD: i32 = 0;
pub const NETHER: i32 = 1;
pub const END: i32 = 2;

/// How long a portal may take to carry the player (it waits 4 s in survival, then the loading).
const PORTAL_TICKS: u32 = 600;

/// Places `item` into `cell`, clicking any solid neighbour, walking closer if it is out of reach.
pub async fn place_at(ctx: &mut Ctx, item: &str, cell: [i32; 3]) -> SkillResult {
    place_from(ctx, item, cell, None).await
}

/// [`place_at`] walking to `stand` (when given) rather than anywhere near the cell.
pub async fn place_from(ctx: &mut Ctx, item: &str, cell: [i32; 3], stand: Option<[i32; 3]>) -> SkillResult {
    if ctx.bot.block_name(cell).is_some_and(|b| b == id(item)) {
        return Ok(());
    }
    // Snow, grass and flowers fill the cell without being solid: off first.
    if !air(ctx, cell) && !solid(ctx, cell) && ctx.bot.block_state(cell).is_some_and(|s| !s.is_liquid()) {
        let _ = crate::ctx::bounded(ctx.bot.break_block(cell)).await;
        ctx.wait(2).await?;
    }
    for round in 0..3 {
        hold(ctx, item).await?;
        for face in Face::ALL {
            let n = face.adjacent(cell);
            let against = [2 * cell[0] - n[0], 2 * cell[1] - n[1], 2 * cell[2] - n[2]];
            if !solid(ctx, against) || ctx.bot.block_state(against).is_some_and(acacia_bot::interact::is_interactive) {
                continue;
            }
            match crate::ctx::bounded(ctx.bot.place_block(against, face)).await {
                Ok(()) => {
                    ctx.wait(2).await?;
                    if ctx.bot.block_name(cell).is_some_and(|b| b == id(item)) {
                        return Ok(());
                    }
                }
                Err(e) => {
                    let e = SkillError::Failed(format!("place {} at {cell:?} against {against:?}: {e}", short(item)));
                    ctx.note_error(&e);
                }
            }
        }
        if round < 2 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(200);
            // Close, but not in the cell.
            let goal = stand.map_or(Goal::Near(cell, 2.5), |s| Goal::Block(s));
            match ctx.walk_with(goal, opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
    }
    Err(SkillError::Failed(format!("could not place {} at {cell:?}", short(item))))
}

/// The cells of a portal frame whose lower-left corner is `o`, along x: (obsidian cells, corner
/// cells, the inside).
fn frame(o: [i32; 3]) -> (Vec<[i32; 3]>, Vec<[i32; 3]>, Vec<[i32; 3]>) {
    let at = |dx: i32, dy: i32| [o[0] + dx, o[1] + dy, o[2]];
    let obsidian = vec![at(1, 0), at(2, 0), at(0, 1), at(0, 2), at(0, 3), at(3, 1), at(3, 2), at(3, 3), at(1, 4), at(2, 4)];
    let corners = vec![at(0, 0), at(3, 0), at(0, 4), at(3, 4)];
    let inside = (1..=2).flat_map(|dx| (1..=3).map(move |dy| (dx, dy))).map(|(dx, dy)| at(dx, dy)).collect();
    (obsidian, corners, inside)
}

/// A spot for a portal frame near the player: four solid blocks to stand it on, no liquid in the
/// way, and as little to dig as can be.
fn portal_site(ctx: &Ctx) -> Option<[i32; 3]> {
    let feet = ctx.feet();
    let mut best: Option<([i32; 3], i32)> = None;
    for dx in -8..=8 {
        for dz in -8..=8 {
            for dy in -3..=3 {
                let o = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                if (0..4).any(|i| !solid(ctx, [o[0] + i, o[1] - 1, o[2]])) {
                    continue;
                }
                let cells: Vec<[i32; 3]> = (0..4).flat_map(|i| (0..5).map(move |j| [o[0] + i, o[1] + j, o[2]])).chain((0..4).flat_map(|i| (0..5).map(move |j| [o[0] + i, o[1] + j, o[2] - 1]))).collect();
                if cells.iter().any(|c| ctx.bot.block_state(*c).is_none_or(|s| s.is_liquid())) {
                    continue;
                }
                // Not over its own enchanting table and shelves, nor where a frame would not go before.
                if cells.iter().any(|c| ctx.bot.block_name(*c).is_some_and(|b| b.ends_with("bookshelf") || b.ends_with("enchanting_table")))
                    || ctx.bad_spots.iter().any(|b| crate::scan::dist2(*b, o) < 36)
                {
                    continue;
                }
                // Solid blocks in the frame's plane are dug; the player's own column is in the way.
                let dig = cells.iter().filter(|c| solid(ctx, **c)).count() as i32;
                let inside_player = (0..4).any(|i| [o[0] + i, o[2]] == [feet[0], feet[2]]);
                let stand_ok = solid(ctx, [o[0] + 1, o[1] - 1, o[2] - 2]);
                let open_sky = (5..20).all(|j| ctx.bot.block_state([o[0] + 1, o[1] + j, o[2]]).is_none_or(|s| s.is_air()));
                let cost = dig * 4 + crate::scan::dist2(o, feet) + if inside_player { 50 } else { 0 } + if stand_ok { 0 } else { 40 } + if open_sky { 0 } else { 200 };
                if best.is_none_or(|(_, b)| cost < b) {
                    best = Some((o, cost));
                }
            }
        }
    }
    best.map(|(o, _)| o)
}

/// Builds a portal frame beside the player (ten obsidian, corners of any block) and lights it.
/// Returns a cell inside it.
pub async fn build_portal(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    let dimension = ctx.dimension();
    let begun = ctx.memory.portal_site.filter(|p| p.dimension == dimension && crate::scan::dist2(p.at, ctx.feet()) < 48 * 48).map(|p| p.at);
    let o = match begun {
        Some(o) => o,
        None => portal_site(ctx).ok_or_else(|| SkillError::NotFound("no flat ground for a portal near".into()))?,
    };
    ctx.memory.portal_site = Some(Place { at: o, dimension });
    let (obsidian, corners, inside) = frame(o);
    let placed = obsidian.iter().filter(|c| ctx.bot.block_name(**c).is_some_and(|b| short(b) == "obsidian")).count() as u32;
    planner::obtain(ctx, "obsidian", 10 - placed).await?;
    planner::obtain(ctx, "flint_and_steel", 1).await?;
    ctx.doing = format!("build a portal at {} {} {}", o[0], o[1], o[2]);
    // The ground under it, and nothing in the way.
    for dx in 0..4 {
        let below = [o[0] + dx, o[1] - 1, o[2]];
        if !solid(ctx, below) {
            skills::fill(ctx, below).await?;
        }
    }
    let front: Vec<[i32; 3]> = (0..4).flat_map(|i| (0..5).map(move |j| [o[0] + i, o[1] + j, o[2] - 1])).collect();
    let stand = [o[0] + 1, o[1], o[2] - 2];
    for cell in obsidian.iter().chain(&corners).chain(&inside).chain(&front).chain([stand, [stand[0], stand[1] + 1, stand[2]]].iter()) {
        let frame_block = ctx.bot.block_name(*cell).is_some_and(|b| short(b) == "obsidian") && obsidian.contains(cell);
        if !frame_block && (solid(ctx, *cell) || !air(ctx, *cell)) {
            let _ = dig(ctx, *cell).await;
        }
    }
    if !solid(ctx, [stand[0], stand[1] - 1, stand[2]]) {
        let _ = skills::fill(ctx, [stand[0], stand[1] - 1, stand[2]]).await;
    }
    // Build from in front of it, out of its plane.
    match ctx.walk(Goal::Block(stand)).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    let block = ["cobblestone", "cobbled_deepslate", "dirt", "netherrack"].iter().map(|b| id(b)).find(|b| count(&ctx.bot, b) > 0).ok_or_else(|| SkillError::NotFound("no blocks for the portal's corners".into()))?;
    // Bottom corners, then the sides upwards, then the top corners and the top.
    // Layer by layer, each from a stand a block below it (the eye must see the top of the block
    // under the cell): the stand rises on a pillar in front of the frame.
    let mut cells: Vec<([i32; 3], String)> = Vec::new();
    for layer in 0..5 {
        for c in corners.iter().filter(|c| c[1] - o[1] == layer) {
            cells.push((*c, block.clone()));
        }
        for c in obsidian.iter().filter(|c| c[1] - o[1] == layer) {
            cells.push((*c, "minecraft:obsidian".into()));
        }
    }
    for (cell, item) in cells {
        let rise = (cell[1] - o[1] - 1).max(0);
        let from = [stand[0], stand[1] + rise, stand[2]];
        if crate::scan::dist2(ctx.feet(), from) > 0 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(300);
            match ctx.walk_with(Goal::Block(from), opts).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
        if let Err(e) = place_from(ctx, &item, cell, Some(from)).await {
            // A frame that will not go up here: another site next time.
            if !e.fatal() {
                ctx.memory.portal_site = None;
                ctx.bad_spots.push(o);
            }
            return Err(e);
        }
    }
    // Down off the pillar to light it.
    match ctx.walk(Goal::Block(stand)).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    hold(ctx, "flint_and_steel").await?;
    for _ in 0..3 {
        ctx.walk(Goal::Near(obsidian[0], 3.0)).await.ok();
        let _ = crate::ctx::bounded(ctx.bot.use_item_on_block(obsidian[0], Face::Up)).await;
        ctx.wait(4).await?;
        if ctx.bot.block_name(inside[0]).is_some_and(|b| short(b) == "portal") {
            ctx.memory.portal = Some(Place { at: inside[0], dimension: ctx.dimension() });
            ctx.memory.portal_site = None;
            ctx.say(&format!("portal lit at {} {} {}", o[0], o[1], o[2]));
            return Ok(inside[0]);
        }
    }
    Err(SkillError::Failed("the portal did not light".into()))
}

/// Walks into a portal cell and waits until it has carried the player to `to`.
pub async fn through(ctx: &mut Ctx, cell: [i32; 3], to: i32) -> SkillResult {
    let from = ctx.dimension();
    ctx.doing = format!("through the portal at {} {} {}", cell[0], cell[1], cell[2]);
    let mut opts = crate::ctx::walk_opts();
    opts.tolerance = 0.1;
    ctx.walk_with(Goal::Block(cell), opts).await?;
    for _ in 0..PORTAL_TICKS {
        if ctx.dimension() == to && ctx.bot.movement().is_some_and(|m| m.is_started()) {
            ctx.wait(20).await?;
            let here = ctx.feet();
            ctx.say(&format!("through the portal: {} → {} at {} {} {}", crate::ctx::dimension_name(from), crate::ctx::dimension_name(to), here[0], here[1], here[2]));
            return Ok(());
        }
        // Stand still in it; out of it (the walk stopped beside the frame, a push), back in.
        if let Some(c) = ctx.bot.controls() {
            c.forward = 0.0;
        }
        if ctx.tick() % 40 == 0 {
            let f = ctx.feet();
            let in_portal = [f, [f[0], f[1] + 1, f[2]]].iter().any(|p| ctx.bot.block_name(*p).is_some_and(|b| short(b) == "portal"));
            if !in_portal && ctx.dimension() == from {
                let mut opts = crate::ctx::walk_opts();
                opts.tolerance = 0.1;
                opts.give_up_ticks = Some(100);
                let _ = ctx.walk_with(Goal::Block(cell), opts).await;
            }
        }
        ctx.bot.wait_ticks(1).await?;
        ctx.housekeeping();
        ctx.alive()?;
    }
    Err(SkillError::Failed(format!("the portal did not carry the player to the {}", crate::ctx::dimension_name(to))))
}

/// To the Nether through the run's portal (built if there is none).
pub async fn to_nether(ctx: &mut Ctx) -> SkillResult {
    if ctx.dimension() == NETHER {
        return Ok(());
    }
    let portal = match ctx.memory.portal.filter(|p| p.dimension == OVERWORLD) {
        Some(p) if ctx.bot.block_name(p.at).is_none_or(|b| short(b) == "portal") => p.at,
        _ => match ctx.scan.nearest(ctx.feet(), 128, |b| short(b) == "portal", |_| false).first() {
            Some((p, _)) => *p,
            None => build_portal(ctx).await?,
        },
    };
    through(ctx, portal, NETHER).await?;
    ctx.memory.nether_portal = Some(Place { at: ctx.feet(), dimension: NETHER });
    Ok(())
}

/// Back to the overworld through the portal it came by.
pub async fn to_overworld(ctx: &mut Ctx) -> SkillResult {
    if ctx.dimension() == OVERWORLD {
        return Ok(());
    }
    let near = ctx.memory.nether_portal.map_or(ctx.feet(), |p| p.at);
    let portal = ctx.scan.nearest(near, 64, |b| short(b) == "portal", |_| false).first().map(|(p, _)| *p);
    let portal = match portal {
        Some(p) => p,
        None => build_portal(ctx).await?,
    };
    // Far off across the nether (a search took the player hundreds of blocks away): walked to, and
    // tunnelled to where no walk gets there, before the step through.
    if crate::scan::dist2(ctx.feet(), portal) > 48 * 48 {
        ctx.doing = format!("back to the portal at {} {} {}", portal[0], portal[1], portal[2]);
        let near_portal = move |ctx: &Ctx| crate::scan::dist2(ctx.feet(), portal) <= 24 * 24;
        match ctx.walk(Goal::Near(portal, 8.0)).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.say(&format!("back to the portal: {e}; tunnelling"));
                skills::tunnel_toward(ctx, portal[0], portal[2], 600, near_portal).await?;
            }
            Ok(()) => {}
        }
    }
    through(ctx, portal, OVERWORLD).await
}

/// Finds a nether fortress (its nether bricks), exploring along straight lines.
pub async fn find_fortress(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    if let Some(f) = ctx.memory.fortress.filter(|f| f.dimension == NETHER) {
        return Ok(f.at);
    }
    let p = spiral_find(ctx, "fortress", |b| short(b) == "nether_brick").await?;
    ctx.memory.fortress = Some(Place { at: p, dimension: NETHER });
    Ok(p)
}

/// A warped forest (its nylium): where the nether's endermen are many.
pub async fn find_warped_forest(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    if let Some(f) = ctx.memory.warped.filter(|f| f.dimension == NETHER) {
        return Ok(f.at);
    }
    let p = spiral_find(ctx, "warped forest", |b| short(b) == "warped_nylium").await?;
    ctx.memory.warped = Some(Place { at: p, dimension: NETHER });
    Ok(p)
}

/// Looks for a block the index keeps in a square spiral of growing legs, walking each leg and
/// tunnelling on where the walk stops short. The spiral goes on from where the last search for the same
/// thing left it (round the same start), not over ground it has seen; at its end a new one starts round
/// where the player is. Eight legs a call: a call that finds nothing pauses the stage (Interrupted),
/// it does not fail it.
async fn spiral_find(ctx: &mut Ctx, what: &str, target: fn(&str) -> bool) -> SkillResult<[i32; 3]> {
    let found = |ctx: &Ctx| ctx.scan.nearest(ctx.feet(), 160, |b| target(b), |_| false).first().map(|(p, _)| *p);
    if ctx.near_only {
        return Err(SkillError::NotFound(format!("no {what} near (only near is sought)")));
    }
    let here = ctx.feet();
    let state = ctx.memory.searches.entry(what.to_owned()).or_default();
    if state.leg >= 24 {
        state.start = None;
        state.leg = 0;
    }
    let start = *state.start.get_or_insert(here);
    let first = state.leg;
    if first == 0 {
        ctx.say(&format!("{what} search: a spiral round {} {}", start[0], start[2]));
    }
    for leg in first..(first + 8).min(24) {
        if let Some(s) = ctx.memory.searches.get_mut(what) {
            s.leg = leg + 1;
        }
        if let Some(p) = found(ctx) {
            ctx.say(&format!("{what} found at {} {} {}", p[0], p[1], p[2]));
            return Ok(p);
        }
        let reach = 96 * (leg as i32 / 2 + 1);
        let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][leg as usize % 4];
        let (gx, gz) = (start[0] + dx * reach, start[2] + dz * reach);
        ctx.doing = format!("look for a {what} (XZ({gx}, {gz}))");
        walk_hops(ctx, gx, gz, &|ctx: &Ctx| found(ctx).is_some()).await?;
        // Stopped well short (lava, cliffs): on by tunnel, until it is in sight.
        let here = ctx.feet();
        let short_by = (((gx - here[0]).pow(2) + (gz - here[2]).pow(2)) as f32).sqrt();
        if short_by > 64.0 {
            let seen = move |ctx: &Ctx| !ctx.scan.nearest(ctx.feet(), 160, |b| target(b), |_| false).is_empty();
            match skills::tunnel_toward(ctx, gx, gz, 400, seen).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(n) => ctx.say(&format!("tunnelled {n} blocks towards {gx} {gz} (the walk stopped {short_by:.0} short)")),
            }
        }
    }
    if let Some(p) = found(ctx) {
        ctx.say(&format!("{what} found at {} {} {}", p[0], p[1], p[2]));
        return Ok(p);
    }
    let legs = ctx.memory.searches.get(what).map_or(0, |s| s.leg);
    ctx.say(&format!("no {what} yet after {legs} legs of the search"));
    Err(SkillError::Interrupted("searching"))
}

/// Fights mobs of a kind about a spot (a spawner) for an item.
pub async fn farm(ctx: &mut Ctx, spot: [i32; 3], mobs: &[&str], item: &str, n: u32) -> SkillResult {
    let item = id(item);
    let start = count(&ctx.bot, &item);
    let mut idle = 0;
    let mut shots: std::collections::HashMap<u64, (u32, Option<f32>)> = std::collections::HashMap::new();
    let mut visited: Vec<[i32; 3]> = vec![spot];
    let mut turn_tick = u64::MAX;
    let mut room_walks_failed = 0u32;
    while count(&ctx.bot, &item) < start + n {
        // A tick a turn at least (see fight_dragon): no spinning with the server unanswered.
        if ctx.tick() == turn_tick {
            ctx.step().await?;
        }
        turn_tick = ctx.tick();
        ctx.alive()?;
        // What lies about (rods dropped at a death here, a kill's drops the last collect missed).
        if let Some(drop) = ctx.drops_near(ctx.feet(), 10.0).first().copied() {
            skills::collect(ctx, drop).await?;
        }
        // Hurt: healed walled in before the next one (blazes and skeletons wear the player down).
        if ctx.bot.state().player.health < 10.0 {
            skills::hide_and_heal(ctx, 18.0).await?;
        }
        let me = ctx.me();
        let target = ctx
            .bot
            .state()
            .entities
            .nearest(&me, |e| mobs.contains(&e.kind.as_str()) && e.distance_sq(&me) < 32.0 * 32.0 && !ctx.is_left_alone(e.runtime_id))
            .map(|e| (e.runtime_id, e.feet()));
        match target {
            Some((target, at)) => {
                idle = 0;
                ctx.doing = format!("fight {} for {} ({}/{n})", short(mobs[0]), short(&item), count(&ctx.bot, &item) - start);
                let high = (at.y - me.y).abs() > 2.0;
                if high && count(&ctx.bot, "bow") > 0 && count(&ctx.bot, "arrow") > 0 {
                    // High up: shot, on a clear arc only; one that six arrows have not hurt (it dodges, it
                    // is behind a wall) is left alone a while for another.
                    let health = ctx.entity(target).and_then(|e| e.health());
                    let tries = shots.entry(target).or_insert((0, health));
                    if tries.0 >= 6 && health.zip(tries.1).is_none_or(|(now, then)| now >= then) {
                        ctx.left_alone.insert(target, ctx.tick() + 1200);
                        ctx.say(&format!("left the {} alone: {} tries and unhurt", short(mobs[0]), tries.0));
                        continue;
                    }
                    // A try either way: a blaze with no clear arc to it (far above, over a wall) is left
                    // alone as soon, and the farm's way back to the spawner taken instead.
                    tries.0 += 1;
                    if clear_shot(ctx, target) {
                        shoot(ctx, target).await?;
                    } else {
                        ctx.wait(10).await?;
                    }
                } else {
                    ctx.fight(target).await?;
                }
                if ctx.entity(target).is_none() {
                    skills::collect(ctx, [at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32]).await?;
                }
            }
            None => {
                idle += 1;
                if idle > 240 {
                    // A while with none (the spawner not found yet, the fortress walked round): a pause,
                    // the roaming goes on next time, no failure.
                    ctx.say(&format!("no {} came for {} ticks; on round the fortress", short(mobs[0]), idle * 20));
                    return Err(SkillError::Interrupted("farming"));
                }
                if idle % 60 == 0 {
                    // What is about, for the log: the spawner may not be theirs, or nothing spawns here.
                    let me = ctx.me();
                    let mut kinds: Vec<String> = ctx.bot.state().entities.iter().filter(|e| e.distance_sq(&me) < 48.0 * 48.0).map(|e| short(&e.kind).to_owned()).collect();
                    kinds.sort();
                    kinds.dedup();
                    let line = format!("no {} for {} ticks; about: {}", short(mobs[0]), idle * 20, if kinds.is_empty() { "nothing".to_owned() } else { kinds.join(", ") });
                    ctx.say(&line);
                }
                // A spawner of theirs, once one is in the index (waited at for a while, then left for
                // the fortress's halls, where they spawn too), else on round the fortress's bricks.
                let at_spawner = (idle / 60) % 2 == 0;
                let spawner = ctx.scan.nearest(ctx.feet(), 128, |b| short(b) == "mob_spawner", |p| ctx.avoided(p)).first().map(|(p, _)| *p).filter(|_| at_spawner);
                let goal = match spawner {
                    Some(s) => s,
                    None if idle % 15 == 1 => {
                        let bricks = ctx.scan.nearest(ctx.feet(), 96, |b| short(b) == "nether_brick", |p| visited.iter().any(|v| crate::scan::dist2(*v, p) < 24 * 24));
                        match bricks.get(bricks.len() / 2).or(bricks.first()) {
                            Some((p, _)) => {
                                visited.push(*p);
                                *p
                            }
                            None => spot,
                        }
                    }
                    None => ctx.feet(),
                };
                // A spawner works with a player within 16 of it: near enough is near enough (a walk to a
                // cell in its room that will not come kept the player walking, nothing spawning).
                // In its room first (the blazes come there, and a blow reaches them); only once a walk
                // into the room has failed twice is anywhere within 12 near enough.
                let near = match spawner {
                    Some(sp) if room_walks_failed >= 2 => crate::scan::dist2(ctx.feet(), sp) <= 12 * 12 && (ctx.feet()[1] - sp[1]).abs() <= 6,
                    Some(sp) => crate::scan::dist2(ctx.feet(), sp) <= 36 && (ctx.feet()[1] - sp[1]).abs() <= 2,
                    None => crate::scan::dist2(ctx.feet(), goal) <= 36,
                };
                if !near {
                    ctx.doing = format!("{} at {} {} {}", if spawner.is_some() { "to the spawner" } else { "round the fortress" }, goal[0], goal[1], goal[2]);
                    let mut opts = crate::ctx::walk_opts();
                    opts.give_up_ticks = Some(300);
                    // A spawner's mobs come in its own room: a cell beside it at its height, not
                    // the roof over it.
                    let walk_goal = match spawner {
                        Some(sp) => room_cell(ctx, sp).map_or(Goal::Near(sp, 3.0), Goal::Block),
                        None => Goal::Near(goal, 4.0),
                    };
                    let before = ctx.feet();
                    match ctx.walk_with(walk_goal, opts).await {
                        Err(e) if e.fatal() => return Err(e),
                        Err(_) => {
                            // Far under it (fallen to the nether's floor): up by pillar, the way no walk
                            // finds through the rock.
                            climb_toward(ctx, goal).await?;
                            ctx.avoid_for(goal, 6000);
                            if spawner.is_some() {
                                room_walks_failed += 1;
                            }
                        }
                        Ok(()) => {
                            if spawner.is_some() && crate::scan::dist2(ctx.feet(), before) < 4 {
                                room_walks_failed += 1;
                            }
                        }
                    }
                } else if over_a_drop(ctx) {
                    // Waiting on a bridge over the lava sea: a ring of blocks at the feet, so a blow or a
                    // fireball does not knock the player off it.
                    skills::guard_ring(ctx).await?;
                }
                ctx.wait(20).await?;
            }
        }
    }
    Ok(())
}

/// A fully drawn arrow: speed (blocks a tick), gravity and drag per tick.
// A player's arrow at full draw (the arrow entity's projectile definition): power 3, gravity 0.05, from
// 0.1 below the eye, with no spread to speak of.
const ARROW_SPEED: f32 = 3.0;
const ARROW_DROP: f32 = 0.1;
const ARROW_GRAVITY: f32 = 0.05;
const ARROW_DRAG: f32 = 0.99;

/// The pitch (degrees, up positive) that lands an arrow `dh` above the bow at horizontal distance
/// `d`, and the ticks it flies: the flattest that does, from a simulated flight.
/// How high an arrow loosed at `pitch` is when it is `d` out, and after how many ticks.
fn height_at(pitch: f32, d: f32) -> Option<(f32, u32)> {
    let r = pitch.to_radians();
    let (mut x, mut y, mut vx, mut vy) = (0.0f32, 0.0f32, ARROW_SPEED * r.cos(), ARROW_SPEED * r.sin());
    for t in 1..400u32 {
        // In steps of a quarter tick near the end, for the steep arcs.
        if x + vx >= d {
            let f = (d - x) / vx;
            return Some((y + vy * f, t));
        }
        x += vx;
        y += vy;
        vx *= ARROW_DRAG;
        vy = vy * ARROW_DRAG - ARROW_GRAVITY;
        if vx < 0.005 {
            return None;
        }
    }
    None
}

/// Both arcs that carry an arrow `d` out and `dh` up: the flat one and the lob, which comes down on
/// the target from above (over a pillar's edge the flat one runs into). Each `(pitch, ticks)`.
pub fn ballistic_arcs(d: f32, dh: f32) -> (Option<(f32, u32)>, Option<(f32, u32)>) {
    // The height at `d` rises with the pitch to a top, then falls: one crossing of `dh` each side.
    let mut samples: Vec<(f32, f32)> = Vec::new();
    let mut pitch = -60.0f32;
    while pitch <= 89.5 {
        if let Some((y, _)) = height_at(pitch, d) {
            samples.push((pitch, y));
        }
        pitch += 0.5;
    }
    let Some(top) = samples.iter().enumerate().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).map(|(i, _)| i) else { return (None, None) };
    if samples[top].1 < dh {
        return (None, None);
    }
    let solve = |lo: f32, hi: f32| -> Option<(f32, u32)> {
        // f(lo) and f(hi) on either side of dh: halved down to a hundredth of a degree.
        let f = |p: f32| height_at(p, d).map(|(y, _)| y - dh);
        let (mut a, mut b) = (lo, hi);
        let (fa, fb) = (f(a)?, f(b)?);
        if fa.signum() == fb.signum() {
            return None;
        }
        for _ in 0..40 {
            let m = (a + b) / 2.0;
            let fm = f(m)?;
            if fm.signum() == fa.signum() { a = m } else { b = m }
        }
        let p = (a + b) / 2.0;
        height_at(p, d).filter(|(y, _)| (y - dh).abs() < 0.5).map(|(_, t)| (p, t))
    };
    let flat = samples[..=top].windows(2).find(|w| (w[0].1 - dh).signum() != (w[1].1 - dh).signum()).and_then(|w| solve(w[0].0, w[1].0));
    let lob = samples[top..].windows(2).find(|w| (w[0].1 - dh).signum() != (w[1].1 - dh).signum()).and_then(|w| solve(w[0].0, w[1].0));
    (flat, lob)
}

pub fn ballistic(d: f32, dh: f32) -> Option<(f32, u32)> {
    let mut best: Option<(f32, f32, u32)> = None;
    let mut pitch = -60.0f32;
    while pitch <= 80.0 {
        let r = pitch.to_radians();
        let (mut x, mut y, mut vx, mut vy) = (0.0f32, 0.0f32, ARROW_SPEED * r.cos(), ARROW_SPEED * r.sin());
        for t in 1..200u32 {
            x += vx;
            y += vy;
            vx *= ARROW_DRAG;
            vy = vy * ARROW_DRAG - ARROW_GRAVITY;
            if x >= d {
                let miss = (y - dh).abs();
                if best.is_none_or(|(_, m, _)| miss < m) {
                    best = Some((pitch, miss, t));
                }
                break;
            }
            if vx < 0.01 {
                break;
            }
        }
        pitch += 0.25;
    }
    best.filter(|(_, miss, _)| *miss < 1.0).map(|(p, _, t)| (p, t))
}

/// Whether an arrow shot at the mob now flies clear of the blocks to it (a flat arc, from the eye to
/// its middle): a wall between is no shot, only arrows into the wall.
pub fn clear_shot(ctx: &Ctx, target: u64) -> bool {
    let Some(e) = ctx.entity(target) else { return false };
    let eye = ctx.bot.eye_position();
    let at = [e.position.x, e.position.y + aim_height(short(&e.kind)), e.position.z];
    let d = (at[0] - eye[0]).hypot(at[2] - eye[2]);
    ballistic(d, at[1] - (eye[1] - ARROW_DROP)).is_some_and(|(pitch, _)| arc_clear(ctx, eye, at, pitch, 0.6))
}

/// Whether an arrow loosed from `eye` towards `target` at `pitch` flies clear of the blocks until it
/// is within `reach` of the target (flat): the solved arc stepped tick by tick, each tick's leg in
/// quarters.
pub fn arc_clear(ctx: &Ctx, eye: [f32; 3], target: [f32; 3], pitch: f32, reach: f32) -> bool {
    let (dx, dz) = (target[0] - eye[0], target[2] - eye[2]);
    let d = dx.hypot(dz).max(0.01);
    let (ux, uz) = (dx / d, dz / d);
    let r = pitch.to_radians();
    let (mut flat, mut y, mut vf, mut vy) = (0.0f32, eye[1] - ARROW_DROP, ARROW_SPEED * r.cos(), ARROW_SPEED * r.sin());
    for _ in 0..200 {
        for q in 1..=4 {
            let f = flat + vf * q as f32 / 4.0;
            if f >= d - reach {
                return true;
            }
            let h = y + vy * q as f32 / 4.0;
            let cell = [(eye[0] + ux * f).floor() as i32, h.floor() as i32, (eye[2] + uz * f).floor() as i32];
            if skills::solid(ctx, cell) {
                return false;
            }
        }
        flat += vf;
        y += vy;
        vf *= ARROW_DRAG;
        vy = vy * ARROW_DRAG - ARROW_GRAVITY;
        if vf < 0.01 {
            return false;
        }
    }
    false
}

/// Where on an entity an arrow is aimed, above its position: a crystal's upper part (a shot from
/// below clears its pillar's edge the sooner), the dragon's body.
pub fn aim_height(kind: &str) -> f32 {
    match kind {
        "ender_dragon" => 1.5,
        "ender_crystal" => 1.7,
        _ => 1.0,
    }
}

/// A cell to stand in by a spawner, in its room: air for the body, solid under, within two blocks of
/// its height, nearest first.
fn room_cell(ctx: &Ctx, spawner: [i32; 3]) -> Option<[i32; 3]> {
    let mut best: Option<([i32; 3], i32)> = None;
    for dx in -4..=4 {
        for dz in -4..=4 {
            for dy in -2..=1 {
                let c = [spawner[0] + dx, spawner[1] + dy, spawner[2] + dz];
                if (dx, dz) == (0, 0) || !air(ctx, c) || !air(ctx, [c[0], c[1] + 1, c[2]]) || !solid(ctx, [c[0], c[1] - 1, c[2]]) {
                    continue;
                }
                let d = crate::scan::dist2(c, spawner);
                if best.is_none_or(|(_, b)| d < b) {
                    best = Some((c, d));
                }
            }
        }
    }
    best.map(|(c, _)| c)
}

/// The dragon's breath (a lingering cloud, or a fireball on its way) within `r` of the player.
pub fn breath_near(ctx: &Ctx, r: f32) -> bool {
    let me = ctx.me();
    ctx.bot.state().entities.nearest(&me, |e| matches!(short(&e.kind), "area_effect_cloud" | "dragon_fireball") && e.distance_sq(&me) < r * r).is_some()
}

/// One arrow at a mob: drawn, aimed where it will be when the arrow gets there, loosed.
pub async fn shoot(ctx: &mut Ctx, target: u64) -> SkillResult {
    hold(ctx, "bow").await?;
    ctx.bot.use_item();
    for tick in 0..22 {
        // Something coming at the player while it draws (an arrow, a mob near, a creeper): the draw
        // given up, the shield up again (the fight goes on from there).
        if ctx.guarded_draw && crate::combat::draw_threatened(ctx) {
            ctx.bot.release_item();
            ctx.step().await?;
            return Ok(());
        }
        let Some(e) = ctx.entity(target) else { break };
        let (p, v) = (e.position.clone(), e.velocity.clone());
        let middle = aim_height(short(&e.kind));
        let eye = ctx.bot.eye_position();
        let bias = ctx.aim_bias.get(&target).copied().unwrap_or(0.0);
        // Across the line of the shot, as learnt from the arrows before (+ to the right).
        let side = ctx.aim_side.get(&target).copied().unwrap_or(0.0);
        let p = {
            let (dx, dz) = (p.x - eye[0], p.z - eye[2]);
            let d = dx.hypot(dz).max(0.01);
            let mut q = p.clone();
            q.x += -dz / d * side;
            q.z += dx / d * side;
            q
        };
        let mut aim = [p.x, p.y + middle + bias, p.z];
        let mut aimed = None;
        for _ in 0..3 {
            let (dx, dz) = (aim[0] - eye[0], aim[2] - eye[2]);
            let arc = if ctx.lob.contains(&target) { ballistic_arcs(dx.hypot(dz), aim[1] - (eye[1] - ARROW_DROP)).1 } else { ballistic(dx.hypot(dz), aim[1] - (eye[1] - ARROW_DROP)) };
            let Some((pitch, t)) = arc else { break };
            aimed = Some(pitch);
            aim = [p.x + v.x * t as f32, p.y + middle + bias + v.y * t as f32, p.z + v.z * t as f32];
        }
        // A point along the solved direction: towards the lead, at the solved pitch.
        let (dx, dz) = (aim[0] - eye[0], aim[2] - eye[2]);
        let flat = dx.hypot(dz).max(0.01);
        let point = match aimed {
            Some(pitch) => [eye[0] + dx / flat * 10.0, eye[1] + pitch.to_radians().tan() * 10.0, eye[2] + dz / flat * 10.0],
            None => aim,
        };
        crate::ctx::bounded(ctx.bot.look_at(point)).await?;
        // Loosed at once with breath coming: the player is not to stand in it.
        if tick >= 20 || (tick >= 5 && breath_near(ctx, 8.0)) {
            break;
        }
        ctx.step().await?;
    }
    let eye = ctx.bot.eye_position();
    let before: Vec<u64> = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "arrow").map(|e| e.runtime_id).collect();
    ctx.bot.release_item();
    let tick = ctx.tick();
    let kind = ctx.entity(target).map_or("gone".to_owned(), |e| short(&e.kind).to_owned());
    let middle = aim_height(&kind);
    ctx.log.collapsed(tick, "shot", &format!("shot at {kind} ({} arrows left)", count(&ctx.bot, "arrow")));
    // Watch the arrow: how high it passes at the target's distance teaches the next aim.
    let mut arrow: Option<u64> = None;
    let mut miss: Option<f32> = None;
    let mut path: Vec<(f32, f32, f32)> = Vec::new();
    ctx.last_miss = None;
    for _ in 0..60 {
        ctx.step().await?;
        if breath_near(ctx, 8.0) {
            return Ok(());
        }
        let Some(t) = ctx.entity(target).map(|e| e.position.clone()) else { return Ok(()) };
        let d_target = (t.x - eye[0]).hypot(t.z - eye[2]);
        if arrow.is_none() {
            arrow = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "arrow" && !before.contains(&e.runtime_id)).min_by(|a, b| {
                let da = (a.position.x - eye[0]).hypot(a.position.z - eye[2]);
                let db = (b.position.x - eye[0]).hypot(b.position.z - eye[2]);
                da.total_cmp(&db)
            }).map(|e| e.runtime_id);
        }
        let Some(a) = arrow.and_then(|id| ctx.bot.state().entities.get(id)).map(|e| e.position.clone()) else { continue };
        path.push((a.x, a.y, a.z));
        if path.len() == 6 && ctx.shots.values().sum::<u32>() < 4 {
            // The arrow's speed and fall a tick, for the aim's model.
            let steps: Vec<String> = path.windows(2).map(|w| format!("{:.2}/{:.3}", ((w[1].0 - w[0].0).powi(2) + (w[1].2 - w[0].2).powi(2)).sqrt(), w[1].1 - w[0].1)).collect();
            let line = format!("arrow flight (flat/rise a tick): {}", steps.join(" "));
            ctx.say(&line);
        }
        let d_arrow = (a.x - eye[0]).hypot(a.z - eye[2]);
        if d_arrow >= d_target - 1.0 {
            miss = Some(a.y - (t.y + middle));
            // Across the line of the shot: + to its right.
            let (ux, uz) = ((t.x - eye[0]) / d_target.max(0.01), (t.z - eye[2]) / d_target.max(0.01));
            let right = (a.x - t.x) * -uz + (a.z - t.z) * ux;
            ctx.last_miss = Some((a.y - (t.y + middle), right));
            if right.abs() < 20.0 {
                let side = ctx.aim_side.entry(target).or_insert(0.0);
                *side = (*side - right * 0.7).clamp(-8.0, 8.0);
            }
            break;
        }
    }
    if let Some(m) = miss.filter(|m| m.abs() < 30.0) {
        let bias = ctx.aim_bias.entry(target).or_insert(0.0);
        *bias = (*bias - m * 0.5).clamp(-4.0, 4.0);
        tracing::debug!(miss = m, bias = *bias, "arrow passed the target");
    }
    Ok(())
}

/// Blaze rods: a fortress, its blaze spawner, blazes fought there.
pub async fn blaze_rods(ctx: &mut Ctx, n: u32) -> SkillResult {
    to_nether(ctx).await?;
    let fortress = find_fortress(ctx).await?;
    let spawner = ctx.scan.nearest(fortress, 96, |b| short(b) == "mob_spawner", |_| false).first().map(|(p, _)| *p);
    let spot = match spawner {
        Some(p) => p,
        None => {
            // To the fortress; a tunnel when no walk gets there (its bricks behind netherrack, over lava).
            match ctx.walk(Goal::Near(fortress, 4.0)).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => {
                    ctx.say(&format!("to the fortress: {e}; tunnelling"));
                    climb_toward(ctx, fortress).await?;
                    let spawner_seen = |ctx: &Ctx| !ctx.scan.nearest(ctx.feet(), 64, |b| short(b) == "mob_spawner", |_| false).is_empty();
                    skills::tunnel_toward(ctx, fortress[0], fortress[2], 200, spawner_seen).await?;
                }
                Ok(()) => {}
            }
            ctx.scan.nearest(ctx.feet(), 96, |b| short(b) == "mob_spawner", |_| false).first().map_or(fortress, |(p, _)| *p)
        }
    };
    farm(ctx, spot, &["minecraft:blaze"], "blaze_rod", n.saturating_sub(count(&ctx.bot, "blaze_rod"))).await
}

/// Ender pearls from endermen, wherever they are about.
pub async fn ender_pearls(ctx: &mut Ctx, n: u32) -> SkillResult {
    let have = count(&ctx.bot, "ender_pearl");
    if have >= n {
        return Ok(());
    }
    // Endermen keep to the warped forests down here, and spawn wherever it is dark up there: hunted
    // in the overworld.
    // In the nether: its warped forests, where endermen come in crowds, by day as by night; searched
    // for two rounds of the spiral before the overworld's nights are tried.
    if ctx.dimension() == NETHER && ctx.memory.searches.get("warped forest").is_none_or(|s| s.leg < 16 || ctx.memory.warped.is_some()) {
        let forest = find_warped_forest(ctx).await?;
        ctx.doing = format!("to the warped forest at {} {} {}", forest[0], forest[1], forest[2]);
        match ctx.walk(Goal::Near(forest, 6.0)).await {
            Err(e) if e.fatal() => return Err(e),
            Err(_) => {
                skills::tunnel_toward(ctx, forest[0], forest[2], 200, |_| false).await?;
            }
            Ok(()) => {}
        }
        for _ in 0..30 {
            let have = count(&ctx.bot, "ender_pearl");
            if have >= n {
                return Ok(());
            }
            let before = ctx.tick();
            match skills::hunt(ctx, &["minecraft:enderman"], "ender_pearl", n - have).await {
                Err(e) if e.fatal() => return Err(e),
                Err(_) | Ok(()) => {}
            }
            if ctx.tick() < before + 20 {
                ctx.wait(20).await?;
            }
        }
        let line = format!("pearls: {} of {n} in the warped forest", count(&ctx.bot, "ender_pearl"));
        ctx.say(&line);
        if count(&ctx.bot, "ender_pearl") >= n {
            return Ok(());
        }
        return Err(SkillError::Interrupted("hunting endermen"));
    }
    if ctx.dimension() == NETHER {
        ctx.say("pearls: back to the overworld, where endermen walk at night");
        to_overworld(ctx).await?;
    }
    if ctx.dimension() != OVERWORLD {
        return skills::hunt(ctx, &["minecraft:enderman"], "ender_pearl", n - have).await;
    }
    // Endermen are few even at night: hunted all night long, over several nights, the days waited out
    // (a day is 24000 ticks).
    for night in 0..5 {
        if !ctx.is_night() {
            ctx.doing = "wait for the night (endermen)".into();
            for _ in 0..700 {
                if ctx.is_night() {
                    break;
                }
                ctx.wait(20).await?;
            }
        }
        while ctx.is_night() {
            let have = count(&ctx.bot, "ender_pearl");
            if have >= n {
                return Ok(());
            }
            let before = ctx.tick();
            match skills::hunt(ctx, &["minecraft:enderman"], "ender_pearl", n - have).await {
                Err(e) if e.fatal() => return Err(e),
                Err(_) | Ok(()) => {}
            }
            // A hunt over at once (nothing to go to) is no reason to spin: the night only passes with ticks.
            if ctx.tick() < before + 20 {
                ctx.wait(20).await?;
            }
        }
        let line = format!("pearls: {} of {n} after night {}", count(&ctx.bot, "ender_pearl"), night + 1);
        ctx.say(&line);
        if count(&ctx.bot, "ender_pearl") >= n {
            return Ok(());
        }
    }
    Err(SkillError::NotFound(format!("only {} ender pearls after five nights", count(&ctx.bot, "ender_pearl"))))
}

/// A water source near the player (a still block with air or the player above it).
/// One leg of a spiral out from where the search for `what` began (64 blocks more each second leg),
/// the search's place kept in the memory. After every eighth leg with nothing (`found` says), a pause:
/// no failure, the milestone comes back to it; after twenty-four, none is near.
pub async fn search_leg(ctx: &mut Ctx, what: &str, found: impl Fn(&Ctx) -> bool) -> SkillResult {
    if ctx.near_only {
        return Err(SkillError::NotFound(format!("no {what} near (only near is sought)")));
    }
    let here = ctx.feet();
    let state = ctx.memory.searches.entry(what.to_owned()).or_default();
    if state.leg >= 24 {
        state.start = None;
        state.leg = 0;
        return Err(SkillError::NotFound(format!("no {what} within 800 blocks")));
    }
    let start = *state.start.get_or_insert(here);
    let leg = state.leg;
    state.leg += 1;
    let reach = 64 * (leg as i32 / 2 + 1);
    let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][leg as usize % 4];
    let (gx, gz) = (start[0] + dx * reach, start[2] + dz * reach);
    ctx.doing = format!("look for {what} (XZ({gx}, {gz}))");
    if leg == 0 {
        ctx.say(&format!("{what} search: a spiral round {} {}", start[0], start[2]));
    }
    let leg_start = ctx.feet();
    if let Err(e) = walk_hops(ctx, gx, gz, &found).await {
        if let Some(s) = ctx.memory.searches.get_mut(what) {
            s.leg = s.leg.saturating_sub(1);
        }
        return Err(e);
    }
    // Stopped well short of the leg's end (a jungle's undergrowth, a cliff, a ravine): on by tunnel, as the
    // fortress search goes, so the spiral covers the ground it says it does.
    let here = ctx.feet();
    let short_by = (((gx - here[0]).pow(2) + (gz - here[2]).pow(2)) as f32).sqrt();
    // (Not in the overworld's deepslate, under y 0: sixty-four of it took a stone pickaxe fifteen thousand
    // ticks.)
    let tunnel_ok = ctx.dimension() != OVERWORLD || here[1] >= 0;
    if short_by > 24.0 && tunnel_ok && !found(ctx) {
        match skills::tunnel_toward(ctx, gx, gz, 64, &found).await {
            Err(e) if e.fatal() => {
                if let Some(s) = ctx.memory.searches.get_mut(what) {
                    s.leg = s.leg.saturating_sub(1);
                }
                return Err(e);
            }
            Err(e) => ctx.note_error(&e),
            Ok(_) => {}
        }
    }
    // The leg went nowhere (no way on from here): out by exploring (which tunnels, or steps out by hand),
    // and the leg not counted, so a spot with no walk out does not use up the search in a few hundred
    // ticks.
    if crate::scan::dist2(ctx.feet(), leg_start) < 8 * 8 && !found(ctx) {
        skills::explore(ctx).await?;
        if let Some(s) = ctx.memory.searches.get_mut(what) {
            s.leg = s.leg.saturating_sub(1);
        }
        return Ok(());
    }
    if leg % 8 == 7 && !found(ctx) {
        return Err(SkillError::Interrupted("searching"));
    }
    Ok(())
}

fn water_source(ctx: &Ctx, range: i32) -> Option<[i32; 3]> {
    let feet = ctx.feet();
    let mut best: Option<([i32; 3], i32)> = None;
    for dx in -range..=range {
        for dz in -range..=range {
            for dy in -12..=8 {
                let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                let still = ctx.bot.block_state(p).is_some_and(|s| short(s.name) == "water" && s.properties.contains("liquid_depth=0"));
                if still && air(ctx, [p[0], p[1] + 1, p[2]]) && !ctx.avoided(p) {
                    let d = crate::scan::dist2(p, feet);
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some((p, d));
                    }
                }
            }
        }
    }
    best.map(|(p, _)| p)
}

/// Fills the bag's bucket at water near (exploring for some if none is).
pub async fn fill_bucket(ctx: &mut Ctx) -> SkillResult {
    // Far and wide before giving up: a portal's casting needs it, and a dry stretch (jungle, desert) can
    // have none for a hundred blocks.
    for _ in 0..24 {
        let Some(w) = water_source(ctx, 48) else {
            search_leg(ctx, "water", |ctx| water_source(ctx, 48).is_some()).await?;
            continue;
        };
        ctx.doing = format!("fill a bucket at {} {} {}", w[0], w[1], w[2]);
        match ctx.walk(Goal::Near(w, 2.5)).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        hold(ctx, "bucket").await?;
        crate::ctx::bounded(ctx.bot.look_at([w[0] as f32 + 0.5, w[1] as f32 + 0.9, w[2] as f32 + 0.5])).await?;
        if let Err(e) = crate::ctx::bounded(ctx.bot.use_item_on_liquid(w)).await {
            tracing::debug!(?w, %e, "bucket on the water refused");
        }
        ctx.wait(4).await?;
        if count(&ctx.bot, "water_bucket") > 0 {
            return Ok(());
        }
        ctx.bot.use_item();
        ctx.wait(4).await?;
        if count(&ctx.bot, "water_bucket") > 0 {
            return Ok(());
        }
        ctx.avoid_for(w, 6000);
    }
    Err(SkillError::NotFound("no water to fill the bucket at".into()))
}

/// Obsidian from a lava pool: water poured beside a still lava block runs onto it and turns it (and
/// its neighbours) to obsidian, mined after.
pub async fn cast_obsidian(ctx: &mut Ctx) -> SkillResult {
    let feet = ctx.feet();
    let lava: Vec<[i32; 3]> = ctx
        .scan
        .nearest(feet, 128, |b| short(b) == "lava", |p| ctx.avoided(p))
        .into_iter()
        .map(|(p, _)| p)
        .filter(|p| ctx.bot.block_state(*p).is_some_and(|s| s.properties.contains("liquid_depth=0")) && air(ctx, [p[0], p[1] + 1, p[2]]))
        .collect();
    if lava.is_empty() {
        // Lava lies deep: go down and look again next time.
        ctx.doing = "look for lava".into();
        let _ = ctx.walk(Goal::Y(-50)).await;
        return Err(SkillError::NotFound("no still lava with air over it in reach".into()));
    }
    // The nearest lava at the pool's edge: a solid block beside it with air over it, water poured onto
    // which runs into the pool (one in the middle has lava all round, no shore).
    let shore_of = |ctx: &Ctx, pool: [i32; 3]| {
        [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]]
            .iter()
            .map(|d| [pool[0] + d[0], pool[1], pool[2] + d[2]])
            .find(|s| solid(ctx, *s) && air(ctx, [s[0], s[1] + 1, s[2]]))
    };
    let Some((pool, shore)) = lava.iter().find_map(|p| shore_of(ctx, *p).map(|s| (*p, s))) else {
        for p in lava.iter().take(16) {
            ctx.avoid_for(*p, 12_000);
        }
        return Err(SkillError::Failed("no shore beside the lava to pour from".into()));
    };
    ctx.doing = format!("cast obsidian at {} {} {}", pool[0], pool[1], pool[2]);
    let stand = [shore[0] * 2 - pool[0], shore[1], shore[2] * 2 - pool[2]];
    match ctx.walk(Goal::Near(stand, 1.5)).await {
        Err(e) if e.fatal() => return Err(e),
        _ => {}
    }
    hold(ctx, "water_bucket").await?;
    crate::ctx::bounded(ctx.bot.use_item_on_block(shore, Face::Up)).await?;
    ctx.wait(40).await?;
    // Take the water back up, then let the index see the obsidian.
    let water = [shore[0], shore[1] + 1, shore[2]];
    if count(&ctx.bot, "bucket") > 0 {
        hold(ctx, "bucket").await?;
        let _ = crate::ctx::bounded(ctx.bot.use_item_on_liquid(water)).await;
        ctx.wait(4).await?;
    }
    ctx.scan.poll(&ctx.bot);
    if ctx.scan.nearest(pool, 6, |b| short(b) == "obsidian", |_| false).is_empty() {
        ctx.avoid_for(pool, 12_000);
        return Err(SkillError::Failed("the water made no obsidian".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_shot_aims_a_little_up_and_a_high_one_much_more() {
        let (near, t) = ballistic(20.0, 0.0).unwrap();
        assert!(near > 0.0 && near < 5.0, "{near}");
        assert!(t > 5 && t < 12, "{t}");
        let (high, _) = ballistic(20.0, 30.0).unwrap();
        assert!(high > 55.0, "{high}");
        assert!(ballistic(500.0, 0.0).is_none(), "out of range");
        let (flat, lob) = ballistic_arcs(30.0, 20.0);
        let (flat, lob) = (flat.unwrap(), lob.unwrap());
        assert!(lob.0 > flat.0 + 10.0 && lob.1 > flat.1, "the lob is steeper and longer: {flat:?} {lob:?}");
    }
}

/// Back through the portal to where the player last died in the nether, while what it dropped there still
/// lies (an item despawns 6000 ticks after it falls), and what is there picked up. Once a death.
pub async fn back_for_drops(ctx: &mut Ctx) -> SkillResult {
    let Some(death) = ctx.memory.deaths.last().cloned() else { return Ok(()) };
    if death.dimension != NETHER || ctx.tick().saturating_sub(death.tick) > 4500 || ctx.drops_fetched == Some(death.tick) {
        return Ok(());
    }
    // Not across the nether: four hundred blocks from the portal the trip back wore the player down to
    // a few hp, and it died on the way, again and again.
    let portal = ctx.memory.nether_portal.map(|p| p.at);
    if portal.is_some_and(|p| crate::scan::dist2(p, death.at) > 160 * 160) {
        ctx.drops_fetched = Some(death.tick);
        ctx.say(&format!("drops at {} {} {} too far from the portal to go back for", death.at[0], death.at[1], death.at[2]));
        return Ok(());
    }
    ctx.drops_fetched = Some(death.tick);
    to_nether(ctx).await?;
    ctx.doing = format!("back for the drops at {} {} {}", death.at[0], death.at[1], death.at[2]);
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(600);
    match ctx.walk_with(Goal::Near(death.at, 2.0), opts).await {
        Err(e) if e.fatal() => return Err(e),
        Err(e) => {
            ctx.say(&format!("not back at the death spot: {e}"));
            return Ok(());
        }
        Ok(()) => {}
    }
    let before = (count(&ctx.bot, "blaze_rod"), count(&ctx.bot, "ender_pearl"));
    skills::collect(ctx, death.at).await?;
    for _ in 0..4 {
        let Some(drop) = ctx.drops_near(ctx.feet(), 8.0).first().copied() else { break };
        skills::collect(ctx, drop).await?;
    }
    let line = format!(
        "back at the death spot: {} rods, {} pearls picked up",
        count(&ctx.bot, "blaze_rod").saturating_sub(before.0),
        count(&ctx.bot, "ender_pearl").saturating_sub(before.1)
    );
    ctx.say(&line);
    Ok(())
}

/// A cell beside the player with nothing under it for four blocks (a bridge's edge, a cliff).
fn over_a_drop(ctx: &Ctx) -> bool {
    let f = ctx.feet();
    [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dz)| {
        let side = [f[0] + dx, f[1], f[2] + dz];
        skills::air(ctx, side) && (1..=4).all(|d| !skills::solid(ctx, [side[0], side[1] - d, side[2]]))
    })
}

/// Towards (gx, gz) in hops of 48 (a path searched for hundreds of blocks at once over rough ground cost the
/// bot a quarter of a second a tick), each given up after 600 ticks, until it is there, `found` says so, or a
/// hop gets nowhere. Fails only as a walk fails fatally (the night, a death).
pub async fn walk_hops(ctx: &mut Ctx, gx: i32, gz: i32, found: &dyn Fn(&Ctx) -> bool) -> SkillResult {
    loop {
        let here = ctx.feet();
        let (dx, dz) = ((gx - here[0]) as f32, (gz - here[2]) as f32);
        let left = dx.hypot(dz);
        if left < 8.0 || found(ctx) {
            return Ok(());
        }
        let step = left.min(48.0);
        let (hx, hz) = (here[0] + (dx / left * step) as i32, here[2] + (dz / left * step) as i32);
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(600);
        match ctx.walk_with(Goal::XZ(hx, hz), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        if crate::scan::dist2(ctx.feet(), here) < 4 * 4 {
            return Ok(());
        }
    }
}

/// Up by pillar to near the height of `goal` when it is more than six over the feet: the way out of the
/// deeps that no walk finds (fifty blocks under a fortress, in its own tunnel). Not into lava overhead.
pub async fn climb_toward(ctx: &mut Ctx, goal: [i32; 3]) -> SkillResult {
    let f = ctx.feet();
    if goal[1] - f[1] <= 6 || skills::building_block(ctx).is_none() {
        return Ok(());
    }
    let lava_over = (2..=5).any(|d| ctx.bot.block_name([f[0], f[1] + d, f[2]]).is_some_and(|b| b.contains("lava")));
    if lava_over {
        return Ok(());
    }
    ctx.say(&format!("climbing from {} towards {} (y {})", f[1], goal[1] - 1, goal[1]));
    match skills::pillar_up(ctx, goal[1] - 1).await {
        Err(e) if e.fatal() => Err(e),
        Err(e) => {
            ctx.note_error(&e);
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}
