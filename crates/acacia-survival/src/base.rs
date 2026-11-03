//! The home base: a house of three rooms in a row near the spawn (living: bed, table, furnace; storage:
//! double chests; enchanting: a table in a ring of bookshelves), built a room at a time as the
//! phases ask for it.
//!
//! The house runs along +x from its origin, the lowest north-west corner of its floor (`y` is the
//! floor's top: the floor blocks lie at `y - 1`):
//!
//! ```text
//!  z 0  W W W D W W W W W W W W W W W W W W W W W     D door, W wall (3 high), roof over all
//!    1  W t . . . t W c c t c c W t . . . . . t W     c chest (two high), t torch
//!    2  W . . . . . W . . . . . W . b b b b b . W     b bookshelf
//!    3  W . . . . . W . . . . . W . b . . . b . W
//!    4  W . . . . . . . . . . . . . . . E . b . W     E enchanting table (doorways at x 6 and 12)
//!    5  W . . . . . W . . . . . W . b . . . b . W
//!    6  W B . . . F W . . . . . W . b b b b b . W     B bed (foot; head at z 7), F furnace
//!    7  W B s s . T W c c t c c W t . . . . . t W     s the living room's chest, T crafting table
//!    8  W W W W W W W W W W W W W W W W W W W W W
//!       x 0         6           12              20
//! ```

use acacia_bot::interact::Face;
use acacia_bot::pathfind::Goal;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{id, short};
use crate::memory::{Base, Chest, Place};
use crate::scan::dist2;
use crate::skills::{self, air, dig, hold, replaceable, solid};

pub const LENGTH: i32 = 21;
pub const WIDTH: i32 = 9;
/// Wall height (the roof lies on top).
pub const HEIGHT: i32 = 3;
/// How far from where it stands a site is looked for.
const SITE_RANGE: i32 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    Living,
    Storage,
    Enchanting,
}

impl Room {
    pub fn id(self) -> &'static str {
        match self {
            Room::Living => "living",
            Room::Storage => "storage",
            Room::Enchanting => "enchanting",
        }
    }

    /// Its x span (walls included; a room shares its west wall with the room before it).
    fn span(self) -> (i32, i32) {
        match self {
            Room::Living => (0, 6),
            Room::Storage => (6, 12),
            Room::Enchanting => (12, 20),
        }
    }
}

/// What a cell of the house is to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// Any solid block.
    Wall,
    /// Nothing: dug out.
    Air,
}

const DOOR: (i32, i32) = (3, 0);

/// The cells of a room's shell, in house coordinates from `origin`.
pub fn blueprint(origin: [i32; 3], room: Room) -> Vec<([i32; 3], Cell)> {
    let (a, b) = room.span();
    let [x0, y0, z0] = origin;
    let mut out = Vec::new();
    // The wall shared with the room before is that room's: here only its doorway is opened.
    let first = if room == Room::Living { a } else { a + 1 };
    if room != Room::Living {
        for dy in 0..2 {
            out.push(([x0 + a, y0 + dy, z0 + 4], Cell::Air));
        }
    }
    for x in first..=b {
        for z in 0..WIDTH {
            let edge = x == a || x == b || z == 0 || z == WIDTH - 1;
            out.push(([x0 + x, y0 - 1, z0 + z], Cell::Wall));
            for dy in 0..HEIGHT {
                let door = room == Room::Living && (x, z) == DOOR && dy < 2;
                out.push(([x0 + x, y0 + dy, z0 + z], if edge && !door { Cell::Wall } else { Cell::Air }));
            }
            out.push(([x0 + x, y0 + HEIGHT, z0 + z], Cell::Wall));
        }
    }
    out
}

/// Where a fixture of the house stands (house offsets from the origin, y 0 the floor's top).
pub fn spot(origin: [i32; 3], fixture: &str) -> Option<[i32; 3]> {
    let (x, y, z) = match fixture {
        "bed" => (1, 0, 6),
        "furnace" => (5, 0, 6),
        "table" => (5, 0, 7),
        "door" => (DOOR.0, 0, DOOR.1),
        "enchanting_table" => (16, 0, 4),
        _ => return None,
    };
    Some([origin[0] + x, origin[1] + y, origin[2] + z])
}

/// The torches of a room.
pub fn torches(origin: [i32; 3], room: Room) -> Vec<[i32; 3]> {
    let cells: &[(i32, i32)] = match room {
        Room::Living => &[(1, 1), (5, 1)],
        Room::Storage => &[(9, 1), (9, 7)],
        Room::Enchanting => &[(13, 1), (19, 1), (13, 7), (19, 7)],
    };
    cells.iter().map(|(x, z)| [origin[0] + x, origin[1], origin[2] + z]).collect()
}

/// The double chests (each its two halves) of a room: the living room's one, and the storage room's eight
/// along its long walls, two high.
pub fn chest_pairs(origin: [i32; 3], room: Room) -> Vec<([i32; 3], [i32; 3])> {
    let [x0, y0, z0] = origin;
    match room {
        Room::Living => vec![([x0 + 2, y0, z0 + 7], [x0 + 3, y0, z0 + 7])],
        Room::Storage => {
            let mut out = Vec::new();
            for z in [1, 7] {
                for dy in 0..2 {
                    for x in [7, 10] {
                        out.push(([x0 + x, y0 + dy, z0 + z], [x0 + x + 1, y0 + dy, z0 + z]));
                    }
                }
            }
            out
        }
        Room::Enchanting => Vec::new(),
    }
}

/// The bookshelves round the enchanting table (two out, one gap towards the door).
pub fn bookshelves(origin: [i32; 3]) -> Vec<[i32; 3]> {
    let [x0, y0, z0] = origin;
    let (cx, cz) = (16, 4);
    let mut out = Vec::new();
    for dx in -2..=2i32 {
        for dz in -2..=2i32 {
            if (dx.abs() == 2 || dz.abs() == 2) && !(dx == -2 && dz == 0) {
                out.push([x0 + cx + dx, y0, z0 + cz + dz]);
            }
        }
    }
    out
}

/// The roles of the storage room's chests, in the order they are placed.
const ROLES: [&str; 8] = ["wood", "stone", "stone", "ores", "food", "drops", "gear", "misc"];

/// Whether a block is ground to build on (not a plant, a tree or a liquid).
fn ground(name: &str) -> bool {
    let s = short(name);
    !(s.contains("leaves") || crate::knowledge::is_log(name) || s.contains("water") || s.contains("lava") || s == "air")
}

/// The top of the ground of a column near `y` (the first block under the air that is ground).
fn ground_top(ctx: &Ctx, x: i32, z: i32, y: i32) -> Option<(i32, bool)> {
    for dy in (-16..=16).rev() {
        let p = [x, y + dy, z];
        let Some(name) = ctx.bot.block_name(p) else { continue };
        if solid(ctx, p) && ground(name) {
            return Some((p[1], false));
        }
        if name.contains("water") || name.contains("lava") {
            return Some((p[1], true));
        }
    }
    None
}

/// The flattest dry site near the player for the whole house (and a margin round it): its origin.
pub fn pick_site(ctx: &Ctx) -> Option<[i32; 3]> {
    pick_site_with(ctx, false)
}

/// [`pick_site`], `loose`: witches only within 24, and up to 16 up or down (none found by the strict rules
/// in three places, the wood milestone failed for want of a house).
fn pick_site_with(ctx: &Ctx, loose: bool) -> Option<[i32; 3]> {
    let feet = ctx.feet();
    let mut heights = std::collections::HashMap::new();
    let (lx, lz) = (LENGTH + 2, WIDTH + 2);
    for x in feet[0] - SITE_RANGE - lx..=feet[0] + SITE_RANGE {
        for z in feet[2] - SITE_RANGE - lz..=feet[2] + SITE_RANGE {
            if let Some(h) = ground_top(ctx, x, z, feet[1]) {
                heights.insert((x, z), h);
            }
        }
    }
    let trees = |x: i32, z: i32, y: i32| (1..=4).any(|dy| ctx.bot.block_name([x, y + dy, z]).is_some_and(crate::knowledge::is_log));
    // Not by witches (a hut's witches killed it at its door again and again): where one is in sight, or
    // where one killed the player.
    let mut witches: Vec<[i32; 3]> = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "witch").map(|e| {
        let f = e.feet();
        [f.x as i32, f.y as i32, f.z as i32]
    }).collect();
    witches.extend(ctx.memory.witches.iter().copied());
    witches.extend(ctx.memory.deaths.iter().filter(|d| d.cause.contains("witch") && d.dimension == crate::nether::OVERWORLD).map(|d| d.at));
    let keep_off = if loose { 24 } else { 48 };
    let by_witches = |x: i32, z: i32| witches.iter().any(|w| (w[0] - x).pow(2) + (w[2] - z).pow(2) < keep_off * keep_off);
    let mut best: Option<(i64, [i32; 3])> = None;
    for ox in (feet[0] - SITE_RANGE..=feet[0] + SITE_RANGE - lx).step_by(2) {
        for oz in (feet[2] - SITE_RANGE..=feet[2] + SITE_RANGE - lz).step_by(2) {
            let mut ys = Vec::with_capacity((lx * lz) as usize);
            let mut wet = false;
            for x in ox..ox + lx {
                for z in oz..oz + lz {
                    match heights.get(&(x, z)) {
                        Some((y, w)) => {
                            wet |= *w;
                            ys.push(*y);
                        }
                        None => wet = true,
                    }
                }
            }
            if wet || by_witches(ox + lx / 2, oz + lz / 2) {
                continue;
            }
            ys.sort_unstable();
            let median = ys[ys.len() / 2];
            // Not up a cliff or down a pit from where the player stands (a site 17 over it on a hilltop: no way
            // up found, the build failed time after time).
            if (median - feet[1]).abs() > if loose { 16 } else { 10 } {
                continue;
            }
            let rough: i64 = ys.iter().map(|y| i64::from((y - median).abs())).sum();
            let mut logs = 0i64;
            for x in (ox..ox + lx).step_by(2) {
                for z in (oz..oz + lz).step_by(2) {
                    if trees(x, z, median) {
                        logs += 1;
                    }
                }
            }
            let far = i64::from(dist2([ox + lx / 2, median, oz + lz / 2], feet)) / 64;
            let score = rough * 4 + logs * 30 + far;
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, [ox + 1, median + 1, oz + 1]));
            }
        }
    }
    best.map(|(_, o)| o)
}

/// The base founded (its site chosen, near the world's spawn) if it is not yet.
pub async fn found(ctx: &mut Ctx) -> SkillResult<[i32; 3]> {
    if let Some(base) = &ctx.memory.base {
        return Ok(base.origin);
    }
    if let Some(spawn) = ctx.memory.spawn
        && dist2(spawn, ctx.feet()) > 32 * 32
        && ctx.dimension() == crate::nether::OVERWORLD
    {
        skills::travel(ctx, spawn[0], spawn[2]).await?;
    }
    // None here (water, hills, a witches' hut near): further off, away from the witches (or on), and again.
    let mut site = pick_site(ctx);
    for round in 0..3 {
        if site.is_some() {
            break;
        }
        let f = ctx.feet();
        let away = ctx.memory.witches.iter().chain(ctx.memory.deaths.iter().map(|d| &d.at)).min_by_key(|w| dist2(**w, f)).copied();
        let (dx, dz) = match away {
            Some(w) if dist2(w, f) < 96 * 96 => {
                let (vx, vz) = ((f[0] - w[0]) as f32, (f[2] - w[2]) as f32);
                let n = (vx * vx + vz * vz).sqrt().max(1.0);
                ((vx / n * 64.0) as i32, (vz / n * 64.0) as i32)
            }
            _ => [(64, 0), (0, 64), (-64, 0)][round],
        };
        ctx.say(&format!("no site for a house here: on {dx} {dz} to look"));
        skills::travel(ctx, f[0] + dx, f[2] + dz).await?;
        site = pick_site(ctx);
    }
    if site.is_none() {
        site = pick_site_with(ctx, true);
    }
    let origin = site.ok_or_else(|| SkillError::NotFound("no dry site for a house near".into()))?;
    ctx.memory.base = Some(Base { origin, ..Default::default() });
    ctx.memory.home = Some(Place { at: origin, dimension: crate::nether::OVERWORLD });
    ctx.say(&format!("home founded at {} {} {}", origin[0], origin[1], origin[2]));
    Ok(origin)
}

/// The bed at home, while it stands (or its chunk is out of view).
pub fn home_bed(ctx: &Ctx) -> Option<[i32; 3]> {
    let at = ctx.memory.base.as_ref()?.bed?;
    ctx.bot.block_name(at).is_none_or(|b| b.ends_with("bed")).then_some(at)
}

/// Whether the player stands inside the house.
pub fn inside(ctx: &Ctx) -> bool {
    let Some(o) = origin(ctx) else { return false };
    let f = ctx.feet();
    ctx.dimension() == crate::nether::OVERWORLD && f[1] == o[1] && (o[0] + 1..o[0] + LENGTH - 1).contains(&f[0]) && (o[2] + 1..o[2] + WIDTH - 1).contains(&f[2])
}

/// Whether a block is of the base (its house, with a block round it, and its field): never mined.
pub fn part_of_base(ctx: &Ctx, p: [i32; 3]) -> bool {
    let Some(o) = origin(ctx) else { return false };
    let house = (o[0] - 1..=o[0] + LENGTH).contains(&p[0]) && (o[1] - 2..=o[1] + HEIGHT + 1).contains(&p[1]) && (o[2] - 1..=o[2] + WIDTH).contains(&p[2]);
    let field = ctx.memory.base.as_ref().is_some_and(|b| b.farm.is_some())
        && (o[0] - 1..=o[0] + crate::farm::FIELD).contains(&p[0])
        && (o[1] - 3..=o[1] + 1).contains(&p[1])
        && (o[2] + WIDTH..=o[2] + WIDTH + crate::farm::FIELD + 1).contains(&p[2]);
    house || field
}

/// A hostile mob inside the house (or in its doorway): fought whatever the gear, it shoots the player in
/// its bed otherwise, again after each respawn there.
pub fn intruder(ctx: &Ctx) -> Option<u64> {
    let o = origin(ctx)?;
    ctx.bot
        .state()
        .entities
        .iter()
        .filter(|e| crate::knowledge::is_hostile(&e.kind) && e.health().is_none_or(|h| h > 0.0) && !ctx.is_left_alone(e.runtime_id))
        .find(|e| {
            // Inside the rooms, not the walls nor the doorway's outside (a zombie at the shut door, out of
            // reach, was "fought" twenty times in a tick while the ones in killed the player).
            let p = e.feet();
            let (x, y, z) = (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
            (o[0] + 1..o[0] + LENGTH - 1).contains(&x) && (o[1]..o[1] + HEIGHT).contains(&y) && (o[2] + 1..o[2] + WIDTH - 1).contains(&z)
        })
        .map(|e| e.runtime_id)
}

/// The cells a walk leaves alone: the built rooms' walls and roof (not the doorway), the bed (both halves),
/// stations, chests (both halves) and torches.
pub fn kept_cells(ctx: &Ctx) -> std::collections::HashSet<[i32; 3]> {
    let mut out = std::collections::HashSet::new();
    let Some(base) = &ctx.memory.base else { return out };
    let o = base.origin;
    let door = doorway(o);
    for room in [Room::Living, Room::Storage, Room::Enchanting] {
        if !base.has(room.id()) {
            continue;
        }
        for (p, c) in blueprint(o, room) {
            if c == Cell::Wall && p[1] >= o[1] && !door.contains(&p) {
                out.insert(p);
            }
        }
        out.extend(torches(o, room));
        for (a, b) in chest_pairs(o, room) {
            out.insert(a);
            out.insert(b);
        }
    }
    if let Some(b) = base.bed {
        out.insert(b);
        out.insert([b[0], b[1], b[2] + 1]);
    }
    out.extend(base.table.iter().copied());
    out.extend(base.furnace.iter().copied());
    out
}

/// Whether a room is built.
pub fn built(ctx: &Ctx, room: Room) -> bool {
    ctx.memory.base.as_ref().is_some_and(|b| b.has(room.id()))
}

/// The house's origin, once founded.
pub fn origin(ctx: &Ctx) -> Option<[i32; 3]> {
    ctx.memory.base.as_ref().map(|b| b.origin)
}

/// Whether the player is at home: in the overworld, within `range` of the house.
pub fn near_home(ctx: &Ctx, range: i32) -> bool {
    ctx.dimension() == crate::nether::OVERWORLD && origin(ctx).is_some_and(|o| dist2([o[0] + LENGTH / 2, o[1], o[2] + WIDTH / 2], ctx.feet()) <= range * range)
}

/// The block a house is built of: the bag's commonest, not its logs (they are kept).
fn house_block(ctx: &Ctx) -> Option<String> {
    let preferred = ["cobblestone", "cobbled_deepslate", "stone", "dirt", "andesite", "diorite", "granite", "tuff", "deepslate", "sandstone", "mud"];
    preferred
        .iter()
        .map(|b| id(b))
        .find(|b| crate::planner::count(&ctx.bot, b) > 0)
        .or_else(|| crate::planner::owned_all(&ctx.bot).into_iter().find(|(n, c)| short(n).ends_with("_planks") && *c > PLANKS_KEPT).map(|(n, _)| n))
}

/// Planks never built with: a pickaxe's and its sticks' worth (the walls took the last of them, and the
/// player, its pickaxe worn out in a hole of its own cobblestone, could make no other).
const PLANKS_KEPT: u32 = 8;

/// How many blocks the bag holds that a house is built of.
fn house_blocks(ctx: &Ctx) -> u32 {
    let preferred = ["cobblestone", "cobbled_deepslate", "stone", "dirt", "andesite", "diorite", "granite", "tuff", "deepslate", "sandstone", "mud"];
    let named: u32 = preferred.iter().map(|b| crate::planner::count(&ctx.bot, &id(b))).sum();
    named + crate::planner::owned_all(&ctx.bot).into_iter().filter(|(n, _)| short(n).ends_with("_planks")).map(|(_, c)| c.saturating_sub(PLANKS_KEPT)).sum::<u32>()
}

/// Building blocks for `n` more cells in the bag (at most three stacks at a time): cobblestone where it
/// has a pickaxe, else planks. A room run out of them half way, up on its pillar, left its whole roof.
async fn blocks_for(ctx: &mut Ctx, n: u32) -> SkillResult {
    let want = n.min(3 * 64);
    let have = house_blocks(ctx);
    if have >= want || (have > 0 && n == 0) {
        return Ok(());
    }
    let more = (want - have).max(16);
    if crate::planner::best_tier(&ctx.bot, "pickaxe").is_some() {
        match crate::planner::gather(ctx, "#stone_tool_materials", more).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => return Ok(()),
        }
    }
    if house_blocks(ctx) > 0 {
        return Ok(());
    }
    crate::planner::obtain_planks(ctx, more.min(64)).await
}

/// Within reach of a cell: walked up to unless it is.
async fn reach(ctx: &mut Ctx, cell: [i32; 3]) -> SkillResult {
    // Down in the mine (its mouth shut over it): out by the staircase first, no walk gets out otherwise.
    // (Or under the ground near it: a cell off the mine's own, an old staircase given up, is down there all
    // the same, its mouth shut over it.)
    let f = ctx.feet();
    let below = |m: &crate::mine::Mine| m.stairs.first().is_some_and(|e| f[1] < e[1] - 1 && dist2(*e, f) < 32 * 32);
    if ctx.memory.mine.as_ref().is_some_and(|m| crate::mine::inside(m, f) || below(m)) {
        let out: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(crate::mine::leave(ctx));
        out.await?;
    }
    let eye = ctx.bot.eye_position();
    let d2 = (eye[0] - cell[0] as f32 - 0.5).powi(2) + (eye[1] - cell[1] as f32 - 0.5).powi(2) + (eye[2] - cell[2] as f32 - 0.5).powi(2);
    if d2 <= 3.5 * 3.5 {
        return Ok(());
    }
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(400);
    match ctx.walk_with(Goal::Near(cell, 3.0), opts).await {
        Err(e) if e.fatal() => Err(e),
        _ => Ok(()),
    }
}

/// A solid block put in a cell, clicking a face beside it the eye sees.
async fn put_block(ctx: &mut Ctx, cell: [i32; 3], block: &str) -> SkillResult {
    hold(ctx, block).await?;
    for face in Face::ALL {
        let against = face.adjacent(cell);
        let against = [2 * cell[0] - against[0], 2 * cell[1] - against[1], 2 * cell[2] - against[2]];
        let usable = ctx.bot.block_state(against).is_some_and(|s| !acacia_bot::interact::is_interactive(s));
        if !(solid(ctx, against) && usable && ctx.bot.sees_face(against, face)) {
            continue;
        }
        if crate::ctx::bounded(ctx.bot.place_block(against, face)).await.is_ok() {
            ctx.wait(2).await?;
            if solid(ctx, cell) {
                return Ok(());
            }
        }
    }
    // No face the eye sees took it: the others (the server may take what the client thinks hidden).
    let mut sides = 0;
    let mut last = String::from("none tried");
    for face in Face::ALL {
        let against = face.adjacent(cell);
        let against = [2 * cell[0] - against[0], 2 * cell[1] - against[1], 2 * cell[2] - against[2]];
        let usable = ctx.bot.block_state(against).is_some_and(|s| !acacia_bot::interact::is_interactive(s));
        if !(solid(ctx, against) && usable) || ctx.bot.sees_face(against, face) {
            continue;
        }
        sides += 1;
        match crate::ctx::bounded(ctx.bot.place_block(against, face)).await {
            Ok(()) => {
                ctx.wait(2).await?;
                if solid(ctx, cell) {
                    return Ok(());
                }
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(SkillError::Failed(format!("could not place {} at {cell:?} ({sides} hidden sides tried; last: {last})", short(block))))
}

/// A block put in a cell, walked up to.
pub async fn put_block_at(ctx: &mut Ctx, cell: [i32; 3], block: &str) -> SkillResult {
    reach(ctx, cell).await?;
    put_block(ctx, cell, block).await
}

/// Builds a room's shell: what is in the way dug out (top down), then the floor, the walls and the
/// roof (bottom up). Cells that will not take a block are counted; a room with more than a tenth of
/// them is not done.
pub async fn build(ctx: &mut Ctx, room: Room) -> SkillResult {
    let origin = found(ctx).await?;
    if built(ctx, room) {
        return Ok(());
    }
    ctx.doing = format!("build the {} room", room.id());
    let cells = blueprint(origin, room);
    let mut digs: Vec<[i32; 3]> = cells.iter().filter(|(_, c)| *c == Cell::Air).map(|(p, _)| *p).collect();
    digs.sort_by_key(|p| -p[1]);
    let mut failed = 0usize;
    for p in digs {
        ctx.alive()?;
        if air(ctx, p) || ctx.bot.block_name(p).is_some_and(|b| b.contains("water") || b.contains("lava")) {
            continue;
        }
        reach(ctx, p).await?;
        match dig(ctx, p).await {
            Err(e) if e.fatal() => return Err(e),
            Err(_) => failed += 1,
            Ok(()) => {}
        }
    }
    let mut walls: Vec<[i32; 3]> = cells.iter().filter(|(_, c)| *c == Cell::Wall).map(|(p, _)| *p).collect();
    walls.sort_by_key(|p| (p[1], p[0], p[2]));
    let total = walls.len() + 1;
    let todo = walls.iter().filter(|p| !solid(ctx, **p)).count() as u32;
    let mut placed = 0u32;
    // The floor and the two lower rows from the ground: each block clicked on the top of the one under
    // it, which the eye sees from above.
    blocks_for(ctx, todo).await?;
    let low: Vec<[i32; 3]> = walls.iter().copied().filter(|p| p[1] <= origin[1] + 1).collect();
    let (p, f) = place_cells(ctx, &low, todo, &mut placed, None).await?;
    failed += f;
    let _ = p;
    // The top row and the roof from up on a pillar in the room (two blocks up, the eye over the roof's
    // underside), a half of the room from each of two spots; the cell over the player left for after.
    let high: Vec<[i32; 3]> = walls.iter().copied().filter(|p| p[1] > origin[1] + 1).collect();
    for spot in pillar_spots(origin, room) {
        let left: Vec<[i32; 3]> = high.iter().copied().filter(|p| !solid(ctx, *p)).collect();
        if left.is_empty() {
            break;
        }
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(600);
        match ctx.walk_with(Goal::Block(spot), opts).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.say(&format!("not to the spot to roof from ({e})"));
                continue;
            }
            Ok(()) => {}
        }
        // Blocks for this half of the top and the pillar, before going up.
        blocks_for(ctx, left.len() as u32 / 2 + 6).await?;
        match skills::pillar_up(ctx, origin[1] + 2).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.say(&format!("no pillar to roof from ({e})"));
                continue;
            }
            Ok(()) => {}
        }
        let me = ctx.feet();
        let near: Vec<[i32; 3]> = left.into_iter().filter(|p| !(p[0] == me[0] && p[2] == me[2]) && dist2(*p, [me[0], me[1] + 1, me[2]]) <= 18).collect();
        let (_, f) = place_cells(ctx, &near, todo, &mut placed, Some(me)).await?;
        failed += f;
        match skills::dig_down(ctx, origin[1]).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    // What is left (the cells over the pillars, those no face of which was seen from where the player
    // stood): again, walked up close to each, twice at most; every pass leaves fewer.
    for pass in 0..3 {
        let left: Vec<[i32; 3]> = walls.iter().copied().filter(|p| !solid(ctx, *p)).collect();
        if left.is_empty() {
            break;
        }
        let mut f = 0;
        for p in left {
            ctx.alive()?;
            if pass > 0 {
                let mut opts = crate::ctx::walk_opts();
                opts.give_up_ticks = Some(200);
                match ctx.walk_with(Goal::Near(p, 2.0), opts).await {
                    Err(e) if e.fatal() => return Err(e),
                    _ => {}
                }
            }
            let (_, ff) = place_cells(ctx, &[p], todo, &mut placed, if pass > 0 { Some(ctx.feet()) } else { None }).await?;
            f += ff;
        }
        failed = f;
    }
    if failed * 5 > total {
        return Err(SkillError::Failed(format!("the {} room: {failed} of {total} cells would not take a block", room.id())));
    }
    if let Some(base) = ctx.memory.base.as_mut() {
        base.built.push(room.id().to_owned());
    }
    ctx.say(&format!("built the {} room ({placed} blocks placed, {failed} cells left)", room.id()));
    Ok(())
}

/// Where a room's top is built from: a spot by each corner, inside, so every wall cell is close under the
/// eye (from the middle the walls were three off, the faces seen too flat, the roof already laid in the way).
fn pillar_spots(origin: [i32; 3], room: Room) -> [[i32; 3]; 4] {
    let (a, b) = room.span();
    let (x1, x2) = (origin[0] + a + 1, origin[0] + b - 1);
    let (z1, z2) = (origin[2] + 2, origin[2] + WIDTH - 3);
    [[x1, origin[1], z1], [x2, origin[1], z1], [x2, origin[1], z2], [x1, origin[1], z2]]
}

/// Blocks put in cells (bottom up), walking to each unless `from` holds the player where it stands.
/// Returns (placed, failed).
async fn place_cells(ctx: &mut Ctx, cells: &[[i32; 3]], todo: u32, placed: &mut u32, from: Option<[i32; 3]>) -> SkillResult<(u32, usize)> {
    let mut failed = 0;
    let mut ok = 0;
    for &p in cells {
        ctx.alive()?;
        if solid(ctx, p) {
            continue;
        }
        // Hurt with nothing to eat, it cannot heal: off to hunt first (it built at 4 hp for 13000 ticks,
        // and a witch at the unfinished walls killed it the night after). The runner hunts between steps.
        if ctx.bot.state().player.health < 10.0 && ctx.bot.state().player.hunger < 16.0 && crate::milestones::food_in_bag(ctx) == 0 && !ctx.foraging {
            return Err(SkillError::Interrupted("hurt and nothing to eat: food first".into()));
        }
        if replaceable(ctx, p) {
            let _ = dig(ctx, p).await;
        }
        if from.is_none() {
            // Out of blocks: enough for what is left fetched in one go.
            if house_blocks(ctx) == 0 {
                blocks_for(ctx, todo.saturating_sub(*placed)).await?;
            }
            // A floor cell from the floor's level beside it, looking down into it (from in a pit under it no
            // face is seen).
            let floor = ctx.memory.base.as_ref().map_or(p[1], |b| b.origin[1]);
            // Far off (132 blocks, after a sheep): home by the long trip's legs first, one walk falls short.
            if dist2(ctx.feet(), p) > 48 * 48 {
                let home: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(skills::travel(ctx, p[0], p[2]));
                home.await?;
            }
            reach(ctx, if p[1] < floor { [p[0], floor, p[2]] } else { p }).await?;
            // No way up to it (shut in a hole off the house): out, and the build again from elsewhere, not
            // every cell after failed from afar.
            // Under the ground still (a branch of the mine, an old hole): straight up to the floor's height,
            // digging the way (no walk found a way out from there), and the walk again.
            if dist2(ctx.feet(), p) > 7 * 7 && ctx.feet()[1] < floor - 1 && skills::building_block(ctx).is_some() {
                let up: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(skills::pillar_up(ctx, floor));
                if let Err(e) = up.await
                    && e.fatal()
                {
                    return Err(e);
                }
                reach(ctx, if p[1] < floor { [p[0], floor, p[2]] } else { p }).await?;
            }
            if dist2(ctx.feet(), p) > 7 * 7 {
                let f = ctx.feet();
                return Err(SkillError::NoPath(format!("not near the house ({} {} {}, {} off {p:?})", f[0], f[1], f[2], f64::from(dist2(f, p)).sqrt() as i32)));
            }
        }
        let Some(block) = house_block(ctx) else {
            failed += 1;
            continue;
        };
        match put_block(ctx, p, &block).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                failed += 1;
                if failed <= 3 {
                    let f = ctx.feet();
                    ctx.say(&format!("build: {e} (from {} {} {})", f[0], f[1], f[2]));
                }
            }
            Ok(()) => {
                *placed += 1;
                ok += 1;
            }
        }
    }
    Ok((ok, failed))
}

/// An item (a station, a chest, a torch, a bed) set down in a cell, clicking the cell under it (or, for a
/// chest's upper half, the wall behind it). True if it stands there after.
pub async fn place_at(ctx: &mut Ctx, item: &str, cell: [i32; 3], from: Option<[i32; 3]>) -> SkillResult {
    let item = id(item);
    let is_it = |ctx: &Ctx| stands(ctx, cell, &item);
    if is_it(ctx) {
        return Ok(());
    }
    if !air(ctx, cell) {
        dig(ctx, cell).await?;
    }
    if crate::planner::count(&ctx.bot, &item) == 0 {
        crate::planner::obtain(ctx, &item, 1).await?;
    }
    match from {
        Some(stand) => {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(400);
            match ctx.walk_with(Goal::Block(stand), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            // Not got there (a chest tried from 5 off, no face seen): up to the cell by the ordinary way.
            if dist2(ctx.feet(), cell) > 4 * 4 {
                reach(ctx, cell).await?;
            }
        }
        None => reach(ctx, cell).await?,
    }
    // Nothing under it (the floor's cell gone): the floor put back first, a chest set on nothing failed
    // five times over ("no face seen").
    let under = [cell[0], cell[1] - 1, cell[2]];
    if !solid(ctx, under) {
        if let Some(block) = house_block(ctx) {
            let _ = put_block(ctx, under, &block).await;
        }
    }
    hold(ctx, &item).await?;
    // A bed only on the floor (it points the way the player looks); the rest on the floor, else on the
    // wall behind (a chest's upper half: the one under it would open, not take it).
    let mut tried: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let faces: &[Face] = if item.ends_with("bed") { &[Face::Up] } else { &[Face::Up, Face::North, Face::South, Face::West, Face::East] };
    for &face in faces {
        let against = face.adjacent(cell);
        let against = [2 * cell[0] - against[0], 2 * cell[1] - against[1], 2 * cell[2] - against[2]];
        let usable = ctx.bot.block_state(against).is_some_and(|s| !acacia_bot::interact::is_interactive(s));
        if !(solid(ctx, against) && usable && ctx.bot.sees_face(against, face)) {
            let what = ctx.bot.block_name(against).map_or("?", short).to_owned();
            skipped.push(format!("{face:?} {what}{}", if !solid(ctx, against) { " not solid" } else if !usable { " opens" } else { " unseen" }));
            continue;
        }
        match crate::ctx::bounded(ctx.bot.place_block(against, face)).await {
            Ok(()) => {
                ctx.wait(2).await?;
                if is_it(ctx) {
                    return Ok(());
                }
                tried.push(format!("{face:?}: placed, now {}", ctx.bot.block_name(cell).map_or("?", short)));
            }
            Err(e) => tried.push(format!("{face:?}: {e}")),
        }
    }
    // The building's own way last (hidden faces, other stands), not for a bed (its facing matters).
    if !item.ends_with("bed") {
        let _ = put_block(ctx, cell, &item).await;
        if is_it(ctx) {
            return Ok(());
        }
    }
    let f = ctx.feet();
    let cell_now = ctx.bot.block_name(cell).map_or("?", short).to_owned();
    Err(SkillError::Failed(format!(
        "could not place {} at {cell:?} ({cell_now}) from {} {} {} ({})",
        short(&item),
        f[0],
        f[1],
        f[2],
        if tried.is_empty() { format!("no face seen: {}", skipped.join(", ")) } else { tried.join("; ") }
    )))
}

/// Whether the block an item makes stands in a cell.
pub fn stands(ctx: &Ctx, cell: [i32; 3], item: &str) -> bool {
    let Some(b) = ctx.bot.block_name(cell) else { return false };
    let (b, i) = (short(b), short(item));
    b == i || (i.ends_with("bed") && b.ends_with("bed")) || (i.ends_with("door") && b.ends_with("door")) || (i == "torch" && b.contains("torch")) || b.strip_prefix("lit_") == Some(i)
}

/// The bed set down at home (its foot clicked from the cell before it, so its head points into the
/// corner); the spawn set by lying down in it.
pub async fn place_home_bed(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let foot = spot(origin, "bed").expect("a bed spot");
    let bed = skills::bed_item(ctx).ok_or_else(|| SkillError::NotFound("no bed item".into()))?;
    let stand = [foot[0], foot[1], foot[2] - 1];
    place_at(ctx, &bed, foot, Some(stand)).await?;
    if let Some(base) = ctx.memory.base.as_mut() {
        base.bed = Some(foot);
    }
    ctx.say(&format!("bed set down at home ({} {} {})", foot[0], foot[1], foot[2]));
    // Using the bed by day sets the spawn point there.
    let _ = crate::ctx::bounded(ctx.bot.sleep(foot)).await;
    let _ = crate::ctx::bounded(ctx.bot.wake()).await;
    Ok(())
}

/// A station (`crafting_table`, `furnace`) set down at its home spot and remembered.
pub async fn place_station(ctx: &mut Ctx, name: &str) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let key = if short(name) == "crafting_table" { "table" } else { "furnace" };
    let at = spot(origin, key).expect("a station spot");
    place_at(ctx, name, at, None).await?;
    let place = Place { at, dimension: crate::nether::OVERWORLD };
    let base = ctx.memory.base.as_mut().expect("a base");
    if key == "table" {
        base.table = Some(at);
        if !ctx.memory.tables.contains(&place) {
            ctx.memory.tables.push(place);
        }
    } else {
        base.furnace = Some(at);
        if !ctx.memory.furnaces.contains(&place) {
            ctx.memory.furnaces.push(place);
        }
    }
    Ok(())
}

/// The double chests of a room placed (both halves from the aisle in front, so they face it and join)
/// and remembered with their roles.
pub async fn place_chests(ctx: &mut Ctx, room: Room) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let pairs = chest_pairs(origin, room);
    for (i, (a, b)) in pairs.into_iter().enumerate() {
        if ctx.memory.base.as_ref().is_some_and(|base| base.chests.iter().any(|c| c.at == a)) {
            continue;
        }
        // From the aisle (z 4 of the house), facing the wall the chest stands at.
        let stand = [a[0], origin[1], origin[2] + 4];
        let have = crate::planner::count(&ctx.bot, "minecraft:chest");
        if have < 2 {
            crate::planner::obtain(ctx, "minecraft:chest", 2).await?;
        }
        place_at(ctx, "minecraft:chest", a, Some(stand)).await?;
        // The second half refused: a single chest is still storage.
        if let Err(e) = place_at(ctx, "minecraft:chest", b, Some(stand)).await {
            if e.fatal() {
                return Err(e);
            }
            ctx.say(&format!("a single chest at {} {} {}: {e}", a[0], a[1], a[2]));
        }
        let role = if room == Room::Living { "wood" } else { ROLES[i % ROLES.len()] };
        ctx.memory.base.as_mut().expect("a base").chests.push(Chest { at: a, role: role.to_owned(), contents: Vec::new(), slots_used: 0 });
        ctx.say(&format!("a {role} chest at {} {} {}", a[0], a[1], a[2]));
    }
    Ok(())
}

/// Torches set down in a room (coal or charcoal and sticks made into them first).
pub async fn light(ctx: &mut Ctx, room: Room) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    for cell in torches(origin, room) {
        if ctx.bot.block_name(cell).is_some_and(|b| b.contains("torch")) {
            continue;
        }
        if crate::planner::count(&ctx.bot, "minecraft:torch") == 0 {
            crate::planner::obtain(ctx, "minecraft:torch", 4).await?;
        }
        place_at(ctx, "minecraft:torch", cell, None).await?;
    }
    Ok(())
}

/// Where the grounds round the house and its field are lit: a grid five apart, out to six from them
/// (columns; the torch stands on the ground's top).
pub fn ground_lamps(origin: [i32; 3]) -> Vec<(i32, i32)> {
    let [x0, _, z0] = origin;
    let (x1, x2) = (x0 - 6, x0 + LENGTH + 5);
    let (z1, z2) = (z0 - 6, z0 + WIDTH + crate::farm::FIELD + 7);
    let house = |x: i32, z: i32| (x0 - 1..=x0 + LENGTH).contains(&x) && (z0 - 1..=z0 + WIDTH).contains(&z);
    let field = |x: i32, z: i32| (x0 - 1..=x0 + crate::farm::FIELD).contains(&x) && (z0 + WIDTH..=z0 + WIDTH + crate::farm::FIELD + 1).contains(&z);
    let mut out = Vec::new();
    for x in (x1..=x2).step_by(5) {
        for z in (z1..=z2).step_by(5) {
            if !house(x, z) && !field(x, z) {
                out.push((x, z));
            }
        }
    }
    out
}

/// The grounds about the house lit: a torch on the ground at each lamp of the grid (torches made as
/// needed); a lamp over water or with no ground near is left.
pub async fn light_grounds(ctx: &mut Ctx) -> SkillResult {
    let Some(o) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let lamps = ground_lamps(o);
    let mut lit = 0;
    for (x, z) in lamps.iter().copied() {
        ctx.alive()?;
        let Some((top, wet)) = ground_top(ctx, x, z, o[1]) else { continue };
        let cell = [x, top + 1, z];
        if wet || ctx.bot.block_name(cell).is_some_and(|b| b.contains("torch")) {
            lit += 1;
            continue;
        }
        if crate::planner::count(&ctx.bot, "minecraft:torch") == 0 {
            crate::planner::obtain(ctx, "minecraft:torch", 16).await?;
        }
        match place_at(ctx, "minecraft:torch", cell, None).await {
            Err(e) if e.fatal() => return Err(e),
            Err(_) => {}
            Ok(()) => lit += 1,
        }
    }
    if let Some(b) = ctx.memory.base.as_mut() {
        b.grounds_lit = lit * 10 >= lamps.len() * 8;
    }
    ctx.say(&format!("the grounds lit: {lit} of {} torches", lamps.len()));
    Ok(())
}

/// Whether a room's torches all stand.
pub fn lit(ctx: &Ctx, room: Room) -> bool {
    origin(ctx).is_some_and(|o| torches(o, room).iter().all(|c| ctx.bot.block_name(*c).is_none_or(|b| b.contains("torch"))))
}

/// The enchanting table and its fifteen bookshelves set down in the enchanting room.
pub async fn furnish_enchanting(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let table = spot(origin, "enchanting_table").expect("a table spot");
    place_at(ctx, "minecraft:enchanting_table", table, None).await?;
    let shelves: Vec<[i32; 3]> = bookshelves(origin).into_iter().filter(|p| !stands(ctx, *p, "minecraft:bookshelf")).collect();
    let have = crate::planner::count(&ctx.bot, "minecraft:bookshelf");
    if (have as usize) < shelves.len() {
        crate::planner::obtain(ctx, "minecraft:bookshelf", shelves.len() as u32).await?;
    }
    for p in shelves {
        place_at(ctx, "minecraft:bookshelf", p, None).await?;
    }
    ctx.say("the enchanting table stands in its ring of bookshelves");
    Ok(())
}

/// Whether the enchanting table stands with all its bookshelves.
pub fn enchanting_ready(ctx: &Ctx) -> bool {
    origin(ctx).is_some_and(|o| stands(ctx, spot(o, "enchanting_table").expect("a spot"), "minecraft:enchanting_table") && bookshelves(o).iter().all(|p| stands(ctx, *p, "minecraft:bookshelf")))
}

/// The doorway's two cells.
pub fn doorway(origin: [i32; 3]) -> [[i32; 3]; 2] {
    let d = spot(origin, "door").expect("a door spot");
    [d, [d[0], d[1] + 1, d[2]]]
}

/// The doorway shut with blocks for the night, from inside (a door the pathfinder opened and shut and
/// opened again, four times, and went no way).
pub async fn shut(ctx: &mut Ctx) -> SkillResult {
    let Some(o) = origin(ctx) else { return Ok(()) };
    for cell in doorway(o) {
        if !solid(ctx, cell) {
            blocks_for(ctx, 2).await?;
            if let Some(block) = house_block(ctx) {
                let _ = put_block_at(ctx, cell, &block).await;
            }
        }
    }
    Ok(())
}

/// The gaps a build left in the walls and roof of the rooms built filled, from inside (a skeleton shot
/// the player in its house through one).
pub async fn patch(ctx: &mut Ctx) -> SkillResult {
    let Some(o) = origin(ctx) else { return Ok(()) };
    let rooms: Vec<Room> = [Room::Living, Room::Storage, Room::Enchanting].into_iter().filter(|r| built(ctx, *r)).collect();
    let door = doorway(o);
    let mut gaps: Vec<[i32; 3]> = Vec::new();
    for room in rooms {
        for (p, c) in blueprint(o, room) {
            if c == Cell::Wall && p[1] >= o[1] && !door.contains(&p) && !solid(ctx, p) {
                gaps.push(p);
            }
        }
    }
    if gaps.is_empty() {
        return Ok(());
    }
    let n = gaps.len() as u32;
    let mut placed = 0;
    // The low ones from the floor; the top row and the roof from up on a pillar by each corner, as built.
    let low: Vec<[i32; 3]> = gaps.iter().copied().filter(|p| p[1] <= o[1] + 1).collect();
    let (mut done, _) = place_cells(ctx, &low, n, &mut placed, None).await?;
    let standing: Vec<Room> = [Room::Living, Room::Storage, Room::Enchanting].into_iter().filter(|r| built(ctx, *r)).collect();
    for room in standing {
        for spot in pillar_spots(o, room) {
            let me = [spot[0], o[1] + 2, spot[2]];
            let near: Vec<[i32; 3]> = gaps.iter().copied().filter(|p| p[1] > o[1] + 1 && !solid(ctx, *p) && !(p[0] == me[0] && p[2] == me[2]) && dist2(*p, [me[0], me[1] + 1, me[2]]) <= 18).collect();
            if near.is_empty() {
                continue;
            }
            match ctx.walk_with(Goal::Block(spot), crate::ctx::walk_opts()).await {
                Err(e) if e.fatal() => return Err(e),
                Err(_) => continue,
                Ok(()) => {}
            }
            blocks_for(ctx, near.len() as u32 + 4).await?;
            if skills::pillar_up(ctx, o[1] + 2).await.is_err() {
                continue;
            }
            let (d, _) = place_cells(ctx, &near, n, &mut placed, Some(ctx.feet())).await?;
            done += d;
            let _ = skills::dig_down(ctx, o[1]).await;
        }
    }
    ctx.say(&format!("house patched: {done} of {n} gaps filled"));
    Ok(())
}

/// The doorway opened again in the morning.
pub async fn open_door(ctx: &mut Ctx) -> SkillResult {
    let Some(o) = origin(ctx) else { return Ok(()) };
    for cell in doorway(o).into_iter().rev() {
        if solid(ctx, cell) && !ctx.bot.block_name(cell).is_some_and(|b| b.ends_with("door")) {
            reach(ctx, cell).await?;
            let _ = dig(ctx, cell).await;
        }
    }
    Ok(())
}

/// The door hung in the living room's doorway.
pub async fn hang_door(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = origin(ctx) else { return Err(SkillError::NotFound("no home".into())) };
    let at = spot(origin, "door").expect("a door spot");
    if ctx.bot.block_name(at).is_some_and(|b| b.contains("door")) {
        return Ok(());
    }
    place_at(ctx, "minecraft:wooden_door", at, None).await
}

/// A stage's base made by command (`@base <milestone>`): the rooms the phases up to that milestone build,
/// their stations, torches and chests, the chests stocked as those phases leave them; the player put in
/// the living room, its spawn there. The bed is left to the player (its kit gives one).
pub async fn base_kit(ctx: &mut Ctx, level: &str) -> SkillResult {
    let origin = pick_site(ctx).ok_or_else(|| SkillError::NotFound("no site for the stage's base".into()))?;
    let [x0, y0, z0] = origin;
    let rooms: &[Room] = match level {
        "wood" => &[Room::Living],
        "diamonds" => &[Room::Living, Room::Storage, Room::Enchanting],
        _ => &[Room::Living, Room::Storage],
    };
    let mut commands = Vec::new();
    // Room for the house (trees and hills over it cleared), then each room a hollow box of cobblestone.
    commands.push(format!("fill {} {} {} {} {} {} air", x0 - 1, y0, z0 - 1, x0 + LENGTH, y0 + 12, z0 + WIDTH));
    for room in rooms {
        let (a, b) = room.span();
        commands.push(format!("fill {} {} {} {} {} {} cobblestone hollow", x0 + a, y0 - 1, z0, x0 + b, y0 + HEIGHT, z0 + WIDTH - 1));
        for (p, c) in blueprint(origin, *room) {
            if c == Cell::Air && (p[0] == x0 + a || p[2] == z0 || p[2] == z0 + WIDTH - 1) {
                commands.push(format!("setblock {} {} {} air", p[0], p[1], p[2]));
            }
        }
        for t in torches(origin, *room) {
            commands.push(format!("setblock {} {} {} torch", t[0], t[1], t[2]));
        }
        for (a, b) in chest_pairs(origin, *room) {
            commands.push(format!("setblock {} {} {} chest", a[0], a[1], a[2]));
            commands.push(format!("setblock {} {} {} chest", b[0], b[1], b[2]));
        }
    }
    let table = spot(origin, "table").expect("a spot");
    let furnace = spot(origin, "furnace").expect("a spot");
    commands.push(format!("setblock {} {} {} crafting_table", table[0], table[1], table[2]));
    commands.push(format!("setblock {} {} {} furnace", furnace[0], furnace[1], furnace[2]));
    if rooms.contains(&Room::Enchanting) {
        let e = spot(origin, "enchanting_table").expect("a spot");
        commands.push(format!("setblock {} {} {} enchanting_table", e[0], e[1], e[2]));
        for s in bookshelves(origin) {
            commands.push(format!("setblock {} {} {} bookshelf", s[0], s[1], s[2]));
        }
    }
    // The last room's east wall closed where the next room's doorway will open.
    let last = rooms.last().copied().unwrap_or(Room::Living);
    if last != Room::Enchanting {
        let (_, b) = last.span();
        commands.push(format!("fill {} {} {} {} {} {} cobblestone", x0 + b, y0, z0 + 4, x0 + b, y0 + 1, z0 + 4));
    }
    // What the phases up to the level leave in the chests: (role, item, stacks).
    let mut stock: Vec<(&str, &str, u32)> = vec![("wood", "oak_log", 4)];
    if level != "wood" {
        stock.push(("stone", "cobblestone", 4));
    }
    if matches!(level, "iron" | "diamonds") {
        stock.push(("ores", "iron_ingot", 1));
        stock.push(("ores", "coal", 1));
    }
    if level == "diamonds" {
        stock.push(("ores", "lapis_lazuli", 1));
    }
    for c in commands {
        ctx.bot.client().command(&c);
        ctx.bot.wait_ticks(2).await?;
    }
    ctx.bot.wait_ticks(10).await?;
    let mut base = Base { origin, built: rooms.iter().map(|r| r.id().to_owned()).collect(), table: Some(table), furnace: Some(furnace), ..Default::default() };
    for room in rooms {
        for (i, (a, _)) in chest_pairs(origin, *room).into_iter().enumerate() {
            let role = if *room == Room::Living { "wood" } else { ROLES[i % ROLES.len()] };
            base.chests.push(Chest { at: a, role: role.to_owned(), contents: Vec::new(), slots_used: 0 });
        }
    }
    for (role, item, stacks) in stock {
        let Some(i) = base.chests.iter().rposition(|c| c.role == role).or(if base.chests.is_empty() { None } else { Some(0) }) else { continue };
        let chest = &mut base.chests[i];
        for n in 0..stacks {
            let slot = chest.slots_used + n;
            ctx.bot.client().command(&format!("replaceitem block {} {} {} slot.container {slot} {item} 64", chest.at[0], chest.at[1], chest.at[2]));
            ctx.bot.wait_ticks(2).await?;
        }
        chest.slots_used += stacks;
        match chest.contents.iter_mut().find(|(n, _)| n == &id(item)) {
            Some((_, c)) => *c += 64 * stacks,
            None => chest.contents.push((id(item), 64 * stacks)),
        }
    }
    ctx.memory.tables.push(Place { at: table, dimension: crate::nether::OVERWORLD });
    ctx.memory.furnaces.push(Place { at: furnace, dimension: crate::nether::OVERWORLD });
    ctx.memory.base = Some(base);
    ctx.memory.home = Some(Place { at: origin, dimension: crate::nether::OVERWORLD });
    ctx.memory.spawn = Some(origin);
    let stand = [x0 + 3, y0, z0 + 4];
    ctx.bot.client().command(&format!("tp @s {} {} {}", stand[0], stand[1], stand[2]));
    ctx.bot.client().command(&format!("spawnpoint @s {} {} {}", stand[0], stand[1], stand[2]));
    ctx.bot.wait_ticks(20).await?;
    ctx.say(&format!("kit: a {level} base at {x0} {y0} {z0} ({} rooms)", rooms.len()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_share_walls_and_open_doorways() {
        let o = [0, 64, 0];
        let living = blueprint(o, Room::Living);
        let storage = blueprint(o, Room::Storage);
        // The storage room opens the living room's east wall at the aisle, two high, and builds no wall there.
        assert!(storage.contains(&([6, 64, 4], Cell::Air)) && storage.contains(&([6, 65, 4], Cell::Air)));
        assert!(!storage.iter().any(|(p, c)| p[0] == 6 && *c == Cell::Wall));
        // The living room: 7 by 9, a floor, 3 high, a roof; its door open.
        assert_eq!(living.iter().filter(|(p, _)| p[1] == 63).count(), 7 * 9);
        assert_eq!(living.iter().filter(|(p, _)| p[1] == 67).count(), 7 * 9);
        assert!(living.contains(&([3, 64, 0], Cell::Air)) && living.contains(&([3, 65, 0], Cell::Air)));
        assert!(living.contains(&([3, 66, 0], Cell::Wall)));
    }

    #[test]
    fn fixtures_stand_inside_their_rooms_and_clear_of_each_other() {
        let o = [0, 64, 0];
        let mut taken: Vec<[i32; 3]> = Vec::new();
        let living: Vec<[i32; 3]> = blueprint(o, Room::Living).into_iter().filter(|(_, c)| *c == Cell::Air).map(|(p, _)| p).collect();
        for f in ["bed", "furnace", "table"] {
            let p = spot(o, f).unwrap();
            assert!(living.contains(&p), "{f}");
            taken.push(p);
        }
        taken.push([1, 64, 7]); // the bed's head
        for room in [Room::Living, Room::Storage, Room::Enchanting] {
            let inside: Vec<[i32; 3]> = blueprint(o, room).into_iter().filter(|(_, c)| *c == Cell::Air).map(|(p, _)| p).collect();
            let mut cells = torches(o, room);
            for (a, b) in chest_pairs(o, room) {
                assert_eq!(dist2(a, b), 1);
                cells.push(a);
                cells.push(b);
            }
            for c in cells {
                assert!(inside.contains(&c), "{room:?} {c:?}");
                assert!(!taken.contains(&c), "{room:?} {c:?} twice");
                taken.push(c);
            }
        }
        // No two double chests side by side in a row (they would join wrongly).
        let pairs = chest_pairs(o, Room::Storage);
        assert_eq!(pairs.len(), 8);
        for (i, (_, b)) in pairs.iter().enumerate() {
            for (j, (c, _)) in pairs.iter().enumerate() {
                assert!(i == j || dist2(*b, *c) > 1);
            }
        }
    }

    #[test]
    fn fifteen_bookshelves_two_out_from_the_table() {
        let o = [0, 64, 0];
        let table = spot(o, "enchanting_table").unwrap();
        let shelves = bookshelves(o);
        assert_eq!(shelves.len(), 15);
        for s in &shelves {
            assert_eq!((s[0] - table[0]).abs().max((s[2] - table[2]).abs()), 2);
        }
        // The gap faces the doorway.
        assert!(!shelves.contains(&[14, 64, 4]));
    }
}
