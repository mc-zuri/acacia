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
    if ctx.bot.block_name(cell).is_some_and(|b| b == id(item)) {
        return Ok(());
    }
    for round in 0..3 {
        hold(ctx, item).await?;
        for face in Face::ALL {
            let n = face.adjacent(cell);
            let against = [2 * cell[0] - n[0], 2 * cell[1] - n[1], 2 * cell[2] - n[2]];
            if !solid(ctx, against) || ctx.bot.block_state(against).is_some_and(acacia_bot::interact::is_interactive) {
                continue;
            }
            if ctx.bot.place_block(against, face).await.is_ok() {
                ctx.wait(2).await?;
                if ctx.bot.block_name(cell).is_some_and(|b| b == id(item)) {
                    return Ok(());
                }
            }
        }
        if round < 2 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(200);
            // Close, but not in the cell.
            match ctx.walk_with(Goal::Near(cell, 2.5), opts).await {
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

/// Builds a portal frame beside the player (ten obsidian, corners of any block) and lights it.
/// Returns a cell inside it.
pub async fn build_portal(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    planner::obtain(ctx, "obsidian", 10).await?;
    planner::obtain(ctx, "flint_and_steel", 1).await?;
    let feet = ctx.feet();
    let o = [feet[0] - 1, feet[1], feet[2] + 2];
    let (obsidian, corners, inside) = frame(o);
    ctx.doing = format!("build a portal at {} {} {}", o[0], o[1], o[2]);
    // The ground under it, and nothing in the way.
    for dx in 0..4 {
        let below = [o[0] + dx, o[1] - 1, o[2]];
        if !solid(ctx, below) {
            skills::fill(ctx, below).await?;
        }
    }
    for cell in obsidian.iter().chain(&corners).chain(&inside) {
        if solid(ctx, *cell) || !air(ctx, *cell) {
            let _ = dig(ctx, *cell).await;
        }
    }
    let block = ["cobblestone", "cobbled_deepslate", "dirt", "netherrack"].iter().map(|b| id(b)).find(|b| count(&ctx.bot, b) > 0).ok_or_else(|| SkillError::NotFound("no blocks for the portal's corners".into()))?;
    // Bottom corners, then the sides upwards, then the top corners and the top.
    for cell in [corners[0], corners[1]] {
        place_at(ctx, &block, cell).await?;
    }
    for cell in &obsidian[..8] {
        place_at(ctx, "obsidian", *cell).await?;
    }
    for cell in [corners[2], corners[3]] {
        place_at(ctx, &block, cell).await?;
    }
    for cell in &obsidian[8..] {
        place_at(ctx, "obsidian", *cell).await?;
    }
    hold(ctx, "flint_and_steel").await?;
    for _ in 0..3 {
        ctx.walk(Goal::Near(obsidian[0], 3.0)).await.ok();
        let _ = ctx.bot.use_item_on_block(obsidian[0], Face::Up).await;
        ctx.wait(4).await?;
        if ctx.bot.block_name(inside[0]).is_some_and(|b| short(b) == "portal") {
            ctx.memory.portal = Some(Place { at: inside[0], dimension: ctx.dimension() });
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
        // Stand still in it.
        if let Some(c) = ctx.bot.controls() {
            c.forward = 0.0;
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
    through(ctx, portal, OVERWORLD).await
}

/// Finds a nether fortress (its nether bricks), exploring along straight lines.
pub async fn find_fortress(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    if let Some(f) = ctx.memory.fortress.filter(|f| f.dimension == NETHER) {
        return Ok(f.at);
    }
    let start = ctx.feet();
    for leg in 0..12 {
        if let Some((p, _)) = ctx.scan.nearest(ctx.feet(), 160, |b| short(b) == "nether_brick", |_| false).first() {
            ctx.memory.fortress = Some(Place { at: *p, dimension: NETHER });
            ctx.say(&format!("fortress found at {} {} {}", p[0], p[1], p[2]));
            return Ok(*p);
        }
        // A square spiral of growing legs.
        let reach = 96 * (leg / 2 + 1);
        let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][leg as usize % 4];
        let goal = Goal::XZ(start[0] + dx * reach, start[2] + dz * reach);
        ctx.doing = format!("look for a fortress ({goal:?})");
        match ctx.walk(goal).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    Err(SkillError::NotFound("no fortress found".into()))
}

/// Fights mobs of a kind about a spot (a spawner) for an item.
pub async fn farm(ctx: &mut Ctx, spot: [i32; 3], mobs: &[&str], item: &str, n: u32) -> SkillResult {
    let item = id(item);
    let start = count(&ctx.bot, &item);
    let mut idle = 0;
    while count(&ctx.bot, &item) < start + n {
        ctx.alive()?;
        let me = ctx.bot.state().player.position.clone();
        let target = ctx.bot.state().entities.nearest(&me, |e| mobs.contains(&e.kind.as_str()) && e.distance_sq(&me) < 32.0 * 32.0).map(|e| (e.runtime_id, e.feet()));
        match target {
            Some((target, at)) => {
                idle = 0;
                ctx.doing = format!("fight {} for {} ({}/{n})", short(mobs[0]), short(&item), count(&ctx.bot, &item) - start);
                if count(&ctx.bot, "bow") > 0 && count(&ctx.bot, "arrow") > 0 && (at.y - me.y).abs() > 2.0 {
                    shoot(ctx, target).await?;
                } else {
                    ctx.fight(target).await?;
                }
                if ctx.entity(target).is_none() {
                    skills::collect(ctx, [at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32]).await?;
                }
            }
            None => {
                idle += 1;
                if idle > 60 {
                    return Err(SkillError::NotFound(format!("no {} came for {} ticks", short(mobs[0]), idle * 20)));
                }
                if crate::scan::dist2(ctx.feet(), spot) > 64 {
                    ctx.doing = format!("to the spawner at {} {} {}", spot[0], spot[1], spot[2]);
                    match ctx.walk(Goal::Near(spot, 5.0)).await {
                        Err(e) if e.fatal() => return Err(e),
                        _ => {}
                    }
                }
                ctx.wait(20).await?;
            }
        }
    }
    Ok(())
}

/// One arrow at a mob: draw, aim (leading it a little), loose.
pub async fn shoot(ctx: &mut Ctx, target: u64) -> SkillResult {
    hold(ctx, "bow").await?;
    ctx.bot.use_item();
    for tick in 0..22 {
        let Some(e) = ctx.entity(target) else { break };
        let (p, v) = (e.position.clone(), e.velocity.clone());
        let eye = ctx.bot.eye_position();
        let d = ((p.x - eye[0]).powi(2) + (p.z - eye[2]).powi(2)).sqrt();
        // Lead and drop: aim higher the farther it is.
        let aim = [p.x + v.x * 4.0, p.y + 0.9 + d * d * 0.0025 + v.y * 4.0, p.z + v.z * 4.0];
        ctx.bot.look_at(aim).await?;
        if tick >= 20 {
            break;
        }
        ctx.step().await?;
    }
    ctx.bot.release_item();
    ctx.wait(5).await
}

/// Blaze rods: a fortress, its blaze spawner, blazes fought there.
pub async fn blaze_rods(ctx: &mut Ctx, n: u32) -> SkillResult {
    to_nether(ctx).await?;
    let fortress = find_fortress(ctx).await?;
    let spawner = ctx.scan.nearest(fortress, 96, |b| short(b) == "mob_spawner", |_| false).first().map(|(p, _)| *p);
    let spot = match spawner {
        Some(p) => p,
        None => {
            ctx.walk(Goal::Near(fortress, 4.0)).await?;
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
    skills::hunt(ctx, &["minecraft:enderman"], "ender_pearl", n - have).await
}
