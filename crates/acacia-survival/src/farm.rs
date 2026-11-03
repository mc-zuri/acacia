//! Farms by the house, for food that grows back: a wheat field round a water source (sugar cane on the
//! four cells beside the water, for paper), harvested when ripe and sown again; and the animals near home
//! bred with wheat.
//!
//! The field lies south of the house (z from the house's +10), its north-west corner at the house's x,
//! its soil at the floor's level less one:
//!
//! ```text
//!   s s s s s s s s s      s farmland (wheat)
//!   s s s s s s s s s      c sugar cane (on dirt)
//!   s s s s c s s s s      w water
//!   s s s c w c s s s
//!   s s s s c s s s s
//! ```

use acacia_bot::interact::Face;
use acacia_bot::pathfind::Goal;

use crate::base;
use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::short;
use crate::planner::{self, count};
use crate::skills::{self, air, collect, dig, hold, solid};

/// The field's side.
pub const FIELD: i32 = 9;
/// Ticks between harvests.
pub const HARVEST_EVERY: u64 = 6000;
/// Ticks between breedings (an animal bred waits five minutes).
pub const BREED_EVERY: u64 = 6000;

/// The field's north-west corner, at the soil's level.
fn corner(origin: [i32; 3]) -> [i32; 3] {
    [origin[0], origin[1] - 1, origin[2] + base::WIDTH + 1]
}

/// The water at the field's middle.
pub fn water(origin: [i32; 3]) -> [i32; 3] {
    let c = corner(origin);
    [c[0] + FIELD / 2, c[1], c[2] + FIELD / 2]
}

/// The cane cells beside the water.
pub fn cane(origin: [i32; 3]) -> [[i32; 3]; 4] {
    let w = water(origin);
    [[w[0] + 1, w[1], w[2]], [w[0] - 1, w[1], w[2]], [w[0], w[1], w[2] + 1], [w[0], w[1], w[2] - 1]]
}

/// The farmland cells.
pub fn soil(origin: [i32; 3]) -> Vec<[i32; 3]> {
    let c = corner(origin);
    let w = water(origin);
    let canes = cane(origin);
    let mut out = Vec::new();
    for x in 0..FIELD {
        for z in 0..FIELD {
            let p = [c[0] + x, c[1], c[2] + z];
            if p != w && !canes.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

fn is_dirt(name: &str) -> bool {
    matches!(short(name), "dirt" | "grass_block" | "grass" | "farmland" | "coarse_dirt" | "podzol" | "dirt_with_roots" | "rooted_dirt")
}

/// Whether the field is made (its water and soil remembered).
pub fn has_field(ctx: &Ctx) -> bool {
    ctx.memory.base.as_ref().is_some_and(|b| b.farm.is_some())
}

/// Water to make the field with: a bucket of it, or a bucket and water a short walk off (a search for
/// water across the hills took a day for a field that can wait).
pub fn can_water(ctx: &Ctx) -> bool {
    if count(&ctx.bot, "minecraft:water_bucket") > 0 {
        return true;
    }
    if count(&ctx.bot, "minecraft:bucket") == 0 {
        return false;
    }
    let f = ctx.feet();
    (-24..=24).step_by(2).any(|dx: i32| {
        (-24..=24).step_by(2).any(|dz: i32| (-6..=6).any(|dy| ctx.bot.block_name([f[0] + dx, f[1] + dy, f[2] + dz]).is_some_and(|b| short(b) == "water")))
    })
}

/// Seeds: grass broken near until there are `n` (a few each, by chance).
async fn seeds(ctx: &mut Ctx, n: u32) -> SkillResult {
    for _ in 0..40 {
        if count(&ctx.bot, "minecraft:wheat_seeds") >= n {
            return Ok(());
        }
        let feet = ctx.feet();
        let mut grass = Vec::new();
        for dx in -12..=12 {
            for dz in -12..=12 {
                for dy in -3..=3 {
                    let p = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                    if ctx.bot.block_name(p).is_some_and(|b| matches!(short(b), "short_grass" | "tall_grass" | "grass" | "fern")) && !ctx.avoided(p) {
                        grass.push(p);
                    }
                }
            }
        }
        grass.sort_by_key(|p| crate::scan::dist2(*p, feet));
        let Some(&p) = grass.first() else {
            // None about: a walk off, and look again.
            skills::explore(ctx).await?;
            continue;
        };
        ctx.avoid_for(p, 2400);
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(200);
        match ctx.walk_with(Goal::Near(p, 3.0), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        match dig(ctx, p).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        collect(ctx, p).await?;
    }
    if count(&ctx.bot, "minecraft:wheat_seeds") > 0 { Ok(()) } else { Err(SkillError::NotFound("no wheat seeds from the grass about".into())) }
}

/// Uses the held item on the top of a block, walked up to.
async fn use_on_top(ctx: &mut Ctx, p: [i32; 3]) -> SkillResult {
    let eye = ctx.bot.eye_position();
    let d2 = (eye[0] - p[0] as f32 - 0.5).powi(2) + (eye[1] - p[1] as f32 - 1.0).powi(2) + (eye[2] - p[2] as f32 - 0.5).powi(2);
    if d2 > 3.5 * 3.5 {
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(300);
        match ctx.walk_with(Goal::Near([p[0], p[1] + 1, p[2]], 2.5), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
    }
    crate::ctx::bounded(ctx.bot.use_item_on_block(p, Face::Up)).await?;
    ctx.wait(2).await
}

/// Makes the field: the ground levelled to dirt, the water poured in its middle, the soil tilled and sown,
/// cane set beside the water when there is some.
pub async fn make_field(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = base::origin(ctx) else { return Err(SkillError::NotFound("no home for a field".into())) };
    ctx.doing = "make the wheat field".into();
    let w = water(origin);
    let mut cells = soil(origin);
    cells.extend(cane(origin));
    // Levelled: nothing over the soil, dirt in it.
    for &p in &cells {
        ctx.alive()?;
        for dy in [2, 1] {
            let up = [p[0], p[1] + dy, p[2]];
            if !air(ctx, up) && !ctx.bot.block_name(up).is_some_and(|b| short(b) == "wheat") {
                let _ = dig(ctx, up).await;
            }
        }
        if ctx.bot.block_name(p).is_some_and(is_dirt) {
            continue;
        }
        if solid(ctx, p) {
            let _ = dig(ctx, p).await;
        }
        if count(&ctx.bot, "minecraft:dirt") == 0 {
            planner::obtain(ctx, "minecraft:dirt", 16).await?;
        }
        let _ = base::put_block_at(ctx, p, "minecraft:dirt").await;
    }
    // The water.
    if !ctx.bot.block_name(w).is_some_and(|b| b.contains("water")) {
        if count(&ctx.bot, "minecraft:water_bucket") == 0 {
            planner::obtain(ctx, "minecraft:water_bucket", 1).await?;
        }
        if !air(ctx, w) {
            dig(ctx, w).await?;
        }
        let below = [w[0], w[1] - 1, w[2]];
        if !solid(ctx, below) {
            let _ = base::put_block_at(ctx, below, "minecraft:dirt").await;
        }
        hold(ctx, "minecraft:water_bucket").await?;
        use_on_top(ctx, below).await?;
        if !ctx.bot.block_name(w).is_some_and(|b| b.contains("water")) {
            return Err(SkillError::Failed(format!("no water in the field at {w:?}")));
        }
    }
    // Tilled and sown.
    let hoe = if crate::planner::best_tier(&ctx.bot, "hoe").is_some() {
        None
    } else {
        Some(planner::obtain(ctx, "minecraft:stone_hoe", 1).await)
    };
    if let Some(Err(e)) = hoe {
        if e.fatal() {
            return Err(e);
        }
        planner::obtain(ctx, "minecraft:wooden_hoe", 1).await?;
    }
    let soil = soil(origin);
    seeds(ctx, soil.len() as u32 / 2).await?;
    sow(ctx, &soil).await?;
    if let Some(b) = ctx.memory.base.as_mut() {
        b.farm = Some(w);
    }
    ctx.say(&format!("wheat field made at {} {} {}", w[0], w[1], w[2]));
    // Cane, where some is found near (it is for books: not needed to have the field).
    let _ = plant_cane(ctx).await;
    Ok(())
}

/// The hoe in hand.
async fn hold_hoe(ctx: &mut Ctx) -> SkillResult {
    let hoe = crate::planner::owned_all(&ctx.bot).into_iter().map(|(n, _)| n).find(|n| short(n).ends_with("_hoe")).ok_or_else(|| SkillError::NotFound("no hoe".into()))?;
    hold(ctx, &hoe).await
}

/// Tills what is dirt and sows what is tilled and bare.
async fn sow(ctx: &mut Ctx, cells: &[[i32; 3]]) -> SkillResult {
    for &p in cells {
        ctx.alive()?;
        if ctx.bot.block_name(p).is_some_and(|b| short(b) != "farmland" && is_dirt(b)) && air(ctx, [p[0], p[1] + 1, p[2]]) {
            hold_hoe(ctx).await?;
            let _ = use_on_top(ctx, p).await;
        }
    }
    for &p in cells {
        ctx.alive()?;
        if count(&ctx.bot, "minecraft:wheat_seeds") == 0 {
            break;
        }
        if ctx.bot.block_name(p).is_some_and(|b| short(b) == "farmland") && air(ctx, [p[0], p[1] + 1, p[2]]) {
            hold(ctx, "minecraft:wheat_seeds").await?;
            let _ = use_on_top(ctx, p).await;
        }
    }
    Ok(())
}

/// Sugar cane set on the cells beside the water (some found near and broken for it first).
pub async fn plant_cane(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = base::origin(ctx) else { return Ok(()) };
    let cells = cane(origin);
    let bare: Vec<[i32; 3]> = cells.iter().copied().filter(|p| air(ctx, [p[0], p[1] + 1, p[2]])).collect();
    if bare.is_empty() {
        return Ok(());
    }
    if count(&ctx.bot, "minecraft:sugar_cane") < bare.len() as u32 {
        let found = ctx.scan.nearest(ctx.feet(), 96, |b| short(b) == "sugar_cane" || short(b) == "reeds", |p| ctx.avoided(p));
        for (p, _) in found.into_iter().take(8) {
            if count(&ctx.bot, "minecraft:sugar_cane") >= bare.len() as u32 {
                break;
            }
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(600);
            match ctx.walk_with(Goal::Near(p, 3.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            let _ = dig(ctx, p).await;
            collect(ctx, p).await?;
        }
    }
    for p in bare {
        if count(&ctx.bot, "minecraft:sugar_cane") == 0 {
            break;
        }
        hold(ctx, "minecraft:sugar_cane").await?;
        let _ = use_on_top(ctx, p).await;
        if let Some(b) = ctx.memory.base.as_mut()
            && !b.cane.contains(&p)
        {
            b.cane.push(p);
        }
    }
    Ok(())
}

/// Ripe wheat in the field.
pub fn ripe(ctx: &Ctx) -> Vec<[i32; 3]> {
    let Some(origin) = base::origin(ctx) else { return Vec::new() };
    soil(origin)
        .into_iter()
        .map(|p| [p[0], p[1] + 1, p[2]])
        .filter(|p| ctx.bot.block_state(*p).is_some_and(|s| short(&s.name) == "wheat" && s.property("growth").is_some_and(|g| g == "7")))
        .collect()
}

/// The ripe wheat cut and the field sown again; cane over its first block cut too.
pub async fn harvest(ctx: &mut Ctx) -> SkillResult {
    let Some(origin) = base::origin(ctx) else { return Ok(()) };
    ctx.doing = "harvest the field".into();
    let before = count(&ctx.bot, "minecraft:wheat");
    for p in ripe(ctx) {
        ctx.alive()?;
        let mut opts = crate::ctx::walk_opts();
        opts.give_up_ticks = Some(200);
        match ctx.walk_with(Goal::Near(p, 3.0), opts).await {
            Err(e) if e.fatal() => return Err(e),
            _ => {}
        }
        let _ = dig(ctx, p).await;
        collect(ctx, p).await?;
    }
    for c in cane(origin) {
        let top = [c[0], c[1] + 2, c[2]];
        if ctx.bot.block_name(top).is_some_and(|b| short(b) == "sugar_cane" || short(b) == "reeds") {
            let _ = dig(ctx, top).await;
            collect(ctx, top).await?;
        }
    }
    sow(ctx, &soil(origin)).await?;
    let got = count(&ctx.bot, "minecraft:wheat").saturating_sub(before);
    ctx.say(&format!("field harvested: {got} wheat"));
    // Bread of it.
    let breads = count(&ctx.bot, "minecraft:wheat") / 3;
    if breads > 0 {
        let _ = skills::craft(ctx, "minecraft:bread", breads, false).await;
    }
    Ok(())
}

/// Two grown animals of a kind near home fed wheat, so they breed (the young grow into food and leather).
pub async fn breed(ctx: &mut Ctx) -> SkillResult {
    use acacia_client::proto::types::MetadataFlags1;
    if count(&ctx.bot, "minecraft:wheat") < 2 {
        return Ok(());
    }
    for kind in ["cow", "sheep"] {
        let me = ctx.me();
        let mut adults: Vec<(u64, f32)> = ctx
            .bot
            .state()
            .entities
            .iter()
            .filter(|e| short(&e.kind) == kind && !e.metadata.flags().contains(MetadataFlags1::BABY) && e.distance_sq(&me) < 32.0 * 32.0)
            .map(|e| (e.runtime_id, e.distance_sq(&me)))
            .collect();
        adults.sort_by(|a, b| a.1.total_cmp(&b.1));
        if adults.len() < 2 {
            continue;
        }
        let mut fed = 0;
        for (id, _) in adults.into_iter().take(2) {
            if count(&ctx.bot, "minecraft:wheat") == 0 {
                break;
            }
            let Some(at) = ctx.entity(id).map(|e| e.feet()) else { continue };
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(200);
            match ctx.walk_with(Goal::Near([at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32], 2.0), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
            hold(ctx, "minecraft:wheat").await?;
            if crate::ctx::bounded(ctx.bot.interact_entity(id)).await.is_ok() {
                fed += 1;
            }
            ctx.wait(4).await?;
        }
        if fed == 2 {
            ctx.say(&format!("two {kind}s fed wheat to breed"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_field_lies_clear_of_the_house_round_its_water() {
        let o = [0, 64, 0];
        let soil = soil(o);
        assert_eq!(soil.len() as i32, FIELD * FIELD - 5);
        let w = water(o);
        // Every soil cell within four of the water (wet), none in the house.
        for p in &soil {
            assert!((p[0] - w[0]).abs() <= 4 && (p[2] - w[2]).abs() <= 4);
            assert!(p[2] >= o[2] + base::WIDTH, "{p:?}");
            assert_eq!(p[1], o[1] - 1);
        }
        for c in cane(o) {
            assert_eq!(crate::scan::dist2(c, w), 1);
        }
    }
}
