//! Plays: the next milestone not reached, its work, again after a failure (backing off), and after a
//! death the way back to the things it dropped.

use std::time::Instant;

use acacia_bot::pathfind::Goal;

use crate::ctx::{Ctx, SkillError, dimension_name};
use crate::knowledge::{is_hostile, short};
use crate::memory::Death;
use crate::milestones::{MILESTONES, Milestone, Phase, stock};
use crate::skills;

/// Failures in a row of one milestone before play stops.
pub const MAX_FAILURES: u32 = 5;
/// Deaths in a row (no milestone between) before play stops.
pub const MAX_DEATHS: u32 = 12;
/// How often stock is checked against the phases' low marks.
const UPKEEP_EVERY: u64 = 2400;
/// How long an optional phase that failed is put off.
const DEFER_TICKS: u64 = 6000;
/// Drops lie this long (ticks) before they despawn.
const DROP_LIFETIME: u64 = 6000;

/// How play ended.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Outcome {
    /// The milestone it played for is reached.
    Reached,
    OutOfTicks,
    /// A milestone failed too often in a row.
    Failed(String),
    Disconnected,
}

pub struct Run {
    pub until: String,
    pub max_ticks: u64,
    pub milestone_ticks: Vec<(String, u64, f64)>,
    pub deaths: u32,
}

impl Run {
    pub fn new(until: &str, max_ticks: u64) -> Self {
        Self { until: until.to_owned(), max_ticks, milestone_ticks: Vec::new(), deaths: 0 }
    }

    /// A phase reached: its line, and its time kept with the milestones'.
    fn mark(&mut self, ctx: &mut Ctx, key: &str, start_tick: u64, started: Instant) {
        let ticks = ctx.tick() - start_tick;
        let wall = started.elapsed().as_secs_f64();
        self.milestone_ticks.push((key.to_owned(), ticks, wall));
        ctx.progress.progressed(ctx.tick());
        ctx.say(&format!("phase {key} reached ({ticks} ticks, {wall:.0} s wall)"));
    }

    pub async fn play(&mut self, ctx: &mut Ctx, memory_path: &std::path::Path) -> Outcome {
        let started = Instant::now();
        let start_tick = ctx.tick();
        let mut failures: std::collections::HashMap<String, u32> = Default::default();
        let mut deferred: std::collections::HashMap<String, u64> = Default::default();
        let mut upkeep_at = 0u64;
        let mut deposit_due = false;
        // A test of the recovery: the player killed every so many ticks (`ACACIA_SURVIVAL_CHAOS=<ticks>`).
        let chaos: Option<u64> = std::env::var("ACACIA_SURVIVAL_CHAOS").ok().and_then(|v| v.parse().ok()).filter(|t| *t > 0);
        let mut chaos_at = chaos.map_or(u64::MAX, |t| ctx.tick() + t);
        // Kept phases lost and being had again.
        let mut reopened: Vec<String> = Vec::new();
        let (mut harvest_at, mut breed_at) = (0u64, 0u64);
        if ctx.memory.spawn.is_none() && ctx.dimension() == crate::nether::OVERWORLD {
            ctx.memory.spawn = Some(ctx.feet());
        }
        let mut deaths_in_a_row = 0;
        let mut marks_at_death = 0;
        let mut working_on = String::new();
        let (mut last_tick, mut still) = (u64::MAX, 0u32);
        loop {
            // A round that let no tick pass, again and again, is a loop: let time pass.
            if ctx.tick() == last_tick {
                still += 1;
                if still >= 20 {
                    still = 0;
                    if matches!(ctx.wait(20).await, Err(SkillError::Disconnected)) {
                        return Outcome::Disconnected;
                    }
                }
            } else {
                still = 0;
            }
            last_tick = ctx.tick();
            // Stuck outside a milestone's work (its recovery, a meal): cleared here, never left to fail
            // every step after.
            if ctx.stuck.is_some() {
                unstick(ctx).await;
            }
            let _ = skills::reclaim_ui(ctx).await;
            // A witch near and the player in poor gear: walked away from (slow, its potions short of reach),
            // not fought; its potions killed it at the spawn again and again.
            if ctx.dimension() == crate::nether::OVERWORLD && !ctx.armored() && ctx.alive().is_ok() {
                let me = ctx.me();
                // Every witch seen remembered (no home is founded near their hut).
                let seen: Vec<[i32; 3]> = ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "witch").map(|e| {
                    let f = e.feet();
                    [f.x as i32, f.y as i32, f.z as i32]
                }).collect();
                for w in seen {
                    if !ctx.memory.witches.iter().any(|k| crate::scan::dist2(*k, w) < 16 * 16) {
                        ctx.memory.witches.push(w);
                    }
                }
                let witch = ctx.bot.state().entities.iter().find(|e| short(&e.kind) == "witch" && e.distance_sq(&me) < 16.0 * 16.0).map(|e| e.feet());
                if let Some(w) = witch {
                    ctx.say("a witch near: walked away from");
                    let mut opts = crate::ctx::walk_opts();
                    opts.give_up_ticks = Some(400);
                    if let Err(SkillError::Disconnected) = ctx.walk_with(Goal::Away([w.x as i32, w.y as i32, w.z as i32], 32.0), opts).await {
                        return Outcome::Disconnected;
                    }
                }
            }
            // In the water with a drowned near: out onto the land (it is not fought there).
            if ctx.in_water() && ctx.alive().is_ok() && {
                let me = ctx.me();
                ctx.bot.state().entities.iter().any(|e| short(&e.kind) == "drowned" && e.distance_sq(&me) < 10.0 * 10.0)
            } {
                ctx.say("a drowned near in the water: out onto the land");
                if let Err(SkillError::Disconnected) = skills::to_land(ctx).await {
                    return Outcome::Disconnected;
                }
            }
            // No pickaxe at all (worn out, lost at a death): one made before anything (shut in by its own
            // cobblestone with none, it stood 8900 ticks until a witch killed it).
            if ctx.dimension() == crate::nether::OVERWORLD
                && ctx.memory.reached("wood/mid")
                // By day: the wood for it is fetched outside.
                && !ctx.is_night()
                && !crate::planner::owned_all(&ctx.bot).iter().any(|(n, _)| short(n).ends_with("_pickaxe"))
                && ctx.alive().is_ok()
            {
                ctx.say("no pickaxe: one made first");
                let pick = if crate::planner::count(&ctx.bot, "minecraft:cobblestone") >= 3 { "stone_pickaxe" } else { "wooden_pickaxe" };
                match crate::planner::obtain(ctx, pick, 1).await {
                    Err(SkillError::Disconnected) => return Outcome::Disconnected,
                    Err(e) => ctx.note_error(&e),
                    Ok(()) => {}
                }
            }
            // Out of food and getting hungry (the food went at a death): more hunted first, whatever the
            // milestone; with none the player cannot heal, and walls up to heal for nothing.
            if ctx.dimension() == crate::nether::OVERWORLD
                && crate::milestones::food_in_bag(ctx) < 8
                && ctx.bot.state().player.hunger < 16.0
                // Before the food milestone too, when hurt with nothing to eat: no healing without food (it lay
                // 12000 ticks at 1 hp in a hole, hungry, and the first harm after killed it).
                && (ctx.memory.reached("food") || ctx.bot.state().player.health < 10.0)
                && ctx.alive().is_ok()
            {
                ctx.say("out of food: hunting more");
                ctx.foraging = true;
                let hunted = crate::milestones::food(ctx).await;
                ctx.foraging = false;
                match hunted {
                    Err(SkillError::Disconnected) => return Outcome::Disconnected,
                    Err(e) => {
                        ctx.note_error(&e);
                        let _ = ctx.wait(100).await;
                    }
                    Ok(()) => {}
                }
                continue;
            }
            if ctx.tick() - start_tick > self.max_ticks {
                ctx.say(&format!("out of ticks ({})", self.max_ticks));
                return Outcome::OutOfTicks;
            }
            if let Some(every) = chaos
                && ctx.tick() >= chaos_at
                && ctx.alive().is_ok()
            {
                chaos_at = ctx.tick() + every;
                ctx.say("chaos: killed to test the recovery");
                ctx.bot.client().command("kill @s");
                let _ = ctx.wait(10).await;
            }
            if ctx.alive().is_err() {
                self.deaths += 1;
                // Deaths only count as in a row while nothing gets done between them.
                if ctx.progress.marks > marks_at_death + 1 {
                    deaths_in_a_row = 0;
                }
                marks_at_death = ctx.progress.marks;
                deaths_in_a_row += 1;
                if !recover(ctx).await {
                    return Outcome::Disconnected;
                }
                if deaths_in_a_row >= MAX_DEATHS {
                    return Outcome::Failed(format!("{deaths_in_a_row} deaths in a row"));
                }
                continue;
            }
            // Phases and milestones reached from what the player has; then the next to work on: an optional
            // phase that can be had now (of the milestones up to the current one), else the current
            // milestone's next phase.
            let mut next: Option<(&'static Milestone, &'static Phase)> = None;
            let mut optional: Option<(&'static Milestone, &'static Phase)> = None;
            for m in &MILESTONES {
                let milestone_reached = ctx.memory.reached(m.id);
                let mut pending = false;
                for p in m.phases {
                    let key = p.key(m);
                    // An optional phase is a thing kept (the bed): lost, it is had again.
                    // So is a kept one (the gear a death took): made again, out of the storage.
                    let lost = (p.optional || p.kept) && (ctx.memory.reached(&key) || (p.kept && milestone_reached)) && !(p.done)(ctx);
                    if lost && ctx.alive().is_ok() && ctx.after_death.is_empty() && !reopened.contains(&key) {
                        ctx.memory.reached.retain(|r| *r != key);
                        reopened.push(key.clone());
                        ctx.say(&format!("{key} lost: to be had again"));
                    }
                    if p.kept && reopened.contains(&key) && !ctx.memory.reached(&key) {
                        // Worked on below as the next phase, its milestone reached or not.
                    } else if ctx.memory.reached(&key) || (milestone_reached && !p.optional) {
                        continue;
                    }
                    if (p.done)(ctx) {
                        reopened.retain(|r| *r != key);
                        ctx.memory.reached.push(key.clone());
                        self.mark(ctx, &key, start_tick, started);
                        deposit_due = true;
                        deaths_in_a_row = 0;
                        ctx.memory.save(memory_path);
                        continue;
                    }
                    if p.optional {
                        if optional.is_none() && (p.available)(ctx) && deferred.get(key.as_str()).is_none_or(|t| ctx.tick() >= *t) {
                            optional = Some((m, p));
                        }
                        continue;
                    }
                    pending = true;
                    next = Some((m, p));
                    break;
                }
                if !milestone_reached && !pending {
                    ctx.memory.reached.push(m.id.to_owned());
                    let ticks = ctx.tick() - start_tick;
                    let wall = started.elapsed().as_secs_f64();
                    self.milestone_ticks.push((m.id.to_owned(), ticks, wall));
                    ctx.progress.progressed(ctx.tick());
                    deaths_in_a_row = 0;
                    let line = format!("milestone {} reached ({ticks} ticks, {wall:.0} s wall) stock: {}", m.id, stock(ctx));
                    ctx.say(&line);
                    ctx.memory.save(memory_path);
                }
                if next.is_some() {
                    break;
                }
            }
            if ctx.memory.reached(&self.until) {
                return Outcome::Reached;
            }
            // The bed is had whenever it can be (sheep in sight), not only in its turn: the nights before it
            // are the deadliest.
            if optional.is_none()
                && let Some(bed) = crate::milestones::milestone("bed")
            {
                for p in bed.phases {
                    let key = p.key(bed);
                    if p.optional && !ctx.memory.reached(&key) && !(p.done)(ctx) && (p.available)(ctx) && deferred.get(key.as_str()).is_none_or(|t| ctx.tick() >= *t) {
                        optional = Some((bed, p));
                        break;
                    }
                }
            }
            // The field ripe (or the animals near ready to breed) and the player at home by day: tended.
            if crate::farm::has_field(ctx) && crate::base::near_home(ctx, 64) && !ctx.is_night() && ctx.alive().is_ok() {
                if ctx.tick() >= harvest_at && !crate::farm::ripe(ctx).is_empty() {
                    harvest_at = ctx.tick() + crate::farm::HARVEST_EVERY;
                    match crate::farm::harvest(ctx).await {
                        Err(SkillError::Disconnected) => return Outcome::Disconnected,
                        Err(e) => ctx.note_error(&e),
                        Ok(()) => {}
                    }
                    deposit_due = true;
                } else if ctx.tick() >= breed_at {
                    breed_at = ctx.tick() + crate::farm::BREED_EVERY;
                    match crate::farm::breed(ctx).await {
                        Err(SkillError::Disconnected) => return Outcome::Disconnected,
                        Err(e) => ctx.note_error(&e),
                        Ok(()) => {}
                    }
                }
            }
            // At home with a bag to empty (full, or a phase just reached): the surplus put away.
            if (deposit_due || crate::storage::bag_full(ctx)) && crate::base::near_home(ctx, 48) && ctx.alive().is_ok() && ctx.memory.base.as_ref().is_some_and(|b| !b.chests.is_empty()) {
                deposit_due = false;
                match crate::storage::deposit(ctx).await {
                    Err(SkillError::Disconnected) => return Outcome::Disconnected,
                    Err(e) => ctx.note_error(&e),
                    Ok(()) => {}
                }
            }
            // Stock fallen under a reached phase's low mark: fetched up to its high mark first, one a round.
            if ctx.tick() >= upkeep_at && ctx.dimension() == crate::nether::OVERWORLD && !ctx.is_night() && ctx.alive().is_ok() {
                upkeep_at = ctx.tick() + UPKEEP_EVERY;
                if let Some((what, have, high)) = crate::milestones::shortfalls(ctx).into_iter().next() {
                    ctx.say(&format!("restock {} {have} → {high}", what.trim_start_matches('#')));
                    match crate::milestones::stock_up(ctx, what, high).await {
                        Err(SkillError::Disconnected) => return Outcome::Disconnected,
                        Err(SkillError::Stuck(_)) => unstick(ctx).await,
                        Err(e) => {
                            ctx.note_error(&e);
                            ctx.say(&format!("restock {} failed: {e}", what.trim_start_matches('#')));
                        }
                        Ok(()) => {}
                    }
                    continue;
                }
            }
            let (m, p, is_optional) = match (optional, next) {
                (Some((m, p)), _) => (m, p, true),
                (None, Some((m, p))) => (m, p, false),
                (None, None) => return Outcome::Reached,
            };
            let key = p.key(m);
            if working_on != key {
                working_on = key.clone();
                ctx.say(&format!("{key}: start ({})", p.title));
            }
            let t0 = ctx.tick();
            match (p.work)(ctx).await {
                Ok(()) => {}
                Err(SkillError::Died) => {}
                Err(SkillError::Interrupted("night")) => match skills::shelter(ctx).await {
                    Err(SkillError::Disconnected) => return Outcome::Disconnected,
                    Err(SkillError::Died) | Ok(()) => {}
                    Err(e) => {
                        // Whatever went wrong, time passes before the next try: never a loop in one tick.
                        ctx.note_error(&e);
                        let tick = ctx.tick();
                        ctx.log.collapsed(tick, "shelter failed", &format!("night: shelter failed: {e}"));
                        ctx.sheltering = true;
                        let _ = ctx.wait(200).await;
                        ctx.sheltering = false;
                    }
                },
                Err(SkillError::Interrupted(_)) => {}
                Err(SkillError::Disconnected) => return Outcome::Disconnected,
                Err(e) => {
                    if let SkillError::Stuck(_) = e {
                        // A fresh start: the watch on the spot begins again, and the spot is left by the
                        // next try's plan.
                        unstick(ctx).await;
                    }
                    ctx.note_error(&e);
                    if is_optional {
                        // An optional phase that failed is put off, the next one gone on with.
                        ctx.say(&format!("{key} put off: {e}"));
                        deferred.insert(key.clone(), ctx.tick() + DEFER_TICKS);
                        continue;
                    }
                    let n = failures.entry(key.clone()).or_insert(0);
                    *n += 1;
                    ctx.say(&format!("milestone {} failed ({n}): {e}", m.id));
                    if *n >= MAX_FAILURES {
                        let body = ctx.report_body();
                        let tick = ctx.tick();
                        ctx.log.report(tick, "failed", &format!("milestone {key} failed {n} times; last: {e}"), body);
                        return Outcome::Failed(format!("{key}: {e}"));
                    }
                    // A quick failure waits before the next try (the world may change: day, mobs, drops).
                    if ctx.tick() - t0 < 600 {
                        // And from somewhere else: a spot where the work cannot be done (no room for a
                        // table in a tree's crown) fails it the same way every time.
                        move_off(ctx).await;
                        let wait = 300 * 2u32.pow(*n - 1);
                        if ctx.wait(wait).await.is_err() {
                            continue;
                        }
                    }
                }
            }
        }
    }
}

/// After a death: back up, then to where it died for what it dropped, when that is worth it.
/// False if the connection is gone.
async fn recover(ctx: &mut Ctx) -> bool {
    let tick = ctx.tick();
    let (at, dimension) = (ctx.last_alive.0, ctx.last_alive.1);
    let near: Vec<String> = {
        let me = &ctx.me();
        ctx.bot.state().entities.iter().filter(|e| is_hostile(&e.kind) && e.distance_sq(me) < 16.0 * 16.0).map(|e| short(&e.kind).to_owned()).collect()
    };
    let lava = ctx.bot.block_name(at).is_some_and(|b| b.contains("lava"));
    // The server's death message, once it has come.
    for _ in 0..10 {
        ctx.housekeeping();
        if ctx.death_message.is_some() || ctx.bot.wait_ticks(1).await.is_err() {
            break;
        }
    }
    let cause = if let Some(message) = ctx.death_message.take() {
        if near.is_empty() { message } else { format!("{message} (near {})", near.join(", ")) }
    } else if lava {
        "lava".to_owned()
    } else if near.is_empty() {
        "no hostile near (fall, drowning, starving?)".to_owned()
    } else {
        format!("near {}", near.join(", "))
    };
    // Back alive (the bot respawns by itself).
    for _ in 0..2000 {
        if ctx.bot.state().player.alive {
            break;
        }
        if ctx.bot.wait_ticks(1).await.is_err() {
            return false;
        }
    }
    ctx.deaths_seen = ctx.bot.state().player.deaths;
    // Where it was going when it died is no place to go again (a shot spot it fell from).
    for (_, spot) in ctx.shot_spots.drain() {
        ctx.bad_spots.push(spot);
    }
    if !ctx.after_death.is_empty() {
        // The kit at once (armor first): a respawn among the mobs that killed it gives no time.
        ctx.memory.deaths.push(Death { tick, at, dimension, cause: cause.clone() });
        ctx.say(&format!("died at {} {} {} ({}): {cause}", at[0], at[1], at[2], dimension_name(dimension)));
        for command in ctx.after_death.clone() {
            if let Err(e) = crate::session::kit_step(ctx, &command).await
                && matches!(e, SkillError::Disconnected)
            {
                return false;
            }
        }
        let _ = ctx.wait(10).await;
        ctx.say("stage kit given again after the death");
        return !matches!(ctx.alive(), Err(SkillError::Disconnected));
    }
    ctx.memory.deaths.push(Death { tick, at, dimension, cause: cause.clone() });
    let _ = ctx.wait(20).await;
    // Back at home: what the storage keeps taken out first, so nothing is begun again from nothing.
    if crate::storage::reachable(ctx) {
        match crate::storage::reequip(ctx).await {
            Err(SkillError::Disconnected) => return false,
            Err(e) => ctx.note_error(&e),
            Ok(()) => {}
        }
    }
    // Back at the bed with nothing, at night or among mobs: into the ground at once and up again in the
    // morning (the mobs round the bed killed it four times in a thousand ticks, twelve deaths in a row).
    let threatened = ctx.threat().is_some() || ctx.bot.state().entities.iter().any(|e| is_hostile(&e.kind) && e.distance_sq(&ctx.me()) < 16.0 * 16.0);
    // (Not in the house: its walls keep them out, and a hole in its floor would let them in.)
    if ctx.dimension() == crate::nether::OVERWORLD && (ctx.is_night() || threatened) && !crate::base::inside(ctx) {
        // Up out of their reach on a pillar (zombies killed it in a hole as it dug, seven times in a
        // night); a hole only when there are no blocks to pillar with.
        // Up by day once they are gone, or a while into the morning anyway (a mob that does not burn,
        // in the shade of a swamp, stood by the hole for a whole day).
        let done = |ctx: &Ctx| {
            !ctx.is_night() && ((1500..12_000).contains(&ctx.time_of_day()) || !ctx.bot.state().entities.iter().any(|e| is_hostile(&e.kind) && e.distance_sq(&ctx.me()) < 12.0 * 12.0))
        };
        let top = ctx.feet()[1] + 4;
        // A house near: run into it and shut the door (it respawns with an empty bag, nothing to pillar
        // with, and a hole dug by hand among the zombies was its grave).
        // Not when the house failed it already (deaths minutes apart at its walls: a house with gaps let the
        // skeletons' arrows in, seven deaths in 5000 ticks): away from it then.
        let deaths = &ctx.memory.deaths;
        let again = deaths.len() >= 2 && deaths[deaths.len() - 1].tick.saturating_sub(deaths[deaths.len() - 2].tick) < 2000;
        let home = !again && crate::base::built(ctx, crate::base::Room::Living) && crate::base::near_home(ctx, 64);
        let pillared = !home && skills::has_building_block(ctx) && skills::pillar_up(ctx, top).await.is_ok();
        if home {
            ctx.say("respawned among the mobs: into the house");
            match skills::shelter(ctx).await {
                Err(SkillError::Disconnected) => return false,
                _ => {}
            }
        } else if pillared {
            ctx.say("respawned among the mobs: up on a pillar until the morning");
            ctx.sheltering = true;
            let mut waited = 0;
            while !done(ctx) && waited < 12_000 {
                if let Some(target) = ctx.threat()
                    && ctx.entity(target).is_some_and(|e| e.distance_sq(&ctx.me()) < 3.5 * 3.5)
                {
                    let _ = ctx.fight(target).await;
                }
                if ctx.wait(20).await.is_err() {
                    break;
                }
                waited += 20;
            }
            ctx.sheltering = false;
            let _ = skills::dig_down(ctx, top - 4).await;
        } else {
            // Away from them first (the spawn is where they wait): a hole dug among them is a grave.
            let me = ctx.me();
            let mut near: Vec<[f32; 3]> = ctx.bot.state().entities.iter().filter(|e| is_hostile(&e.kind) && e.distance_sq(&me) < 12.0 * 12.0).map(|e| {
                let f = e.feet();
                [f.x, f.y, f.z]
            }).collect();
            // Away from the witches' places too, weighed thrice (away from the mobs alone led it to their hut,
            // and the skeletons by it shot it).
            if !near.is_empty() {
                let f = ctx.feet();
                for w in ctx.memory.witches.iter().filter(|w| crate::scan::dist2(**w, f) < 96 * 96) {
                    near.extend([[w[0] as f32, w[1] as f32, w[2] as f32]; 3]);
                }
            }
            if !near.is_empty() {
                let n = near.len() as f32;
                let c = near.iter().fold([0.0f32; 3], |a, p| [a[0] + p[0] / n, a[1] + p[1] / n, a[2] + p[2] / n]);
                // Far off: at twenty-four the skeletons still shot it as it dug, death after death through a night.
                let mut opts = crate::ctx::walk_opts();
                opts.give_up_ticks = Some(600);
                let _ = ctx.walk_with(Goal::Away([c[0] as i32, c[1] as i32, c[2] as i32], 48.0), opts).await;
            }
            // (Not into the water: a swamp's spawn led it into a pond, where no hole is dug and it drowned.)
            if ctx.in_water() {
                let _ = skills::to_land(ctx).await;
            }
            ctx.say("respawned among the mobs: away from them and into the ground until they are gone");
            match skills::hole_until(ctx, "dug in after a death", done, 600).await {
                Err(SkillError::Disconnected) => return false,
                _ => {}
            }
        }
    }
    let spawn = ctx.feet();
    let far = crate::scan::dist2(spawn, at) as f64;
    let skip = if dimension != ctx.dimension() {
        Some("another dimension")
    } else if ctx.dimension() == crate::nether::OVERWORLD && ctx.is_night() && !ctx.armored() {
        // Out in the night for them is the next death (twice from its bed to the spot, shot each time).
        Some("night: the player stays in")
    } else if lava {
        Some("lava burnt the drops")
    } else if at[1] < -64 {
        Some("the void")
    } else if far.sqrt() * 5.0 > (DROP_LIFETIME - 600) as f64 {
        Some("too far to get there before they despawn")
    } else if ctx.memory.deaths.iter().rev().skip(1).take(3).any(|d| crate::scan::dist2(d.at, at) < 64) {
        Some("died there before")
    } else {
        None
    };
    let mut line = format!("died at {} {} {} ({}): {cause}", at[0], at[1], at[2], dimension_name(dimension));
    match skip {
        Some(why) => line.push_str(&format!("; drops left: {why}")),
        None => {
            let before: u32 = crate::planner::owned_all(&ctx.bot).iter().map(|(_, c)| c).sum();
            let back = ctx.walk(Goal::Near(at, 2.0)).await;
            if back.is_ok() {
                let _ = skills::collect(ctx, at).await;
            }
            let after: u32 = crate::planner::owned_all(&ctx.bot).iter().map(|(_, c)| c).sum();
            match back {
                Ok(()) => line.push_str(&format!("; back to the spot, picked up {} items", after.saturating_sub(before))),
                Err(e) => line.push_str(&format!("; not back to the spot: {e}")),
            }
        }
    }
    ctx.say(&line);
    !matches!(ctx.alive(), Err(SkillError::Disconnected))
}

/// Clears a stuck: the watch on the spot starts again, a report is written, and the player walks sixteen
/// blocks off so the next try does not start where it stuck.
async fn unstick(ctx: &mut Ctx) {
    let Some(why) = ctx.stuck.take() else { return };
    ctx.stuck_anchor = ([0; 3], 0, 0);
    ctx.progress.progressed(ctx.tick());
    let body = ctx.report_body();
    let tick = ctx.tick();
    ctx.log.report(tick, "stuck", &format!("STUCK: {why}"), body);
    move_off(ctx).await;
}

/// Sixteen blocks off the spot (by the pathfinder, by hand where it finds no way), so the next try does
/// not start where the last one failed.
async fn move_off(ctx: &mut Ctx) {
    let feet = ctx.feet();
    // Held in a column of vines (twisting, weeping, a wall's): the vines broken out of it first, so the
    // next way through is not a climb.
    for dy in -1..=3 {
        let cell = [feet[0], feet[1] + dy, feet[2]];
        if ctx.bot.block_name(cell).is_some_and(|b| b.contains("vines") || short(b) == "vine") {
            let _ = skills::dig(ctx, cell).await;
        }
    }
    let mut opts = crate::ctx::walk_opts();
    opts.give_up_ticks = Some(600);
    for round in 0..3 {
        match ctx.walk_with(Goal::Away(feet, 16.0), opts.clone()).await {
            Ok(()) => return,
            Err(e) if e.fatal() => return,
            Err(e) => {
                ctx.say(&format!("not off the stuck spot: {e}"));
                // No way the pathfinder sees: a step by hand into an open cell, and the walk again.
                if round == 2 || !matches!(skills::nudge(ctx).await, Ok(true)) {
                    return;
                }
            }
        }
    }
}
