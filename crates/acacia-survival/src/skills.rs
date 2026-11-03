//! The player's skills: mining with drop pickup, stations placed and used (crafting table,
//! furnace), hunting, exploring, equipping.

use acacia_bot::interact::Face;
use acacia_bot::pathfind::Goal;
use acacia_bot::survival::Destination;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, MineSource, drop_of, id, is_log, short};
use crate::planner::{self, count};
use crate::scan::dist2;

const FACES: [Face; 6] = [Face::Down, Face::Up, Face::North, Face::South, Face::West, Face::East];
/// How far the index is searched for a block to mine.
const MINE_RANGE: i32 = 96;
/// How far around the player a block the index does not keep (stone, dirt, sand) is looked for.
const LOCAL_RANGE: i32 = 10;
/// A block that failed is left alone this long.
const AVOID_TICKS: u64 = 6000;
/// How far a station counts as at hand.
const STATION_RANGE: i32 = 24;
/// How far off a station the player placed before is walked back to rather than another made.
const REUSE_RANGE: i32 = 64;

pub fn solid(ctx: &Ctx, p: [i32; 3]) -> bool {
    ctx.bot.block_state(p).is_some_and(|s| !s.is_air() && !s.is_liquid() && !s.boxes.is_empty())
}

/// A bed set down beside the feet. It takes two cells in a row, the foot where it is clicked (on the top
/// of the block under it) and the head beyond it the way the player faces, both with ground under them; so
/// a line of two is looked for (cleared of what is in it if none is free), the player facing along it.
async fn place_bed(ctx: &mut Ctx, bed: &str) -> SkillResult<[i32; 3]> {
    let f = ctx.feet();
    let open = |ctx: &Ctx, p: [i32; 3]| air(ctx, p) || replaceable(ctx, p);
    let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let line = |d: (i32, i32)| ([f[0] + d.0, f[1], f[2] + d.1], [f[0] + 2 * d.0, f[1], f[2] + 2 * d.1]);
    let floor = |ctx: &Ctx, p: [i32; 3]| solid(ctx, [p[0], p[1] - 1, p[2]]);
    let mut pick = dirs.iter().copied().find(|d| {
        let (foot, head) = line(*d);
        open(ctx, foot) && open(ctx, head) && floor(ctx, foot) && floor(ctx, head)
    });
    if pick.is_none() {
        // None free: the one with ground under both cleared out (not into lava or water, not bedrock).
        pick = dirs.iter().copied().find(|d| {
            let (foot, head) = line(*d);
            floor(ctx, foot)
                && floor(ctx, head)
                && [foot, head].iter().all(|c| ctx.bot.block_name(*c).is_some_and(|b| !b.contains("lava") && !b.contains("water") && short(b) != "bedrock"))
        });
        if let Some(d) = pick {
            let (foot, head) = line(d);
            for c in [foot, head] {
                if !open(ctx, c) {
                    let _ = dig(ctx, c).await;
                }
            }
        }
    }
    let Some(d) = pick else { return place_near(ctx, bed).await };
    let (foot, head) = line(d);
    for c in [foot, head] {
        if replaceable(ctx, c) {
            let _ = dig(ctx, c).await;
        }
    }
    hold(ctx, bed).await?;
    // Facing along the line (the bed's head goes the way the player looks).
    let eye = ctx.bot.eye_position();
    let _ = crate::ctx::bounded(ctx.bot.look_at([head[0] as f32 + 0.5, eye[1] - 1.0, head[2] as f32 + 0.5])).await;
    let below = [foot[0], foot[1] - 1, foot[2]];
    crate::ctx::bounded(ctx.bot.place_block(below, Face::Up)).await.map_err(|e| SkillError::Failed(format!("bed at {foot:?}: {e}")))?;
    ctx.wait(2).await?;
    if ctx.bot.block_name(foot).is_some_and(|b| b.contains("bed")) {
        Ok(foot)
    } else if ctx.bot.block_name(head).is_some_and(|b| b.contains("bed")) {
        Ok(head)
    } else {
        Err(SkillError::Failed(format!("no bed at {foot:?} after placing it")))
    }
}

/// What a placed block takes the place of: plants and thin layers.
pub fn replaceable(ctx: &Ctx, p: [i32; 3]) -> bool {
    ctx.bot.block_name(p).is_some_and(|b| {
        matches!(short(b), "short_grass" | "tall_grass" | "fern" | "large_fern" | "leaf_litter" | "snow_layer" | "deadbush" | "dead_bush" | "vine" | "short_dry_grass" | "tall_dry_grass" | "bush")
    })
}

pub fn air(ctx: &Ctx, p: [i32; 3]) -> bool {
    ctx.bot.block_state(p).is_some_and(|s| s.is_air())
}

/// Blocks matching `pred` near the player, nearest first: from the index, or for blocks it does not
/// keep, a look at the blocks around.
/// A block at a lake's or the sea's bottom (water in the three over it): no way down to it but a swim, and
/// the walks to it get no nearer for good.
fn under_water(ctx: &Ctx, p: [i32; 3]) -> bool {
    // A dozen up: a lake's bed lies eight and more under its top, and the player swam over it drowning.
    if (1..=12).any(|d| ctx.bot.block_name([p[0], p[1] + d, p[2]]).is_some_and(|b| b.contains("water"))) {
        return true;
    }
    // A tree standing in water (a swamp's, a mangrove's in its roots): its trunk is cut from in the water,
    // where the player was held under and drowned, twice at one tree. Its base, and the water round it.
    if ctx.bot.block_name(p).is_some_and(is_log) {
        let mut base = p;
        while base[1] > p[1] - 12 && ctx.bot.block_name([base[0], base[1] - 1, base[2]]).is_some_and(is_log) {
            base[1] -= 1;
        }
        let wet = |q: [i32; 3]| ctx.bot.block_name(q).is_some_and(|b| b.contains("water") || b.contains("mangrove_roots"));
        return [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dz)| wet([base[0] + dx, base[1], base[2] + dz]) || wet([base[0] + dx, base[1] - 1, base[2] + dz]));
    }
    false
}

/// A block that opens on a cave: out of the sky's reach, with a large pocket of air round it (where the
/// mobs of the dark are). Never mined: the player digs its own way to what lies in the rock instead.
pub fn in_a_cave(ctx: &Ctx, p: [i32; 3]) -> bool {
    if ctx.dimension() != 0 {
        return false;
    }
    // Where it died lately is as bad (a spawner's zombies under the ground killed it there four times).
    let dim = ctx.dimension();
    if ctx.memory.deaths.iter().rev().take(4).any(|d| d.dimension == dim && dist2(d.at, p) < 16 * 16) {
        return true;
    }
    // A tree is no cave: its leaves hide the sky and the air between its boughs is many cells.
    let tree = |b: &str| is_log(b) || b.contains("leaves") || b.contains("vine");
    if ctx.bot.block_name(p).is_some_and(tree) {
        return false;
    }
    let sky = (1..=24).all(|dy| {
        let q = [p[0], p[1] + dy, p[2]];
        ctx.bot.block_state(q).is_none_or(|s| s.is_air() || s.boxes.is_empty()) || ctx.bot.block_name(q).is_some_and(tree)
    });
    if sky {
        return false;
    }
    let mut open = 0;
    for dx in -2..=2 {
        for dy in -2..=2 {
            for dz in -2..=2 {
                if ctx.bot.block_state([p[0] + dx, p[1] + dy, p[2] + dz]).is_some_and(|s| s.is_air()) {
                    open += 1;
                }
            }
        }
    }
    // A tunnel the player dug is a dozen or so cells; a cave many more.
    open > 30
}

/// A block by a witch (within twenty of one in sight): not gone for in poor gear (a tree by one, its
/// potions killed it as it chopped).
fn by_a_witch(witches: &[[f32; 3]], p: [i32; 3]) -> bool {
    witches.iter().any(|w| (w[0] - p[0] as f32).powi(2) + (w[2] - p[2] as f32).powi(2) < 20.0 * 20.0)
}

fn candidates(ctx: &Ctx, pred: fn(&str) -> bool) -> Vec<[i32; 3]> {
    let feet = ctx.feet();
    let witches: Vec<[f32; 3]> = if ctx.armored() {
        Vec::new()
    } else {
        // Those in sight, and those met before (a hut's witches killed it at the trees by it, death after
        // death, whenever none was in sight from where it chose them).
        let mut w: Vec<[f32; 3]> = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "witch").map(|e| {
            let f = e.feet();
            [f.x, f.y, f.z]
        }).collect();
        let met = ctx.memory.witches.iter().copied().chain(ctx.memory.deaths.iter().filter(|d| d.cause.contains("witch") && d.dimension == 0).map(|d| d.at));
        w.extend(met.map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]));
        w
    };
    // The index as it stood when the chunk was read; a block dug since (by the player, a creeper) is
    // looked at as it is now, where its chunk is in view.
    let indexed: Vec<[i32; 3]> = ctx
        .scan
        .nearest(feet, MINE_RANGE, pred, |p| ctx.avoided(p))
        .into_iter()
        .map(|(p, _)| p)
        .take(64)
        .filter(|p| ctx.bot.block_name(*p).is_none_or(pred) && !under_water(ctx, *p) && !in_a_cave(ctx, *p) && !by_a_witch(&witches, *p))
        .collect();
    if !indexed.is_empty() {
        return indexed;
    }
    let mut out = Vec::new();
    for dx in -LOCAL_RANGE..=LOCAL_RANGE {
        for dy in -LOCAL_RANGE / 2..=LOCAL_RANGE / 2 {
            for dz in -LOCAL_RANGE..=LOCAL_RANGE {
                let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                if ctx.bot.block_name(p).is_some_and(pred) && !ctx.avoided(p) && !under_water(ctx, p) && !in_a_cave(ctx, p) && !by_a_witch(&witches, p) {
                    out.push(p);
                }
            }
        }
    }
    out.sort_by_key(|p| dist2(*p, feet) + if p[1] < feet[1] { 2 } else { 0 });
    out
}

/// A torch set down in the tunnel under the feet when none is near (the dark under the ground spawns
/// mobs, the player's own tunnels too): made of the bag's coal when there is some.
pub async fn light_tunnel(ctx: &mut Ctx) -> SkillResult {
    if ctx.dimension() != 0 {
        return Ok(());
    }
    let f = ctx.feet();
    let sky = (2..=24).all(|dy| ctx.bot.block_state([f[0], f[1] + dy, f[2]]).is_none_or(|s| s.is_air() || s.boxes.is_empty()));
    if sky || ctx.torches.iter().any(|t| dist2(*t, f) < 7 * 7) || ctx.memory.mine.as_ref().is_some_and(|m| crate::mine::lit(m, f)) {
        return Ok(());
    }
    if count(&ctx.bot, "minecraft:torch") == 0 {
        if count(&ctx.bot, "minecraft:coal") + count(&ctx.bot, "minecraft:charcoal") == 0 || ctx.tick() < ctx.torch_retry_at {
            return Ok(());
        }
        match planner::obtain(ctx, "minecraft:torch", 8).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                // Refused (the recipe would not take what the bag has): not again at every step.
                ctx.torch_retry_at = ctx.tick() + 2400;
                ctx.note_error(&e);
                return Ok(());
            }
            Ok(()) => {}
        }
    }
    let floor = [f[0], f[1] - 1, f[2]];
    if !solid(ctx, floor) || !air(ctx, f) && !ctx.bot.block_name(f).is_some_and(|b| b.contains("torch")) {
        return Ok(());
    }
    hold(ctx, "minecraft:torch").await?;
    if crate::ctx::bounded(ctx.bot.place_block(floor, Face::Up)).await.is_ok() {
        ctx.torches.push(f);
        if let Some(m) = ctx.memory.mine.as_mut()
            && m.dug.contains(&f)
        {
            m.torches.push(f);
        }
    }
    Ok(())
}

/// Torches in the bag.
pub fn count_torches(ctx: &Ctx) -> u32 {
    count(&ctx.bot, "minecraft:torch")
}

/// Mines `n` of what a source drops.
pub async fn mine(ctx: &mut Ctx, source: &MineSource, n: u32) -> SkillResult {
    mine_for(ctx, source, n, None).await
}

/// [`mine`] counting a wanted item (flint from gravel), not the block's own drop.
pub async fn mine_for(ctx: &mut Ctx, source: &MineSource, n: u32, want: Option<&str>) -> SkillResult {
    // Under the ground only by the branch mine: its staircase and branches, every cell checked first (no
    // walk through a cave to an ore, no block broken that opens on lava, water or a cave).
    if crate::mine::underground(ctx, source) {
        return crate::mine::branch_mine(ctx, source, n, want).await;
    }
    let mut gained = 0;
    let mut explored = 0;
    let mut failures = 0;
    let mut turn_tick = u64::MAX;
    while gained < n {
        // A tick a turn at least (see hunt).
        if ctx.tick() == turn_tick {
            ctx.step().await?;
        }
        turn_tick = ctx.tick();
        ctx.alive()?;
        ctx.night_check()?;
        // The tool worn out on the way (a wooden pickaxe lasts 59 blocks): by hand the ore drops nothing, and
        // the mining went on for good with nothing to show. Back to the planner, which makes another.
        if source.tier > knowledge::HAND && !source.tool.is_empty() && planner::best_tier(&ctx.bot, source.tool).is_none_or(|t| t < source.tier) {
            return Err(SkillError::Failed(format!("no {} good enough left to mine with", source.tool)));
        }
        let Some(target) = candidates(ctx, source.blocks).into_iter().next() else {
            explored += 1;
            match source.depth {
                Some(y) if ctx.feet()[1] > y + 4 && ctx.dimension() == 0 && explored <= 2 => {
                    ctx.doing = format!("going down to y {y}");
                    ctx.walk(Goal::Y(y)).await.or_else(|e| if e.fatal() { Err(e) } else { Ok(()) })?;
                }
                // None in range: a widening spiral out for it (gravel for flint, sand, clay a long way
                // off), its place kept from try to try; a few explores round the spot found none.
                _ if explored > 3 => {
                    let blocks = source.blocks;
                    let what = format!("{} to mine", want.map_or("blocks", short));
                    crate::nether::search_leg(ctx, &what, move |ctx| !candidates(ctx, blocks).is_empty()).await?;
                }
                _ => explore(ctx).await?,
            }
            continue;
        };
        let block = ctx.bot.block_name(target).unwrap_or("?").to_owned();
        let drop = want.map_or_else(|| drop_of(&block), id);
        ctx.doing = format!("mine {} at {} {} {} ({gained}/{n})", short(&block), target[0], target[1], target[2]);
        make_room(ctx).await?;
        let before = count(&ctx.bot, &drop);
        // The tool that drops it in hand, by name ("mined iron_ore, no raw_iron (held wooden_pickaxe)": what
        // the general tool choice held was not one the ore takes).
        if source.tier > knowledge::HAND {
            reclaim_ui(ctx).await?;
        }
        let tool = if source.tier > knowledge::HAND && !source.tool.is_empty() {
            planner::owned_all(&ctx.bot)
                .into_iter()
                .filter_map(|(n, _)| knowledge::tool(&n).filter(|(k, t)| *k == source.tool && *t >= source.tier).map(|(_, t)| (t, n)))
                .max()
                .map(|(_, n)| n)
        } else {
            None
        };
        let dug = match &tool {
            Some(name) => match hold(ctx, name).await {
                Ok(()) => dig_held(ctx, target).await,
                Err(e) if e.fatal() => Err(e),
                Err(_) => dig(ctx, target).await,
            },
            None => dig(ctx, target).await,
        };
        match dug {
            Ok(()) => {
                collect(ctx, target).await?;
                // The dig broke into a cave: shut again at once, its mobs left in it.
                if in_a_cave(ctx, target) && ctx.feet() != target && [ctx.feet()[0], ctx.feet()[1] + 1, ctx.feet()[2]] != target {
                    let _ = fill(ctx, target).await;
                    let tick = ctx.tick();
                    ctx.log.collapsed(tick, "cave shut", &format!("mining broke into a cave at {} {} {}: shut", target[0], target[1], target[2]));
                }
                light_tunnel(ctx).await?;
                let now = count(&ctx.bot, &drop);
                if now > before {
                    gained += now - before;
                    failures = 0;
                } else {
                    // Mined and nothing came of it: what was in hand says why (a tool not held drops no
                    // ore), once a while in the log.
                    let held = ctx.bot.state().item_name(ctx.bot.state().held_item()).map_or("nothing".to_owned(), |n| short(n).to_owned());
                    let gone = !ctx.bot.block_name(target).is_some_and(source.blocks);
                    let tick = ctx.tick();
                    ctx.log.collapsed(tick, "no drop", &format!("mined {} at {:?}, no {} (held {held}, block {})", short(&block), target, short(&drop), if gone { "gone" } else { "still there" }));
                    if !gone {
                        ctx.avoid_for(target, AVOID_TICKS);
                    }
                }
            }
            Err(e) if e.fatal() => return Err(e),
            Err(e) => {
                ctx.note_error(&e);
                ctx.avoid_for(target, AVOID_TICKS);
                failures += 1;
                // Unreachable time after time: shut in where it stands (a cave pocket, water). Out by
                // exploring (which tunnels where no walk goes), then on with the mining.
                // In the water (a lake between it and the ore): onto the nearest land first, where a
                // shaft can go down and the walks start dry.
                if matches!(e, SkillError::NoPath(_)) && ctx.in_water() {
                    to_land(ctx).await?;
                }
                if matches!(e, SkillError::NoPath(_)) && failures % 3 == 0 && failures < 8 {
                    // Far above the ore: down to its depth first, where the way to it is short (a search
                    // from the surface to ore a hundred blocks off and deep gives up).
                    match source.depth {
                        Some(y) if ctx.feet()[1] > y + 8 && ctx.dimension() == 0 => {
                            ctx.say(&format!("mining: {failures} targets out of reach from {:?}; down to y {y} first", ctx.feet()));
                            dig_down(ctx, y).await?;
                        }
                        _ => {
                            ctx.say(&format!("mining: {failures} targets out of reach from {:?}; out to look elsewhere", ctx.feet()));
                            explore(ctx).await?;
                        }
                    }
                    continue;
                }
                if failures >= 8 {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// [`dig`] with what is held now (the right tool chosen and held by the caller).
pub async fn dig_held(ctx: &mut Ctx, target: [i32; 3]) -> SkillResult {
    let eye = ctx.bot.eye_position();
    let d2 = (eye[0] - target[0] as f32 - 0.5).powi(2) + (eye[1] - target[1] as f32 - 0.5).powi(2) + (eye[2] - target[2] as f32 - 0.5).powi(2);
    if d2 > 16.0 || !FACES.iter().any(|f| ctx.bot.sees_face(target, *f)) {
        let held = ctx.bot.state().item_name(ctx.bot.state().held_item()).map(str::to_owned);
        ctx.walk(Goal::Near(target, 2.0)).await?;
        // The walk may have dug its way with another tool in hand: the chosen one back.
        if let Some(name) = held {
            let _ = hold(ctx, &name).await;
        }
    }
    match crate::ctx::bounded(ctx.bot.break_block(target)).await {
        Err(acacia_bot::ActionError::NotVisible(_)) => dig(ctx, target).await,
        r => {
            r?;
            ctx.alive()
        }
    }
}

/// Walks to a block and breaks it with the best tool.
pub async fn dig(ctx: &mut Ctx, target: [i32; 3]) -> SkillResult {
    let eye = ctx.bot.eye_position();
    let d2 = (eye[0] - target[0] as f32 - 0.5).powi(2) + (eye[1] - target[1] as f32 - 0.5).powi(2) + (eye[2] - target[2] as f32 - 0.5).powi(2);
    if d2 > 16.0 || !FACES.iter().any(|f| ctx.bot.sees_face(target, *f)) {
        ctx.walk(Goal::Near(target, 2.0)).await?;
    }
    crate::ctx::bounded(ctx.bot.equip_best_tool(target)).await?;
    match crate::ctx::bounded(ctx.bot.break_block(target)).await {
        // Behind other blocks: right up to it (the path digs through), then again; still hidden (a cast's
        // obsidian under its own layer), the block in front of it, the side the player is on, dug first.
        Err(acacia_bot::ActionError::NotVisible(_)) => {
            ctx.walk(Goal::Near(target, 1.2)).await?;
            for _ in 0..2 {
                crate::ctx::bounded(ctx.bot.equip_best_tool(target)).await?;
                match crate::ctx::bounded(ctx.bot.break_block(target)).await {
                    Err(acacia_bot::ActionError::NotVisible(_)) => {
                        let Some(front) = in_front_of(ctx, target) else { break };
                        crate::ctx::bounded(ctx.bot.equip_best_tool(front)).await?;
                        crate::ctx::bounded(ctx.bot.break_block(front)).await?;
                        ctx.wait(2).await?;
                    }
                    r => return r.map_err(Into::into).and_then(|()| ctx.alive()),
                }
            }
            crate::ctx::bounded(ctx.bot.equip_best_tool(target)).await?;
            crate::ctx::bounded(ctx.bot.break_block(target)).await?;
        }
        r => r?,
    }
    ctx.alive()
}

/// The solid block next to `target` on the side facing the eye (the axis it is farthest along), when it
/// can be dug: what hides the target.
fn in_front_of(ctx: &Ctx, target: [i32; 3]) -> Option<[i32; 3]> {
    let eye = ctx.bot.eye_position();
    let d = [eye[0] - (target[0] as f32 + 0.5), eye[1] - (target[1] as f32 + 0.5), eye[2] - (target[2] as f32 + 0.5)];
    let mut axes = [(d[0].abs(), 0usize), (d[1].abs(), 1), (d[2].abs(), 2)];
    axes.sort_by(|a, b| b.0.total_cmp(&a.0));
    axes.iter().find_map(|&(_, i)| {
        let mut p = target;
        p[i] += if d[i] > 0.0 { 1 } else { -1 };
        let diggable = solid(ctx, p) && ctx.bot.block_name(p).is_some_and(|b| short(b) != "bedrock" && !b.contains("lava"));
        diggable.then_some(p)
    })
}

/// Items thrown away when the bag runs out of room, least useful first.
const JUNK: [&str; 14] = [
    "dirt", "leaf_litter", "gravel", "sand", "andesite", "diorite", "granite", "tuff", "cobbled_deepslate", "netherrack", "rotten_flesh",
    "wheat_seeds", "short_grass", "poisonous_potato",
];
/// Whether an item is one of the [`JUNK`] the bag throws away first.
pub fn is_junk(name: &str) -> bool {
    JUNK.contains(&short(name))
}

/// Free main-inventory slots kept.
const FREE_SLOTS: usize = 4;

/// Throws junk away while the bag has fewer than [`FREE_SLOTS`] free slots (keeping a stack of
/// cobblestone-like blocks for bridging).
pub async fn make_room(ctx: &mut Ctx) -> SkillResult {
    for junk in JUNK {
        let free = ctx.bot.state().inventory.main.iter().filter(|s| s.is_empty()).count();
        if free >= FREE_SLOTS {
            return Ok(());
        }
        let name = id(junk);
        while let Some(slot) = ctx.bot.find_item(&name) {
            let n = ctx.bot.state().inventory.main.iter().filter(|s| ctx.bot.state().item_name(s) == Some(name.as_str())).count();
            if n <= 1 && matches!(junk, "dirt" | "cobbled_deepslate" | "netherrack") {
                break;
            }
            let stack = ctx.bot.state().find_item(&name).map_or(1, |(_, _, s)| s.count);
            crate::ctx::bounded(ctx.bot.drop_item(slot, stack.min(64) as u8)).await?;
            ctx.wait(1).await?;
            if ctx.bot.state().inventory.main.iter().filter(|s| s.is_empty()).count() >= FREE_SLOTS {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Picks up the drops near a block.
pub async fn collect(ctx: &mut Ctx, at: [i32; 3]) -> SkillResult {
    ctx.wait(4).await?;
    for _ in 0..4 {
        let Some(drop) = ctx.drops_near(at, 6.0).into_iter().next() else { return Ok(()) };
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(100);
        match ctx.walk_with(Goal::Block(drop), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => ctx.wait(3).await?,
        }
    }
    Ok(())
}

/// A long trip, in legs: each leg that gets stuck is tried again bent to either side.
pub async fn travel(ctx: &mut Ctx, x: i32, z: i32) -> SkillResult {
    const LEG: f32 = 48.0;
    let mut stuck = 0;
    // A boat for the seas on the way (best effort).
    let boat = planner::owned_all(&ctx.bot).iter().any(|(n, _)| short(n).ends_with("_boat"));
    // Of the wood in the bag (an oak boat asked of spruce logs failed 8 times over, 6000 ticks gone); none
    // without wood.
    let wood = planner::owned_all(&ctx.bot).into_iter().filter_map(|(n, c)| {
        let n = short(&n).to_owned();
        let w = n.strip_suffix("_planks").or_else(|| n.strip_suffix("_log")).filter(|w| !w.starts_with("stripped_") && !matches!(*w, "crimson" | "warped" | "bamboo"))?.to_owned();
        Some((w, c))
    }).max_by_key(|(_, c)| *c).map(|(w, _)| w);
    if let Some(wood) = wood.filter(|_| !boat && ctx.dimension() == 0) {
        match planner::obtain(ctx, &format!("{wood}_boat"), 1).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    loop {
        let feet = ctx.feet();
        let (dx, dz) = ((x - feet[0]) as f32, (z - feet[2]) as f32);
        let left = dx.hypot(dz);
        if left < 4.0 {
            return Ok(());
        }
        let base = dz.atan2(dx);
        let mut moved = false;
        for bend in [0.0f32, 0.8, -0.8, 1.6, -1.6] {
            let a = base + bend;
            let step = left.min(LEG);
            let goal = Goal::XZ(feet[0] + (a.cos() * step) as i32, feet[2] + (a.sin() * step) as i32);
            ctx.doing = format!("travel to {x} {z} ({left:.0} left)");
            match ctx.walk(goal).await {
                Ok(()) => {
                    moved = true;
                    break;
                }
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
            }
            if crate::scan::dist2(ctx.feet(), feet) > 64 {
                moved = true;
                break;
            }
        }
        if !moved {
            stuck += 1;
            if stuck >= 3 {
                return Err(SkillError::NoPath(format!("stuck {left:.0} blocks from {x} {z}")));
            }
            // Shut in (a night's hole in wet ground, no walk out of it for 14000 ticks): up out of it by hand.
            let y = ctx.feet()[1] + 3;
            let up: std::pin::Pin<Box<dyn std::future::Future<Output = SkillResult> + '_>> = Box::pin(pillar_up(ctx, y));
            match up.await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
    }
}

/// A ring of blocks round the feet on top of a pillar (one high, under the line of a shot), so a
/// knock does not push the player off.
pub async fn guard_ring(ctx: &mut Ctx) -> SkillResult {
    if building_block(ctx).is_none() {
        return Ok(());
    }
    let feet = ctx.feet();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        // The ring's lower cell beside the pillar top, then the cell over it beside the feet.
        for dy in [-1, 0] {
            let cell = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
            if !solid(ctx, cell) {
                let _ = fill(ctx, cell).await;
            }
        }
    }
    Ok(())
}

/// Walls itself in where it stands (the four sides at body height and the cell over the head) and
/// waits, eating, until its health is back to `until` or a minute has gone; the walls are left (the
/// walk out digs through them).
/// Whether the bag has a block to wall in or build with.
pub fn has_building_block(ctx: &Ctx) -> bool {
    building_block(ctx).is_some()
}

pub async fn hide_and_heal(ctx: &mut Ctx, until: f32) -> SkillResult {
    if building_block(ctx).is_none() {
        return Ok(());
    }
    // Nothing heals the player under 18 food with nothing to eat (or a golden apple): walls would only
    // hold it, and use up its blocks, to no end.
    let can_heal = ctx.bot.state().player.hunger >= 18.0
        || crate::milestones::food_in_bag(ctx) > 0
        || count(&ctx.bot, "golden_apple") > 0
        || ctx.bot.state().player.effects.iter().any(|e| matches!(e.id, 6 | 10)); // instant health, regeneration
    if !can_heal {
        return Ok(());
    }
    let tick = ctx.tick();
    ctx.log.collapsed(tick, "heal", &format!("reflex hurt (walled in to heal at hp {:.0})", ctx.bot.state().player.health));
    ctx.sheltering = true;
    let mut placed: Vec<[i32; 3]> = Vec::new();
    let result = async {
        // A golden apple first (its absorption and regeneration carry it through the building), then
        // the roof (a blaze's fireballs come from above), then the walls.
        eat(ctx).await?;
        let feet = ctx.feet();
        let head = [feet[0], feet[1] + 2, feet[2]];
        if !solid(ctx, head) && fill(ctx, head).await.is_ok() {
            placed.push(head);
        }
        // All eight round it, at both heights: a mob reaches in across an open corner.
        for dy in [0, 1] {
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let cell = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                if !solid(ctx, cell) && fill(ctx, cell).await.is_ok() {
                    placed.push(cell);
                }
            }
        }
        ctx.doing = "walled in, healing".into();
        for _ in 0..60 {
            if ctx.bot.state().player.health >= until {
                break;
            }
            if let Some(target) = ctx.threat() {
                ctx.fight(target).await?;
            }
            eat(ctx).await?;
            ctx.wait(20).await?;
        }
        Ok::<(), SkillError>(())
    }
    .await;
    ctx.sheltering = false;
    // Out again however the healing ended: the walls taken down (an arrow shot from inside meets them; a
    // blow cannot reach out). Only a death or a lost connection leaves them.
    if result.as_ref().err().is_none_or(|e| !e.fatal()) {
        for cell in placed {
            if solid(ctx, cell) {
                let _ = dig(ctx, cell).await;
            }
        }
    }
    result
}

/// Digs a hole three deep under itself, seals it over the head and heals in it (eating) until its
/// health is back to `until` or a minute has gone; then up again on blocks. Below the ground what
/// lies on it (the dragon's breath, its fireballs' clouds) does not reach.
pub async fn hole_and_heal(ctx: &mut Ctx, until: f32) -> SkillResult {
    let tick = ctx.tick();
    ctx.log.collapsed(tick, "heal", &format!("reflex hurt (in a hole to heal at hp {:.0})", ctx.bot.state().player.health));
    hole_until(ctx, "in a hole, healing", move |ctx| ctx.bot.state().player.health >= until, 60).await
}

/// Digs a hole three deep under itself, seals it over the head and waits in it (eating) until `done`
/// or `checks` seconds have gone; then up again on blocks. Below the ground what lies on it (the
/// dragon's breath, its fireballs' clouds) does not reach.
pub async fn hole_until(ctx: &mut Ctx, doing: &str, done: impl Fn(&Ctx) -> bool, checks: u32) -> SkillResult {
    // In the End, off the middle of the island first: the dragon perches there and its breath lies
    // over every hole near it.
    if ctx.dimension() == 2 {
        let f = ctx.feet();
        if f[0] * f[0] + f[2] * f[2] < 30 * 30 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(300);
            match ctx.walk_with(Goal::Away([0, f[1], 0], 35.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
    }
    let top = ctx.feet();
    ctx.sheltering = true;
    let result = async {
        for depth in 1..=3 {
            let below = [top[0], top[1] - depth, top[2]];
            let under = [top[0], top[1] - depth - 1, top[2]];
            if !solid(ctx, under) || ctx.bot.block_name(under).is_some_and(|b| b.contains("lava") || b.contains("water")) {
                break;
            }
            if solid(ctx, below) && dig(ctx, below).await.is_err() {
                break;
            }
            ctx.wait(8).await?;
        }
        let head = [ctx.feet()[0], ctx.feet()[1] + 2, ctx.feet()[2]];
        if !solid(ctx, head) {
            let _ = fill(ctx, head).await;
        }
        ctx.doing = doing.to_owned();
        for _ in 0..checks {
            if done(ctx) {
                break;
            }
            eat(ctx).await?;
            ctx.wait(20).await?;
        }
        Ok::<(), SkillError>(())
    }
    .await;
    ctx.sheltering = false;
    result?;
    // Not up into the breath lying over it.
    for _ in 0..30 {
        if !crate::nether::breath_near(ctx, 6.0) {
            break;
        }
        ctx.wait(20).await?;
    }
    if ctx.feet()[1] < top[1] {
        let head = [ctx.feet()[0], ctx.feet()[1] + 2, ctx.feet()[2]];
        if solid(ctx, head) {
            let _ = dig(ctx, head).await;
        }
        pillar_up(ctx, top[1]).await?;
    }
    Ok(())
}


/// Builds a pillar under itself up to a height: a jump, and at its top a block where the feet were.
pub async fn pillar_up(ctx: &mut Ctx, to_y: i32) -> SkillResult {
    // By hand, straight up here (a pathfinder asked for the height climbs whatever is about).
    let mut fails = 0;
    while ctx.feet()[1] < to_y {
        ctx.alive()?;
        let block = building_block(ctx).ok_or_else(|| SkillError::NotFound("no blocks to pillar with".into()))?;
        hold(ctx, &block).await?;
        let base = ctx.feet();
        ctx.doing = format!("pillar up to y {to_y} (at {})", base[1]);
        // Head room first (not into lava: what is over it would pour down).
        for dy in [2, 3] {
            let above = [base[0], base[1] + dy, base[2]];
            if (1..=2).any(|d| ctx.bot.block_name([above[0], above[1] + d, above[2]]).is_some_and(|b| b.contains("lava"))) {
                return Err(SkillError::NoPath(format!("lava over the pillar at {above:?}")));
            }
            if solid(ctx, above) {
                let _ = dig(ctx, above).await;
            }
        }
        // The simulation's own height (the tracked position follows the server, a tick or more late).
        let height = |ctx: &Ctx| ctx.bot.movement().and_then(|m| m.position()).map_or(ctx.bot.state().player.position.y - 1.62, |p| p[1]);
        let start_y = height(ctx);
        let mut placed = false;
        for _ in 0..12 {
            if let Some(c) = ctx.bot.controls() {
                c.jump = true;
                c.forward = 0.0;
                c.pitch = 89.0;
            }
            ctx.bot.wait_ticks(1).await?;
            ctx.housekeeping();
            ctx.alive()?;
            if height(ctx) - start_y > 1.02 && !placed {
                let below = [base[0], base[1] - 1, base[2]];
                match crate::ctx::bounded(ctx.bot.place_block(below, acacia_bot::interact::Face::Up)).await {
                    Ok(()) => placed = true,
                    Err(e) => {
                        let tick = ctx.tick();
                        ctx.log.collapsed(tick, "pillar place", &format!("pillar block refused at {below:?}: {e}"));
                        placed = true;
                    }
                }
            }
        }
        if let Some(c) = ctx.bot.controls() {
            c.jump = false;
            c.pitch = 0.0;
        }
        ctx.wait(4).await?;
        if ctx.feet()[1] <= base[1] {
            fails += 1;
            if fails > 14 {
                return Err(SkillError::Failed(format!("the pillar would not rise at {base:?}")));
            }
        } else {
            fails = 0;
        }
    }
    Ok(())
}

/// Digs straight down to a height: the block under the feet broken, a fall, again; a liquid under
/// it moves the shaft over one block.
pub async fn dig_down(ctx: &mut Ctx, to_y: i32) -> SkillResult {
    // Not from in the water: the shaft fills, and the player swims up out of it for good.
    if ctx.in_water() {
        return Err(SkillError::NoPath("in the water: no shaft down from here".into()));
    }
    let mut shifts = 0;
    let mut stuck = 0;
    while ctx.feet()[1] > to_y {
        ctx.alive()?;
        let feet = ctx.feet();
        ctx.doing = format!("dig down to y {to_y} (at {})", feet[1]);
        let liquid = |ctx: &Ctx, p: [i32; 3]| ctx.bot.block_state(p).is_some_and(|s| s.is_liquid());
        // Stood on a block lower than a full one (soul sand, a slab, mud): the feet's own cell is the one
        // stood on, and the next one down is under it.
        let low_floor = solid(ctx, feet);
        let below = if low_floor { feet } else { [feet[0], feet[1] - 1, feet[2]] };
        let under = [below[0], below[1] - 1, below[2]];
        // In a portal: the shaft starts beside it (the portal hides the frame from the eye).
        if ctx.bot.block_name(feet).is_some_and(|b| short(b) == "portal") {
            stuck = 2;
        }
        // Snow or a plant in the player's own cell hides the block under it.
        if !low_floor && stuck < 2 && !air(ctx, feet) && !solid(ctx, feet) && !liquid(ctx, feet) {
            let _ = crate::ctx::bounded(ctx.bot.break_block(feet)).await;
            ctx.wait(2).await?;
        }
        let refused = stuck >= 2;
        if refused || liquid(ctx, below) || liquid(ctx, under) || ctx.bot.block_name(below).is_some_and(|b| short(b) == "bedrock") {
            stuck = 0;
            shifts += 1;
            if shifts > 16 {
                return Err(SkillError::NoPath(format!("liquid or bedrock under the shaft at {feet:?}")));
            }
            let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][shifts % 4];
            let side = [feet[0] + dx, feet[1], feet[2] + dz];
            for cell in [side, [side[0], side[1] + 1, side[2]]] {
                if solid(ctx, cell) {
                    let _ = dig(ctx, cell).await;
                }
            }
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(60);
            let _ = ctx.walk_with(Goal::Block(side), opts).await;
            continue;
        }
        if solid(ctx, below) {
            match dig(ctx, below).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
        ctx.wait(6).await?;
        if ctx.feet()[1] >= feet[1] {
            // The block under would not go: a short way down by the pathfinder (trees, odd blocks).
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(200);
            match ctx.walk_with(Goal::Y((feet[1] - 4).max(to_y)), opts).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
        if ctx.feet()[1] >= feet[1] {
            stuck += 1;
        } else {
            stuck = 0;
        }
    }
    Ok(())
}

/// Walks a stretch in a direction it has not tried lately.
pub async fn explore(ctx: &mut Ctx) -> SkillResult {
    let start = ctx.feet();
    let turn = (ctx.tick() / 7 + u64::from(ctx.memory.deaths.len() as u32)) % 8;
    // Each way round in turn until one gets somewhere (a walk refused at once is no exploring).
    for k in 0..8u64 {
        let angle = ((turn + k * 3) % 8) as f32 * std::f32::consts::FRAC_PI_4;
        let (x, z) = (start[0] + (angle.cos() * 48.0) as i32, start[2] + (angle.sin() * 48.0) as i32);
        ctx.doing = format!("explore towards {x} {z}");
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(600);
        match ctx.walk_with(Goal::XZ(x, z), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        if crate::scan::dist2(ctx.feet(), start) >= 12 * 12 {
            return Ok(());
        }
    }
    // Every walk refused where a way plainly opens (the pathfinder sees none): a step by hand, then a
    // walk on from there.
    if matches!(nudge(ctx).await, Ok(true)) {
        let here = ctx.feet();
        let (x, z) = (here[0] + (here[0] - start[0]) * 24, here[2] + (here[2] - start[2]) * 24);
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(600);
        match ctx.walk_with(Goal::XZ(x, z), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        if crate::scan::dist2(ctx.feet(), start) >= 6 * 6 {
            return Ok(());
        }
    }
    // Nowhere to walk to (shut in underground): a tunnel two high straight on, the way a miner
    // strips a level for its ore.
    let angle = turn as f32 * std::f32::consts::FRAC_PI_4;
    let (dx, dz) = (angle.cos().round() as i32, angle.sin().round() as i32);
    let (dx, dz) = if (dx, dz) == (0, 0) { (1, 0) } else { (dx, dz) };
    ctx.say(&format!("explore: no way on from {} {} {}; a tunnel towards {dx} {dz}", start[0], start[1], start[2]));
    for i in 1..=24 {
        let feet = ctx.feet();
        let next = [start[0] + dx * i, feet[1], start[2] + dz * i];
        ctx.doing = format!("tunnel on at {} {} {}", next[0], next[1], next[2]);
        for cell in [next, [next[0], next[1] + 1, next[2]]] {
            if solid(ctx, cell) {
                dig(ctx, cell).await?;
            }
        }
        if !solid(ctx, [next[0], next[1] - 1, next[2]]) {
            let _ = fill(ctx, [next[0], next[1] - 1, next[2]]).await;
        }
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(100);
        match ctx.walk_with(Goal::Block(next), opts).await {
            Err(e) if e.fatal() => return Err(e),
            Err(_) => break,
            Ok(()) => {}
        }
    }
    Ok(())
}

/// A station block (`crafting_table`, `furnace`) at hand: one known near, else one made and placed.
pub async fn station(ctx: &mut Ctx, name: &str) -> SkillResult<[i32; 3]> {
    let name = id(name);
    let feet = ctx.feet();
    let lit = format!("minecraft:lit_{}", short(&name));
    // Not one under water (a table set down in a pond: each craft at it drowned the player).
    let known = ctx.scan.nearest(feet, STATION_RANGE, |b| b == "minecraft:crafting_table" || b.ends_with("furnace"), |p| ctx.avoided(p) || under_water(ctx, p));
    if let Some((p, _)) = known.into_iter().find(|(_, b)| *b == name || *b == lit) {
        return Ok(p);
    }
    // One it placed before, a walk off (its home's, the last place it worked): gone back to, not another
    // made. Only one still standing there (the block itself, when its chunk is in view) and not given up on.
    let dimension = ctx.dimension();
    let placed = if short(&name) == "crafting_table" { &ctx.memory.tables } else { &ctx.memory.furnaces };
    let back = placed
        .iter()
        .filter(|p| p.dimension == dimension && crate::scan::dist2(p.at, feet) <= REUSE_RANGE * REUSE_RANGE && !ctx.avoided(p.at) && !under_water(ctx, p.at))
        .filter(|p| ctx.bot.block_name(p.at).is_none_or(|b| b == name || b == lit))
        .min_by_key(|p| crate::scan::dist2(p.at, feet))
        .map(|p| p.at);
    if let Some(p) = back {
        return Ok(p);
    }
    planner::obtain(ctx, &name, 1).await?;
    // Onto dry land first: a station set down in the water is one to drown at.
    if ctx.in_water() {
        to_land(ctx).await?;
    }
    let p = place_near(ctx, &name).await?;
    let place = crate::memory::Place { at: p, dimension: ctx.dimension() };
    if short(&name) == "crafting_table" { ctx.memory.tables.push(place) } else { ctx.memory.furnaces.push(place) }
    Ok(p)
}

/// A station within reach and in sight: walked up to; one that stays hidden (dug round, behind a
/// block) is left for another, placed anew if need be.
pub async fn use_station(ctx: &mut Ctx, name: &str) -> SkillResult<[i32; 3]> {
    for _ in 0..3 {
        let p = station(ctx, name).await?;
        for radius in [3.0, 1.5] {
            if near_and_seen(ctx, p) {
                return Ok(p);
            }
            match ctx.walk(Goal::Near(p, radius)).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
        if near_and_seen(ctx, p) {
            return Ok(p);
        }
        ctx.avoid_for(p, AVOID_TICKS * 4);
    }
    Err(SkillError::NoPath(format!("no {} in reach and sight", short(name))))
}

fn near_and_seen(ctx: &Ctx, p: [i32; 3]) -> bool {
    let eye = ctx.bot.eye_position();
    let d2 = (eye[0] - p[0] as f32 - 0.5).powi(2) + (eye[1] - p[1] as f32 - 0.5).powi(2) + (eye[2] - p[2] as f32 - 0.5).powi(2);
    d2 < 16.0 && FACES.iter().any(|f| ctx.bot.sees_face(p, *f))
}

/// Puts an item in the hand.
pub async fn hold(ctx: &mut Ctx, item: &str) -> SkillResult {
    // Twice: a swap the server refuses (the slot changed under it: an item used up, a bucket
    // filled) is asked again once the inventory has settled.
    for attempt in 0..2 {
        let slot = ctx.bot.find_item(&id(item)).ok_or_else(|| SkillError::NotFound(format!("no {} in the bag", short(item))))?;
        match crate::ctx::bounded(ctx.bot.equip(slot, Destination::Hand)).await {
            Ok(()) => return Ok(()),
            Err(e) if attempt == 0 && !matches!(e, acacia_bot::ActionError::Disconnected) => {
                tracing::debug!(item, error = %e, "hold refused; again");
                ctx.bot.wait_ticks(5).await?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Places a block beside the player; returns where. Any air cell in reach with a solid block to
/// click against will do (the ground under it first); with none, one is dug out.
pub async fn place_near(ctx: &mut Ctx, item: &str) -> SkillResult<[i32; 3]> {
    let (mut candidates_seen, mut first_refusal) = (0usize, None::<String>);
    for attempt in 0..3 {
        hold(ctx, item).await?;
        let feet = ctx.feet();
        let mut cells: Vec<([i32; 3], [i32; 3], Face)> = Vec::new();
        for dx in -2..=2i32 {
            for dz in -2..=2i32 {
                for dy in -1..=2i32 {
                    let cell = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                    // Not where the player stands.
                    // Air, water (a station goes down under water as well; the player stood in it), or what
                    // a placed block replaces (grass, leaf litter, a snow layer).
                    let open = ctx.bot.block_state(cell).is_some_and(|s| s.is_air() || (s.is_liquid() && !s.name.contains("lava"))) || replaceable(ctx, cell);
                    if dx == 0 && dz == 0 && (dy == 0 || dy == 1) || !open {
                        continue;
                    }
                    for face in Face::ALL {
                        // The block clicked is on the other side of the face from the cell.
                        let against = face.adjacent(cell);
                        let against = [2 * cell[0] - against[0], 2 * cell[1] - against[1], 2 * cell[2] - against[2]];
                        let usable = ctx.bot.block_state(against).is_some_and(|s| !acacia_bot::interact::is_interactive(s));
                        // A face the eye sees only (the server takes no click on a hidden one: 33 cells, all
                        // the first 16 a block's underside or back, and "no room").
                        if solid(ctx, against) && usable && ctx.bot.sees_face(against, face) {
                            cells.push((cell, against, face));
                        }
                    }
                }
            }
        }
        cells.sort_by_key(|(cell, _, face)| (dist2(*cell, feet), *face != Face::Up));
        candidates_seen = cells.len();
        for (cell, against, face) in cells.into_iter().take(16) {
            match crate::ctx::bounded(ctx.bot.place_block(against, face)).await {
                Ok(()) => {
                    ctx.wait(2).await?;
                    if ctx.bot.block_name(cell).is_some_and(|b| b == id(item)) {
                        return Ok(cell);
                    }
                    tracing::debug!(?cell, now = ?ctx.bot.block_name(cell), "placed, but the block is not there");
                }
                Err(e) => {
                    tracing::debug!(?cell, %e, "place refused");
                    first_refusal.get_or_insert_with(|| format!("{cell:?}: {e}"));
                }
            }
            ctx.alive()?;
        }
        // No room: dig a cell out beside the feet (a plant or a layer in it broken too).
        let dirs = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        let (dx, dz) = dirs[attempt % 4];
        let cell = [feet[0] + dx, feet[1], feet[2] + dz];
        if !air(ctx, cell) && ctx.bot.block_name(cell).is_some_and(|b| short(b) != "bedrock" && !b.contains("lava") && !b.contains("water")) {
            let _ = dig(ctx, cell).await;
        }
        ctx.wait(2).await?;
    }
    Err(SkillError::Failed(format!(
        "no room to place {} ({candidates_seen} cells; first refused: {})",
        short(item),
        first_refusal.as_deref().unwrap_or("none tried")
    )))
}

/// A block for building (shelters, pillars): the bag's commonest.
pub fn building_block(ctx: &Ctx) -> Option<String> {
    let preferred = ["cobblestone", "cobbled_deepslate", "dirt", "netherrack", "stone", "mud", "end_stone", "andesite", "diorite", "granite", "tuff", "sandstone"];
    preferred.iter().map(|b| id(b)).find(|b| count(&ctx.bot, b) > 0).or_else(|| {
        planner::owned_all(&ctx.bot).into_iter().map(|(n, _)| n).find(|n| short(n).ends_with("_planks") || knowledge::is_log(n))
    })
}

/// Fills one cell with a building block (clicking any solid face beside it).
pub async fn fill(ctx: &mut Ctx, cell: [i32; 3]) -> SkillResult {
    let block = building_block(ctx).ok_or_else(|| SkillError::NotFound("no building block".into()))?;
    hold(ctx, &block).await?;
    for face in Face::ALL {
        let against = face.adjacent(cell);
        let against = [2 * cell[0] - against[0], 2 * cell[1] - against[1], 2 * cell[2] - against[2]];
        if solid(ctx, against) && ctx.bot.block_state(against).is_some_and(|s| !acacia_bot::interact::is_interactive(s)) && crate::ctx::bounded(ctx.bot.place_block(against, face)).await.is_ok() {
            ctx.wait(2).await?;
            if solid(ctx, cell) {
                return Ok(());
            }
        }
    }
    Err(SkillError::Failed(format!("could not fill {cell:?}")))
}

/// The server's bed item (`white_bed`, or `bed` with a colour).
pub fn bed_item(ctx: &Ctx) -> Option<String> {
    let names = ["minecraft:white_bed", "minecraft:bed"];
    names
        .iter()
        .find(|b| count(&ctx.bot, b) > 0)
        .or_else(|| names.iter().find(|b| !ctx.bot.recipes_for(b).is_empty()))
        .or_else(|| names.iter().find(|b| ctx.bot.state().items.id(b).is_some()))
        .map(|b| (*b).to_owned())
}

/// Sleeps the night through in its own bed (placed, slept in, taken back up in the morning), else
/// digs two blocks down, closes the hole over the head and waits for the morning.
pub async fn shelter(ctx: &mut Ctx) -> SkillResult {
    // Down in the mine: out by its staircase first (a walk home from there would dig its own way up).
    match crate::mine::leave(ctx).await {
        Err(e) if matches!(e, SkillError::Died | SkillError::Disconnected) => return Err(e),
        _ => {}
    }
    ctx.sheltering = true;
    // Home near: the night in its bed (or, the bed not to be slept in, inside the house).
    if crate::base::built(ctx, crate::base::Room::Living) && crate::base::near_home(ctx, HOME_NIGHTS) {
        let result = night_at_home(ctx, crate::base::home_bed(ctx)).await;
        ctx.sheltering = false;
        match result {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("night: not at home ({e})")),
            Ok(()) => return Ok(()),
        }
        ctx.sheltering = true;
    }
    let result = match bed_item(ctx).filter(|b| owns(ctx, b)) {
        Some(bed) => match sleep_night(ctx, &bed).await {
            Err(e) if e.fatal() => Err(e),
            Err(e) => {
                ctx.say(&format!("night: no sleep ({e}), digging in"));
                shelter_night(ctx).await
            }
            ok => ok,
        },
        None => shelter_night(ctx).await,
    };
    ctx.sheltering = false;
    result
}

/// How far from home the nights are gone home for.
pub const HOME_NIGHTS: i32 = 96;

/// The night at home: in through the door, into the bed when it takes a sleeper, until the morning; the
/// bed not to be slept in (mobs near), the night waited out inside.
async fn night_at_home(ctx: &mut Ctx, mut bed: Option<[i32; 3]>) -> SkillResult {
    ctx.doing = "home for the night".into();
    let origin = crate::base::origin(ctx).ok_or_else(|| SkillError::NotFound("no home".into()))?;
    // A bed in the bag and none at home (made from a sheep killed for food, after the bed's goal had been
    // put off): set down first, it slept on the floor beside one it carried, nights over.
    if bed.is_none() && bed_item(ctx).is_some_and(|b| count(&ctx.bot, &b) > 0) {
        match Box::pin(crate::base::place_home_bed(ctx)).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => bed = crate::base::home_bed(ctx),
        }
    }
    // By the bed, or (none yet) in the middle of the living room.
    let stand = bed.map_or([origin[0] + 3, origin[1], origin[2] + 4], |b| [b[0], b[1], b[2] - 1]);
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(1200);
    ctx.walk_with(Goal::Near(stand, 1.0), opts).await?;
    for _ in 0..120 {
        if (12_560..23_400).contains(&ctx.time_of_day()) {
            break;
        }
        if let Some(target) = ctx.threat() {
            ctx.fight(target).await?;
        }
        ctx.wait(20).await?;
    }
    // The doorway shut behind the player, and what got in fought out.
    if crate::base::inside(ctx) {
        crate::base::shut(ctx).await?;
        crate::base::patch(ctx).await?;
    }
    for _ in 0..20 {
        let Some(mob) = crate::base::intruder(ctx) else { break };
        ctx.say("night: a mob in the house, fought");
        ctx.fight(mob).await?;
        ctx.wait(1).await?;
    }
    let slept = match bed {
        Some(bed) => crate::ctx::bounded(ctx.bot.sleep(bed)).await.map_err(|e| e.to_string()),
        None => Err("no bed yet".to_owned()),
    };
    match &slept {
        Ok(()) => ctx.say("night: asleep at home"),
        Err(e) => ctx.say(&format!("night: in the house, not asleep ({e})")),
    }
    let mut waited = 0;
    while ctx.time_of_day() >= 12_000 && waited < 12_000 {
        if slept.is_err() {
            // Only what is inside is fought: a creeper out by the wall drew it out of the house to its death.
            if let Some(target) = crate::base::intruder(ctx) {
                ctx.fight(target).await?;
            }
            // A creeper by the wall: to the house's far end from it, out of its blast.
            let me = ctx.me();
            let creeper = ctx.bot.state().entities.iter().find(|e| short(&e.kind) == "creeper" && e.distance_sq(&me) < 6.0 * 6.0).map(|e| e.feet());
            if let (Some(c), Some(o)) = (creeper, crate::base::origin(ctx)) {
                let far_x = if c.x < (o[0] + crate::base::LENGTH / 2) as f32 { o[0] + crate::base::LENGTH - 2 } else { o[0] + 1 };
                let far_z = if c.z < (o[2] + crate::base::WIDTH / 2) as f32 { o[2] + crate::base::WIDTH - 2 } else { o[2] + 1 };
                // Within the rooms that stand.
                let far_x = if crate::base::built(ctx, crate::base::Room::Storage) { far_x } else { far_x.min(o[0] + 5) };
                let _ = ctx.walk_with(Goal::Near([far_x, o[1], far_z], 1.0), crate::ctx::walk_opts()).await;
            }
            // Asleep yet, now the house is clear (the bed refuses with a monster near).
            if let Some(b) = bed
                && crate::base::intruder(ctx).is_none()
                && waited % 400 == 0
                && crate::ctx::bounded(ctx.bot.sleep(b)).await.is_ok()
            {
                ctx.say("night: asleep at home");
                break;
            }
            // Back in, if a fight took the player out.
            if !crate::base::inside(ctx) {
                let _ = ctx.walk_with(Goal::Near(stand, 1.0), crate::ctx::walk_opts()).await;
            }
        }
        ctx.wait(20).await?;
        waited += 20;
    }
    if slept.is_ok() {
        let _ = crate::ctx::bounded(ctx.bot.wake()).await;
    }
    ctx.progress.progressed(ctx.tick());
    crate::base::open_door(ctx).await?;
    ctx.say("morning: up at home");
    Ok(())
}

async fn sleep_night(ctx: &mut Ctx, bed: &str) -> SkillResult {
    // A bed needs two cells: the place skill finds room for the foot, the server the head; the plants and
    // leaf litter round the feet cleared first (the server would not have the head in them).
    let f = ctx.feet();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1), (2, 0), (-2, 0), (0, 2), (0, -2)] {
        let cell = [f[0] + dx, f[1], f[2] + dz];
        if replaceable(ctx, cell) {
            let _ = dig(ctx, cell).await;
        }
    }
    let at = place_bed(ctx, bed).await?;
    ctx.doing = "sleep".into();
    // Come at dusk: the bed takes a sleeper from 12542 of the day to 23459.
    for _ in 0..120 {
        if (12_560..23_400).contains(&ctx.time_of_day()) {
            break;
        }
        ctx.wait(20).await?;
    }
    if !(12_560..23_400).contains(&ctx.time_of_day()) {
        let _ = dig(ctx, at).await;
        let _ = collect(ctx, at).await;
        return Err(SkillError::Failed(format!("not the time for a bed ({})", ctx.time_of_day())));
    }
    let slept = crate::ctx::bounded(ctx.bot.sleep(at)).await;
    if let Err(e) = slept {
        let _ = dig(ctx, at).await;
        let _ = collect(ctx, at).await;
        return Err(SkillError::Failed(format!("sleep: {e}")));
    }
    ctx.say(&format!("night: asleep in a bed at {} {} {}", at[0], at[1], at[2]));
    // Until the morning (the skipped night puts the time back to the day's start): asleep at dusk, the
    // night proper had not begun, and the wait for it ended at once.
    let mut waited = 0;
    while ctx.time_of_day() >= 12_000 && waited < 12_000 {
        ctx.wait(20).await?;
        waited += 20;
    }
    let _ = crate::ctx::bounded(ctx.bot.wake()).await;
    ctx.progress.progressed(ctx.tick());
    ctx.wait(10).await?;
    let _ = dig(ctx, at).await;
    collect(ctx, at).await?;
    ctx.say("morning: up, bed taken");
    Ok(())
}

async fn shelter_night(ctx: &mut Ctx) -> SkillResult {
    // Away from the mobs about first (a respawn at night comes back to them).
    let me = ctx.me();
    let near = ctx.bot.state().entities.nearest(&me, |e| knowledge::is_hostile(&e.kind) && e.distance_sq(&me) < 12.0 * 12.0).map(|e| e.feet());
    if let Some(m) = near {
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(200);
        let away = Goal::Away([m.x as i32, m.y as i32, m.z as i32], 16.0);
        match ctx.walk_with(away, opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    let top = ctx.feet();
    ctx.doing = "shelter for the night".into();
    ctx.say(&format!("night: sheltering at {} {} {}", top[0], top[1], top[2]));
    for depth in 1..=3 {
        let below = [top[0], top[1] - depth, top[2]];
        let under = [top[0], top[1] - depth - 1, top[2]];
        if ctx.bot.block_name(under).is_some_and(|b| b.contains("lava") || b.contains("water")) || !solid(ctx, under) {
            break;
        }
        if solid(ctx, below) {
            match dig(ctx, below).await {
                Err(e) if e.fatal() => return Err(e),
                Err(_) => break,
                Ok(()) => {}
            }
        }
        // The drop falls in with the player: its block closes the hole.
        ctx.wait(10).await?;
        collect(ctx, below).await?;
    }
    let head = [ctx.feet()[0], ctx.feet()[1] + 2, ctx.feet()[2]];
    if !solid(ctx, head) {
        let _ = fill(ctx, head).await;
    }
    let sealed = solid(ctx, head);
    let depth = top[1] - ctx.feet()[1];
    ctx.say(&format!("night: in a hole {depth} deep, {}", if sealed { "sealed" } else { "open" }));
    let mut waited = 0;
    while ctx.is_night() && waited < 12_000 {
        if let Some(target) = ctx.threat() {
            ctx.fight(target).await?;
        }
        ctx.wait(20).await?;
        waited += 20;
    }
    ctx.progress.progressed(ctx.tick());
    if solid(ctx, head) {
        let _ = dig(ctx, head).await;
    }
    ctx.say("morning: out of the shelter");
    Ok(())
}

/// Crafts `n` of an item, at a crafting table when the recipe needs one.
pub async fn craft(ctx: &mut Ctx, item: &str, n: u32, table: bool) -> SkillResult {
    let item = id(item);
    let before = count(&ctx.bot, &item);
    ctx.doing = format!("craft {n} {}", short(&item));
    let at = if table {
        Some(use_station(ctx, "crafting_table").await?)
    } else {
        None
    };
    let first = crate::ctx::bounded(ctx.bot.craft(&item, n, at)).await;
    // Refused by the recipe book (a request the server turned down, a slot it found empty): laid out by
    // hand in the grid once more.
    let first = match first {
        Err(e) if !e.to_string().contains("missing ingredients") && !matches!(e, acacia_bot::ActionError::Disconnected) => {
            tracing::debug!(%e, "recipe-book craft refused; by hand");
            ctx.wait(2).await?;
            crate::ctx::bounded(ctx.bot.craft_with(&item, n, at, acacia_bot::workstation::CraftMode::Grid)).await
        }
        r => r,
    };
    match first {
        Ok(_) => Ok(()),
        Err(e) => {
            // The table given up on a while only when it was the table (out of reach, gone); short of an
            // ingredient, another table would fail the same.
            if let Some(p) = at
                && !e.to_string().contains("missing ingredients")
            {
                ctx.avoid_for(p, 600);
            }
            Err(SkillError::Failed(format!("craft {}: {e}", short(&item))))
        }
    }?;
    if count(&ctx.bot, &item) <= before {
        return Err(SkillError::Failed(format!("crafted no {}", short(&item))));
    }
    if let Some(p) = at {
        take_field_table(ctx, p).await?;
    }
    Ok(())
}

/// A table set down far from home (the home's, or the first one placed, stays where it is): picked up again
/// after use and carried, so one stands at home and no others are left round the world.
async fn take_field_table(ctx: &mut Ctx, p: [i32; 3]) -> SkillResult {
    let dimension = ctx.dimension();
    let anchor = ctx
        .memory
        .home
        .filter(|h| h.dimension == dimension)
        .map(|h| h.at)
        .or_else(|| ctx.memory.tables.iter().find(|t| t.dimension == dimension).map(|t| t.at));
    if anchor.is_none_or(|a| a == p || crate::scan::dist2(a, p) <= REUSE_RANGE * REUSE_RANGE) {
        return Ok(());
    }
    let table = id("crafting_table");
    let held = count(&ctx.bot, &table);
    match dig(ctx, p).await {
        Err(e) if e.fatal() => return Err(e),
        Err(e) => {
            ctx.say(&format!("table at {} {} {} left: {e}", p[0], p[1], p[2]));
            return Ok(());
        }
        Ok(()) => {}
    }
    ctx.memory.tables.retain(|t| t.at != p);
    if count(&ctx.bot, &table) <= held {
        let _ = collect(ctx, p).await;
    }
    Ok(())
}

/// Fuel for `n` smelts from the bag: (item, count).
fn fuel_for(ctx: &Ctx, n: u32) -> Option<(String, u32)> {
    for (fuel, per) in knowledge::FUELS {
        let owned = if fuel == "planks" {
            planner::owned_all(&ctx.bot).into_iter().find(|(name, c)| short(name).ends_with("_planks") && *c as f32 * per >= n as f32).map(|(n, _)| n)
        } else {
            Some(fuel.to_owned()).filter(|f| count(&ctx.bot, f) as f32 * per >= n as f32 || (count(&ctx.bot, f) > 0 && per >= 8.0))
        };
        if let Some(name) = owned {
            let needed = ((n as f32 / per).ceil() as u32).max(1).min(count(&ctx.bot, &name));
            return Some((name, needed));
        }
    }
    None
}

/// Smelts `n` items of `input` (already in the bag) at a furnace.
pub async fn smelt(ctx: &mut Ctx, input: &str, n: u32) -> SkillResult {
    let mut left = n.min(count(&ctx.bot, input));
    if left == 0 {
        return Err(SkillError::NotFound(format!("no {} to smelt", short(input))));
    }
    while left > 0 {
        let batch = left.min(64);
        if fuel_for(ctx, batch).is_none() {
            // Coal if there is some near, else planks.
            if planner::obtain(ctx, "minecraft:coal", batch.div_ceil(8)).await.is_err() {
                let planks = batch.div_ceil(3) * 2;
                crate::planner::obtain_planks(ctx, planks).await?;
            }
        }
        let (fuel, fuel_n) = fuel_for(ctx, batch).ok_or_else(|| SkillError::NotFound("no fuel".into()))?;
        let furnace = use_station(ctx, "furnace").await?;
        ctx.doing = format!("smelt {batch} {} with {fuel_n} {}", short(input), short(&fuel));
        let taken = match crate::ctx::bounded(ctx.bot.smelt(furnace, input, batch as u8, Some((&fuel, fuel_n.min(64) as u8)))).await {
            Ok(t) => t,
            Err(e) => {
                ctx.avoid_for(furnace, AVOID_TICKS);
                return Err(SkillError::from(e));
            }
        };
        ctx.alive()?;
        if taken == 0 {
            return Err(SkillError::Failed(format!("smelted no {}", short(input))));
        }
        left = left.saturating_sub(u32::from(taken));
    }
    Ok(())
}

/// Hunts mobs for an item.
/// The colour (wool's data value, a sheep's colour) of a wool item: white 0 to black 15.
fn wool_colour(item: &str) -> Option<i8> {
    const COLOURS: [&str; 16] = [
        "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
    ];
    let colour = short(item).strip_suffix("_wool")?;
    COLOURS.iter().position(|c| *c == colour).map(|i| i as i8)
}

pub async fn hunt(ctx: &mut Ctx, mobs: &[&str], item: &str, n: u32) -> SkillResult {
    let item = id(item);
    let start = count(&ctx.bot, &item);
    let mut explored = 0;
    let mut kills = 0;
    let mut turn_tick = u64::MAX;
    while count(&ctx.bot, &item) < start + n {
        // A tick a turn at least: an enderman gone (teleported) before the walk or the blow made a turn
        // that took none, and the loop spun on the bot's thread with the game standing still.
        if ctx.tick() == turn_tick {
            ctx.step().await?;
        }
        turn_tick = ctx.tick();
        ctx.alive()?;
        let me = ctx.me();
        // Wool of a colour from a sheep of that colour (a sheep drops its own).
        let colour = wool_colour(&item);
        let target = ctx
            .bot
            .state()
            .entities
            .nearest(&me, |e| mobs.contains(&e.kind.as_str()) && e.distance_sq(&me) < 80.0 * 80.0 && !ctx.is_left_alone(e.runtime_id) && colour.is_none_or(|c| e.metadata.color() == c))
            .map(|e| (e.runtime_id, e.feet()));
        let Some((target, at)) = target else {
            // None in sight: a widening spiral out for them (sheep, cows are found in herds a few hundred
            // blocks off), its place kept from try to try.
            explored += 1;
            let what = mobs.iter().map(|m| short(m)).collect::<Vec<_>>().join(" or ");
            let mobs_owned: Vec<String> = mobs.iter().map(|m| (*m).to_owned()).collect();
            // (Of the wool's colour too: a black sheep in sight is no white wool, and with it counted as
            // found every leg ended at once, twenty-four in as many ticks.)
            let seen = move |ctx: &Ctx| {
                let me = ctx.me();
                ctx.bot
                    .state()
                    .entities
                    .nearest(&me, |e| {
                        mobs_owned.iter().any(|m| *m == e.kind)
                            && e.distance_sq(&me) < 80.0 * 80.0
                            && colour.is_none_or(|c| e.metadata.color() == c)
                            // (Nor one the hunt gave up on: seen, it ended every leg at once.)
                            && !ctx.is_left_alone(e.runtime_id)
                    })
                    .is_some()
            };
            crate::nether::search_leg(ctx, &what, seen).await?;
            continue;
        };
        if explored > 0 {
            ctx.memory.searches.remove(&mobs.iter().map(|m| short(m)).collect::<Vec<_>>().join(" or "));
            explored = 0;
        }
        ctx.doing = format!("hunt {} for {}", short(mobs[0]), short(&item));
        let goal = Goal::Near([at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32], 2.5);
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(200);
        match ctx.walk_with(goal, opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        // An enderman out of reach (over lava, up a ledge): stared at, it comes for the player (its look
        // is what angers it, without a pumpkin worn), and is fought where it comes.
        if mobs.contains(&"minecraft:enderman") && ctx.entity(target).is_some_and(|e| e.distance_sq(&ctx.me()) > 4.0 * 4.0) {
            ctx.doing = "stare down an enderman".into();
            for _ in 0..60 {
                let Some(e) = ctx.entity(target) else { break };
                if e.distance_sq(&ctx.me()) < 3.0 * 3.0 {
                    break;
                }
                let head = [e.position.x, e.position.y + 2.55, e.position.z];
                let _ = crate::ctx::bounded(ctx.bot.look_at(head)).await;
                ctx.step().await?;
            }
        }
        let last = ctx.entity(target).map(|e| e.feet());
        ctx.fight(target).await?;
        if ctx.entity(target).is_none() {
            kills += 1;
            if let Some(p) = last {
                collect(ctx, [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32]).await?;
            }
        }
        if kills > n * 4 + 8 {
            return Err(SkillError::Failed(format!("{kills} kills and still short of {}", short(&item))));
        }
    }
    Ok(())
}

/// Shears sheep (of a wool's colour) for `n` more of that wool: each sheep sheared once, its wool picked
/// up; the sheep lives on and grows it again.
pub async fn shear(ctx: &mut Ctx, item: &str, n: u32) -> SkillResult {
    use acacia_client::proto::types::MetadataFlags1;
    let item = id(item);
    let colour = wool_colour(&item);
    let start = count(&ctx.bot, &item);
    let mut tries = 0;
    while count(&ctx.bot, &item) < start + n {
        tries += 1;
        if tries > n * 3 + 6 {
            return Err(SkillError::Failed(format!("sheared {} of {n} {}", count(&ctx.bot, &item) - start, short(&item))));
        }
        ctx.alive()?;
        let me = ctx.me();
        let target = ctx
            .bot
            .state()
            .entities
            .nearest(&me, |e| {
                short(&e.kind) == "sheep"
                    && e.distance_sq(&me) < 64.0 * 64.0
                    && !ctx.is_left_alone(e.runtime_id)
                    && !e.metadata.flags().contains(MetadataFlags1::SHEARED)
                    && !e.metadata.flags().contains(MetadataFlags1::BABY)
                    && colour.is_none_or(|c| e.metadata.color() == c)
            })
            .map(|e| (e.runtime_id, e.feet()));
        let Some((target, at)) = target else {
            return Err(SkillError::NotFound(format!("no sheep to shear for {}", short(&item))));
        };
        if count(&ctx.bot, "minecraft:shears") == 0 {
            planner::obtain(ctx, "minecraft:shears", 1).await?;
        }
        ctx.doing = format!("shear a sheep for {}", short(&item));
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(200);
        match ctx.walk_with(Goal::Near([at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32], 2.0), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        hold(ctx, "minecraft:shears").await?;
        match crate::ctx::bounded(ctx.bot.interact_entity(target)).await {
            Ok(()) => {
                ctx.wait(6).await?;
                let p = ctx.entity(target).map(|e| e.feet()).unwrap_or(at);
                collect(ctx, [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32]).await?;
            }
            Err(e) => tracing::debug!(target, %e, "shearing refused"),
        }
        // Sheared or not, this one is done with (the flag may come late).
        ctx.leave_alone(target);
    }
    Ok(())
}

/// Eats the best food in the bag now (the bow or a fight may keep the automatic eating off).
pub async fn eat(ctx: &mut Ctx) -> SkillResult {
    if ctx.bot.state().player.hunger >= 20.0 && !(ctx.bot.state().player.health < 10.0 && count(&ctx.bot, "golden_apple") > 0) {
        return Ok(());
    }
    let best = planner::owned_all(&ctx.bot).into_iter().filter(|(n, _)| knowledge::food_points(n) > 0 && knowledge::cooked_of(n).is_none()).max_by_key(|(n, _)| knowledge::food_points(n));
    // Badly hurt: a golden apple first (its absorption and regeneration).
    let urgent = ctx.bot.state().player.health < 10.0 && count(&ctx.bot, "golden_apple") > 0;
    let best = if urgent { Some(("minecraft:golden_apple".to_owned(), 1)) } else { best };
    let Some((food, _)) = best else { return Ok(()) };
    // Gone from the bag meanwhile (eaten, dropped at a death): no food this time, no failure.
    if hold(ctx, &food).await.is_err() {
        return Ok(());
    }
    let _ = crate::ctx::bounded(ctx.bot.consume()).await;
    ctx.alive()
}

/// Holds the best tool of a kind, if any.
pub async fn equip_best(ctx: &mut Ctx, kind: &str) {
    let best = planner::owned_all(&ctx.bot).into_iter().filter_map(|(n, _)| knowledge::tool(&n).filter(|(k, _)| *k == kind).map(|(_, t)| (t, n))).max();
    if let Some((_, name)) = best
        && ctx.bot.state().held_item().network_id != ctx.bot.state().items.id(&name).unwrap_or(-1)
    {
        let _ = hold(ctx, &name).await;
    }
}

/// Wears the best armor and a shield the bag has.
pub async fn equip_armor(ctx: &mut Ctx) -> SkillResult {
    let dest = [Destination::Head, Destination::Chest, Destination::Legs, Destination::Feet];
    for slot in 0..4 {
        let state = ctx.bot.state();
        // A worn pumpkin stays (the endermen's look); it is no armor.
        if state.inventory.armor.get(slot).and_then(|s| state.item_name(s)) == Some("minecraft:carved_pumpkin") {
            continue;
        }
        // By tier, then by how enchanted.
        let rank = |s: &acacia_bot::state::ItemStack| state.item_name(s).and_then(knowledge::armor).filter(|(at, _)| *at == slot).map(|(_, t)| (t, s.enchantments().iter().map(|(_, l)| *l as i32).sum::<i32>()));
        let worn = state.inventory.armor.get(slot).and_then(rank).unwrap_or((0, 0));
        let best = state.inventory.main.iter().enumerate().filter_map(|(i, s)| rank(s).filter(|r| *r > worn).map(|r| (r, i))).max();
        if let Some((_, i)) = best {
            let from = acacia_bot::items::SlotRef::Main(i as u8);
            crate::ctx::bounded(ctx.bot.equip(from, dest[slot])).await?;
            ctx.wait(2).await?;
        }
    }
    let offhand = ctx.bot.state().item_name(&ctx.bot.state().inventory.offhand).map(str::to_owned);
    if offhand.as_deref() != Some("minecraft:shield")
        && let Some(from) = ctx.bot.find_item("minecraft:shield")
    {
        crate::ctx::bounded(ctx.bot.equip(from, Destination::OffHand)).await?;
    }
    Ok(())
}

/// Whether the player owns (carries or wears) at least one of an item.
pub fn owns(ctx: &Ctx, item: &str) -> bool {
    count(&ctx.bot, item) > 0
}

/// Whether a log is about (for the status of the wood milestone).
pub fn knows_logs(ctx: &Ctx) -> bool {
    !ctx.scan.nearest(ctx.feet(), MINE_RANGE, is_log, |_| false).is_empty()
}

/// The armor worn and the best sword, each with its enchantments (`protection 4`), for the log.
pub fn gear_line(ctx: &Ctx) -> String {
    let state = ctx.bot.state();
    let describe = |stack: &acacia_bot::state::ItemStack| -> Option<String> {
        let name = short(state.item_name(stack)?).to_owned();
        let enchants: Vec<String> = stack
            .enchantments()
            .iter()
            .map(|(id, lvl)| format!("{} {lvl}", knowledge::enchantment_name(*id)))
            .collect();
        Some(if enchants.is_empty() { name } else { format!("{name} ({})", enchants.join(", ")) })
    };
    let mut parts: Vec<String> = state.inventory.armor.iter().filter_map(describe).collect();
    if let Some(sword) = state.inventory.main.iter().filter(|s| state.item_name(s).is_some_and(|n| n.ends_with("_sword"))).max_by_key(|s| s.enchantments().len()) {
        parts.extend(describe(sword));
    }
    if parts.is_empty() { "nothing".into() } else { parts.join(", ") }
}

/// Gear an enchanting table is worth using on: armor and swords (and the bow).
fn enchantable(name: &str) -> bool {
    knowledge::armor(name).is_some() || name.ends_with("_sword") || name == "minecraft:bow"
}

/// The first main-inventory slot holding `name` with no enchantment yet.
fn plain_slot(ctx: &Ctx, name: &str) -> Option<u8> {
    let state = ctx.bot.state();
    state.inventory.main.iter().position(|s| !s.is_empty() && state.item_name(s) == Some(name) && s.enchantments().is_empty()).map(|i| i as u8)
}

/// Enchants the plain armor and weapons in the bag at an enchanting table: the one placed before
/// near here, else the bag's own set down with bookshelves round it (the ring two blocks out, a
/// block of air between); each piece with the best option its levels and lapis allow. Then the best
/// armor is put on.
pub async fn enchant_gear(ctx: &mut Ctx) -> SkillResult {
    let lapis = |ctx: &Ctx| count(&ctx.bot, "lapis_lazuli");
    let todo: Vec<String> = {
        let state = ctx.bot.state();
        let mut names: Vec<String> = state
            .inventory
            .main
            .iter()
            .filter(|s| !s.is_empty() && s.enchantments().is_empty())
            .filter_map(|s| state.item_name(s).filter(|n| enchantable(n)).map(str::to_owned))
            .collect();
        names.sort();
        names.dedup();
        names
    };
    if todo.is_empty() || lapis(ctx) == 0 || ctx.bot.state().player.xp_level < 1 {
        return Ok(());
    }
    let feet = ctx.feet();
    // One placed before near here (the index keeps no tables of this kind: the blocks themselves).
    let mut placed = None;
    'look: for r in 0..=10i32 {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs().max(dz.abs()) != r {
                    continue;
                }
                for dy in -3..=3 {
                    let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                    if ctx.bot.block_name(p).is_some_and(|b| b == "minecraft:enchanting_table") {
                        placed = Some(p);
                        break 'look;
                    }
                }
            }
        }
    }
    let table = match placed {
        Some(p) => p,
        None => {
            if count(&ctx.bot, "enchanting_table") == 0 {
                return Ok(());
            }
            // Cramped here (trees, a slope): a few blocks on and again.
            let mut table = None;
            for attempt in 0..3 {
                match place_near(ctx, "enchanting_table").await {
                    Ok(p) => {
                        table = Some(p);
                        break;
                    }
                    Err(e) if e.fatal() || attempt == 2 => return Err(e),
                    Err(_) => {
                        let here = ctx.feet();
                        let mut opts = crate::ctx::walk_opts();
                        opts.give_up_ticks = Some(200);
                        match ctx.walk_with(Goal::Away(here, 6.0 + 4.0 * attempt as f32), opts).await {
                            Err(e) if e.fatal() => return Err(e),
                            _ => {}
                        }
                    }
                }
            }
            let Some(table) = table else { return Ok(()) };
            ctx.scan.poll(&ctx.bot);
            let mut shelves = 0;
            'ring: for dy in [0, 1] {
                for dx in -2..=2i32 {
                    for dz in -2..=2i32 {
                        if dx.abs().max(dz.abs()) != 2 || count(&ctx.bot, "bookshelf") == 0 || shelves >= 15 {
                            if shelves >= 15 || count(&ctx.bot, "bookshelf") == 0 {
                                break 'ring;
                            }
                            continue;
                        }
                        let cell = [table[0] + dx, table[1] + dy, table[2] + dz];
                        // The cell between it and the table must stay air.
                        let between = [table[0] + dx.signum(), table[1] + dy, table[2] + dz.signum()];
                        // Ground in the way is dug out (a shelf counts only with air between it and
                        // the table).
                        if solid(ctx, between) && !ctx.bot.block_name(between).is_some_and(|b| b.ends_with("enchanting_table")) {
                            let _ = dig(ctx, between).await;
                        }
                        if solid(ctx, cell) && !ctx.bot.block_name(cell).is_some_and(|b| b.ends_with("bookshelf")) {
                            let _ = dig(ctx, cell).await;
                        }
                        if !air(ctx, cell) || !air(ctx, between) {
                            continue;
                        }
                        if crate::nether::place_at(ctx, "bookshelf", cell).await.is_ok() && ctx.bot.block_name(cell).is_some_and(|b| b.ends_with("bookshelf")) {
                            shelves += 1;
                        }
                    }
                }
            }
            ctx.say(&format!("enchanting table at {} {} {} with {shelves} bookshelves", table[0], table[1], table[2]));
            table
        }
    };
    ctx.doing = "enchant gear".into();
    // At the table (one placed before may be some blocks off).
    if crate::scan::dist2(ctx.feet(), table) > 9 {
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(300);
        match ctx.walk_with(Goal::Near(table, 2.0), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    let mut done = Vec::new();
    for name in todo {
        let Some(slot) = plain_slot(ctx, &name) else { continue };
        let mut result = None;
        for option in (0..3usize).rev() {
            if lapis(ctx) < option as u32 + 1 || ctx.bot.state().player.xp_level < option as i32 + 1 {
                continue;
            }
            match crate::ctx::bounded(ctx.bot.enchant(table, acacia_bot::items::SlotRef::Main(slot), option)).await {
                Ok(()) => {
                    result = Some(option);
                    break;
                }
                Err(e) => tracing::debug!(item = %name, option, error = %e, "enchant option refused"),
            }
            ctx.wait(2).await?;
        }
        if let Some(option) = result {
            done.push(format!("{} (option {})", short(&name), option + 1));
        }
        ctx.wait(2).await?;
    }
    equip_armor(ctx).await?;
    ctx.say(&format!("enchanted: {}; worn: {}", if done.is_empty() { "nothing".into() } else { done.join(", ") }, gear_line(ctx)));
    Ok(())
}

/// A tunnel two high from here straight towards (x, z), at most `max` blocks of it: the way through
/// ground a walk cannot cross (the nether's lava seas and cliffs). Lava beside a cell is sealed
/// with a block before the cell is opened; a fall is filled. Returns how far it got.
pub async fn tunnel_toward(ctx: &mut Ctx, x: i32, z: i32, max: i32, stop: impl Fn(&Ctx) -> bool) -> SkillResult<i32> {
    // In the nether, under its roof's lava pockets (and well over its lava sea).
    if ctx.dimension() == 1 && ctx.feet()[1] > 90 {
        // Lava under the shaft stops it short: the tunnel goes from where it got to (each cell's lava is
        // sealed off anyway).
        match dig_down(ctx, 75).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("tunnel: not down to 75 ({e}); from here")),
            Ok(()) => {}
        }
    }
    // Lava ahead ends a straight tunnel: round it, four blocks aside (one way, then the other), and on
    // towards the goal from there; three times at most.
    let mut total = 0;
    for detour in 0..=3 {
        let (done, lava) = straight_tunnel(ctx, x, z, max - total, &stop).await?;
        total += done;
        if !lava || detour == 3 || total >= max {
            break;
        }
        let here = ctx.feet();
        let (dx, dz) = ((x - here[0]) as f32, (z - here[2]) as f32);
        let len = dx.hypot(dz).max(1.0);
        let side = if detour % 2 == 0 { 1.0 } else { -1.0 };
        let (sx, sz) = (here[0] + (-dz / len * 4.0 * side).round() as i32, here[2] + (dx / len * 4.0 * side).round() as i32);
        ctx.say(&format!("tunnel: lava ahead at {} {} {}; round it by {sx} {sz}", here[0], here[1], here[2]));
        let (aside, _) = straight_tunnel(ctx, sx, sz, 6, &stop).await?;
        total += aside;
    }
    Ok(total)
}

/// One straight tunnel (see [`tunnel_toward`]); how far it got, and whether lava ended it.
async fn straight_tunnel(ctx: &mut Ctx, x: i32, z: i32, max: i32, stop: &dyn Fn(&Ctx) -> bool) -> SkillResult<(i32, bool)> {
    let start = ctx.feet();
    let (dx, dz) = ((x - start[0]) as f32, (z - start[2]) as f32);
    let len = dx.hypot(dz).max(1.0);
    let (ux, uz) = (dx / len, dz / len);
    let y = start[1];
    let mut prev = start;
    let mut done = 0;
    for i in 1..=max.min(len as i32) {
        ctx.alive()?;
        let cell = [start[0] + (ux * i as f32).round() as i32, y, start[2] + (uz * i as f32).round() as i32];
        if cell == prev {
            continue;
        }
        // What it tunnels for found on the way: no further.
        if i % 16 == 0 && stop(ctx) {
            return Ok((done, false));
        }
        ctx.doing = format!("tunnel towards {x} {z} ({i}/{max})");
        // One axis at a time: a diagonal step between two dug cells is no way through.
        let steps = if cell[0] != prev[0] && cell[2] != prev[2] { vec![[cell[0], y, prev[2]], cell] } else { vec![cell] };
        for step in steps {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(100);
            if let Err(e) = open_tunnel_cell(ctx, step).await {
                if e.fatal() {
                    return Err(e);
                }
                ctx.say(&format!("tunnel stopped at {step:?}: {e}"));
                return Ok((done, e.to_string().contains("lava")));
            }
            match ctx.walk_with(Goal::Block(step), opts).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => {
                    // The step not taken: lava come into it is blocked up before it flows to the player.
                    let lava = seal_lava(ctx, step).await;
                    ctx.say(&format!("tunnel stopped at {step:?}: {e}"));
                    return Ok((done, lava));
                }
                Ok(()) => {}
            }
        }
        prev = cell;
        done = i;
    }
    Ok((done, false))
}

/// A tunnel cell two high opened: lava beside it sealed first, its floor filled if it would drop.
async fn open_tunnel_cell(ctx: &mut Ctx, cell: [i32; 3]) -> SkillResult {
    let lava = |ctx: &Ctx, p: [i32; 3]| ctx.bot.block_name(p).is_some_and(|b| b.contains("lava"));
    // The upper cell first: the eye looks at the lower one through it.
    for c in [[cell[0], cell[1] + 1, cell[2]], cell] {
        for n in [[c[0] + 1, c[1], c[2]], [c[0] - 1, c[1], c[2]], [c[0], c[1], c[2] + 1], [c[0], c[1], c[2] - 1], [c[0], c[1] + 1, c[2]]] {
            if lava(ctx, n) {
                let _ = fill(ctx, n).await;
            }
        }
        if lava(ctx, c) {
            let _ = fill(ctx, c).await;
        }
        if solid(ctx, c) {
            dig(ctx, c).await?;
        }
        // Lava come in from further off once the cell was open: filled before the step into it.
        if lava(ctx, c) {
            let _ = fill(ctx, c).await;
            let _ = dig(ctx, c).await;
        }
    }
    let floor = [cell[0], cell[1] - 1, cell[2]];
    if !solid(ctx, floor) {
        let _ = fill(ctx, floor).await;
    }
    // Still lava in the cell or over it (the fill refused, or more came): sealed, and no step into it.
    if seal_lava(ctx, cell).await {
        return Err(SkillError::NoPath(format!("lava in the tunnel at {cell:?}")));
    }
    Ok(())
}

/// Lava in a tunnel cell (feet or head) blocked up; whether there was any. The player's way back stays
/// open, and the flow does not reach it.
async fn seal_lava(ctx: &mut Ctx, cell: [i32; 3]) -> bool {
    let lava = |ctx: &Ctx, p: [i32; 3]| ctx.bot.block_name(p).is_some_and(|b| b.contains("lava"));
    let cells = [cell, [cell[0], cell[1] + 1, cell[2]]];
    let mut any = false;
    for c in cells {
        if lava(ctx, c) {
            any = true;
            let _ = fill(ctx, c).await;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    #[test]
    fn wool_colours_are_the_sheep_s() {
        assert_eq!(super::wool_colour("minecraft:white_wool"), Some(0));
        assert_eq!(super::wool_colour("minecraft:light_gray_wool"), Some(8));
        assert_eq!(super::wool_colour("minecraft:black_wool"), Some(15));
        assert_eq!(super::wool_colour("minecraft:beef"), None);
    }
}

/// A step out by hand, no pathfinder: into an open cell beside the feet (feet and head clear, ground
/// under or a step up), facing it and walking (jumping a step up) for a second. For when every walk
/// finds no way out of a spot that plainly has one. Returns whether the player moved off its cell.
pub async fn nudge(ctx: &mut Ctx) -> SkillResult<bool> {
    let f = ctx.feet();
    // (A snow layer, grass, leaf litter count as open: they are walked through or onto.)
    let clear = |ctx: &Ctx, p: [i32; 3]| !solid(ctx, p) || replaceable(ctx, p);
    let open = |ctx: &Ctx, p: [i32; 3]| clear(ctx, p) && clear(ctx, [p[0], p[1] + 1, p[2]]) && !ctx.bot.block_name(p).is_some_and(|b| b.contains("lava"));
    let mut way = None;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let side = [f[0] + dx, f[1], f[2] + dz];
        let up = [side[0], side[1] + 1, side[2]];
        if open(ctx, side) && solid(ctx, [side[0], side[1] - 1, side[2]]) {
            way = Some((side, false));
            break;
        }
        // Off a vine or a ledge: open beside, with ground a short drop under it (four at most).
        if open(ctx, side) && (2..=5).any(|d| solid(ctx, [side[0], side[1] - d, side[2]])) && !(1..=5).any(|d| ctx.bot.block_name([side[0], side[1] - d, side[2]]).is_some_and(|b| b.contains("lava"))) {
            way = way.or(Some((side, false)));
        }
        if solid(ctx, side) && !replaceable(ctx, side) && open(ctx, up) && clear(ctx, [f[0], f[1] + 2, f[2]]) {
            way = way.or(Some((up, true)));
        }
    }
    let Some((to, jump)) = way else { return Ok(false) };
    ctx.say(&format!("stepping out by hand to {} {} {}", to[0], to[1], to[2]));
    let target = [to[0] as f32 + 0.5, ctx.bot.eye_position()[1], to[2] as f32 + 0.5];
    for _ in 0..20 {
        let _ = crate::ctx::bounded(ctx.bot.look_at(target)).await;
        if let Some(c) = ctx.bot.controls() {
            c.forward = 1.0;
            c.jump = jump;
        }
        ctx.step().await?;
        if ctx.feet() != f {
            break;
        }
    }
    if let Some(c) = ctx.bot.controls() {
        c.forward = 0.0;
        c.jump = false;
    }
    Ok(ctx.feet() != f)
}

/// Out of the water onto the nearest land within 12 (a cell with ground under it, feet and head dry).
pub async fn to_land(ctx: &mut Ctx) -> SkillResult {
    let f = ctx.feet();
    let wet = |ctx: &Ctx, p: [i32; 3]| ctx.bot.block_name(p).is_some_and(|b| b.contains("water"));
    let mut best: Option<([i32; 3], i32)> = None;
    for dx in -12..=12 {
        for dz in -12..=12 {
            for dy in -2..=3 {
                let p = [f[0] + dx, f[1] + dy, f[2] + dz];
                let ground = [p[0], p[1] - 1, p[2]];
                let head = [p[0], p[1] + 1, p[2]];
                if solid(ctx, ground) && !wet(ctx, ground) && air(ctx, p) && air(ctx, head) {
                    let d = dist2(p, f);
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some((p, d));
                    }
                }
            }
        }
    }
    let Some((land, _)) = best else { return Ok(()) };
    ctx.doing = format!("out of the water to {} {} {}", land[0], land[1], land[2]);
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(400);
    match ctx.walk_with(Goal::Block(land), opts).await {
        Err(e) if e.fatal() => Err(e),
        _ => Ok(()),
    }
}

/// Things left in the screen's slots (the cursor, a crafting grid's cells: a craft whose call never came
/// back) put back in the bag. They count as owned there but cannot be held: a stone pickaxe on the cursor
/// had the iron mined with a wooden one, and nothing dropped.
pub async fn reclaim_ui(ctx: &mut Ctx) -> SkillResult {
    let stuck = ctx.bot.state().inventory.ui.iter().any(|s| !s.is_empty());
    if !stuck {
        return Ok(());
    }
    let cursor = ctx.bot.state().inventory.ui.first().is_some_and(|s| !s.is_empty());
    if cursor
        && let Some(free) = ctx.bot.state().inventory.main.iter().position(|s| s.is_empty())
    {
        let _ = crate::ctx::bounded(ctx.bot.click_slot(acacia_bot::items::SlotRef::Main(free as u8), acacia_bot::items::Click::Left)).await;
    }
    let _ = crate::ctx::bounded(ctx.bot.take_back_ui()).await;
    let left = ctx.bot.state().inventory.ui.iter().filter(|s| !s.is_empty()).count();
    let tick = ctx.tick();
    ctx.log.collapsed(tick, "reclaim", &format!("screen slots put back in the bag ({left} left)"));
    Ok(())
}
