//! The game's progression as milestones, in order. Each says when it is done (from the bag and
//! what the run remembers) and how to work towards it.

use std::future::Future;
use std::pin::Pin;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{self, DIAMOND, IRON, STONE, WOOD, cooked_of, food_points, short};
use crate::planner::{self, best_tier, count, owned_all};
use crate::skills;

pub type Work = for<'a> fn(&'a mut Ctx) -> Pin<Box<dyn Future<Output = SkillResult> + 'a>>;

pub struct Milestone {
    pub id: &'static str,
    pub title: &'static str,
    pub done: fn(&Ctx) -> bool,
    pub work: Work,
}

/// Food points the food milestone banks.
pub const FOOD_POINTS: u32 = 40;

pub static MILESTONES: [Milestone; 9] = [
    Milestone { id: "wood", title: "a wooden pickaxe and a crafting table", done: wood_done, work: |c| Box::pin(wood(c)) },
    Milestone { id: "stone", title: "stone pickaxe, sword, axe and shovel, and a furnace", done: stone_done, work: |c| Box::pin(stone(c)) },
    Milestone { id: "food", title: "40 food points in the bag", done: food_done, work: |c| Box::pin(food(c)) },
    Milestone { id: "bed", title: "a bed to sleep the nights through", done: bed_done, work: |c| Box::pin(bed(c)) },
    Milestone { id: "iron", title: "iron pickaxe and sword, full iron armor, a shield, a bucket", done: iron_done, work: |c| Box::pin(iron(c)) },
    Milestone { id: "diamonds", title: "a diamond pickaxe and sword", done: diamonds_done, work: |c| Box::pin(diamonds(c)) },
    Milestone { id: "nether", title: "blaze rods and ender pearls for 12 eyes of ender", done: nether_done, work: |c| Box::pin(nether(c)) },
    Milestone { id: "eyes", title: "the stronghold's end portal opened, and through it", done: eyes_done, work: |c| Box::pin(eyes(c)) },
    Milestone { id: "end", title: "the ender dragon killed", done: end_done, work: |c| Box::pin(end(c)) },
];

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

fn wood_done(ctx: &Ctx) -> bool {
    tier(ctx, "pickaxe") >= WOOD && table_at_hand(ctx)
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

fn bed_done(ctx: &Ctx) -> bool {
    skills::bed_item(ctx).is_some_and(|b| skills::owns(ctx, &b))
}

pub async fn bed(ctx: &mut Ctx) -> SkillResult {
    let item = skills::bed_item(ctx).ok_or_else(|| SkillError::NotFound("no bed item on this server".into()))?;
    planner::obtain(ctx, &item, 1).await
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

/// A short list of what the bag holds, for the milestone lines.
pub fn stock(ctx: &Ctx) -> String {
    let mut items: Vec<(String, u32)> = owned_all(&ctx.bot);
    items.sort_by(|a, b| b.1.cmp(&a.1));
    items.iter().take(14).map(|(n, c)| format!("{c} {}", short(n))).collect::<Vec<_>>().join(", ")
}

#[allow(dead_code)]
fn _count(ctx: &Ctx, item: &str) -> u32 {
    count(&ctx.bot, item)
}
