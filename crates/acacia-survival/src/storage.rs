//! The storage room's chests: what they hold (as last seen), putting the bag's surplus away and taking
//! out what a plan needs.

use acacia_bot::items::SlotRef;
use acacia_bot::pathfind::Goal;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, id, is_log, short};

/// Slots of a double chest.
const DOUBLE: u32 = 54;
/// How far from home the storage is gone back to for what a plan needs.
pub const FETCH_RANGE: i32 = 96;

/// How many of an item (or any of a `#tag`) the storage held when its chests were last opened.
pub fn stored(ctx: &Ctx, what: &str) -> u32 {
    match what.strip_prefix('#') {
        Some(tag) => {
            let tag = id(tag);
            stored_where(ctx, |n| crate::planner::of_tag(&tag, n))
        }
        None => {
            let name = id(what);
            stored_where(ctx, |n| n == name)
        }
    }
}

/// How many stored items a test takes.
pub fn stored_where(ctx: &Ctx, test: impl Fn(&str) -> bool) -> u32 {
    let Some(base) = &ctx.memory.base else { return 0 };
    base.chests.iter().flat_map(|c| c.contents.iter()).filter(|(n, _)| test(n)).map(|(_, c)| c).sum()
}

/// What a chest is for, by what goes in it.
pub fn role_of(name: &str) -> &'static str {
    let s = short(name);
    if is_log(name) || s.ends_with("_planks") || s == "stick" || s.ends_with("_sapling") {
        "wood"
    } else if knowledge::tool(name).is_some() || knowledge::armor(name).is_some() || matches!(s, "shield" | "bow" | "arrow" | "shears" | "bucket" | "flint_and_steel") {
        "gear"
    } else if knowledge::food_points(name) > 0 || matches!(s, "wheat" | "beef" | "porkchop" | "mutton" | "chicken" | "rabbit" | "cod" | "salmon") {
        "food"
    } else if s.starts_with("raw_") || s.ends_with("_ingot") || s.ends_with("_ore") || matches!(s, "coal" | "charcoal" | "diamond" | "emerald" | "lapis_lazuli" | "redstone" | "quartz" | "obsidian" | "gold_nugget" | "iron_nugget") {
        "ores"
    } else if matches!(s, "rotten_flesh" | "string" | "bone" | "spider_eye" | "gunpowder" | "feather" | "leather" | "ender_pearl" | "blaze_rod" | "slime_ball" | "bone_meal" | "wheat_seeds" | "sugar_cane" | "paper" | "book") || s.ends_with("_wool") {
        "drops"
    } else if matches!(
        s,
        "cobblestone" | "cobbled_deepslate" | "stone" | "deepslate" | "dirt" | "gravel" | "sand" | "andesite" | "diorite" | "granite" | "tuff" | "netherrack" | "blackstone" | "calcite" | "sandstone" | "mud" | "clay_ball" | "flint"
    ) {
        "stone"
    } else {
        "misc"
    }
}

/// How many of an item the bag keeps when it puts the rest away (`None`: all of it). Tools are counted
/// apart (see [`deposit`]).
fn keep(name: &str) -> Option<u32> {
    let s = short(name);
    if is_log(name) || s.ends_with("_planks") || s == "stick" {
        return Some(16);
    }
    if matches!(s, "cobblestone" | "cobbled_deepslate" | "blackstone") {
        return Some(64);
    }
    if s == "iron_ingot" || s == "coal" || s == "charcoal" {
        return Some(16);
    }
    if knowledge::food_points(name) > 0 {
        return Some(32);
    }
    match role_of(name) {
        // What the later milestones count in the bag stays in it (pearls and rods for the eyes).
        "drops" if matches!(s, "ender_pearl" | "blaze_rod") => None,
        "ores" if s == "obsidian" => None,
        "drops" | "stone" | "ores" | "wood" => Some(0),
        "food" => Some(0),
        _ => None,
    }
}

/// Whether the bag is close to full.
pub fn bag_full(ctx: &Ctx) -> bool {
    ctx.bot.state().inventory.main.iter().filter(|s| s.is_empty()).count() < 6
}

/// The chest an item goes to: one of its role with room, else any with room.
fn chest_for(ctx: &Ctx, role: &str) -> Option<usize> {
    let base = ctx.memory.base.as_ref()?;
    let room = |i: &usize| base.chests[*i].slots_used + 2 < DOUBLE;
    (0..base.chests.len()).find(|i| base.chests[*i].role == role && room(i)).or_else(|| (0..base.chests.len()).find(|i| base.chests[*i].role == "misc" && room(i))).or_else(|| (0..base.chests.len()).find(room))
}

/// A chest opened (walked up to first); its contents read into memory.
async fn open(ctx: &mut Ctx, at: [i32; 3]) -> SkillResult {
    // Far from home (gathering took it off): a trip home first, by legs.
    if crate::scan::dist2(at, ctx.feet()) > 48 * 48 {
        crate::skills::travel(ctx, at[0], at[2]).await?;
    }
    for round in 0..2 {
        let eye = ctx.bot.eye_position();
        let d2 = (eye[0] - at[0] as f32 - 0.5).powi(2) + (eye[1] - at[1] as f32 - 0.5).powi(2) + (eye[2] - at[2] as f32 - 0.5).powi(2);
        if d2 > 3.0 * 3.0 || round > 0 {
            let mut opts = crate::ctx::walk_opts();
            opts.give_up_ticks = Some(600);
            match ctx.walk_with(Goal::Near(at, if round == 0 { 2.5 } else { 1.5 }), opts).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
        if crate::scan::dist2(at, ctx.feet()) > 6 * 6 {
            if round == 0 {
                continue;
            }
            return Err(SkillError::NoPath(format!("not back at the chest at {at:?}")));
        }
        match crate::ctx::bounded(ctx.bot.open_container_at(at)).await {
            Ok(_) => {
                ctx.wait(2).await?;
                read_open(ctx, at);
                return Ok(());
            }
            Err(e) if round == 0 => tracing::debug!(?at, %e, "chest not opened; nearer"),
            Err(e) => return Err(SkillError::Failed(format!("chest at {at:?}: {e}"))),
        }
    }
    Ok(())
}

/// The open chest's contents put into what the run remembers of it.
fn read_open(ctx: &mut Ctx, at: [i32; 3]) {
    let Some(open) = ctx.bot.open_container() else { return };
    let state = ctx.bot.state();
    let mut totals: std::collections::BTreeMap<String, u32> = Default::default();
    let mut used = 0;
    for (_, s) in open.iter() {
        used += 1;
        if let Some(n) = state.item_name(s) {
            *totals.entry(n.to_owned()).or_default() += u32::from(s.count);
        }
    }
    if let Some(chest) = ctx.memory.base.as_mut().and_then(|b| b.chests.iter_mut().find(|c| c.at == at)) {
        chest.contents = totals.into_iter().collect();
        chest.slots_used = used;
    }
}

async fn close(ctx: &mut Ctx) {
    if ctx.bot.open_container().is_some() {
        let _ = crate::ctx::bounded(ctx.bot.close_container()).await;
    }
}

/// The bag slots to put away: (slot, role), what [`keep`] leaves in the bag, and of each tool kind the
/// best kept.
fn surplus(ctx: &Ctx) -> Vec<(u8, &'static str)> {
    let state = ctx.bot.state();
    let mut slots: Vec<(u8, String, u32)> = state
        .inventory
        .main
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .filter_map(|(i, s)| Some((i as u8, state.item_name(s)?.to_owned(), u32::from(s.count))))
        .collect();
    // The best tools first, so the ones kept are those.
    slots.sort_by_key(|(_, n, _)| std::cmp::Reverse(knowledge::tool(n).map_or(0, |(_, t)| t)));
    let mut kept: std::collections::HashMap<String, u32> = Default::default();
    let mut out = Vec::new();
    for (slot, name, count) in slots {
        let (key, budget) = match knowledge::tool(&name) {
            // The best of each kind carried; the spares kept at home, where a death does not take them.
            Some((kind, _)) => (format!("tool:{kind}"), Some(1)),
            None => {
                let s = short(&name);
                let key = if is_log(&name) {
                    "logs".to_owned()
                } else if s.ends_with("_planks") {
                    "planks".to_owned()
                } else if knowledge::food_points(&name) > 0 {
                    "food".to_owned()
                } else {
                    name.clone()
                };
                (key, keep(&name))
            }
        };
        let Some(budget) = budget else { continue };
        // A stack goes whole: kept while the budget holds it; food's and building blocks' first stack
        // whatever its size (the player is never left without either).
        let whole_first = key == "food" || matches!(short(&name), "cobblestone" | "cobbled_deepslate" | "blackstone");
        let k = kept.entry(key).or_default();
        let unit = if knowledge::tool(&name).is_some() { 1 } else { count };
        if *k + unit <= budget || (whole_first && *k == 0 && budget > 0) {
            *k += unit;
            continue;
        }
        out.push((slot, role_of(&name)));
    }
    out
}

/// Puts the bag's surplus away in the storage's chests, by role.
pub async fn deposit(ctx: &mut Ctx) -> SkillResult {
    if ctx.memory.base.as_ref().is_none_or(|b| b.chests.is_empty()) {
        return Ok(());
    }
    let mut moved = 0;
    for _ in 0..12 {
        let todo = surplus(ctx);
        let Some(&(_, role)) = todo.first() else { break };
        let Some(i) = chest_for(ctx, role) else {
            ctx.say("storage full");
            break;
        };
        let at = ctx.memory.base.as_ref().expect("a base").chests[i].at;
        ctx.doing = format!("put {role} away");
        open(ctx, at).await?;
        let mut put = 0;
        for (slot, r) in todo {
            // What goes to this chest (its own kind, or what has no room elsewhere).
            if chest_for(ctx, r) != Some(i) {
                continue;
            }
            match crate::ctx::bounded(ctx.bot.quick_move(SlotRef::Main(slot))).await {
                Ok(_) => put += 1,
                Err(e) => {
                    tracing::debug!(slot, %e, "not put away");
                    break;
                }
            }
        }
        ctx.wait(2).await?;
        read_open(ctx, at);
        close(ctx).await;
        moved += put;
        if put == 0 {
            // The chest took nothing (full as the server sees it): counted full.
            if let Some(c) = ctx.memory.base.as_mut().map(|b| &mut b.chests[i]) {
                c.slots_used = DOUBLE;
            }
        }
    }
    if moved > 0 {
        ctx.say(&format!("put {moved} stacks away"));
    }
    Ok(())
}

/// Whether the storage can be gone to for what a plan needs (in the overworld, not far).
pub fn reachable(ctx: &Ctx) -> bool {
    crate::base::near_home(ctx, FETCH_RANGE) && ctx.memory.base.as_ref().is_some_and(|b| !b.chests.is_empty())
}

/// Takes `n` of an item (or any of a `#tag`) out of the storage into the bag, from the chests that held
/// it. Ok if some came out; NotFound if none did (the chests were found not to hold it: remembered so).
pub async fn withdraw(ctx: &mut Ctx, what: &str, n: u32) -> SkillResult {
    let test: Box<dyn Fn(&str) -> bool> = match what.strip_prefix('#') {
        Some(tag) => {
            let tag = id(tag);
            Box::new(move |name: &str| crate::planner::of_tag(&tag, name))
        }
        None => {
            let name = id(what);
            Box::new(move |n: &str| n == name)
        }
    };
    let bag = |ctx: &Ctx| crate::planner::owned_all(&ctx.bot).iter().filter(|(name, _)| test(name)).map(|(_, c)| c).sum::<u32>();
    let start = bag(ctx);
    let chests: Vec<[i32; 3]> = ctx.memory.base.as_ref().map(|b| b.chests.iter().filter(|c| c.contents.iter().any(|(name, _)| test(name))).map(|c| c.at).collect()).unwrap_or_default();
    for at in chests {
        if bag(ctx) >= start + n {
            break;
        }
        ctx.doing = format!("take {n} {} out of storage", what.trim_start_matches('#'));
        open(ctx, at).await?;
        let slots: Vec<u8> = {
            let state = ctx.bot.state();
            ctx.bot.open_container().map(|c| c.iter().filter(|(_, s)| state.item_name(s).is_some_and(|name| test(name))).filter_map(|(i, _)| u8::try_from(i).ok()).collect()).unwrap_or_default()
        };
        for slot in slots {
            if bag(ctx) >= start + n {
                break;
            }
            if let Err(e) = crate::ctx::bounded(ctx.bot.move_to_inventory(slot)).await {
                tracing::debug!(slot, %e, "not taken out");
                break;
            }
        }
        ctx.wait(2).await?;
        read_open(ctx, at);
        close(ctx).await;
    }
    let got = bag(ctx).saturating_sub(start);
    if got == 0 {
        return Err(SkillError::NotFound(format!("no {} in storage", what.trim_start_matches('#'))));
    }
    ctx.say(&format!("took {got} {} out of storage", short(what.trim_start_matches('#'))));
    Ok(())
}

/// The stored item of a test the bag is to take: the one most of.
fn stored_best(ctx: &Ctx, test: impl Fn(&str) -> Option<u8>) -> Option<(String, u8)> {
    let base = ctx.memory.base.as_ref()?;
    base.chests.iter().flat_map(|c| c.contents.iter()).filter_map(|(n, _)| test(n).map(|t| (n.clone(), t))).max_by_key(|(_, t)| *t)
}

/// After a death (back at home with nothing): the best of each tool, the armor, a shield and a bucket,
/// food and building blocks taken out of the storage, so the work goes on where it was.
pub async fn reequip(ctx: &mut Ctx) -> SkillResult {
    if !reachable(ctx) {
        return Ok(());
    }
    let mut took = Vec::new();
    for kind in ["sword", "pickaxe", "axe", "shovel"] {
        let bag = crate::planner::best_tier(&ctx.bot, kind).unwrap_or(0);
        if let Some((item, tier)) = stored_best(ctx, |n| knowledge::tool(n).filter(|(k, _)| *k == kind).map(|(_, t)| t))
            && tier > bag
            && withdraw(ctx, &item, 1).await.is_ok()
        {
            took.push(short(&item).to_owned());
        }
    }
    for slot in 0..4 {
        let worn = crate::planner::owned_all(&ctx.bot).iter().filter_map(|(n, _)| knowledge::armor(n)).filter(|(s, _)| *s == slot).map(|(_, t)| t).max().unwrap_or(0);
        if let Some((item, tier)) = stored_best(ctx, |n| knowledge::armor(n).filter(|(s, _)| *s == slot).map(|(_, t)| t))
            && tier > worn
            && withdraw(ctx, &item, 1).await.is_ok()
        {
            took.push(short(&item).to_owned());
        }
    }
    for item in ["minecraft:shield", "minecraft:bucket", "minecraft:water_bucket", "minecraft:shears", "minecraft:bow"] {
        if crate::planner::count(&ctx.bot, item) == 0 && stored(ctx, item) > 0 && withdraw(ctx, item, 1).await.is_ok() {
            took.push(short(item).to_owned());
        }
    }
    if crate::planner::count(&ctx.bot, "minecraft:bow") > 0 && crate::planner::count(&ctx.bot, "minecraft:arrow") < 16 && stored(ctx, "minecraft:arrow") > 0 {
        let _ = withdraw(ctx, "minecraft:arrow", 64).await;
    }
    if crate::milestones::food_in_bag(ctx) < 24
        && let Some((food, _)) = stored_best(ctx, |n| (knowledge::food_points(n) > 0).then(|| knowledge::food_points(n) as u8))
        && withdraw(ctx, &food, 24).await.is_ok()
    {
        took.push(short(&food).to_owned());
    }
    if crate::skills::building_block(ctx).is_none() && stored(ctx, "#stone_tool_materials") > 0 && withdraw(ctx, "#stone_tool_materials", 64).await.is_ok() {
        took.push("cobblestone".to_owned());
    }
    crate::skills::equip_armor(ctx).await?;
    if !took.is_empty() {
        ctx.say(&format!("re-equipped from storage: {}", took.join(", ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_go_to_the_chest_of_their_kind() {
        assert_eq!(role_of("minecraft:oak_log"), "wood");
        assert_eq!(role_of("minecraft:cobblestone"), "stone");
        assert_eq!(role_of("minecraft:raw_iron"), "ores");
        assert_eq!(role_of("minecraft:iron_pickaxe"), "gear");
        assert_eq!(role_of("minecraft:cooked_beef"), "food");
        assert_eq!(role_of("minecraft:string"), "drops");
        assert_eq!(role_of("minecraft:white_bed"), "misc");
    }

    #[test]
    fn what_the_later_milestones_count_stays_in_the_bag() {
        assert_eq!(keep("minecraft:ender_pearl"), None);
        assert_eq!(keep("minecraft:blaze_rod"), None);
        assert_eq!(keep("minecraft:obsidian"), None);
        assert_eq!(keep("minecraft:flint_and_steel"), None);
        assert_eq!(keep("minecraft:raw_iron"), Some(0));
        assert_eq!(keep("minecraft:oak_log"), Some(16));
    }
}
