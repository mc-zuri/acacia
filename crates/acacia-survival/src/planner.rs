//! Getting items: from the bag, by mining, smelting, crafting (the recipes the server sent) or
//! hunting, each step planned again from what the bag holds after the last one.

use std::future::Future;
use std::pin::Pin;

use acacia_bot::Bot;
use acacia_bot::state::{Ingredient, RecipeKind};

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, id, is_log, mine_source, mob_source, planks_of, short, smelt_source};
use crate::skills;

/// How deep a plan may go (an iron pickaxe: ingots, raw iron, a stone pickaxe, cobblestone, a
/// wooden pickaxe, planks, logs).
const MAX_DEPTH: u32 = 12;

/// What a recipe slot asks for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Need {
    Item(String),
    /// Any item of a tag (`minecraft:planks`).
    Tag(String),
}

impl Need {
    pub fn label(&self) -> String {
        match self {
            Need::Item(n) => short(n).to_owned(),
            Need::Tag(t) => format!("any {}", short(t)),
        }
    }
}

/// The window of the screen's own slots (the cursor, a crafting grid, its result): what lies there is
/// not the player's to use, a stone pickaxe left in a craft's result slot counted as owned while the
/// wooden one mined the iron for nothing.
const SCREEN_WINDOW: i32 = 124;

/// Every item the player has, by name, worn ones too (not what lies in the screen's slots).
pub fn owned_all(bot: &Bot) -> Vec<(String, u32)> {
    let state = bot.state();
    let mut totals: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for (_, _, s) in state.inventory.iter().filter(|(w, _, s)| *w != SCREEN_WINDOW && !s.is_empty()) {
        let name = state.item_name(s).map_or_else(|| format!("#{}", s.network_id), str::to_owned);
        *totals.entry(name).or_default() += u32::from(s.count);
    }
    totals.into_iter().collect()
}

/// How many of an item the player has (worn ones too; not in the screen's slots).
pub fn count(bot: &Bot, name: &str) -> u32 {
    let name = id(name);
    let state = bot.state();
    state
        .inventory
        .iter()
        .filter(|(w, _, s)| *w != SCREEN_WINDOW && !s.is_empty() && state.item_name(s) == Some(name.as_str()))
        .map(|(_, _, s)| u32::from(s.count))
        .sum()
}

/// How many items of a tag the player has.
pub fn count_tag(bot: &Bot, tag: &str) -> u32 {
    let ingredient = Ingredient::Tag { tag: tag.to_owned(), count: 1 };
    let state = bot.state();
    state
        .inventory
        .iter()
        .filter(|(w, _, s)| *w != SCREEN_WINDOW && !s.is_empty())
        .filter(|(_, _, s)| state.item_name(s).is_some_and(|n| tag_accepts(&ingredient, tag, n)))
        .map(|(_, _, s)| u32::from(s.count))
        .sum()
}

fn tag_accepts(ingredient: &Ingredient, tag: &str, name: &str) -> bool {
    ingredient.accepts(name, 0) || tag_fallback(tag, name)
}

/// Tags the recipe tables may not know.
fn tag_fallback(tag: &str, name: &str) -> bool {
    match short(tag) {
        "planks" => short(name).ends_with("_planks"),
        "logs" | "logs_that_burn" => is_log(name),
        "stone_tool_materials" | "stone_crafting_materials" => matches!(short(name), "cobblestone" | "cobbled_deepslate" | "blackstone"),
        "coals" => matches!(short(name), "coal" | "charcoal"),
        "wool" => short(name).ends_with("_wool"),
        _ => false,
    }
}

pub fn has(bot: &Bot, need: &Need) -> u32 {
    match need {
        Need::Item(n) => count(bot, n),
        Need::Tag(t) => count_tag(bot, t),
    }
}

/// The best tier of a tool kind the player has.
pub fn best_tier(bot: &Bot, kind: &str) -> Option<knowledge::Tier> {
    owned_all(bot).iter().filter_map(|(n, _)| knowledge::tool(n)).filter(|(k, _)| *k == kind).map(|(_, t)| t).max()
}

type Boxed<'a> = Pin<Box<dyn Future<Output = SkillResult> + 'a>>;

/// Gets the player `n` of an item, in whatever way it can.
pub fn obtain<'a>(ctx: &'a mut Ctx, item: &'a str, n: u32) -> Boxed<'a> {
    Box::pin(obtain_need(ctx, Need::Item(id(item)), n, 0))
}

/// Gets the player `n` of an item, or of any item of a `#tag` (`#logs`).
pub fn obtain_what<'a>(ctx: &'a mut Ctx, what: &'a str, n: u32) -> Boxed<'a> {
    let need = match what.strip_prefix('#') {
        Some(tag) => Need::Tag(id(tag)),
        None => Need::Item(id(what)),
    };
    Box::pin(obtain_need(ctx, need, n, 0))
}

/// Gathers `n` more of an item or `#tag` for stock: mined, crafted or hunted, not taken out of the storage.
pub async fn gather(ctx: &mut Ctx, what: &str, n: u32) -> SkillResult {
    let what = match what.strip_prefix('#') {
        Some(tag) => format!("#{}", short(tag)),
        None => id(what),
    };
    let target = match what.strip_prefix('#') {
        Some(tag) => count_tag(&ctx.bot, &id(tag)),
        None => count(&ctx.bot, &what),
    } + n;
    let before = ctx.gathering.replace(what.clone());
    let result = obtain_what(ctx, &what, target).await;
    ctx.gathering = before;
    result
}

/// Whether a name (`minecraft:oak_log`) is of a tag (`minecraft:logs`), by the recipe tables or the
/// known fallbacks.
pub fn of_tag(tag: &str, name: &str) -> bool {
    tag_accepts(&Ingredient::Tag { tag: tag.to_owned(), count: 1 }, tag, name)
}

/// Gets the player `n` planks of any wood.
pub fn obtain_planks<'a>(ctx: &'a mut Ctx, n: u32) -> Boxed<'a> {
    Box::pin(obtain_need(ctx, Need::Tag("minecraft:planks".into()), n, 0))
}

fn obtain_need<'a>(ctx: &'a mut Ctx, need: Need, n: u32, depth: u32) -> Boxed<'a> {
    Box::pin(async move {
        let mut tries = 0;
        loop {
            ctx.alive()?;
            let have = has(&ctx.bot, &need);
            if have >= n {
                return Ok(());
            }
            if depth > MAX_DEPTH {
                return Err(SkillError::NotFound(format!("{} (too deep a plan)", need.label())));
            }
            tries += 1;
            if tries > 6 {
                return Err(SkillError::Failed(format!("{}: {have}/{n} after {} tries", need.label(), tries - 1)));
            }
            let missing = n - have;
            let before = have;
            let step = step_for(ctx, &need, missing, depth).await;
            let label = format!("{} {}", need.label(), n);
            match &step {
                Ok(()) => {}
                Err(SkillError::Died | SkillError::Disconnected | SkillError::Interrupted(_)) => return step,
                Err(e) => {
                    ctx.note_error(e);
                    if let Some((kind, diagnosis)) = ctx.progress.step(&label, false) {
                        let body = ctx.report_body();
                        let tick = ctx.tick();
                        ctx.log.report(tick, kind, &format!("{diagnosis}: {e}"), body);
                    }
                    // Nothing gained and nothing to try next: give up on this item.
                    if has(&ctx.bot, &need) <= before && !matches!(e, SkillError::NoPath(_) | SkillError::Failed(_)) {
                        return step;
                    }
                }
            }
            if step.is_ok() {
                ctx.progress.step(&label, true);
            }
        }
    })
}

/// One way towards `missing` more of `need`.
async fn step_for(ctx: &mut Ctx, need: &Need, missing: u32, depth: u32) -> SkillResult {
    // From the storage at home, when it holds some (and this is not what is gathered to fill it).
    let what = match need {
        Need::Item(i) => i.clone(),
        Need::Tag(t) => format!("#{}", short(t)),
    };
    if ctx.gathering.as_deref() != Some(what.as_str()) && crate::storage::reachable(ctx) && crate::storage::stored(ctx, &what) > 0 {
        match crate::storage::withdraw(ctx, &what, missing).await {
            Ok(()) => return Ok(()),
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
        }
    }
    let item = match need {
        Need::Tag(tag) => return obtain_tag(ctx, tag, missing, depth).await,
        Need::Item(item) => item.clone(),
    };
    if is_log(&item) {
        return skills::mine(ctx, &mine_source(&item).expect("logs are mined"), missing).await;
    }
    if short(&item).ends_with("_planks") {
        return planks(ctx, Some(&item), missing, depth).await;
    }
    match short(&item) {
        "water_bucket" => {
            obtain_need(ctx, Need::Item("minecraft:bucket".into()), 1, depth + 1).await?;
            return crate::nether::fill_bucket(ctx).await;
        }
        "obsidian" if ctx.scan.nearest(ctx.feet(), 96, |b| short(b) == "obsidian", |p| ctx.avoided(p)).is_empty() => {
            tool_for(ctx, knowledge::DIAMOND, "pickaxe", depth).await?;
            obtain_need(ctx, Need::Item("minecraft:water_bucket".into()), 1, depth + 1).await?;
            return crate::nether::cast_obsidian(ctx).await;
        }
        _ => {}
    }
    if let Some(source) = mine_source(&item) {
        tool_for(ctx, source.tier, source.tool, depth).await?;
        return skills::mine_for(ctx, &source, missing, Some(&item)).await;
    }
    if let Some(input) = smelt_source(&item) {
        let input = if short(&item) == "charcoal" { any_log(&ctx.bot).unwrap_or_else(|| input.to_owned()) } else { input.to_owned() };
        obtain_need(ctx, if is_log(&input) { Need::Tag("minecraft:logs".into()) } else { Need::Item(input.clone()) }, missing, depth + 1).await?;
        let input = if is_log(&input) { any_log(&ctx.bot).unwrap_or(input) } else { input };
        return skills::smelt(ctx, &input, missing).await;
    }
    // Wool shorn where there are shears (or the iron for them): the sheep lives on.
    if short(&item).ends_with("_wool") && (count(&ctx.bot, "minecraft:shears") > 0 || count(&ctx.bot, "minecraft:iron_ingot") >= 2) {
        match skills::shear(ctx, &item, missing).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => return Ok(()),
        }
    }
    // Mob drops are hunted before any recipe is tried: wool's recipes go round in circles (dye).
    if let Some(mobs) = mob_source(&item) {
        tool_for(ctx, knowledge::WOOD, "sword", depth).await.ok();
        return skills::hunt(ctx, mobs, &item, missing).await;
    }
    if craftable(ctx, &item) {
        return craft(ctx, &item, missing, depth).await;
    }
    Err(SkillError::NotFound(format!("no way to get {}", short(&item))))
}

/// A pickaxe (or other tool) of at least `tier`, made if missing.
async fn tool_for(ctx: &mut Ctx, tier: knowledge::Tier, kind: &str, depth: u32) -> SkillResult {
    if tier == knowledge::HAND || kind.is_empty() || best_tier(&ctx.bot, kind).is_some_and(|t| t >= tier) {
        return Ok(());
    }
    obtain_need(ctx, Need::Item(knowledge::tool_item(kind, tier)), 1, depth + 1).await
}

/// The log type the player has most of.
fn any_log(bot: &Bot) -> Option<String> {
    owned_all(bot).into_iter().filter(|(n, _)| is_log(n)).max_by_key(|(_, c)| *c).map(|(n, _)| n)
}

/// Planks: of the wanted wood, or of whatever logs the bag has (mining some first).
async fn planks(ctx: &mut Ctx, want: Option<&str>, missing: u32, depth: u32) -> SkillResult {
    let crafts = missing.div_ceil(4);
    let log = match want {
        Some(p) => owned_all(&ctx.bot).into_iter().map(|(n, _)| n).find(|n| is_log(n) && planks_of(n).as_deref() == Some(p)),
        None => any_log(&ctx.bot),
    };
    let log = match log {
        Some(l) if count(&ctx.bot, &l) >= crafts => l,
        _ => {
            obtain_need(ctx, Need::Tag("minecraft:logs".into()), crafts, depth + 1).await?;
            any_log(&ctx.bot).ok_or_else(|| SkillError::NotFound("logs".into()))?
        }
    };
    let planks = planks_of(&log).ok_or_else(|| SkillError::Failed(format!("no planks of {log}")))?;
    skills::craft(ctx, &planks, crafts * 4, false).await
}

async fn obtain_tag(ctx: &mut Ctx, tag: &str, missing: u32, depth: u32) -> SkillResult {
    match short(tag) {
        "planks" => planks(ctx, None, missing, depth).await,
        "logs" | "logs_that_burn" => skills::mine(ctx, &mine_source("minecraft:oak_log").expect("logs"), missing).await,
        "stone_tool_materials" | "stone_crafting_materials" => {
            tool_for(ctx, knowledge::WOOD, "pickaxe", depth).await?;
            let source = knowledge::MineSource { blocks: |b| matches!(short(b), "stone" | "cobblestone" | "deepslate" | "cobbled_deepslate"), tier: knowledge::WOOD, tool: "pickaxe", depth: None };
            skills::mine(ctx, &source, missing).await
        }
        "coals" => obtain_need(ctx, Need::Item("minecraft:coal".into()), missing, depth + 1).await,
        "wool" => obtain_need(ctx, Need::Item("minecraft:white_wool".into()), missing, depth + 1).await,
        _ => Err(SkillError::NotFound(format!("no way to get any {}", short(tag)))),
    }
}

/// Whether there is a known way to get a need (without looking into its own recipes' ingredients).
fn obtainable(ctx: &Ctx, need: &Need) -> bool {
    match need {
        Need::Tag(t) => matches!(short(t), "planks" | "logs" | "logs_that_burn" | "stone_tool_materials" | "stone_crafting_materials" | "coals" | "wool"),
        Need::Item(i) => is_log(i) || short(i).ends_with("_planks") || mine_source(i).is_some() || smelt_source(i).is_some() || mob_source(i).is_some() || craftable(ctx, i),
    }
}

fn craftable(ctx: &Ctx, item: &str) -> bool {
    ctx.bot.recipes_for(item).iter().any(|r| r.block == "crafting_table" && matches!(r.kind, RecipeKind::Shaped { .. } | RecipeKind::Shapeless))
}

/// What one craft of a recipe takes, slot by slot merged.
fn needs_of(inputs: &[Ingredient]) -> Option<Vec<(Need, u32)>> {
    let mut out: Vec<(Need, u32)> = Vec::new();
    for i in inputs.iter().filter(|i| !i.is_empty()) {
        let need = match i {
            Ingredient::Item { name, .. } => Need::Item(id(name)),
            Ingredient::Tag { tag, .. } => Need::Tag(tag.clone()),
            _ => return None,
        };
        match out.iter_mut().find(|(n, _)| *n == need) {
            Some((_, c)) => *c += u32::from(i.count()),
            None => out.push((need, u32::from(i.count()))),
        }
    }
    Some(out)
}

/// Crafts `missing` of an item: the recipe whose ingredients the bag is closest to having, its
/// ingredients got first.
async fn craft(ctx: &mut Ctx, item: &str, missing: u32, depth: u32) -> SkillResult {
    let mut best: Option<(u32, Vec<(Need, u32)>, u32, bool)> = None;
    for r in ctx.bot.recipes_for(item).into_iter().filter(|r| r.block == "crafting_table" && matches!(r.kind, RecipeKind::Shaped { .. } | RecipeKind::Shapeless)) {
        let Some(needs) = needs_of(&r.inputs) else { continue };
        // A recipe that takes the item itself (or its tag: recolouring) gets nowhere.
        if needs.iter().any(|(n, _)| match n {
            Need::Item(i) => *i == item,
            Need::Tag(t) => tag_accepts(&Ingredient::Tag { tag: t.clone(), count: 1 }, t, item),
        }) {
            continue;
        }
        let per = r.outputs.first().map_or(1, |o| u32::from(o.count.max(1)));
        let crafts = missing.div_ceil(per);
        // Rare ingredients (gold, gems) make a recipe a last resort.
        let rare = needs.iter().any(|(n, _)| matches!(n, Need::Item(i) if ["gold", "diamond", "emerald", "netherite", "copper"].iter().any(|r| i.contains(r)) && !item.contains("diamond")));
        // An ingredient there is no known way to get makes a recipe a last resort too.
        let unknown = needs.iter().filter(|(n, c)| has(&ctx.bot, n) < c * crafts && !obtainable(ctx, n)).count() as u32;
        // A dyed ingredient (black wool) costs a dye more than the white one a sheep gives: white wins a tie.
        let dyed = needs
            .iter()
            .filter(|(n, c)| has(&ctx.bot, n) < c * crafts && matches!(n, Need::Item(i) if is_dyed(i)))
            .count() as u32;
        let short_of: u32 = needs.iter().map(|(n, c)| (c * crafts).saturating_sub(has(&ctx.bot, n))).sum::<u32>() + if rare { 1000 } else { 0 } + unknown * 10_000 + dyed * 5;
        if best.as_ref().is_none_or(|(s, ..)| short_of < *s) {
            best = Some((short_of, needs, crafts, !r.fits_2x2()));
        }
    }
    let Some((_, needs, crafts, table)) = best else { return Err(SkillError::NotFound(format!("no recipe for {}", short(item)))) };
    for (need, per_craft) in &needs {
        obtain_need(ctx, need.clone(), per_craft * crafts, depth + 1).await?;
    }
    skills::craft(ctx, item, missing, table).await
}

/// A coloured block or item other than white (`black_wool`, `red_carpet`).
fn is_dyed(item: &str) -> bool {
    const COLOURS: [&str; 15] = [
        "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
    ];
    let name = short(item);
    COLOURS.iter().any(|c| name.starts_with(&format!("{c}_")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_s_slots_merge_into_needs() {
        let inputs = vec![
            Ingredient::Tag { tag: "minecraft:planks".into(), count: 1 },
            Ingredient::Tag { tag: "minecraft:planks".into(), count: 1 },
            Ingredient::Empty,
            Ingredient::Item { name: "minecraft:stick".into(), metadata: None, count: 1 },
        ];
        let needs = needs_of(&inputs).unwrap();
        assert_eq!(needs, vec![(Need::Tag("minecraft:planks".into()), 2), (Need::Item("minecraft:stick".into()), 1)]);
    }

    #[test]
    fn dyed_items_are_told_from_white_ones() {
        assert!(is_dyed("minecraft:black_wool"));
        assert!(is_dyed("minecraft:light_gray_wool"));
        assert!(!is_dyed("minecraft:white_wool"));
        assert!(!is_dyed("minecraft:oak_planks"));
    }

    #[test]
    fn tags_the_tables_may_miss_fall_back() {
        assert!(tag_fallback("minecraft:planks", "minecraft:birch_planks"));
        assert!(tag_fallback("minecraft:stone_tool_materials", "minecraft:cobbled_deepslate"));
        assert!(!tag_fallback("minecraft:coals", "minecraft:stick"));
    }
}
