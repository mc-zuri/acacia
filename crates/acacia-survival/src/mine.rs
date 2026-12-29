//! The branch mine: one staircase from the surface by the house down through the levels, each level a
//! corridor off the staircase with straight branches every three blocks (two of rock between), their far
//! ends joined. Every cell is checked before it is broken: none next to it may be liquid or open space
//! that is not the mine's own (a cave, a ravine, a lake's bed), so the mine never opens on what kills.
//! The player walks only in what the mine dug (no digging walks), in and out by the staircase.
//!
//! ```text
//!   level, seen from above (S the staircase's cell at this level, c along the corridor, b the branches):
//!
//!   S c c c c c c c c c c ...      corridor (the branches' beginning joined)
//!         b     b     b
//!         b     b     b            a branch every three
//!         b     b     b
//!         b f f b f f b ...        far ends joined
//! ```

use std::collections::HashSet;

use acacia_bot::pathfind::Goal;
use serde::{Deserialize, Serialize};

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, MineSource, drop_of, short};
use crate::planner::count;
use crate::skills::{self, hold, light_tunnel};

/// Blocks between the branches.
pub const SPACING: i32 = 3;
/// A branch's length.
pub const BRANCH_LEN: i32 = 24;
/// Branches a level has (its corridor `SPACING` times as long).
pub const BRANCHES: i32 = 10;
/// The deepest a level goes (bedrock lies under).
const FLOOR: i32 = -58;
/// The first steps down from the surface may have the sky over them.
const OPEN_STEPS: usize = 4;

/// A horizontal direction (dx, dz).
pub type Dir = (i32, i32);

/// One level of the mine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub y: i32,
    /// The staircase's cell at this level, where the corridor begins.
    pub start: [i32; 3],
    /// Along the corridor.
    pub corridor: Dir,
    /// Along the branches.
    pub branch: Dir,
    /// Branches done (dug to their end, or stopped at an unsafe cell).
    #[serde(default)]
    pub rungs: i32,
    /// The corridor met an unsafe cell: no branches further.
    #[serde(default)]
    pub done: bool,
}

/// The mine, remembered from session to session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mine {
    /// The staircase's cells (feet), from the entrance at the surface down.
    pub stairs: Vec<[i32; 3]>,
    /// The way the staircase goes down.
    pub dir: Dir,
    pub levels: Vec<Level>,
    /// Every cell dug (feet and head cells alike): open space that is the mine's own.
    pub dug: HashSet<[i32; 3]>,
    /// Staircases given up (blocked all round): a new one is begun elsewhere.
    #[serde(default)]
    pub restarts: u32,
    /// Torches set down in it (the dark of a tunnel spawns mobs: one came up the staircase and killed the
    /// player twice there).
    #[serde(default)]
    pub torches: Vec<[i32; 3]>,
    /// The staircase shut at the surface behind the player (the night's mobs walked down it: seven of
    /// them met it at the bottom).
    #[serde(default)]
    pub sealed: bool,
    /// Trips in a row that failed in the mine itself (no way, a cell not reached): at 4 it is begun again.
    #[serde(default)]
    pub fails: u32,
}

/// The two cells that shut the staircase from the surface: the first step's own cell, and the second's
/// head cell (its top is the open air over the ground; what is left open above them leads nowhere). The
/// first is filled from the second step, the second from the third.
pub fn mouth(m: &Mine) -> Option<[[i32; 3]; 2]> {
    let s1 = *m.stairs.get(1)?;
    let s2 = *m.stairs.get(2)?;
    Some([s1, up(s2, 1)])
}

/// The staircase shut behind the player (standing a step or two below its mouth).
async fn seal(ctx: &mut Ctx) -> SkillResult {
    let Some(cells) = ctx.memory.mine.as_ref().filter(|m| !m.sealed).and_then(mouth) else { return Ok(()) };
    if skills::building_block(ctx).is_none() {
        return Ok(());
    }
    let mut why = String::new();
    let f = ctx.feet();
    for c in cells {
        // Not where the player stands (the second's head is filled from the third step).
        if c == f || c == up(f, 1) {
            continue;
        }
        if !skills::solid(ctx, c) {
            let Some(block) = skills::building_block(ctx) else { break };
            // (The face the eye sees first: a blind click on the first solid face was refused.)
            if let Err(e) = crate::base::put_block_at(ctx, c, &block).await {
                why = e.to_string();
            }
        }
    }
    if !cells.iter().all(|c| skills::solid(ctx, *c)) && !cells.iter().any(|c| *c == f || *c == up(f, 1)) {
        let tick = ctx.tick();
        ctx.log.collapsed(tick, "mine not sealed", &format!("mine: the staircase could not be shut behind (from {f:?}, cells {cells:?}: {why})"));
    }
    if cells.iter().all(|c| skills::solid(ctx, *c)) {
        if let Some(m) = ctx.memory.mine.as_mut() {
            m.sealed = true;
        }
        let tick = ctx.tick();
        ctx.log.collapsed(tick, "mine sealed", "mine: the staircase shut behind");
    }
    Ok(())
}

/// The staircase's mouth opened (from either side of it).
async fn unseal(ctx: &mut Ctx) -> SkillResult {
    let Some(cells) = ctx.memory.mine.as_ref().filter(|m| m.sealed).and_then(mouth) else { return Ok(()) };
    for c in cells.into_iter().rev() {
        if skills::solid(ctx, c) {
            skills::dig(ctx, c).await?;
        }
    }
    if let Some(m) = ctx.memory.mine.as_mut() {
        m.sealed = false;
    }
    Ok(())
}

/// Whether a cell is down in the mine: one it dug, under the entrance's height (the cells at the mouth,
/// level with the ground, are the surface's: one stood on the shut step counted itself inside and walked
/// into it).
pub fn inside(mine: &Mine, p: [i32; 3]) -> bool {
    mine.dug.contains(&p) && mine.stairs.first().is_some_and(|e| p[1] < e[1])
}

/// Whether a cell of the mine has a torch near.
pub fn lit(mine: &Mine, p: [i32; 3]) -> bool {
    mine.torches.iter().any(|t| crate::scan::dist2(*t, p) < 6 * 6)
}

/// What a block is to the safety rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Solid,
    Air,
    /// Air with the sky over it (the surface).
    Sky,
    Liquid,
    /// Not loaded: nothing known, nothing broken next to it.
    Unknown,
}

fn add(p: [i32; 3], d: Dir, n: i32) -> [i32; 3] {
    [p[0] + d.0 * n, p[1], p[2] + d.1 * n]
}

fn up(p: [i32; 3], n: i32) -> [i32; 3] {
    [p[0], p[1] + n, p[2]]
}

fn left(d: Dir) -> Dir {
    (d.1, -d.0)
}

const NEIGHBOURS: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];

/// Why a cell may not be broken: a neighbour (not of the mine) that is liquid, open space, or not known.
/// `sky_ok` lets the surface's open air pass (the first steps down).
pub fn unsafe_reason(cell: [i32; 3], dug: &HashSet<[i32; 3]>, sky_ok: bool, kind: impl Fn([i32; 3]) -> Kind) -> Option<String> {
    match kind(cell) {
        Kind::Liquid => return Some(format!("liquid in {cell:?}")),
        // Open already and not the mine's: a cave's or a ravine's own air.
        Kind::Air if !dug.contains(&cell) => return Some(format!("{cell:?} is open space")),
        Kind::Sky if !sky_ok && !dug.contains(&cell) => return Some(format!("{cell:?} is under the sky")),
        Kind::Unknown => return Some(format!("{cell:?} not in view")),
        _ => {}
    }
    for d in NEIGHBOURS {
        let n = [cell[0] + d[0], cell[1] + d[1], cell[2] + d[2]];
        if dug.contains(&n) {
            continue;
        }
        match kind(n) {
            Kind::Solid => {}
            Kind::Sky if sky_ok => {}
            Kind::Liquid => return Some(format!("liquid at {n:?}")),
            Kind::Air | Kind::Sky => return Some(format!("open space at {n:?}")),
            Kind::Unknown => return Some(format!("{n:?} not in view")),
        }
    }
    None
}

/// The cells a step down the staircase opens from `from` (feet) in `d`: the head height ahead, the feet height
/// ahead and the new feet cell under it (the player walks off and drops a block).
pub fn stair_step(from: [i32; 3], d: Dir) -> [[i32; 3]; 3] {
    let ahead = add(from, d, 1);
    [up(ahead, 1), ahead, up(ahead, -1)]
}

/// The feet cells of a level's rung `k` (1-based), in the order they are dug: the corridor on to the branch,
/// the branch, then along its far end back to the branch before (from the second rung on).
pub fn rung(level: &Level, k: i32) -> Vec<[i32; 3]> {
    let s = level.start;
    let mut out = Vec::new();
    for j in SPACING * (k - 1) + 1..=SPACING * k {
        out.push(add(s, level.corridor, j));
    }
    let root = add(s, level.corridor, SPACING * k);
    for m in 1..=BRANCH_LEN {
        out.push(add(root, level.branch, m));
    }
    if k >= 2 {
        let end = add(root, level.branch, BRANCH_LEN);
        for j in 1..SPACING {
            out.push(add(end, level.corridor, -j));
        }
    }
    out
}

impl Kind {
    fn of(ctx: &Ctx, p: [i32; 3]) -> Kind {
        let Some(s) = ctx.bot.block_state(p) else { return Kind::Unknown };
        // Magma and fire burn what stands by them (it stood on magma in a stair and burned, twice): as a
        // liquid is, never broken beside nor walked on.
        if s.is_liquid() || s.name.contains("water") || s.name.contains("lava") || s.name.contains("magma") || s.name.ends_with(":fire") {
            return Kind::Liquid;
        }
        if s.is_air() || s.boxes.is_empty() {
            let sky = (1..=24).all(|dy| ctx.bot.block_state([p[0], p[1] + dy, p[2]]).is_none_or(|s| s.is_air() || s.boxes.is_empty() && !s.is_liquid()));
            return if sky { Kind::Sky } else { Kind::Air };
        }
        Kind::Solid
    }
}

/// The walk inside the mine: no digging, no bridging, no leaps (only what the mine opened is walked).
fn mine_walk() -> acacia_bot::pathfind::GotoOpts {
    let mut opts = crate::ctx::walk_opts();
    opts.search.allow_dig = false;
    opts.search.allow_bridge = false;
    opts.search.parkour = false;
    opts.search.macros = false;
    opts.search.boats = false;
    opts.give_up_ticks = Some(600);
    opts
}

/// Where the mine begins: by the house (west of it) when there is one, else where the player stands.
fn entrance(ctx: &Ctx) -> ([i32; 3], Dir) {
    entrance_n(ctx, 0)
}

/// The `n`th place round the house a staircase is begun (the first west of it; the next ones off its other
/// sides, for when one is blocked all round near the top).
fn entrance_n(ctx: &Ctx, n: u32) -> ([i32; 3], Dir) {
    // Begun again: where the ground under is whole, looked for first (by a swamp the set places fell in
    // caves and water four times in 1400 ticks).
    if n > 0 {
        let around = crate::base::origin(ctx).filter(|_| crate::base::near_home(ctx, 128)).unwrap_or_else(|| ctx.feet());
        if let Some(found) = whole_ground(ctx, around) {
            return found;
        }
    }
    const AT: [(i32, i32, Dir); 5] = [(-4, 4, (-1, 0)), (-4, -10, (0, -1)), (crate::base::LENGTH + 3, 4, (1, 0)), (crate::base::LENGTH + 3, -10, (0, -1)), (8, -14, (0, -1))];
    if let Some(o) = crate::base::origin(ctx)
        && crate::base::near_home(ctx, 128)
    {
        let (dx, dz, dir) = AT[n as usize % AT.len()];
        let (x, z) = (o[0] + dx, o[2] + dz);
        let y = (-16..=16).rev().map(|dy| o[1] + dy).find(|y| skills::solid(ctx, [x, *y - 1, z]) && !skills::solid(ctx, [x, *y, z])).unwrap_or(o[1]);
        return ([x, y, z], dir);
    }
    let f = ctx.feet();
    ([f[0] + 12 * n as i32, f[1], f[2]], (1, 0))
}

/// The best pickaxe in the bag, held: none good enough is a failure (the planner makes one).
async fn hold_pickaxe(ctx: &mut Ctx, tier: knowledge::Tier) -> SkillResult {
    let best = crate::planner::owned_all(&ctx.bot)
        .into_iter()
        .filter_map(|(n, _)| knowledge::tool(&n).filter(|(k, _)| *k == "pickaxe").map(|(_, t)| (t, n)))
        .max();
    match best {
        Some((t, name)) if t >= tier => hold(ctx, &name).await,
        _ => Err(SkillError::Failed("no pickaxe good enough for the mine".into())),
    }
}

/// What the mining loop counts: the drops of the blocks it wants, as they were at the start.
struct Tally {
    want: Option<String>,
    start: Vec<(String, u32)>,
}

impl Tally {
    fn gained(&self, ctx: &Ctx) -> u32 {
        match &self.want {
            Some(w) => count(&ctx.bot, w).saturating_sub(self.start.first().map_or(0, |(_, c)| *c)),
            None => self.start.iter().map(|(n, c)| count(&ctx.bot, n).saturating_sub(*c)).sum(),
        }
    }

    fn saw(&mut self, ctx: &Ctx, drop: &str) {
        if self.want.is_none() && !self.start.iter().any(|(n, _)| n == drop) {
            self.start.push((drop.to_owned(), count(&ctx.bot, drop)));
        }
    }
}

/// Breaks one cell of the mine, when the safety rule lets it: gravel and sand that fall in are dug again.
/// Err(Failed("unsafe…")) leaves it be.
async fn open(ctx: &mut Ctx, cell: [i32; 3], sky_ok: bool, source: &MineSource, tally: &mut Tally) -> SkillResult {
    let why = {
        let empty = HashSet::new();
        let dug = ctx.memory.mine.as_ref().map_or(&empty, |m| &m.dug);
        unsafe_reason(cell, dug, sky_ok, |p| Kind::of(ctx, p))
    };
    if let Some(why) = why {
        return Err(SkillError::Failed(format!("unsafe: {why}")));
    }
    for _ in 0..8 {
        if matches!(Kind::of(ctx, cell), Kind::Air | Kind::Sky) {
            break;
        }
        let block = ctx.bot.block_name(cell).unwrap_or("?").to_owned();
        if short(&block) == "bedrock" {
            return Err(SkillError::Failed("unsafe: bedrock".into()));
        }
        hold_pickaxe(ctx, knowledge::WOOD).await?;
        crate::ctx::bounded(ctx.bot.break_block(cell)).await?;
        ctx.wait(3).await?;
        if (source.blocks)(&block) {
            tally.saw(ctx, &drop_of(&block));
        }
        // A falling block from over it fills it again: once more, after it lands.
        ctx.wait(4).await?;
    }
    if !matches!(Kind::of(ctx, cell), Kind::Air | Kind::Sky) {
        return Err(SkillError::Failed(format!("{cell:?} would not stay open")));
    }
    if let Some(m) = ctx.memory.mine.as_mut() {
        m.dug.insert(cell);
    }
    Ok(())
}

/// Walks to a cell of the mine (along what it dug).
async fn go(ctx: &mut Ctx, feet: [i32; 3]) -> SkillResult {
    if ctx.feet() == feet {
        return Ok(());
    }
    if let Err(e) = ctx.walk_with(Goal::Block(feet), mine_walk()).await {
        if e.fatal() {
            return Err(e);
        }
        // A cell of the mine filled again (gravel fallen, a block placed in a fight): dug out, and once more.
        for c in [up(feet, 1), feet] {
            if skills::solid(ctx, c) {
                let _ = skills::dig(ctx, c).await;
            }
        }
        if let Err(e) = ctx.walk_with(Goal::Block(feet), mine_walk()).await {
            if e.fatal() {
                return Err(e);
            }
            // Off the mine's own cells (beside its mouth, in a hole of a night): onto them by an ordinary walk,
            // a step that may dig (6000 ticks stood one cell off the first step, the mine's walk finding none).
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(300);
            ctx.walk_with(Goal::Block(feet), opts).await?;
        }
    }
    if ctx.feet() != feet && crate::scan::dist2(ctx.feet(), feet) > 1 {
        return Err(SkillError::NoPath(format!("not at {feet:?} in the mine (at {:?})", ctx.feet())));
    }
    Ok(())
}

/// The wanted blocks in the walls, floor and ceiling round the player's cells, mined when the safety rule
/// lets each; a vein followed while it stays in reach.
async fn wall_ores(ctx: &mut Ctx, source: &MineSource, tally: &mut Tally, n: u32) -> SkillResult {
    for _ in 0..12 {
        if tally.gained(ctx) >= n {
            return Ok(());
        }
        let f = ctx.feet();
        let empty = HashSet::new();
        let dug = ctx.memory.mine.as_ref().map_or(&empty, |m| &m.dug);
        let mut seen: Vec<[i32; 3]> = Vec::new();
        for c in [f, up(f, 1)] {
            for d in NEIGHBOURS {
                let p = [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
                if !dug.contains(&p) && ctx.bot.block_name(p).is_some_and(source.blocks) && !seen.contains(&p) {
                    seen.push(p);
                }
            }
        }
        // A vein: what is next to the tunnel's own walls further on.
        let Some(&ore) = seen.first() else { return Ok(()) };
        let block = ctx.bot.block_name(ore).unwrap_or("?").to_owned();
        let why = unsafe_reason(ore, dug, false, |p| Kind::of(ctx, p));
        if let Some(why) = why {
            let tick = ctx.tick();
            ctx.log.collapsed(tick, "unsafe ore", &format!("mine: {} at {ore:?} left (unsafe: {why})", short(&block)));
            ctx.avoid_for(ore, 24_000);
            // Not taken: on with the tunnel (counted as seen so the loop does not pick it again).
            if let Some(m) = ctx.memory.mine.as_mut() {
                m.dug.insert(ore);
            }
            continue;
        }
        let tool = crate::planner::owned_all(&ctx.bot)
            .into_iter()
            .filter_map(|(n, _)| knowledge::tool(&n).filter(|(k, t)| *k == source.tool && *t >= source.tier).map(|(_, t)| (t, n)))
            .max()
            .map(|(_, n)| n);
        if source.tier > knowledge::HAND {
            match tool {
                Some(t) => hold(ctx, &t).await?,
                None => return Err(SkillError::Failed(format!("no {} good enough left to mine with", source.tool))),
            }
        }
        crate::ctx::bounded(ctx.bot.break_block(ore)).await?;
        ctx.wait(4).await?;
        tally.saw(ctx, &drop_of(&block));
        if let Some(m) = ctx.memory.mine.as_mut() {
            m.dug.insert(ore);
        }
        // Its drop, if it lies off the player's cell, picked up along the mine.
        for d in ctx.drops_near(ore, 3.0).into_iter().take(2) {
            let opts = mine_walk();
            match ctx.walk_with(Goal::Near(d, 0.6), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
        go(ctx, f).await.ok();
        let tick = ctx.tick();
        ctx.log.collapsed(tick, "ore mined", &format!("mine: {} at {} {} {}", short(&block), ore[0], ore[1], ore[2]));
    }
    Ok(())
}

/// One step on from where the player stands to `to` (a level step, or a step down the staircase when
/// `to` is a block lower): its cells opened (top down), walked into. Unsafe: Err(Failed("unsafe…")).
async fn step(ctx: &mut Ctx, to: [i32; 3], sky_ok: bool, source: &MineSource, tally: &mut Tally) -> SkillResult {
    ctx.alive()?;
    ctx.night_check()?;
    let from = ctx.feet();
    // Never on into the dark: out of torches where the mine is unlit, a few made of the bag's coal, else
    // the mine is left for more (a staircase dug on in the dark below y 0 filled with skeletons).
    let dark = ctx.memory.mine.as_ref().is_some_and(|m| !lit(m, to));
    if dark && skills::count_torches(ctx) == 0 {
        if ctx.tick() >= ctx.torch_retry_at && ctx.mine_depth <= 1 {
            match crate::planner::obtain(ctx, "minecraft:torch", 4).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => {
                    ctx.torch_retry_at = ctx.tick() + 2400;
                    ctx.note_error(&e);
                }
                Ok(()) => {}
            }
        }
        // The first level (a dozen under the entrance, its mouth shut behind) is dug unlit when there is no
        // coal yet to light it: the first stone and coal come from it. Deeper, never.
        let shallow = ctx.memory.mine.as_ref().is_some_and(|m| to[1] >= m.stairs[0][1] - 14);
        if skills::count_torches(ctx) == 0 && !shallow {
            return Err(SkillError::Failed("dark: no torches left for the mine".into()));
        }
    }
    let cells: Vec<[i32; 3]> = if to[1] < from[1] { vec![up(to, 2), up(to, 1), to] } else { vec![up(to, 1), to] };
    for c in cells {
        if ctx.memory.mine.as_ref().is_some_and(|m| m.dug.contains(&c)) && matches!(Kind::of(ctx, c), Kind::Air | Kind::Sky) {
            continue;
        }
        open(ctx, c, sky_ok, source, tally).await?;
    }
    go(ctx, to).await?;
    light_tunnel(ctx).await?;
    skills::make_room(ctx).await
}

/// The staircase down to `y` (or as deep as it may safely go): walked to its bottom, extended a step at a
/// time; a blocked step turned to either side. Returns the bottom cell.
async fn descend(ctx: &mut Ctx, y: i32, source: &MineSource, tally: &mut Tally) -> SkillResult<[i32; 3]> {
    let (stairs, mut dir) = {
        let m = ctx.memory.mine.as_ref().expect("a mine");
        (m.stairs.clone(), m.dir)
    };
    // Down what is dug, a step at a time (a torch set where a stretch of it is dark, the mouth shut behind).
    let ti = stairs.iter().position(|s| s[1] <= y).unwrap_or(stairs.len() - 1);
    let target = stairs[ti];
    go_stairs(ctx, ti).await?;
    let mut bottom = target;
    while bottom[1] > y.max(FLOOR) {
        let n = ctx.memory.mine.as_ref().map_or(0, |m| m.stairs.len());
        let sky_ok = n < OPEN_STEPS;
        let mut stepped = false;
        for turn in [dir, left(dir), left(left(left(dir)))] {
            let next = [bottom[0] + turn.0, bottom[1] - 1, bottom[2] + turn.1];
            match step(ctx, next, sky_ok, source, tally).await {
                Ok(()) => {
                    dir = turn;
                    bottom = next;
                    if let Some(m) = ctx.memory.mine.as_mut() {
                        m.stairs.push(next);
                        m.dir = dir;
                    }
                    // Two steps down a new staircase: its mouth shut behind.
                    if ctx.memory.mine.as_ref().is_some_and(|m| m.stairs.len() == 3 || m.stairs.len() == 4) {
                        seal(ctx).await?;
                    }
                    stepped = true;
                    break;
                }
                Err(SkillError::Failed(why)) if why.starts_with("unsafe") || why.contains("would not stay open") => {
                    let tick = ctx.tick();
                    ctx.log.collapsed(tick, "stairs turned", &format!("mine: the staircase at y {} turns ({why})", bottom[1]));
                }
                Err(e) => return Err(e),
            }
        }
        if !stepped {
            ctx.say(&format!("mine: the staircase is blocked all round at y {}", bottom[1]));
            // Blocked so near the top, with no level yet (caves all round): given up, and begun again off
            // another side of the house (it stood at the top of the first one, at 3 hp, for 6000 ticks).
            let m = ctx.memory.mine.as_ref().expect("a mine");
            if m.levels.is_empty() && m.restarts < 4 && bottom[1] > m.stairs[0][1] - 8 {
                begin_again(ctx);
                return Err(SkillError::Failed("the staircase was blocked near the top: begun again elsewhere".into()));
            }
            break;
        }
    }
    Ok(bottom)
}

/// The level at `y` (or the nearest above it the staircase reached), begun if new.
fn level_at(ctx: &mut Ctx, bottom: [i32; 3]) -> usize {
    let m = ctx.memory.mine.as_mut().expect("a mine");
    if let Some(i) = m.levels.iter().position(|l| l.y == bottom[1] && !l.done) {
        return i;
    }
    // The corridor off the staircase's side; the branches back along it (away from the steps below).
    let corridor = left(m.dir);
    let branch = (-m.dir.0, -m.dir.1);
    m.levels.push(Level { y: bottom[1], start: bottom, corridor, branch, rungs: 0, done: false });
    m.levels.len() - 1
}

/// Mines `n` of what a source drops (the drop `want`, when given) in the branch mine: down the staircase to
/// the source's depth, along the level's branches (opening new ones as it goes), the wanted blocks in their
/// walls taken where safe. A level used up, the staircase goes on down to the next.
pub async fn branch_mine(ctx: &mut Ctx, source: &MineSource, n: u32, want: Option<&str>) -> SkillResult {
    // Torches need coal, coal is mined, the mine wants torches: round and round until the stack gave out.
    if ctx.mine_depth >= 2 {
        return Err(SkillError::NotFound("a mine trip inside a mine trip inside another".into()));
    }
    ctx.mine_depth += 1;
    let result = mine_levels(ctx, source, n, want).await;
    ctx.mine_depth -= 1;
    // A mine that fails trip after trip for its own reasons (a cell it cannot reach, a block hidden, a way
    // shut: 8 trips in a row, the stone milestone held up) is begun again elsewhere.
    // (Not an ore hidden or out of a clear reach: the mine was fine, its walls only, and was begun again
    // for it.)
    let own = match &result {
        Err(SkillError::NoPath(w) | SkillError::Failed(w) | SkillError::Stuck(w)) => !(w.contains("not visible") || w.contains("behind other blocks") || w.contains("out of reach")),
        // A mine that gives nothing of the stone all round it: its levels done and no way further down.
        Err(SkillError::NotFound(w)) => w.starts_with("none of it in the mine"),
        _ => false,
    };
    let fails = match ctx.memory.mine.as_mut() {
        Some(m) if own => {
            m.fails += 1;
            m.fails
        }
        Some(m) if result.is_ok() => {
            m.fails = 0;
            0
        }
        _ => 0,
    };

    // Out by the staircase when it failed (a walk out of the mine goes up the staircase by itself; done,
    // the player stays below for the next ore).
    if result.is_err() && !matches!(result, Err(SkillError::Died | SkillError::Disconnected)) && ctx.alive().is_ok() {
        match leave(ctx).await {
            Err(e) if e.fatal() && !matches!(e, SkillError::Interrupted(_)) => return Err(e),
            _ => {}
        }
    }
    // Out of the old one first, by its own staircase.
    if fails >= 4 && ctx.memory.mine.as_ref().is_some_and(|m| m.restarts < 6) {
        begin_again(ctx);
    }
    result
}

async fn mine_levels(ctx: &mut Ctx, source: &MineSource, n: u32, want: Option<&str>) -> SkillResult {
    if ctx.memory.mine.is_none() {
        let (at, dir) = entrance(ctx);
        let mut mine = Mine { stairs: vec![at], dir, ..Default::default() };
        mine.dug.insert(at);
        mine.dug.insert(up(at, 1));
        ctx.say(&format!("mine: a staircase begun at {} {} {}", at[0], at[1], at[2]));
        ctx.memory.mine = Some(mine);
    }
    // Torches to light it with (coal from the storage, made into them).
    // (A craft at a time: the server refused twelve at once, and took four.)
    for _ in 0..6 {
        let have = skills::count_torches(ctx);
        if have >= 24 || ctx.mine_depth > 1 || ctx.tick() < ctx.torch_retry_at {
            break;
        }
        match crate::planner::obtain(ctx, "minecraft:torch", have + 4).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.torch_retry_at = ctx.tick() + 2400;
                ctx.say(&format!("mine: short of torches ({have}: {e})"));
                break;
            }
            Ok(()) => {}
        }
    }
    let want = want.map(crate::knowledge::id);
    let mut tally = Tally { start: want.iter().map(|w| (w.clone(), count(&ctx.bot, w))).collect(), want };
    // The depth: the source's, else (stone) the first level, a dozen under the entrance.
    let entrance = ctx.memory.mine.as_ref().expect("a mine").stairs[0];
    let mut y = source.depth.unwrap_or(entrance[1] - 12).min(entrance[1] - 6);
    // To the staircase: walked there over the ground (outside the mine), unless already in it.
    let in_mine = ctx.memory.mine.as_ref().is_some_and(|m| inside(m, ctx.feet()));
    if !in_mine {
        ctx.doing = "to the mine".into();
        // Far off (190 blocks): there by the long trip's legs first, one walk falls short.
        if crate::scan::dist2(ctx.feet(), entrance) > 48 * 48 {
            let trip: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(skills::travel(ctx, entrance[0], entrance[2]));
            match trip.await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
        // Beside it will do (its cell filled, the walk to it stood one off for 6400 ticks). Out of reach, the
        // mine is not had now: not a failure of the mine's own (the same walk failed 2048 times in a tick).
        match ctx.walk(Goal::Near(entrance, 1.5)).await {
            Err(SkillError::NoPath(why)) => return Err(SkillError::NotFound(format!("the mine is out of reach: {why}"))),
            r => r?,
        }
    }
    // Shut and the player not below its mouth (outside, or at the entrance it shut from): opened first.
    let below_mouth = ctx.memory.mine.as_ref().is_some_and(|m| m.stairs.get(2).is_some_and(|s2| ctx.feet()[1] <= s2[1]) && inside(m, ctx.feet()));
    if ctx.memory.mine.as_ref().is_some_and(|m| m.sealed) && !below_mouth {
        if crate::scan::dist2(ctx.feet(), entrance) > 2 {
            ctx.walk(Goal::Near(entrance, 1.5)).await?;
        }
        unseal(ctx).await?;
    }
    for _ in 0..6 {
        if tally.gained(ctx) >= n {
            break;
        }
        ctx.doing = format!("mine: down to y {y}");
        let bottom = descend(ctx, y, source, &mut tally).await?;
        let li = level_at(ctx, bottom);
        let level = ctx.memory.mine.as_ref().expect("a mine").levels[li].clone();
        if level.rungs == 0 && !level.done {
            ctx.say(&format!("mine: level at y {} begun", level.y));
        }
        let mut k = level.rungs + 1;
        while k <= BRANCHES && tally.gained(ctx) < n {
            ctx.doing = format!("mine: level y {} branch {k} ({}/{n})", level.y, tally.gained(ctx));
            let cells = rung(&level, k);
            let corridor_len = SPACING as usize;
            // Back to where this rung starts (the corridor's last dug cell), along the mine.
            let from = if k == 1 { level.start } else { add(level.start, level.corridor, SPACING * (k - 1)) };
            go(ctx, from).await?;
            let mut blocked_at = None;
            for (i, c) in cells.iter().enumerate() {
                // Into the branch: back to its root when the far end's connection begins.
                match step(ctx, *c, false, source, &mut tally).await {
                    Ok(()) => wall_ores(ctx, source, &mut tally, n).await?,
                    Err(SkillError::Failed(why)) if why.starts_with("unsafe") || why.contains("would not stay open") => {
                        blocked_at = Some((i, why));
                        break;
                    }
                    Err(e) => return Err(e),
                }
                if tally.gained(ctx) >= n {
                    break;
                }
            }
            if let Some((i, why)) = &blocked_at {
                let tick = ctx.tick();
                ctx.log.collapsed(tick, "unsafe", &format!("mine: unsafe, left: level y {} branch {k} cell {i} ({why})", level.y));
                if *i < corridor_len {
                    // The corridor itself is blocked: this level is done; the next one deeper.
                    if let Some(m) = ctx.memory.mine.as_mut() {
                        m.levels[li].done = true;
                    }
                    break;
                }
            }
            if tally.gained(ctx) >= n && blocked_at.is_none() && cells.iter().any(|c| !ctx.memory.mine.as_ref().is_some_and(|m| m.dug.contains(c))) {
                // Stopped part way: this rung goes on next time.
                break;
            }
            if let Some(m) = ctx.memory.mine.as_mut() {
                m.levels[li].rungs = k;
            }
            k += 1;
        }
        if k > BRANCHES {
            if let Some(m) = ctx.memory.mine.as_mut() {
                m.levels[li].done = true;
            }
            ctx.say(&format!("mine: level at y {} used up", level.y));
        }
        if ctx.memory.mine.as_ref().is_some_and(|m| m.levels[li].done) {
            // The next level a few under (the ore's band goes on down), never through bedrock.
            y = (level.y - 4).max(FLOOR);
            if level.y <= FLOOR {
                break;
            }
        }
    }
    let got = tally.gained(ctx);
    if got >= n {
        return Ok(());
    }
    if got > 0 {
        return Err(SkillError::Failed(format!("the mine gave {got} of {n}")));
    }
    Err(SkillError::NotFound(format!("none of it in the mine (y {y})")))
}

/// The nearest place 6 to 40 off `around` where the ground is whole 16 down, three wide, along the way
/// the staircase goes: a staircase there meets no cave, water or sky for its first levels.
fn whole_ground(ctx: &Ctx, around: [i32; 3]) -> Option<([i32; 3], Dir)> {
    let mut best: Option<(i32, [i32; 3], Dir)> = None;
    for dx in (-40..=40).step_by(3) {
        for dz in (-40..=40).step_by(3) {
            let d2 = dx * dx + dz * dz;
            if !(36..=1600).contains(&d2) || best.is_some_and(|(b, _, _)| b <= d2) {
                continue;
            }
            let (x, z) = (around[0] + dx, around[2] + dz);
            let Some(y) = (-12..=12).rev().map(|dy| around[1] + dy).find(|y| skills::solid(ctx, [x, *y - 1, z]) && !skills::solid(ctx, [x, *y, z])) else { continue };
            // Not where the base stands.
            if crate::base::part_of_base(ctx, [x, y - 1, z]) {
                continue;
            }
            for dir in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let whole = (1..=16).all(|i| {
                    let (cx, cz) = (x + dir.0 * i, z + dir.1 * i);
                    (-1..=1).all(|side| {
                        let (sx, sz) = (cx + dir.1 * side, cz + dir.0 * side);
                        // The step's floor and two under it, its feet and head: under the surface only.
                        (y - i - 2..=y - i + 1).filter(|cy| *cy < y).all(|cy| matches!(Kind::of(ctx, [sx, cy, sz]), Kind::Solid))
                    })
                });
                if whole {
                    best = Some((d2, [x, y, z], dir));
                    break;
                }
            }
        }
    }
    best.map(|(_, at, dir)| (at, dir))
}

/// The mine given up and begun again at the next entrance by the house.
fn begin_again(ctx: &mut Ctx) {
    let restarts = ctx.memory.mine.as_ref().map_or(0, |m| m.restarts) + 1;
    let (at, dir) = entrance_n(ctx, restarts);
    let mut fresh = Mine { stairs: vec![at], dir, restarts, ..Default::default() };
    fresh.dug.insert(at);
    fresh.dug.insert(up(at, 1));
    ctx.memory.mine = Some(fresh);
    ctx.say(&format!("mine: begun again at {} {} {}", at[0], at[1], at[2]));
}

/// A cell of the mine's own filled again (gravel or sand fallen in): opened, by the same rule. Not the
/// mouth while it is shut.
async fn clear(ctx: &mut Ctx, feet: [i32; 3]) -> SkillResult {
    for c in [up(feet, 2), up(feet, 1), feet] {
        let (ours, shut) = match ctx.memory.mine.as_ref() {
            Some(m) => (m.dug.contains(&c), m.sealed && mouth(m).is_some_and(|cells| cells.contains(&c))),
            None => (false, false),
        };
        if !ours || shut || !skills::solid(ctx, c) {
            continue;
        }
        let why = {
            let empty = HashSet::new();
            let dug = ctx.memory.mine.as_ref().map_or(&empty, |m| &m.dug);
            unsafe_reason(c, dug, true, |p| Kind::of(ctx, p))
        };
        if let Some(why) = why {
            // The way through is shut for good (it refused the same cell 16 times, 4000 ticks): the mine is
            // begun again elsewhere while there are sides left to try.
            if ctx.memory.mine.as_ref().is_some_and(|m| m.restarts < 6) {
                begin_again(ctx);
                return Err(SkillError::Failed(format!("the mine's {c:?} filled in ({why}): begun again elsewhere")));
            }
            return Err(SkillError::Failed(format!("unsafe: the mine's {c:?} filled in ({why})")));
        }
        hold_pickaxe(ctx, knowledge::WOOD).await?;
        for _ in 0..6 {
            if !skills::solid(ctx, c) {
                break;
            }
            crate::ctx::bounded(ctx.bot.break_block(c)).await?;
            ctx.wait(6).await?;
        }
    }
    Ok(())
}

/// Along the staircase, a step at a time, to its cell `to` (down or up): what fell into it cleared, a
/// torch set where it is dark, its mouth shut behind on the way down.
async fn go_stairs(ctx: &mut Ctx, to: usize) -> SkillResult {
    let stairs = ctx.memory.mine.as_ref().map(|m| m.stairs.clone()).unwrap_or_default();
    if stairs.is_empty() {
        return Ok(());
    }
    let feet = ctx.feet();
    let cur = stairs.iter().position(|s| *s == feet).unwrap_or_else(|| (0..stairs.len()).min_by_key(|i| crate::scan::dist2(stairs[*i], feet)).unwrap_or(0));
    if stairs[cur] != feet {
        go(ctx, stairs[cur]).await?;
    }
    let path: Vec<usize> = if to >= cur { (cur + 1..=to.min(stairs.len() - 1)).collect() } else { (to..cur).rev().collect() };
    for i in path {
        let s = stairs[i];
        clear(ctx, ctx.feet()).await?;
        clear(ctx, s).await?;
        go(ctx, s).await?;
        if to > cur {
            if ctx.memory.mine.as_ref().is_some_and(|m| !lit(m, s)) && skills::count_torches(ctx) > 0 {
                light_tunnel(ctx).await?;
            }
            if i == 2 || i == 3 {
                seal(ctx).await?;
            }
        }
    }
    Ok(())
}

/// Out of the mine by the staircase, to the surface.
pub async fn leave(ctx: &mut Ctx) -> SkillResult {
    let Some(m) = ctx.memory.mine.as_ref() else { return Ok(()) };
    if !inside(m, ctx.feet()) {
        return Ok(());
    }
    let has_below = m.stairs.len() > 3;
    // At its top already (beside the entrance, at its height): out, shut behind if it is not (the walk up
    // a staircase from its top stood 5000 ticks there).
    let (top, f) = (m.stairs[0], ctx.feet());
    if (f[0] - top[0]).abs() <= 2 && (f[2] - top[2]).abs() <= 2 && f[1] >= top[1] - 1 {
        if has_below && !m.sealed {
            let was = std::mem::replace(&mut ctx.sheltering, true);
            let r = seal(ctx).await;
            ctx.sheltering = was;
            return r;
        }
        return Ok(());
    }
    ctx.doing = "out of the mine by the staircase".into();
    // The night's rule (stop where you are) not for this walk: it is the way to shelter.
    let was = std::mem::replace(&mut ctx.sheltering, true);
    let r = async {
        // Up the staircase from wherever the player is in the mine (its nearest step first).
        if has_below && ctx.memory.mine.as_ref().is_some_and(|m| m.sealed) {
            go_stairs(ctx, 3).await?;
            unseal(ctx).await?;
        }
        go_stairs(ctx, 0).await?;
        // Shut again from outside: left open while the player was away (a night at home), the mobs walked
        // down it and met the player on it in the morning, six of them.
        if has_below {
            seal(ctx).await?;
        }
        Ok(())
    }
    .await;
    ctx.sheltering = was;
    r
}

/// Whether a source is mined in the branch mine: what lies under the ground (an ore of a depth, the
/// stone), in the overworld.
pub fn underground(ctx: &Ctx, source: &MineSource) -> bool {
    ctx.dimension() == 0 && source.tool == "pickaxe" && (source.depth.is_some() || (source.blocks)("minecraft:stone") || (source.blocks)("minecraft:deepslate"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level() -> Level {
        Level { y: 16, start: [0, 16, 0], corridor: (0, 1), branch: (1, 0), rungs: 0, done: false }
    }

    #[test]
    fn branches_every_three_their_far_ends_joined() {
        let l = level();
        let first = rung(&l, 1);
        // The corridor's three, then the branch from its third.
        assert_eq!(&first[..3], &[[0, 16, 1], [0, 16, 2], [0, 16, 3]]);
        assert_eq!(first[3], [1, 16, 3]);
        assert_eq!(first.last().copied(), Some([BRANCH_LEN, 16, 3]));
        let second = rung(&l, 2);
        assert_eq!(second[3], [1, 16, 6]);
        // Its far end joined back to the first branch's.
        let joined = &second[3 + BRANCH_LEN as usize..];
        assert_eq!(joined, &[[BRANCH_LEN, 16, 5], [BRANCH_LEN, 16, 4]]);
        assert_eq!(crate::scan::dist2(joined[1], [BRANCH_LEN, 16, 3]), 1);
        // Every step one block from the last, all on the level.
        for r in [first, second] {
            for w in r.windows(2) {
                assert!(w.iter().all(|c| c[1] == 16));
            }
        }
    }

    #[test]
    fn a_stair_step_opens_three_cells_a_block_down() {
        let cells = stair_step([0, 64, 0], (1, 0));
        assert_eq!(cells, [[1, 65, 0], [1, 64, 0], [1, 63, 0]]);
    }

    #[test]
    fn nothing_broken_next_to_liquid_or_a_cave() {
        let mut dug = HashSet::new();
        dug.insert([0, 0, 0]);
        dug.insert([0, 1, 0]);
        let rock = |_: [i32; 3]| Kind::Solid;
        assert_eq!(unsafe_reason([1, 0, 0], &dug, false, |p| if p == [0, 0, 0] || p == [0, 1, 0] { Kind::Air } else { rock(p) }), None);
        let water = |p: [i32; 3]| if p == [2, 0, 0] { Kind::Liquid } else { Kind::Solid };
        assert!(unsafe_reason([1, 0, 0], &dug, false, water).unwrap().contains("liquid"));
        let cave = |p: [i32; 3]| if p == [1, 1, 1] { Kind::Air } else { Kind::Solid };
        assert!(unsafe_reason([1, 1, 0], &dug, false, cave).unwrap().contains("open space"));
        let over = |p: [i32; 3]| if p == [1, 2, 0] { Kind::Air } else { Kind::Solid };
        assert!(unsafe_reason([1, 1, 0], &dug, false, over).is_some(), "open space over the head cell");
        let unknown = |p: [i32; 3]| if p == [1, -1, 0] { Kind::Unknown } else { Kind::Solid };
        assert!(unsafe_reason([1, 0, 0], &dug, false, unknown).is_some());
        // The surface's open air passes for the first steps only.
        let sky = |p: [i32; 3]| if p[1] > 0 { Kind::Sky } else { Kind::Solid };
        assert!(unsafe_reason([3, 0, 0], &dug, true, sky).is_none());
        assert!(unsafe_reason([3, 0, 0], &dug, false, sky).is_some());
    }
}
