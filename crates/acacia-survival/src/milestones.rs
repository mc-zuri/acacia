//! The game's progression as milestones, in order. Each says when it is done (from the bag and
//! what the run remembers) and how to work towards it.

use std::future::Future;
use std::pin::Pin;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, DIAMOND, IRON, STONE, WOOD, cooked_of, food_points, short};
use crate::planner::{self, best_tier, count, owned_all};
use crate::base::{self, Room};
use crate::skills;

pub type Work = for<'a> fn(&'a mut Ctx) -> Pin<Box<dyn Future<Output = SkillResult> + 'a>>;

/// A stretch of the game: phases in order (early, mid, end), each reached once its `done` holds; the
/// milestone is reached with its last phase that is not optional.
pub struct Milestone {
    pub id: &'static str,
    pub title: &'static str,
    pub phases: &'static [Phase],
}

impl Milestone {
    /// Whether every phase it needs is done now.
    pub fn done(&self, ctx: &Ctx) -> bool {
        self.phases.iter().filter(|p| !p.optional).all(|p| (p.done)(ctx))
    }
}

/// One step of a milestone, with the stock it leaves: once reached, what it lists is kept between its
/// low and high marks (fetched again when below low), so a death or a broken tool takes the player back to
/// its storage, not to the start.
pub struct Phase {
    pub id: &'static str,
    pub title: &'static str,
    pub done: fn(&Ctx) -> bool,
    pub work: Work,
    /// Never holds the milestone up: worked on when `available`, put off a while when it fails.
    pub optional: bool,
    /// Had again when lost (the gear a death takes): reached, it is worked on anew once its check fails,
    /// out of what the storage keeps.
    pub kept: bool,
    pub available: fn(&Ctx) -> bool,
    pub stock: &'static [Stock],
}

/// An item (or `#tag`) kept in stock: fetched up to `high` when the bag and storage hold less than `low`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stock {
    pub what: &'static str,
    pub low: u32,
    pub high: u32,
}

impl Phase {
    /// The phase's key in what the run remembers: `wood/mid`.
    pub fn key(&self, milestone: &Milestone) -> String {
        format!("{}/{}", milestone.id, self.id)
    }
}

const fn always(_: &Ctx) -> bool {
    true
}

/// A phase that has to be done.
const fn phase(id: &'static str, title: &'static str, done: fn(&Ctx) -> bool, work: Work, stock: &'static [Stock]) -> Phase {
    Phase { id, title, done, work, optional: false, kept: false, available: always, stock }
}

/// A phase that has to be done, and done again when what it made is lost.
const fn kept(id: &'static str, title: &'static str, done: fn(&Ctx) -> bool, work: Work) -> Phase {
    Phase { id, title, done, work, optional: false, kept: true, available: always, stock: &[] }
}

/// Food points the food milestone banks.
pub const FOOD_POINTS: u32 = 40;
/// A stack.
pub const STACK: u32 = 64;

pub static MILESTONES: [Milestone; 9] = [
    Milestone {
        id: "wood",
        title: "logs, spare wooden tools and a crafting table",
        phases: &[
            phase("early", "10 logs", |c| logs(c) >= 10, |c| Box::pin(obtain_logs(c, 10)), &[]),
            phase("mid", "a wooden sword, 3 wooden pickaxes, 3 wooden axes, a crafting table, 32 logs", wood_mid_done, |c| Box::pin(wood_mid(c)), &[Stock { what: "#logs", low: 16, high: 32 }]),
            phase(
                "end",
                "home founded, its living room built, a chest in it holding 2 stacks of logs",
                wood_end_done,
                |c| Box::pin(wood_end(c)),
                &[Stock { what: "#logs", low: 2 * STACK, high: 2 * STACK + 32 }],
            ),
        ],
    },
    Milestone {
        id: "stone",
        title: "stone tools, a furnace and stone in stock",
        phases: &[
            kept("early", "stone pickaxe, sword, axe and shovel, and a furnace", stone_done, |c| Box::pin(stone(c))),
            phase(
                "mid",
                "the storage room built, 2 to 4 stacks of stone and of logs in it, 2 spare stone pickaxes",
                stone_mid_done,
                |c| Box::pin(stone_mid(c)),
                &[Stock { what: "#stone_tool_materials", low: 2 * STACK, high: 4 * STACK }, Stock { what: "#logs", low: 2 * STACK, high: 4 * STACK }],
            ),
            phase("end", "the house and the grounds about it lit, the table and furnace in it", stone_end_done, |c| Box::pin(stone_end(c)), &[]),
        ],
    },
    Milestone {
        id: "food",
        title: "food in the bag",
        phases: &[
            phase("early", "40 food points in the bag", food_done, |c| Box::pin(food(c)), &[]),
            Phase {
                id: "mid",
                title: "a wheat field by the house (once there is water for it)",
                done: crate::farm::has_field,
                work: |c| Box::pin(crate::farm::make_field(c)),
                optional: true,
                kept: false,
                available: |c| base::built(c, Room::Living) && crate::farm::can_water(c) && base::near_home(c, 128),
                stock: &[],
            },
        ],
    },
    Milestone {
        id: "bed",
        title: "a bed to sleep the nights through",
        phases: &[Phase { id: "early", title: "a bed (at home once the house stands)", done: bed_done, work: |c| Box::pin(bed(c)), optional: true, kept: false, available: bed_available, stock: &[] }],
    },
    Milestone {
        id: "iron",
        title: "iron tools and armor, a shield, a bucket, spares",
        phases: &[
            kept("early", "iron pickaxe and sword, full iron armor, a shield, a bucket", iron_done, |c| Box::pin(iron(c))),
            phase(
                "mid",
                "a spare iron pickaxe, shears, 16 iron ingots, 16 coal",
                iron_mid_done,
                |c| Box::pin(iron_mid(c)),
                &[Stock { what: "minecraft:iron_ingot", low: 8, high: 16 }, Stock { what: "#coals", low: 8, high: 16 }],
            ),
        ],
    },
    Milestone {
        id: "diamonds",
        title: "a diamond pickaxe and sword",
        phases: &[
            kept("early", "a diamond pickaxe and sword", diamonds_done, |c| Box::pin(diamonds(c))),
            phase(
                "mid",
                "for the enchanting table: 4 obsidian, 2 diamonds, 16 lapis",
                diamonds_mid_done,
                |c| Box::pin(diamonds_mid(c)),
                &[Stock { what: "minecraft:lapis_lazuli", low: 8, high: 32 }],
            ),
            phase("end", "the enchanting room: its table in a ring of 15 bookshelves, the gear enchanted", diamonds_end_done, |c| Box::pin(diamonds_end(c)), &[]),
        ],
    },
    Milestone {
        id: "nether",
        title: "blaze rods and ender pearls for 12 eyes of ender",
        phases: &[phase("early", "blaze rods and ender pearls for 12 eyes of ender", nether_done, |c| Box::pin(nether(c)), &[])],
    },
    Milestone {
        id: "eyes",
        title: "the stronghold's end portal opened, and through it",
        phases: &[phase("early", "the stronghold's end portal opened, and through it", eyes_done, |c| Box::pin(eyes(c)), &[])],
    },
    Milestone { id: "end", title: "the ender dragon killed", phases: &[phase("early", "the ender dragon killed", end_done, |c| Box::pin(end(c)), &[])] },
];

/// How many of an item (or `#tag`) the player has: in the bag and in its storage.
pub fn stock_count(ctx: &Ctx, what: &str) -> u32 {
    let bag = match what.strip_prefix('#') {
        Some(tag) => planner::count_tag(&ctx.bot, &knowledge::id(tag)),
        None => count(&ctx.bot, what),
    };
    bag + crate::storage::stored(ctx, what)
}

fn logs(ctx: &Ctx) -> u32 {
    stock_count(ctx, "#logs")
}

async fn obtain_logs(ctx: &mut Ctx, n: u32) -> SkillResult {
    stock_up(ctx, "#logs", n).await
}

/// More of an item or `#tag` gathered until the bag and the storage hold `target`.
pub async fn stock_up(ctx: &mut Ctx, what: &str, target: u32) -> SkillResult {
    let have = stock_count(ctx, what);
    if have >= target {
        return Ok(());
    }
    planner::gather(ctx, what, target - have).await
}

/// Tools of a kind at a tier or better, in the bag and stored.
pub fn tools(ctx: &Ctx, kind: &str, tier: knowledge::Tier) -> u32 {
    let bag: u32 = owned_all(&ctx.bot).iter().filter(|(n, _)| knowledge::tool(n).is_some_and(|(k, t)| k == kind && t >= tier)).map(|(_, c)| c).sum();
    bag + crate::storage::stored_where(ctx, |n| knowledge::tool(n).is_some_and(|(k, t)| k == kind && t >= tier))
}

/// Spare tools: one of a kind made (of the tier) until `n` are had.
async fn spares(ctx: &mut Ctx, kind: &str, tier: knowledge::Tier, n: u32) -> SkillResult {
    let item = knowledge::tool_item(kind, tier);
    for _ in 0..n {
        let have = tools(ctx, kind, tier);
        if have >= n {
            break;
        }
        let bag = count(&ctx.bot, &item);
        planner::obtain(ctx, &item, bag + 1).await?;
    }
    Ok(())
}

fn wood_mid_done(ctx: &Ctx) -> bool {
    tools(ctx, "sword", WOOD) >= 1 && tools(ctx, "pickaxe", WOOD) >= 3 && tools(ctx, "axe", WOOD) >= 3 && table_at_hand(ctx) && logs(ctx) >= 32
}

async fn wood_mid(ctx: &mut Ctx) -> SkillResult {
    wood(ctx).await?;
    // A sword: the skeletons and zombies of the first days met with bare hands killed it again and again.
    spares(ctx, "sword", WOOD, 1).await?;
    spares(ctx, "pickaxe", WOOD, 3).await?;
    spares(ctx, "axe", WOOD, 3).await?;
    obtain_logs(ctx, 32).await
}

/// Whether the storage room stands with its chests.
fn storage_room(ctx: &Ctx) -> bool {
    base::built(ctx, Room::Storage) && ctx.memory.base.as_ref().is_some_and(|b| b.chests.len() > 1)
}

fn wood_end_done(ctx: &Ctx) -> bool {
    base::built(ctx, Room::Living) && ctx.memory.base.as_ref().is_some_and(|b| !b.chests.is_empty()) && crate::storage::stored(ctx, "#logs") >= 2 * STACK
}

async fn wood_end(ctx: &mut Ctx) -> SkillResult {
    base::found(ctx).await?;
    base::build(ctx, Room::Living).await?;
    base::place_chests(ctx, Room::Living).await?;
    // A table at home (one placed near will do meanwhile).
    if ctx.memory.base.as_ref().is_some_and(|b| b.table.is_none()) {
        match base::place_station(ctx, "minecraft:crafting_table").await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.say(&format!("no table at home yet: {e}")),
            Ok(()) => {}
        }
    }
    // Two stacks in the chest, put away as they come (a death loses only what is carried).
    while crate::storage::stored(ctx, "#logs") < 2 * STACK {
        let target = (stock_count(ctx, "#logs") + 32).min(2 * STACK + 16);
        stock_up(ctx, "#logs", target).await?;
        crate::storage::deposit(ctx).await?;
        if crate::storage::stored(ctx, "#logs") < 2 * STACK && stock_count(ctx, "#logs") >= 2 * STACK + 16 {
            return Err(SkillError::Failed("the logs would not go into the chest".into()));
        }
    }
    Ok(())
}

fn stone_mid_done(ctx: &Ctx) -> bool {
    storage_room(ctx) && tools(ctx, "pickaxe", STONE) >= 3 && crate::storage::stored(ctx, "#stone_tool_materials") >= 2 * STACK && crate::storage::stored(ctx, "#logs") >= 2 * STACK
}

async fn stone_mid(ctx: &mut Ctx) -> SkillResult {
    base::found(ctx).await?;
    base::build(ctx, Room::Storage).await?;
    base::place_chests(ctx, Room::Storage).await?;
    spares(ctx, "pickaxe", STONE, 3).await?;
    for what in ["#stone_tool_materials", "#logs"] {
        while crate::storage::stored(ctx, what) < 2 * STACK {
            let target = (stock_count(ctx, what) + 64).min(2 * STACK + 64);
            stock_up(ctx, what, target).await?;
            crate::storage::deposit(ctx).await?;
            if crate::storage::stored(ctx, what) < 2 * STACK && stock_count(ctx, what) >= 2 * STACK + 64 {
                return Err(SkillError::Failed(format!("{} would not go into the chests", what.trim_start_matches('#'))));
            }
        }
    }
    Ok(())
}

fn stone_end_done(ctx: &Ctx) -> bool {
    ctx.memory.base.as_ref().is_some_and(|b| b.grounds_lit) && base::lit(ctx, Room::Living) && base::lit(ctx, Room::Storage) && ctx.memory.base.as_ref().is_some_and(|b| b.table.is_some() && b.furnace.is_some())
}

async fn stone_end(ctx: &mut Ctx) -> SkillResult {
    if ctx.memory.base.as_ref().is_some_and(|b| b.furnace.is_none()) {
        base::place_station(ctx, "minecraft:furnace").await?;
    }
    if ctx.memory.base.as_ref().is_some_and(|b| b.table.is_none()) {
        base::place_station(ctx, "minecraft:crafting_table").await?;
    }
    base::light(ctx, Room::Living).await?;
    base::light(ctx, Room::Storage).await?;
    // The grounds about the house too: no mob spawns in the light.
    base::light_grounds(ctx).await
}

fn iron_mid_done(ctx: &Ctx) -> bool {
    tools(ctx, "pickaxe", IRON) >= 2 && stock_count(ctx, "minecraft:shears") >= 1 && stock_count(ctx, "minecraft:iron_ingot") >= 16 && stock_count(ctx, "#coals") >= 16
}

async fn iron_mid(ctx: &mut Ctx) -> SkillResult {
    spares(ctx, "pickaxe", IRON, 2).await?;
    if stock_count(ctx, "minecraft:shears") == 0 {
        planner::obtain(ctx, "minecraft:shears", 1).await?;
    }
    for what in ["minecraft:iron_ingot", "#coals"] {
        stock_up(ctx, what, 16).await?;
    }
    Ok(())
}

/// Eyes of ender the bag can make: eyes, plus pearls matched with powder (two a rod).
pub fn eyes_possible(ctx: &Ctx) -> u32 {
    let powder = count(&ctx.bot, "blaze_powder") + 2 * count(&ctx.bot, "blaze_rod");
    count(&ctx.bot, "ender_eye") + count(&ctx.bot, "ender_pearl").min(powder)
}

fn nether_done(ctx: &Ctx) -> bool {
    eyes_possible(ctx) >= crate::end::EYES || ctx.dimension() == crate::nether::END
}

async fn nether(ctx: &mut Ctx) -> SkillResult {
    // Died in the nether a little while ago: back there for what lies at the spot (rods and pearls),
    // before it despawns.
    crate::nether::back_for_drops(ctx).await?;
    // Rods: eight make sixteen powder.
    let rods = crate::end::EYES.div_ceil(2).saturating_sub(count(&ctx.bot, "blaze_rod") + count(&ctx.bot, "blaze_powder") / 2);
    if rods > 0 {
        crate::nether::blaze_rods(ctx, rods).await?;
    }
    let pearls = crate::end::EYES.saturating_sub(count(&ctx.bot, "ender_pearl") + count(&ctx.bot, "ender_eye"));
    if pearls > 0 {
        // Endermen walk the Nether's forests and the overworld's nights.
        match crate::nether::ender_pearls(ctx, pearls).await {
            Err(e) if e.fatal() => return Err(e),
            Err(_) => {
                crate::nether::to_overworld(ctx).await?;
                crate::nether::ender_pearls(ctx, pearls).await?;
            }
            Ok(()) => {}
        }
    }
    Ok(())
}

fn eyes_done(ctx: &Ctx) -> bool {
    ctx.dimension() == crate::nether::END || ctx.memory.reached("end")
}

async fn eyes(ctx: &mut Ctx) -> SkillResult {
    let have = count(&ctx.bot, "ender_eye");
    if have < crate::end::EYES {
        crate::end::make_eyes(ctx, crate::end::EYES.min(eyes_possible(ctx))).await?;
    }
    crate::end::to_end(ctx).await
}

fn end_done(ctx: &Ctx) -> bool {
    crate::end::dragon_dead(ctx)
}

async fn end(ctx: &mut Ctx) -> SkillResult {
    crate::end::fight_dragon(ctx).await
}

pub fn milestone(id: &str) -> Option<&'static Milestone> {
    MILESTONES.iter().find(|m| m.id == id)
}

fn tier(ctx: &Ctx, kind: &str) -> u8 {
    best_tier(&ctx.bot, kind).unwrap_or(0)
}

fn table_at_hand(ctx: &Ctx) -> bool {
    skills::owns(ctx, "crafting_table") || !ctx.memory.tables.is_empty()
}

async fn wood(ctx: &mut Ctx) -> SkillResult {
    planner::obtain(ctx, "wooden_pickaxe", 1).await?;
    if !table_at_hand(ctx) {
        planner::obtain(ctx, "crafting_table", 1).await?;
    }
    Ok(())
}

const STONE_TOOLS: [&str; 4] = ["pickaxe", "sword", "axe", "shovel"];

fn stone_done(ctx: &Ctx) -> bool {
    STONE_TOOLS.iter().all(|k| tier(ctx, k) >= STONE) && (skills::owns(ctx, "furnace") || !ctx.memory.furnaces.is_empty())
}

async fn stone(ctx: &mut Ctx) -> SkillResult {
    for kind in STONE_TOOLS {
        if tier(ctx, kind) < STONE {
            planner::obtain(ctx, &knowledge::tool_item(kind, STONE), 1).await?;
        }
    }
    if !skills::owns(ctx, "furnace") && ctx.memory.furnaces.is_empty() {
        planner::obtain(ctx, "furnace", 1).await?;
    }
    Ok(())
}

/// Food points of everything in the bag.
pub fn food_in_bag(ctx: &Ctx) -> u32 {
    owned_all(&ctx.bot).iter().map(|(n, c)| food_points(n) * c).sum()
}

fn food_done(ctx: &Ctx) -> bool {
    food_in_bag(ctx) >= FOOD_POINTS
}

/// Hunts animals, then cooks what it got.
pub async fn food(ctx: &mut Ctx) -> SkillResult {
    let mut rounds = 0;
    while food_in_bag(ctx) < FOOD_POINTS {
        rounds += 1;
        if rounds > 6 {
            return Err(SkillError::NotFound(format!("only {} food points after {} hunts", food_in_bag(ctx), rounds - 1)));
        }
        let me = ctx.me();
        let animal = ctx.bot.state().entities.nearest(&me, |e| knowledge::FOOD_ANIMALS.contains(&e.kind.as_str())).map(|e| e.kind.clone());
        let meat = match animal.as_deref().map(short) {
            Some("pig") => "porkchop",
            Some("sheep") => "mutton",
            Some("chicken") => "chicken",
            _ => "beef",
        };
        let mobs = knowledge::mob_source(meat).unwrap_or(&knowledge::FOOD_ANIMALS);
        match skills::hunt(ctx, mobs, meat, 3).await {
            Err(e) if e.fatal() => return Err(e),
            Err(e) => ctx.note_error(&e),
            Ok(()) => {}
        }
        cook(ctx).await?;
    }
    cook(ctx).await
}

/// Cooks the raw meat in the bag, when it has a furnace's worth of reason to.
pub async fn cook(ctx: &mut Ctx) -> SkillResult {
    for (raw, n) in owned_all(&ctx.bot) {
        if cooked_of(&raw).is_some() && n > 0 {
            match skills::smelt(ctx, &raw, n).await {
                Err(e) if e.fatal() => return Err(e),
                Err(e) => ctx.note_error(&e),
                Ok(()) => {}
            }
        }
    }
    Ok(())
}

/// A bed slept in: the one at home once the house stands, else one in the bag.
fn bed_done(ctx: &Ctx) -> bool {
    if base::built(ctx, Room::Living) {
        base::home_bed(ctx).is_some()
    } else {
        skills::bed_item(ctx).is_some_and(|b| skills::owns(ctx, &b))
    }
}

/// A bed is had for the asking: one in the bag, wool for it, or white sheep in sight.
fn bed_available(ctx: &Ctx) -> bool {
    if ctx.dimension() != crate::nether::OVERWORLD {
        return false;
    }
    // With the house standing, a bed is looked for whatever is in sight: without one each death comes back
    // at the world's spawn, out in the night, among the mobs that made it.
    // With the first tools (wood/mid) too, by day: a bed looked for before the house (each death without one
    // came back at the world's spawn among the mobs that made it, twelve in a row).
    if base::built(ctx, Room::Living) || (ctx.memory.reached("wood/mid") && !ctx.is_night()) {
        return true;
    }
    let me = ctx.me();
    skills::bed_item(ctx).is_some_and(|b| skills::owns(ctx, &b))
        || stock_count(ctx, "minecraft:white_wool") >= 3
        || ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "sheep" && e.metadata.color() == 0 && e.distance_sq(&me) < 48.0 * 48.0 && !ctx.is_left_alone(e.runtime_id)).is_some()
}

pub async fn bed(ctx: &mut Ctx) -> SkillResult {
    let item = skills::bed_item(ctx).ok_or_else(|| SkillError::NotFound("no bed item on this server".into()))?;
    if !skills::owns(ctx, &item) {
        // Wool only from sheep in sight (or the wool had): the search for them spiralled hundreds of blocks off,
        // the player starving and lost; put off, it is tried again when some are near.
        let me = ctx.me();
        let sheep = ctx.bot.state().entities.nearest(&me, |e| short(&e.kind) == "sheep" && e.distance_sq(&me) < 64.0 * 64.0 && !ctx.is_left_alone(e.runtime_id)).is_some();
        if !sheep && stock_count(ctx, "minecraft:white_wool") < 3 {
            return Err(SkillError::NotFound("no sheep near for a bed".into()));
        }
        // Those near only: a sheep lost sight of sent the search spiralling hundreds of blocks off.
        ctx.near_only = true;
        let got = planner::obtain(ctx, &item, 1).await;
        ctx.near_only = false;
        got?;
    }
    if base::built(ctx, Room::Living) {
        base::place_home_bed(ctx).await?;
    }
    Ok(())
}

const IRON_GEAR: [&str; 8] = ["iron_pickaxe", "iron_sword", "iron_helmet", "iron_chestplate", "iron_leggings", "iron_boots", "shield", "bucket"];

fn iron_done(ctx: &Ctx) -> bool {
    tier(ctx, "pickaxe") >= IRON
        && tier(ctx, "sword") >= IRON
        && (0..4).all(|slot| armor_tier(ctx, slot) >= IRON)
        && (skills::owns(ctx, "shield") || ctx.memory.no_shield)
        && (skills::owns(ctx, "bucket") || skills::owns(ctx, "water_bucket") || skills::owns(ctx, "lava_bucket"))
}

fn armor_tier(ctx: &Ctx, slot: usize) -> u8 {
    owned_all(&ctx.bot).iter().filter_map(|(n, _)| knowledge::armor(n)).filter(|(s, _)| *s == slot).map(|(_, t)| t).max().unwrap_or(0)
}

async fn iron(ctx: &mut Ctx) -> SkillResult {
    for item in IRON_GEAR {
        let have = match item {
            "iron_pickaxe" => tier(ctx, "pickaxe") >= IRON,
            "iron_sword" => tier(ctx, "sword") >= IRON,
            "bucket" => skills::owns(ctx, "bucket") || skills::owns(ctx, "water_bucket") || skills::owns(ctx, "lava_bucket"),
            other => knowledge::armor(other).map_or_else(|| skills::owns(ctx, other), |(slot, _)| armor_tier(ctx, slot) >= IRON),
        };
        if !have && !(item == "shield" && ctx.memory.no_shield) {
            match planner::obtain(ctx, item, 1).await {
                // The shield's recipe would not take the planks the player has (a wood it does not list):
                // on without one; the rest of the iron gear is what counts.
                Err(e) if item == "shield" && ctx.errors.iter().rev().take(12).any(|(_, m)| m.contains("missing ingredients for minecraft:shield")) && !e.fatal() => {
                    ctx.say(&format!("no shield: its recipe would not take these planks ({e})"));
                    ctx.memory.no_shield = true;
                }
                r => r?,
            }
            skills::equip_armor(ctx).await?;
        }
    }
    skills::equip_armor(ctx).await
}

fn diamonds_done(ctx: &Ctx) -> bool {
    tier(ctx, "pickaxe") >= DIAMOND && tier(ctx, "sword") >= DIAMOND
}

async fn diamonds(ctx: &mut Ctx) -> SkillResult {
    if tier(ctx, "pickaxe") < DIAMOND {
        planner::obtain(ctx, "diamond_pickaxe", 1).await?;
    }
    if tier(ctx, "sword") < DIAMOND {
        planner::obtain(ctx, "diamond_sword", 1).await?;
    }
    Ok(())
}

fn diamonds_mid_done(ctx: &Ctx) -> bool {
    (base::enchanting_ready(ctx) || (stock_count(ctx, "minecraft:obsidian") >= 4 && stock_count(ctx, "minecraft:diamond") >= 2)) && stock_count(ctx, "minecraft:lapis_lazuli") >= 16
}

async fn diamonds_mid(ctx: &mut Ctx) -> SkillResult {
    if !base::enchanting_ready(ctx) {
        stock_up(ctx, "minecraft:obsidian", 4).await?;
        stock_up(ctx, "minecraft:diamond", 2).await?;
    }
    stock_up(ctx, "minecraft:lapis_lazuli", 16).await
}

fn diamonds_end_done(ctx: &Ctx) -> bool {
    base::built(ctx, Room::Enchanting) && base::enchanting_ready(ctx)
}

async fn diamonds_end(ctx: &mut Ctx) -> SkillResult {
    base::build(ctx, Room::Enchanting).await?;
    base::light(ctx, Room::Enchanting).await?;
    base::furnish_enchanting(ctx).await?;
    // At the table: what the levels allow enchanted now (more as they grow).
    let at = base::spot(base::origin(ctx).expect("a home"), "enchanting_table").expect("a spot");
    let _ = ctx.walk(acacia_bot::pathfind::Goal::Near(at, 2.0)).await;
    if crate::planner::count(&ctx.bot, "minecraft:lapis_lazuli") == 0 {
        let _ = crate::storage::withdraw(ctx, "minecraft:lapis_lazuli", 16).await;
    }
    skills::enchant_gear(ctx).await
}

/// A short list of what the bag holds, for the milestone lines.
pub fn stock(ctx: &Ctx) -> String {
    let mut items: Vec<(String, u32)> = owned_all(&ctx.bot);
    items.sort_by(|a, b| b.1.cmp(&a.1));
    items.iter().take(14).map(|(n, c)| format!("{c} {}", short(n))).collect::<Vec<_>>().join(", ")
}

/// What a phase keeps in stock that has fallen under its low mark: (item or `#tag`, have, high), the
/// shortest first. Only phases reached (or of milestones reached) count.
pub fn shortfalls(ctx: &Ctx) -> Vec<(&'static str, u32, u32)> {
    let mut out: Vec<(&'static str, u32, u32)> = Vec::new();
    for m in &MILESTONES {
        for p in m.phases {
            if !(ctx.memory.reached(m.id) || ctx.memory.reached(&p.key(m))) {
                continue;
            }
            for s in p.stock {
                let have = stock_count(ctx, s.what);
                if have < s.low {
                    match out.iter_mut().find(|(w, ..)| *w == s.what) {
                        Some(o) => o.2 = o.2.max(s.high),
                        None => out.push((s.what, have, s.high)),
                    }
                }
            }
        }
    }
    out.sort_by_key(|(_, have, high)| u64::from(*have) * 1000 / u64::from((*high).max(1)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_have_distinct_ids_and_sane_stock() {
        for m in &MILESTONES {
            assert!(!m.phases.is_empty(), "{}", m.id);
            for (i, p) in m.phases.iter().enumerate() {
                assert!(m.phases[..i].iter().all(|q| q.id != p.id), "{}/{}", m.id, p.id);
                for s in p.stock {
                    assert!(s.low <= s.high, "{}/{} {}", m.id, p.id, s.what);
                }
            }
        }
    }

    #[test]
    fn the_bed_never_holds_progress_up() {
        let bed = milestone("bed").unwrap();
        assert!(bed.phases.iter().all(|p| p.optional));
    }
}
