//! Fighting several mobs at once without being hit: every hostile near watched (where it is, whether a
//! creeper's fuse burns, which arrows are in flight towards the player), creepers fled the moment they
//! hiss or come close, the shield up towards what threatens most, blows struck as a mob's guard after the
//! last one ends with a step back after each, and the player backing away so no mob gets behind it.
//!
//! [`trial`] is a stage of its own: an arena flattened round the player, mobs summoned about it, and the
//! fight scored (hits taken, explosions, kills).

use std::collections::HashSet;

use acacia_client::proto::types::MetadataFlags1;

use crate::ctx::{Ctx, SkillError, SkillResult};
use crate::knowledge::{is_hostile, short};
use crate::runner::Outcome;

/// How far hostiles are watched.
const WATCH: f32 = 24.0;
/// A creeper this near is fled (its blast reaches seven).
const CREEPER_NEAR: f32 = 4.5;
/// A hissing creeper is fled until this far.
const CREEPER_SAFE: f32 = 9.0;
/// A melee mob's guard after a blow, in ticks.
const GUARD: u64 = 10;
/// Within this a mob is struck (eye to the mob's middle, a little under the bot's own reach).
const STRIKE: f32 = 2.7;
/// A mob within this that is off to the side counts as getting round the player.
const FLANK: f32 = 5.0;
/// Half the arc in front that the shield and the eye cover, degrees.
const FRONT: f32 = 55.0;

/// One hostile as the fight sees it.
#[derive(Debug, Clone)]
pub struct Foe {
    pub id: u64,
    pub kind: String,
    pub at: [f32; 3],
    pub dist: f32,
    pub fuse: bool,
}

impl Foe {
    fn shooter(&self) -> bool {
        matches!(self.kind.as_str(), "skeleton" | "stray" | "bogged" | "pillager" | "witch")
    }

    fn creeper(&self) -> bool {
        self.kind == "creeper"
    }
}

/// The hostiles near, nearest first.
pub fn foes(ctx: &Ctx) -> Vec<Foe> {
    let me = ctx.me();
    let mut out: Vec<Foe> = ctx
        .bot
        .state()
        .entities
        .iter()
        .filter(|e| is_hostile(&e.kind) && e.health().is_none_or(|h| h > 0.0) && e.distance_sq(&me) < WATCH * WATCH && !ctx.is_left_alone(e.runtime_id))
        .filter(|e| !(short(&e.kind) == "enderman" && e.distance_sq(&me) > 9.0))
        .map(|e| {
            let p = e.feet();
            Foe { id: e.runtime_id, kind: short(&e.kind).to_owned(), at: [p.x, p.y, p.z], dist: e.distance_sq(&me).sqrt(), fuse: e.metadata.flags().contains(MetadataFlags1::IGNITED) }
        })
        .collect();
    out.sort_by(|a, b| a.dist.total_cmp(&b.dist));
    out
}

/// An arrow in flight that will pass within reach of the player soon: the way it comes from (x, z).
fn incoming_arrow(ctx: &Ctx) -> Option<[f32; 2]> {
    let me = ctx.me();
    let (mx, my, mz) = (me.x, me.y - 0.8, me.z);
    for e in ctx.bot.state().entities.iter().filter(|e| short(&e.kind) == "arrow") {
        let v = if e.motion.x.abs() + e.motion.z.abs() > 0.05 { &e.motion } else { &e.velocity };
        let speed2 = v.x * v.x + v.z * v.z;
        if speed2 < 0.04 {
            continue;
        }
        // Where along its flight it comes nearest the player, and how near.
        let (dx, dy, dz) = (mx - e.position.x, my - e.position.y, mz - e.position.z);
        let t = (dx * v.x + dy * v.y + dz * v.z) / (speed2 + v.y * v.y);
        if !(0.0..=30.0).contains(&t) {
            continue;
        }
        let (cx, cy, cz) = (e.position.x + v.x * t - mx, e.position.y + v.y * t - my, e.position.z + v.z * t - mz);
        let near = dx * dx + dz * dz < 7.0 * 7.0 && (dx * v.x + dz * v.z) / ((dx * dx + dz * dz).sqrt().max(0.01) * speed2.sqrt()) > 0.7;
        if cx * cx + cy * cy + cz * cz < 3.0 * 3.0 || near {
            let n = speed2.sqrt();
            return Some([-v.x / n, -v.z / n]);
        }
    }
    None
}

/// Whether a draw of the bow is to be given up: an arrow coming, a melee mob within four, a creeper
/// within six.
pub fn draw_threatened(ctx: &Ctx) -> bool {
    let y = ctx.me().y;
    // (Not one two and more below, up a pillar: it cannot come at the player.)
    incoming_arrow(ctx).is_some() || foes(ctx).iter().any(|f| (f.creeper() && f.dist < 6.0 && f.fuse) || (f.creeper() && f.dist < 6.0 && y - f.at[1] < 2.0) || (!f.shooter() && !f.creeper() && f.dist < 4.0 && y - f.at[1] < 2.0))
}

/// A shot at a mob with nothing in the way: no block (the bow's own test) and no other mob within a body's
/// width of the line from the eye (an arrow at a creeper took the zombie in front of it).
pub fn clear_line(ctx: &Ctx, target: u64) -> bool {
    if !crate::nether::clear_shot(ctx, target) {
        return false;
    }
    let Some(t) = ctx.entity(target) else { return false };
    let eye = ctx.bot.eye_position();
    let (tx, ty, tz) = (t.position.x, t.position.y + 0.9, t.position.z);
    let (lx, ly, lz) = (tx - eye[0], ty - eye[1], tz - eye[2]);
    let len2 = (lx * lx + ly * ly + lz * lz).max(0.01);
    !ctx.bot.state().entities.iter().filter(|e| e.runtime_id != target && is_hostile(&e.kind)).any(|e| {
        let (px, py, pz) = (e.position.x - eye[0], e.position.y + 0.9 - eye[1], e.position.z - eye[2]);
        let k = (px * lx + py * ly + pz * lz) / len2;
        if !(0.0..1.0).contains(&k) {
            return false;
        }
        let (cx, cy, cz) = (px - k * lx, py - k * ly, pz - k * lz);
        cx * cx + cy * cy + cz * cz < 0.9 * 0.9
    })
}

/// Degrees of yaw facing from the player along (x, z) (0 faces +z, 90 faces -x).
fn yaw_to(dx: f32, dz: f32) -> f32 {
    (-dx).atan2(dz).to_degrees()
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

/// What the controller sets for one tick.
#[derive(Debug, Default, Clone, Copy)]
struct Move {
    yaw: f32,
    pitch: f32,
    /// The way to walk, (x, z), or none.
    go: Option<[f32; 2]>,
    sprint: bool,
    shield: bool,
    jump: bool,
}

/// The fight's state from tick to tick.
#[derive(Debug, Default)]
pub struct Brawl {
    last_blow: u64,
    /// A creeper being got away from (kept up until it is far, not stopped and begun at the edge).
    fleeing: Option<u64>,
    /// Ticks to step back after a blow.
    backing: u32,
    pub blows: u32,
    /// What it did last tick (for the hit lines).
    pub doing: &'static str,
    /// Walled on three sides where it stands, open towards this yaw (the fight's front).
    fort: Option<([i32; 3], f32)>,
    /// A fort tried here and given up (no blocks, no room).
    no_fort: bool,
    /// Without a shield: dug in once for this fight.
    dug: bool,
    /// Ticks to back away from a creeper struck.
    creeper_backing: u32,
    /// Tries at mending each fort cell.
    mend_tries: std::collections::HashMap<[i32; 3], u32>,
    /// Up a pillar (`ACACIA_COMBAT_PILLAR`): the height of its top.
    pillar: Option<i32>,
    no_pillar: bool,
    /// Without a shield: walled in where it stands (the cell), and since when none was near.
    walled: Option<([i32; 3], u64)>,
    /// With a shield in the walls: out once the mobs that fight up close are gone (the shooters are met
    /// outside), and not walled in again until this tick.
    shielded: bool,
    box_again_at: u64,
}

impl Brawl {
    /// One tick of the fight (the turtle's: the shield up all the time, turned where the most harm comes
    /// from; a blow only when nothing else can strike meanwhile). False when no hostile is near any more.
    pub async fn tick(&mut self, ctx: &mut Ctx) -> SkillResult<bool> {
        if std::env::var("ACACIA_COMBAT_OLD").is_ok() {
            return self.tick_old(ctx).await;
        }
        let foes = foes(ctx);
        self.doing = "?";
        if foes.is_empty() {
            release(ctx);
            return Ok(false);
        }
        // A creeper among others: walled in as without a shield, the shield or not (no shield fight against a
        // creeper in a crowd survived: six rounds of trials, iron armor too; walled in, 0 hits on 11 of 12).
        let creeper_in_crowd = foes.iter().any(|f| f.kind == "creeper" && f.dist < 16.0) && foes.iter().filter(|f| f.dist < 16.0).count() >= 2;
        if !ctx.shield_in_hand() || creeper_in_crowd {
            self.shielded = false;
            return self.tick_bare(ctx, &foes).await;
        }
        // A crowd (three or more near, or melee mobs with a shooter behind them): walled in on four sides,
        // struck at over the wall, the shield up the while; out for the shooters once the rest are dead.
        let close_melee = foes.iter().filter(|f| !f.shooter() && f.dist < 16.0).count();
        let crowd = foes.iter().filter(|f| f.dist < 16.0).count() >= 3 || (close_melee >= 1 && foes.iter().any(|f| f.shooter() && f.dist < 16.0));
        // (`ACACIA_COMBAT_BOX`: tried, with and without a doorway; the mobs never came in reach shut out, and
        // a creeper by the wall killed at a blow: worse than the fort.)
        let boxing = std::env::var("ACACIA_COMBAT_BOX").is_ok();
        if boxing && (self.walled.is_some() || (crowd && close_melee >= 1 && ctx.tick() >= self.box_again_at && self.fort.is_none())) {
            self.shielded = true;
            return self.tick_bare(ctx, &foes).await;
        }
        // Up a pillar against a crowd with a creeper in it (`ACACIA_COMBAT_PILLAR`): out of every melee mob's
        // reach, the bow on them from above.
        if std::env::var("ACACIA_COMBAT_PILLAR").is_ok() {
            if let Some(top) = self.pillar {
                if ctx.feet()[1] >= top {
                    return self.tick_pillar(ctx, &foes).await;
                }
                self.pillar = None;
            }
            let crowd_with_creeper = foes.iter().filter(|f| f.dist < 16.0).count() >= 3 && foes.iter().any(|f| f.creeper() && f.dist < 16.0);
            if !self.no_pillar && crowd_with_creeper && !foes.iter().any(|f| f.dist < 4.0) && crate::skills::building_block(ctx).is_some() {
                self.doing = "pillar";
                release(ctx);
                let top = ctx.feet()[1] + 3;
                match Box::pin(crate::skills::pillar_up(ctx, top)).await {
                    Err(e) if e.fatal() => return Err(e),
                    Err(_) => self.no_pillar = true,
                    Ok(()) => self.pillar = Some(top),
                }
                return Ok(true);
            }
        }
        // A creeper first, before any walls are put up (one by a wall blows it and the player with it) — unless
        // it comes among the melee mobs: then the fort first, while it is still off, and the creeper met at the
        // fort's opening.
        let in_fort = self.fort.is_some();
        let creeper_among = foes.iter().find(|f| f.creeper() && f.dist < 14.0).is_some_and(|c| {
            let nearest_melee = foes.iter().filter(|f| !f.shooter() && !f.creeper()).map(|f| f.dist).fold(f32::MAX, f32::min);
            c.dist + 4.0 > nearest_melee
        });
        let creeper_run = std::env::var("ACACIA_COMBAT_CREEPER_RUN").is_ok();
        let fort_first = !creeper_run && !in_fort && !self.no_fort && creeper_among && !foes.iter().any(|f| f.dist < 4.0);
        if !fort_first && self.creeper_step(ctx, &foes, in_fort).await?.is_some() {
            return Ok(true);
        }
        // Two or more: walled behind and at the sides first (they come only from the front then, where the
        // shield keeps them off), while they are still off.
        if self.fort.is_some_and(|(at, _)| at != ctx.feet()) {
            self.fort = None;
        }
        if self.fort.is_none() && !self.no_fort && foes.iter().filter(|f| f.dist < 16.0).count() >= 2 && !foes.iter().any(|f| f.dist < 3.0) {
            self.doing = "fort";
            release(ctx);
            match fort(ctx, &foes).await {
                Ok(Some(front)) => self.fort = Some((ctx.feet(), front)),
                Ok(None) => self.no_fort = true,
                Err(e) if e.fatal() => return Err(e),
                Err(_) => self.no_fort = true,
            }
            return Ok(true);
        }
        let me = ctx.me();
        let (mx, my, mz) = (me.x, me.y, me.z);
        let dir = |f: &Foe| yaw_to(f.at[0] - mx, f.at[2] - mz);
        let pitch_to = |f: &Foe| {
            let (dx, dz) = (f.at[0] - mx, f.at[2] - mz);
            (-(f.at[1] + 0.9 - my).atan2((dx * dx + dz * dz).sqrt().max(0.1))).to_degrees()
        };
        let arrow = incoming_arrow(ctx);
        let melee: Vec<&Foe> = foes.iter().filter(|f| !f.shooter() && !f.creeper()).collect();
        // What threatens, from which way, how much.
        let mut threats: Vec<(f32, f32)> = Vec::new();
        if let Some([ax, az]) = arrow {
            threats.push((yaw_to(ax, az), 10.0));
        }
        for f in &foes {
            let w = if f.creeper() {
                if f.fuse { 10.0 } else if f.dist < 8.0 { 5.0 } else { 0.0 }
            } else if f.shooter() {
                if f.dist < 20.0 { 2.0 } else { 0.0 }
            } else if f.dist < 6.0 {
                3.0 + (6.0 - f.dist)
            } else {
                0.0
            };
            if w > 0.0 {
                threats.push((dir(f), w));
            }
        }
        // The look that covers most of it within the shield's arc.
        let cover = |yaw: f32| threats.iter().filter(|(d, _)| angle_diff(*d, yaw) <= 70.0).map(|(_, w)| w).sum::<f32>();
        let best = threats.iter().map(|(d, _)| *d).max_by(|a, b| cover(*a).total_cmp(&cover(*b)));
        let nearest = &foes[0];
        let mut m = Move { yaw: best.unwrap_or_else(|| dir(nearest)), pitch: pitch_to(nearest).clamp(-30.0, 30.0), shield: true, ..Move::default() };
        // No melee mob within four, no arrow on its way: the shield to the nearest skeleton in sight.
        if arrow.is_none() && !melee.iter().any(|f| f.dist < 4.0)
            && let Some(sk) = foes.iter().find(|f| f.shooter() && f.kind != "witch" && f.dist < 20.0 && crate::nether::clear_shot(ctx, f.id))
        {
            m.yaw = dir(sk);
        }
        // In the fort: the look kept to its opening (nothing comes from elsewhere), the player kept in it.
        let fort_front = self.fort.map(|(_, front)| front);
        // A gap in its walls filled while nothing is within three.
        if let Some(front) = fort_front
            && !foes.iter().any(|f| f.dist < 3.0)
        {
            let r = front.to_radians();
            let (fx, fz) = ((-r.sin()).round() as i32, r.cos().round() as i32);
            let (lx, lz) = (fz, -fx);
            let f = ctx.feet();
            let gap = [(lx, lz, 2), (-lx, -lz, 2), (-fx, -fz, 3), (-fx + lx, -fz + lz, 3), (-fx - lx, -fz - lz, 3)]
                .iter()
                .flat_map(|&(dx, dz, h)| (0..h).map(move |dy| [f[0] + dx, f[1] + dy, f[2] + dz]))
                .find(|c| !crate::skills::solid(ctx, *c));
            if let Some(cell) = gap
                && self.mend_tries.get(&cell).copied().unwrap_or(0) < 2
            {
                self.doing = "mend the fort";
                *self.mend_tries.entry(cell).or_default() += 1;
                let _ = crate::skills::fill(ctx, cell).await;
                // A tick passes whatever came of it (a fill refused at once took none, and the fight spun).
                ctx.step().await?;
                return Ok(true);
            }
        }
        if let Some(c) = foes.iter().find(|f| f.creeper() && f.dist < 6.0) {
            m.yaw = dir(c);
        }
        if let Some(front) = fort_front {
            let off = (m.yaw - front + 540.0).rem_euclid(360.0) - 180.0;
            m.yaw = front + off.clamp(-45.0, 45.0);
        }
        // A mob near and outside the arc: back off from it, still facing the arc (so it comes round to the
        // front).
        let uncovered: Vec<&Foe> = if fort_front.is_some() { Vec::new() } else { foes.iter().filter(|f| !f.shooter() && f.dist < 4.5 && angle_diff(dir(f), m.yaw) > 70.0).collect() };
        if !uncovered.is_empty() {
            let (sx, sz) = uncovered.iter().fold((0.0, 0.0), |(x, z), f| (x + f.at[0] - mx, z + f.at[2] - mz));
            let n = (sx * sx + sz * sz).sqrt().max(0.01);
            m.go = Some(flee_dir(ctx, &foes, [-sx / n, -sz / n]));
        }
        // A blow: the target in reach and in front, its guard over, no arrow on its way, nothing else
        // close that could strike while the shield is down.
        let target = melee.iter().copied().chain(foes.iter().filter(|f| f.creeper() && !f.fuse)).filter(|f| f.dist < STRIKE + 0.3 && angle_diff(dir(f), m.yaw) <= 60.0).min_by(|a, b| a.dist.total_cmp(&b.dist));
        let others_close = melee.iter().filter(|f| f.dist < 3.5).count() > 1;
        if let Some(t) = target
            && arrow.is_none()
            && uncovered.is_empty()
            && !others_close
            && ctx.tick() >= self.last_blow + GUARD
            && !foes.iter().any(|f| f.creeper() && f.fuse)
        {
            self.doing = "strike";
            let (dx, dz) = (t.at[0] - mx, t.at[2] - mz);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            // (Not a step out of the fort for it.)
            let go = if fort_front.is_some() { None } else { Some([dx / n, dz / n]) };
            apply(ctx, Move { yaw: dir(t), pitch: pitch_to(t), shield: false, go, sprint: go.is_some(), ..Move::default() });
            ctx.step().await?;
            match ctx.bot.click_entity_aimed(t.id, true) {
                Ok(()) => {
                    self.last_blow = ctx.tick();
                    self.blows += 1;
                }
                Err(acacia_bot::ActionError::Disconnected) => return Err(SkillError::Disconnected),
                Err(_) => {}
            }
            apply(ctx, Move { go: None, ..m });
            ctx.step().await?;
            return Ok(true);
        }
        // The bow: for a shooter, a witch or a quiet creeper, with no melee mob within ten and no arrow coming.
        let bow = crate::planner::count(&ctx.bot, "bow") > 0 && crate::planner::count(&ctx.bot, "arrow") > 0;
        let shot = foes.iter().filter(|f| f.creeper() && !f.fuse && f.dist > 6.0).chain(foes.iter().filter(|f| f.shooter())).find(|f| f.dist < 22.0 && clear_line(ctx, f.id));
        if bow
            && arrow.is_none()
            && !melee.iter().any(|f| f.dist < 10.0)
            && !foes.iter().any(|f| f.creeper() && f.dist < 6.0)
            && let Some(t) = shot
        {
            release(ctx);
            self.doing = "shoot";
            let id = t.id;
            Box::pin(crate::nether::shoot(ctx, id)).await?;
            crate::skills::equip_best(ctx, "sword").await;
            return Ok(true);
        }
        // Nothing to strike or shoot: towards the nearest melee mob when it is off (shield up), else hold.
        if m.go.is_none()
            && fort_front.is_none()
            && let Some(f) = melee.first()
            && f.dist > STRIKE
            && !foes.iter().any(|c| c.creeper() && c.dist < 8.0)
        {
            let (dx, dz) = (f.at[0] - mx, f.at[2] - mz);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            m.go = Some([dx / n, dz / n]);
            // Alone and far, no shooter about: at a walk (under the shield the walk is slow).
            if f.dist > 8.0 && !foes.iter().any(|f| f.shooter()) {
                m.shield = false;
                m.sprint = true;
            }
        }
        self.doing = if m.go.is_some() { if uncovered.is_empty() { "advance" } else { "give way" } } else { "guard" };
        apply(ctx, m);
        ctx.step().await?;
        Ok(true)
    }

    /// One tick up the pillar: the shield to an arrow or a hissing creeper, a blow at what climbs up (a
    /// spider), else the bow on the nearest in a clear line, else the shield to the nearest.
    async fn tick_pillar(&mut self, ctx: &mut Ctx, foes: &[Foe]) -> SkillResult<bool> {
        let me = ctx.me();
        let look = |f: &Foe| {
            let (dx, dz) = (f.at[0] - me.x, f.at[2] - me.z);
            let n = (dx * dx + dz * dz).sqrt().max(0.1);
            (yaw_to(dx, dz), (-(f.at[1] + 0.9 - me.y).atan2(n)).to_degrees())
        };
        if let Some([ax, az]) = incoming_arrow(ctx) {
            self.doing = "pillar: arrow";
            apply(ctx, Move { yaw: yaw_to(ax, az), shield: true, ..Move::default() });
            ctx.step().await?;
            return Ok(true);
        }
        if let Some(c) = foes.iter().find(|f| f.creeper() && f.fuse && f.dist < 8.0) {
            self.doing = "pillar: creeper hissing";
            let (yaw, pitch) = look(c);
            apply(ctx, Move { yaw, pitch, shield: true, ..Move::default() });
            ctx.step().await?;
            return Ok(true);
        }
        if let Some(t) = foes.iter().find(|f| f.dist < STRIKE + 0.3 && (me.y - f.at[1]).abs() < 1.5)
            && ctx.tick() >= self.last_blow + GUARD
        {
            self.doing = "pillar: strike";
            let (yaw, pitch) = look(t);
            apply(ctx, Move { yaw, pitch, ..Move::default() });
            ctx.step().await?;
            if ctx.bot.click_entity_aimed(t.id, true).is_ok() {
                self.last_blow = ctx.tick();
                self.blows += 1;
            }
            ctx.step().await?;
            return Ok(true);
        }
        let bow = crate::planner::count(&ctx.bot, "bow") > 0 && crate::planner::count(&ctx.bot, "arrow") > 0;
        // Creepers first, then what shoots, then the rest.
        let order = foes.iter().filter(|f| f.creeper() && !f.fuse).chain(foes.iter().filter(|f| f.shooter())).chain(foes.iter().filter(|f| !f.creeper() && !f.shooter()));
        let shot = order.filter(|f| f.dist < 22.0).find(|f| clear_line(ctx, f.id)).map(|f| f.id);
        if bow && let Some(id) = shot {
            release(ctx);
            self.doing = "pillar: shoot";
            Box::pin(crate::nether::shoot(ctx, id)).await?;
            crate::skills::equip_best(ctx, "sword").await;
            return Ok(true);
        }
        self.doing = "pillar: guard";
        let (yaw, pitch) = look(&foes[0]);
        apply(ctx, Move { yaw, pitch, shield: true, ..Move::default() });
        ctx.step().await?;
        Ok(true)
    }

    /// A creeper dealt with before anything else: shot while it is off, struck back once when close and
    /// quiet (then backed away from), met with the shield (or fled) when it hisses; without a bow kept nine
    /// off. Some(()) when it took the tick.
    async fn creeper_step(&mut self, ctx: &mut Ctx, foes: &[Foe], walled: bool) -> SkillResult<Option<()>> {
        let Some(c) = foes.iter().find(|f| f.creeper() && f.dist < 14.0).cloned() else { return Ok(None) };
        let shield = ctx.shield_in_hand();
        let me = ctx.me();
        let (dx, dz) = (c.at[0] - me.x, c.at[2] - me.z);
        let n = (dx * dx + dz * dz).sqrt().max(0.01);
        let yaw = yaw_to(dx, dz);
        let pitch = (-(c.at[1] + 0.9 - me.y).atan2(n)).to_degrees();
        // Hissing near: the shield to it (a raised one takes the whole blast), or away.
        if c.fuse && c.dist < 7.5 {
            self.doing = "creeper hissing";
            if shield {
                apply(ctx, Move { yaw, pitch, shield: true, ..Move::default() });
            } else if !walled {
                let away = flee_dir(ctx, foes, [-dx / n, -dz / n]);
                apply(ctx, Move { yaw: yaw_to(away[0], away[1]), go: Some(away), sprint: true, ..Move::default() });
            } else {
                apply(ctx, Move { yaw, pitch, ..Move::default() });
            }
            ctx.step().await?;
            return Ok(Some(()));
        }
        // Close and quiet: one blow throws it back out of its fuse's reach; then backed off from.
        if c.dist < 3.2 && ctx.tick() >= self.last_blow + GUARD {
            self.doing = "creeper knocked back";
            apply(ctx, Move { yaw, pitch, go: if walled { None } else { Some([dx / n, dz / n]) }, sprint: !walled, ..Move::default() });
            ctx.step().await?;
            if ctx.bot.click_entity_aimed(c.id, true).is_ok() {
                self.last_blow = ctx.tick();
                self.blows += 1;
                self.creeper_backing = 8;
            }
            ctx.step().await?;
            return Ok(Some(()));
        }
        if self.creeper_backing > 0 && !walled && c.dist < 7.0 {
            self.creeper_backing -= 1;
            self.doing = "back from creeper";
            let away = flee_dir(ctx, foes, [-dx / n, -dz / n]);
            apply(ctx, Move { yaw, pitch, go: Some(away), shield, ..Move::default() });
            ctx.step().await?;
            return Ok(Some(()));
        }
        // Among the melee mobs (`ACACIA_COMBAT_CREEPER_RUN`): away at a sprint until it is four ahead of
        // them (it is the slower), then shot.
        let nearest_melee_run = foes.iter().filter(|f| !f.shooter() && !f.creeper()).map(|f| f.dist).fold(f32::MAX, f32::min);
        if std::env::var("ACACIA_COMBAT_CREEPER_RUN").is_ok() && !walled && !c.fuse && c.dist + 4.0 > nearest_melee_run && nearest_melee_run < 14.0 {
            self.doing = "run to part the creeper";
            let (mut sx, mut sz) = (dx / n, dz / n);
            for f in foes.iter().filter(|f| !f.shooter() && !f.creeper() && f.dist < 14.0) {
                sx += (f.at[0] - me.x) / f.dist.max(1.0);
                sz += (f.at[2] - me.z) / f.dist.max(1.0);
            }
            let k = (sx * sx + sz * sz).sqrt().max(0.01);
            let away = flee_dir(ctx, foes, [-sx / k, -sz / k]);
            apply(ctx, Move { yaw: yaw_to(away[0], away[1]), go: Some(away), sprint: true, ..Move::default() });
            ctx.step().await?;
            return Ok(Some(()));
        }
        // Off: shot (no melee mob near to come while the bow is drawn).
        let bow = crate::planner::count(&ctx.bot, "bow") > 0 && crate::planner::count(&ctx.bot, "arrow") > 0;
        let melee_near = foes.iter().any(|f| !f.shooter() && !f.creeper() && f.dist < 6.0);
        // Only one well ahead of the melee mobs (they come in while the bow is drawn otherwise); with them at
        // its side it is met from the fort, its opening the one way in.
        let nearest_melee = foes.iter().filter(|f| !f.shooter() && !f.creeper()).map(|f| f.dist).fold(f32::MAX, f32::min);
        let ahead = c.dist + 4.0 <= nearest_melee;
        if bow && !c.fuse && c.dist > 4.0 && !melee_near && (ahead || walled) && clear_line(ctx, c.id) {
            release(ctx);
            self.doing = "shoot creeper";
            let id = c.id;
            Box::pin(crate::nether::shoot(ctx, id)).await?;
            crate::skills::equip_best(ctx, "sword").await;
            return Ok(Some(()));
        }
        // No bow: kept nine off (not by one walled in: it stays in its walls).
        if !bow && !walled && c.dist < 9.0 {
            self.doing = "away from creeper";
            let away = flee_dir(ctx, foes, [-dx / n, -dz / n]);
            apply(ctx, Move { yaw: yaw_to(away[0], away[1]), go: Some(away), sprint: true, ..Move::default() });
            ctx.step().await?;
            return Ok(Some(()));
        }
        Ok(None)
    }

    /// Without a shield: no fight with more than one, or with what shoots or blows up; dug in and shut over
    /// the head until they are gone. One melee mob alone is fought.
    async fn tick_bare(&mut self, ctx: &mut Ctx, foes: &[Foe]) -> SkillResult<bool> {
        let walled_now = self.walled.is_some_and(|(cell, _)| cell == ctx.feet());
        if self.creeper_step(ctx, foes, walled_now).await?.is_some() {
            return Ok(true);
        }
        // (Early, while they are still off: walling in takes a while.)
        let near = foes.iter().filter(|f| f.dist < 14.0).count();
        let danger = near >= 2
            || foes.iter().any(|f| (f.creeper() && f.dist < 10.0) || (f.shooter() && f.dist < 16.0 && crate::nether::clear_shot(ctx, f.id)));
        // Walled in: the nearest looked at, struck if it reaches over the wall (a spider); out once none has
        // been near a while.
        if let Some((cell, quiet_since)) = self.walled {
            if ctx.feet() != cell {
                self.walled = None;
            } else {
                let close = if self.shielded { foes.iter().any(|f| !f.shooter() && f.dist < 8.0) } else { foes.iter().any(|f| f.dist < 12.0) };
                let quiet = if close { ctx.tick() } else { quiet_since };
                self.walled = Some((cell, quiet));
                if !close && ctx.tick() > quiet + if self.shielded { 40 } else { 100 } {
                    self.box_again_at = ctx.tick() + 200;
                    self.doing = "out of the walls";
                    release(ctx);
                    let f = ctx.feet();
                    for dy in [1, 0] {
                        let _ = crate::skills::dig(ctx, [f[0] + 1, f[1] + dy, f[2]]).await;
                    }
                    self.walled = None;
                    return Ok(true);
                }
                let t = &foes[0];
                let me = ctx.me();
                let (dx, dz) = (t.at[0] - me.x, t.at[2] - me.z);
                let n = (dx * dx + dz * dz).sqrt().max(0.01);
                let pitch = (-(t.at[1] + 0.9 - me.y).atan2(n)).to_degrees();
                self.doing = "walled in";
                let strike = t.dist < STRIKE + 0.3 && ctx.tick() >= self.last_blow + GUARD;
                // The shield up (towards an arrow on its way, else the nearest), down only for a blow.
                let yaw = match (self.shielded, incoming_arrow(ctx)) {
                    (true, Some([ax, az])) if !strike => yaw_to(ax, az),
                    _ => yaw_to(dx, dz),
                };
                apply(ctx, Move { yaw, pitch, shield: self.shielded && !strike, ..Move::default() });
                if strike {
                    ctx.step().await?;
                    if ctx.bot.click_entity_aimed(t.id, true).is_ok() {
                        self.last_blow = ctx.tick();
                        self.blows += 1;
                    }
                }
                ctx.step().await?;
                return Ok(true);
            }
        }
        if (danger || self.shielded) && crate::skills::building_block(ctx).is_some() {
            self.doing = "wall in";
            release(ctx);
            center(ctx).await?;
            let f = ctx.feet();
            // The four sides first, two high (what keeps the mobs off), then the corners while none is close
            // (a blast comes through a gap there).
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for dy in 0..2 {
                    let cell = [f[0] + dx, f[1] + dy, f[2] + dz];
                    if !crate::skills::solid(ctx, cell) {
                        match crate::skills::fill(ctx, cell).await {
                            Err(e) if e.fatal() => return Err(e),
                            _ => {}
                        }
                    }
                }
            }
            if !foes_close(ctx, 3.0) {
                let mut corners = Vec::new();
                for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                    for dy in 0..2 {
                        corners.push([f[0] + dx, f[1] + dy, f[2] + dz]);
                    }
                }
                for cell in corners {
                    if foes_close(ctx, 3.0) {
                        break;
                    }
                    if !crate::skills::solid(ctx, cell) {
                        match crate::skills::fill(ctx, cell).await {
                            Err(e) if e.fatal() => return Err(e),
                            _ => {}
                        }
                    }
                }
            }
            // With a shield: a doorway opened towards them, so they come one at a time where the shield
            // faces (shut all round, they never come in reach and the fight never ends).
            if self.shielded {
                let me = ctx.me();
                let (mut sx, mut sz) = (0.0, 0.0);
                for f in foes.iter().filter(|f| f.dist < 16.0 && !f.shooter()) {
                    sx += (f.at[0] - me.x) / f.dist.max(1.0);
                    sz += (f.at[2] - me.z) / f.dist.max(1.0);
                }
                let front = (yaw_to(sx, sz) / 90.0).round() * 90.0;
                let r = front.to_radians();
                let (fx, fz) = ((-r.sin()).round() as i32, r.cos().round() as i32);
                for dy in [1, 0] {
                    let _ = crate::skills::dig(ctx, [f[0] + fx, f[1] + dy, f[2] + fz]).await;
                }
                let tick = ctx.tick();
                ctx.log.collapsed(tick, "walled", &format!("walled in, a doorway at yaw {front:.0}"));
                self.fort = Some((ctx.feet(), front));
                self.walled = None;
                return Ok(true);
            }
            let tick = ctx.tick();
            ctx.log.collapsed(tick, "walled", "walled in from the mobs (no shield)");
            self.walled = Some((ctx.feet(), ctx.tick()));
            return Ok(true);
        }
        if danger && !self.dug {
            // No blocks to wall in with: into the ground.
            self.dug = true;
            self.doing = "dig in";
            release(ctx);
            let done = |c: &Ctx| foes_near(c, 12.0) == 0;
            Box::pin(crate::skills::hole_until(ctx, "dug in from the mobs", done, 120)).await?;
            return Ok(true);
        }
        // One alone: met, struck when its guard is over, a step back after.
        let f = &foes[0];
        let me = ctx.me();
        let (dx, dz) = (f.at[0] - me.x, f.at[2] - me.z);
        let n = (dx * dx + dz * dz).sqrt().max(0.01);
        let pitch = (-(f.at[1] + 0.9 - me.y).atan2(n)).to_degrees();
        let mut m = Move { yaw: yaw_to(dx, dz), pitch, ..Move::default() };
        if f.dist < STRIKE + 0.3 && ctx.tick() >= self.last_blow + GUARD {
            self.doing = "strike";
            apply(ctx, Move { go: Some([dx / n, dz / n]), sprint: true, ..m });
            ctx.step().await?;
            if ctx.bot.click_entity_aimed(f.id, true).is_ok() {
                self.last_blow = ctx.tick();
                self.blows += 1;
                self.backing = 4;
            }
            ctx.step().await?;
            return Ok(true);
        }
        if self.backing > 0 {
            self.backing -= 1;
            m.go = Some([-dx / n, -dz / n]);
        } else if f.dist > STRIKE {
            m.go = Some([dx / n, dz / n]);
        }
        self.doing = "one alone";
        apply(ctx, m);
        ctx.step().await?;
        Ok(true)
    }

    /// The first fight (by mob kind, with fleeing from creepers): kept for comparison
    /// (`ACACIA_COMBAT_OLD`).
    async fn tick_old(&mut self, ctx: &mut Ctx) -> SkillResult<bool> {
        let foes = foes(ctx);
        self.doing = "?";
        if foes.is_empty() {
            release(ctx);
            return Ok(false);
        }
        let me = ctx.me();
        let (mx, my, mz) = (me.x, me.y, me.z);
        let from_me = |f: &Foe| [f.at[0] - mx, f.at[2] - mz];
        let mut m = Move::default();
        // Looked at by default: the nearest.
        let face = |f: &Foe| {
            let [dx, dz] = [f.at[0] - mx, f.at[2] - mz];
            let flat = (dx * dx + dz * dz).sqrt().max(0.1);
            (yaw_to(dx, dz), (-(f.at[1] + 0.9 - my).atan2(flat)).to_degrees())
        };
        // A test of the shield alone: the nearest faced, the shield up, nothing else.
        if std::env::var("ACACIA_COMBAT_GUARD_ONLY").is_ok() {
            let f = &foes[0];
            (m.yaw, m.pitch) = face(f);
            m.shield = true;
            self.doing = "guard only";
            apply(ctx, m);
            ctx.step().await?;
            return Ok(true);
        }
        let bow = crate::planner::count(&ctx.bot, "bow") > 0 && crate::planner::count(&ctx.bot, "arrow") > 0;
        let melee_within = |d: f32| foes.iter().any(|f| !f.shooter() && !f.creeper() && f.dist < d);
        // 1. A creeper: shot while it is off (first of all, before it comes near), struck back once when it
        //    is close but quiet, got away from far while it hisses or keeps coming.
        if let Some(c) = foes.iter().find(|f| f.creeper() && f.dist > 5.0 && f.dist < 20.0)
            && bow
            && !melee_within(8.0)
            && !foes.iter().any(|f| f.creeper() && f.dist <= 5.0)
            && crate::nether::clear_shot(ctx, c.id)
        {
            release(ctx);
            self.doing = "shoot creeper";
            let id = c.id;
            Box::pin(crate::nether::shoot(ctx, id)).await?;
            crate::skills::equip_best(ctx, "sword").await;
            return Ok(true);
        }
        if self.fleeing.is_some_and(|id| !foes.iter().any(|f| f.id == id && f.dist < CREEPER_SAFE)) {
            self.fleeing = None;
        }
        if let Some(c) = foes.iter().find(|f| f.creeper() && !f.fuse && f.dist < 3.2 && self.fleeing != Some(f.id))
            && ctx.tick() >= self.last_blow + GUARD
        {
            // In reach and quiet: a sprinting blow throws it back out of its fuse's range.
            self.doing = "strike creeper";
            (m.yaw, m.pitch) = face(c);
            apply(ctx, Move { go: Some({ let [dx, dz] = from_me(c); let n = (dx * dx + dz * dz).sqrt().max(0.01); [dx / n, dz / n] }), sprint: true, ..m });
            ctx.step().await?;
            if ctx.bot.click_entity_aimed(c.id, true).is_ok() {
                self.last_blow = ctx.tick();
                self.blows += 1;
            }
            self.fleeing = Some(c.id);
            ctx.step().await?;
            return Ok(true);
        }
        if let Some(c) = foes.iter().find(|f| f.creeper() && (Some(f.id) == self.fleeing || f.dist < CREEPER_NEAR || (f.fuse && f.dist < CREEPER_SAFE))) {
            self.fleeing = Some(c.id);
            self.doing = "flee creeper";
            let [dx, dz] = from_me(c);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            let away = flee_dir(ctx, &foes, [-dx / n, -dz / n]);
            (m.yaw, m.pitch) = face(c);
            m.go = Some(away);
            m.sprint = true;
            apply(ctx, m);
            let tick = ctx.tick();
            ctx.log.collapsed(tick, "creeper", &format!("creeper at {:.1}{}: away", c.dist, if c.fuse { " hissing" } else { "" }));
            ctx.step().await?;
            return Ok(true);
        }
        // 2. (Tried, `ACACIA_COMBAT_KITE`: two or more that fight up close near at once run from, to string
        //    them out. Worse in the trials: the player never turned to fight, and died.)
        let close: Vec<&Foe> = foes.iter().filter(|f| !f.shooter() && f.dist < 7.0).collect();
        if close.len() >= 2 && std::env::var("ACACIA_COMBAT_KITE").is_ok() {
            let (mut sx, mut sz) = (0.0, 0.0);
            for f in &close {
                let w = 1.0 / f.dist.max(0.5);
                sx += (f.at[0] - mx) * w;
                sz += (f.at[2] - mz) * w;
            }
            let n = (sx * sx + sz * sz).sqrt().max(0.01);
            let away = flee_dir(ctx, &foes, [-sx / n, -sz / n]);
            m.yaw = yaw_to(away[0], away[1]);
            m.pitch = 0.0;
            m.go = Some(away);
            m.sprint = true;
            // A jump now and then keeps the sprint up over a lip.
            m.jump = ctx.bot.movement().is_some_and(|mv| mv.on_ground()) && ctx.tick() % 12 == 0;
            self.doing = "kite";
            apply(ctx, m);
            ctx.step().await?;
            return Ok(true);
        }
        // 3. Shot at: the shield towards the arrow.
        let arrow = incoming_arrow(ctx);
        // 3. The mob to deal with: the nearest that fights up close, else the nearest shooter, else the
        //    nearest creeper (struck from range, or as it comes).
        let melee: Vec<&Foe> = foes.iter().filter(|f| !f.shooter() && !f.creeper()).collect();
        // A witch first, unless a melee mob is on the player: from range it throws its potions (no shield
        // stops a splash) and drinks its healing, so it is killed fast.
        let witch = foes.iter().find(|f| f.kind == "witch" && f.dist < 20.0);
        // Then a skeleton in the open (they do most of the harm): rushed while no melee mob is near.
        let skeleton = foes.iter().find(|f| f.shooter() && f.kind != "witch" && f.dist < 20.0 && crate::nether::clear_shot(ctx, f.id));
        let focus = witch
            .filter(|_| !melee.iter().any(|f| f.dist < 3.5))
            .or_else(|| skeleton.filter(|_| std::env::var("ACACIA_COMBAT_RUSH").is_ok() && !melee.iter().any(|f| f.dist < 5.0)))
            .or_else(|| melee.first().copied().filter(|f| f.dist < 8.0))
            .or_else(|| foes.iter().find(|f| f.shooter()))
            .or_else(|| foes.first())
            .expect("a foe");
        (m.yaw, m.pitch) = face(focus);
        // A bow for what is off and alone: a shooter, a creeper (no melee mob near to come at the player
        // while it draws).
        // (Not with a creeper about: a draw is twenty ticks blind to what comes.)
        let near_melee = melee.iter().any(|f| f.dist < 9.0) || foes.iter().any(|f| f.creeper() && f.dist < 10.0);
        if bow && !near_melee && arrow.is_none() && (focus.shooter() || focus.creeper()) && focus.dist > 5.0 && focus.dist < 22.0 && crate::nether::clear_shot(ctx, focus.id) {
            release(ctx);
            self.doing = "shoot";
            let id = focus.id;
            Box::pin(crate::nether::shoot(ctx, id)).await?;
            crate::skills::equip_best(ctx, "sword").await;
            return Ok(true);
        }
        // 4. Where to stand: no mob round the side or behind. Off the front arc and near: back away from
        //    them all, facing them.
        let flanked = foes.iter().any(|f| f.dist < FLANK && !f.creeper() && angle_diff(yaw_to(f.at[0] - mx, f.at[2] - mz), m.yaw) > FRONT);
        let crowd = melee.iter().filter(|f| f.dist < 4.0).count();
        if flanked || crowd >= 2 {
            let (mut sx, mut sz) = (0.0, 0.0);
            for f in foes.iter().filter(|f| f.dist < 10.0) {
                let w = 1.0 / f.dist.max(0.5);
                sx += (f.at[0] - mx) * w;
                sz += (f.at[2] - mz) * w;
            }
            let n = (sx * sx + sz * sz).sqrt().max(0.01);
            m.go = Some(flee_dir(ctx, &foes, [-sx / n, -sz / n]));
            // Facing the middle of them while backing off, so the shield covers most.
            m.yaw = yaw_to(sx, sz);
        }
        // 5. A blow at the focus when it is in reach and its guard is over; otherwise the shield up.
        let reach = focus.dist < STRIKE + 0.3;
        let ready = ctx.tick() >= self.last_blow + GUARD;
        if arrow.is_none() && reach && ready && !focus.creeper_close() {
            self.doing = "strike";
            // The shield kept up through the blow (`ACACIA_COMBAT_STRIKE_GUARDED`), or lowered for it; the
            // blow struck at a sprint (it throws the mob back the further).
            let guarded = std::env::var("ACACIA_COMBAT_STRIKE_GUARDED").is_ok();
            let [dx, dz] = from_me(focus);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            apply(ctx, Move { shield: guarded, go: Some([dx / n, dz / n]), sprint: true, ..m });
            if !guarded {
                ctx.step().await?;
            }
            match ctx.bot.click_entity_aimed(focus.id, true) {
                Ok(()) => {
                    self.last_blow = ctx.tick();
                    self.blows += 1;
                    self.backing = 3;
                }
                Err(acacia_bot::ActionError::Disconnected) => return Err(SkillError::Disconnected),
                Err(_) => {}
            }
            ctx.step().await?;
            return Ok(true);
        }
        if let Some([ax, az]) = arrow {
            m.yaw = yaw_to(ax, az);
            m.shield = true;
        }
        // The shield up for what is near; for the skeletons, only when an arrow is coming (the walk under
        // it is slow, and a skeleton is outrun at a sprint).
        m.shield = m.shield || melee.iter().any(|f| f.dist < 6.0) || foes.iter().any(|f| f.shooter() && f.kind != "witch" && f.dist < 18.0);
        // Under the shield with no melee mob in reach: faced to the shooters, where the arrows come from.
        let shooters: Vec<&Foe> = foes.iter().filter(|f| f.shooter() && f.kind != "witch" && f.dist < 20.0).collect();
        if !shooters.is_empty() && arrow.is_none() && !melee.iter().any(|f| f.dist < 4.0) && m.shield {
            let (sx, sz) = shooters.iter().fold((0.0, 0.0), |(x, z), f| (x + f.at[0] - mx, z + f.at[2] - mz));
            m.yaw = yaw_to(sx, sz);
        }
        if self.backing > 0 && m.go.is_none() {
            self.backing -= 1;
            let yaw = m.yaw.to_radians();
            m.go = Some([yaw.sin(), -yaw.cos()]);
        } else if m.go.is_none() && std::env::var("ACACIA_COMBAT_RUSH").is_ok() && focus.shooter() && focus.kind != "witch" && focus.dist > STRIKE {
            // At a skeleton: at a sprint, weaving (its arrows go where the player was), the shield up only
            // for an arrow on its way.
            let [dx, dz] = from_me(focus);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            let weave = if (ctx.tick() / 10) % 2 == 0 { 0.7 } else { -0.7 };
            m.go = Some([dx / n - dz / n * weave, dz / n + dx / n * weave]);
            m.shield = arrow.is_some();
            m.sprint = !m.shield;
            if !m.shield {
                (m.yaw, m.pitch) = face(focus);
            }
        } else if m.go.is_none() && !focus.creeper() && !focus.shooter() && focus.dist <= STRIKE + 0.5 {
            // A melee mob in reach, its guard not yet over: round it (circling, the shield up), so the others
            // come at the front and not the back.
            let [dx, dz] = from_me(focus);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            let side = if (ctx.tick() / 40) % 2 == 0 { 1.0 } else { -1.0 };
            m.go = Some([-dz / n * side, dx / n * side]);
        } else if m.go.is_none() && focus.kind == "witch" && focus.dist > STRIKE {
            // At a witch: fast and weaving (its potions are thrown where the player was going).
            let [dx, dz] = from_me(focus);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            let weave = if (ctx.tick() / 8) % 2 == 0 { 0.6 } else { -0.6 };
            m.go = Some([dx / n - dz / n * weave, dz / n + dx / n * weave]);
            m.sprint = true;
            m.shield = false;
        } else if m.go.is_none() && focus.dist > STRIKE && !focus.creeper() {
            // Towards the focus (with the shield up when anything shoots).
            let [dx, dz] = from_me(focus);
            let n = (dx * dx + dz * dz).sqrt().max(0.01);
            m.go = Some([dx / n, dz / n]);
            m.sprint = !m.shield && focus.dist > 6.0;
            // Not up while closing on a lone melee mob far off: the walk is slow under the shield.
            if !foes.iter().any(|f| f.shooter()) && focus.dist > 6.0 {
                m.shield = false;
            }
        }
        self.doing = match (m.go.is_some(), m.shield, flanked || crowd >= 2) {
            (true, _, true) => "back off",
            (true, true, false) => "close in (shield)",
            (true, false, false) => "close in",
            (false, true, _) => "guard",
            (false, false, _) => "wait",
        };
        apply(ctx, m);
        ctx.step().await?;
        Ok(true)
    }
}

impl Foe {
    fn creeper_close(&self) -> bool {
        self.creeper() && (self.fuse || self.dist < CREEPER_NEAR)
    }
}

/// Steps to the middle of the cell the player stands in (off it, its body reaches into the next cells and
/// the server takes no block there).
async fn center(ctx: &mut Ctx) -> SkillResult {
    for _ in 0..12 {
        let me = ctx.me();
        let f = ctx.feet();
        let (dx, dz) = (f[0] as f32 + 0.5 - me.x, f[2] as f32 + 0.5 - me.z);
        if dx.abs() < 0.15 && dz.abs() < 0.15 {
            break;
        }
        let yaw = ctx.bot.controls().map_or(0.0, |c| c.yaw);
        let n = (dx * dx + dz * dz).sqrt().max(0.01);
        apply(ctx, Move { yaw, go: Some([dx / n, dz / n]), shield: true, ..Move::default() });
        ctx.step().await?;
    }
    release(ctx);
    ctx.step().await
}

/// Fills the cells (walls) not yet solid, a few tries each; how many are solid after.
async fn wall_cells(ctx: &mut Ctx, cells: &[[i32; 3]]) -> SkillResult<usize> {
    for round in 0..3 {
        let todo: Vec<[i32; 3]> = cells.iter().copied().filter(|c| !crate::skills::solid(ctx, *c)).collect();
        if todo.is_empty() {
            break;
        }
        if round > 0 {
            center(ctx).await?;
        }
        for cell in todo {
            match crate::skills::fill(ctx, cell).await {
                Err(e) if e.fatal() => return Err(e),
                _ => {}
            }
        }
    }
    Ok(cells.iter().filter(|c| crate::skills::solid(ctx, **c)).count())
}

/// Walls two high on the player's left, right, back and back corners, the way open towards the foes
/// (their weighted middle): the yaw of the opening, or none when there were no blocks or no room.
async fn fort(ctx: &mut Ctx, foes: &[Foe]) -> SkillResult<Option<f32>> {
    if crate::skills::building_block(ctx).is_none() {
        return Ok(None);
    }
    let me = ctx.me();
    let (mut sx, mut sz) = (0.0, 0.0);
    for f in foes.iter().filter(|f| f.dist < 16.0) {
        let w = 1.0 / f.dist.max(1.0);
        sx += (f.at[0] - me.x) * w;
        sz += (f.at[2] - me.z) * w;
    }
    // The opening along the nearest of the four ways to them.
    let front = yaw_to(sx, sz);
    let snapped = (front / 90.0).round() * 90.0;
    let r = snapped.to_radians();
    let (fx, fz) = ((-r.sin()).round() as i32, r.cos().round() as i32);
    let (lx, lz) = (fz, -fx);
    center(ctx).await?;
    let f = ctx.feet();
    // The corners first (on the ground, against nothing yet but it), then the sides and the back; the
    // back and its corners three high (arrows come over two).
    let cols = [(lx, lz), (-lx, -lz), (-fx, -fz), (-fx + lx, -fz + lz), (-fx - lx, -fz - lz)];
    let order = [3usize, 4, 0, 1, 2];
    let mut cells = Vec::new();
    for i in order {
        let (dx, dz) = cols[i];
        let high = if i >= 2 { 3 } else { 2 };
        for dy in 0..high {
            cells.push([f[0] + dx, f[1] + dy, f[2] + dz]);
        }
    }
    let before = cells.iter().filter(|c| crate::skills::solid(ctx, **c)).count();
    let solid = wall_cells(ctx, &cells).await?;
    let placed = solid.saturating_sub(before);
    let walled = cols.iter().filter(|(dx, dz)| (0..2).all(|dy| crate::skills::solid(ctx, [f[0] + dx, f[1] + dy, f[2] + dz]))).count();
    let tick = ctx.tick();
    ctx.log.collapsed(tick, "fort", &format!("walled in on three sides ({placed} blocks, {walled} of 5 columns), open at yaw {snapped:.0}"));
    // Left, right and back are what count (a corner left open is a mob's way in only now and then).
    let sides = cols[..3].iter().all(|(dx, dz)| (0..2).all(|dy| crate::skills::solid(ctx, [f[0] + dx, f[1] + dy, f[2] + dz])));
    Ok((sides || walled >= 4).then_some(snapped))
}

/// The way to back off: the wanted one, turned aside from a wall or a drop when it leads into one, and
/// from any other mob in that way.
fn flee_dir(ctx: &Ctx, foes: &[Foe], want: [f32; 2]) -> [f32; 2] {
    let me = ctx.me();
    let feet = ctx.feet();
    let open = |d: [f32; 2]| {
        (1..=2).all(|k| {
            let x = (me.x + d[0] * k as f32 * 1.2).floor() as i32;
            let z = (me.z + d[1] * k as f32 * 1.2).floor() as i32;
            let body = [x, feet[1], z];
            let floor = [x, feet[1] - 1, z];
            !crate::skills::solid(ctx, body) && !crate::skills::solid(ctx, [x, feet[1] + 1, z]) && crate::skills::solid(ctx, floor)
        }) && !foes.iter().any(|f| {
            let (fx, fz) = (f.at[0] - me.x, f.at[2] - me.z);
            f.dist < 4.0 && (fx * d[0] + fz * d[1]) / f.dist.max(0.1) > 0.5
        })
    };
    let base = want[1].atan2(want[0]);
    for turn in [0.0f32, 30.0, -30.0, 60.0, -60.0, 90.0, -90.0, 135.0, -135.0] {
        let a = base + turn.to_radians();
        let d = [a.cos(), a.sin()];
        if open(d) {
            return d;
        }
    }
    want
}

/// The controls set for a tick: the look, a walk (as keys relative to the look), the shield (a sneak with
/// it in the off hand), a sprint.
fn apply(ctx: &mut Ctx, m: Move) {
    let Some(c) = ctx.bot.controls() else { return };
    c.yaw = m.yaw;
    c.pitch = m.pitch.clamp(-60.0, 60.0);
    c.sneak = m.shield;
    c.jump = m.jump;
    match m.go {
        Some([gx, gz]) => {
            // Facing (x, z) = (-sin yaw, cos yaw); its left (cos yaw, sin yaw).
            let y = m.yaw.to_radians();
            let (fx, fz) = (-y.sin(), y.cos());
            let (lx, lz) = (y.cos(), y.sin());
            let f = gx * fx + gz * fz;
            let l = gx * lx + gz * lz;
            c.forward = if f > 0.35 { 1.0 } else if f < -0.35 { -1.0 } else { 0.0 };
            c.strafe = if l > 0.35 { 1.0 } else if l < -0.35 { -1.0 } else { 0.0 };
            c.sprint = m.sprint && c.forward > 0.0 && !m.shield;
        }
        None => {
            c.forward = 0.0;
            c.strafe = 0.0;
            c.sprint = false;
        }
    }
}

/// The controls let go (the shield down, no walk).
pub fn release(ctx: &mut Ctx) {
    if let Some(c) = ctx.bot.controls() {
        c.stop();
        c.sneak = false;
    }
}

/// Fights every hostile near until none is left (or `max` ticks pass).
pub async fn brawl(ctx: &mut Ctx, max: u64) -> SkillResult {
    let start = ctx.tick();
    crate::skills::equip_best(ctx, "sword").await;
    let mut b = Brawl::default();
    ctx.guarded_draw = true;
    while ctx.tick() < start + max {
        ctx.alive()?;
        // Done when none is near any more (one far off behind a wall is no fight).
        if foes(ctx).iter().all(|f| f.dist > 16.0) {
            break;
        }
        let before = ctx.tick();
        if !b.tick(ctx).await? {
            break;
        }
        // A round that let no tick pass is never left to spin.
        if ctx.tick() == before {
            ctx.step().await?;
        }
    }
    ctx.guarded_draw = false;
    release(ctx);
    Ok(())
}

/// Whether a hostile is within `d`.
fn foes_close(ctx: &Ctx, d: f32) -> bool {
    foes(ctx).iter().any(|f| f.dist < d)
}

/// How many hostiles are within `d`.
pub fn foes_near(ctx: &Ctx, d: f32) -> usize {
    foes(ctx).iter().filter(|f| f.dist < d).count()
}

/// The mobs a trial stage summons.
pub fn trial_foes(stage: &str) -> Option<&'static [&'static str]> {
    Some(match stage {
        "combat-zombie" => &["zombie"],
        "combat-skeleton" => &["skeleton"],
        "combat-creeper" => &["creeper"],
        "combat-spider" => &["spider"],
        "combat-witch" => &["witch"],
        "combat-pack" => &["zombie", "zombie", "zombie"],
        "combat-early-pack" => &["zombie", "zombie", "zombie"],
        "combat-group-iron" => &["zombie", "zombie", "spider", "skeleton", "skeleton", "creeper", "witch"],
        "combat-horde-iron" => &["zombie", "zombie", "zombie", "spider", "skeleton", "skeleton", "skeleton", "creeper", "witch"],
        "combat-early-group" => &["zombie", "zombie", "spider", "skeleton", "creeper"],
        "combat-group" => &["zombie", "zombie", "spider", "skeleton", "skeleton", "creeper", "witch"],
        "combat-horde" => &["zombie", "zombie", "zombie", "spider", "skeleton", "skeleton", "skeleton", "creeper", "witch"],
        _ => return None,
    })
}

/// A trial: the arena (flat stone, forty across, cleared of everything else) round the player, the stage's
/// mobs summoned about it eleven off, and the fight until they are all dead. Passed with every mob dead,
/// no hit taken and no blast; the line says the kills, the hits, the ticks and the health left.
pub async fn trial(ctx: &mut Ctx, stage: &str) -> Outcome {
    if stage == "combat-arc" {
        return arc_trial(ctx).await;
    }
    let Some(kinds) = trial_foes(stage) else { return Outcome::Failed(format!("no trial {stage}")) };
    let f = ctx.feet();
    let (x, y, z) = (f[0], f[1], f[2]);
    if !arena(ctx).await {
        return Outcome::Disconnected;
    }
    trial_fight(ctx, stage, kinds, x, y, z).await
}

/// The arena: forty across of flat stone round the player, everything else gone, day for good, the
/// player whole. False if the connection went.
async fn arena(ctx: &mut Ctx) -> bool {
    let f = ctx.feet();
    let (x, y, z) = (f[0], f[1], f[2]);
    let setup = [
        format!("fill {} {} {} {} {} {} air", x - 20, y, z - 20, x + 20, y + 8, z + 20),
        format!("fill {} {} {} {} {} {} stone", x - 20, y - 1, z - 20, x + 20, y - 1, z + 20),
        "kill @e[type=!player]".to_owned(),
        "time set day".to_owned(),
        "weather clear".to_owned(),
        "gamerule doDaylightCycle false".to_owned(),
        "effect @s clear".to_owned(),
        "effect @s instant_health 1 10".to_owned(),
    ];
    for c in setup {
        ctx.bot.client().command(&c);
        if ctx.wait(3).await.is_err() {
            return false;
        }
    }
    ctx.wait(20).await.is_ok()
}

/// How far round from the look the shield keeps a blow off: the player held still facing one way,
/// shield up, a husk set on it from each of a row of angles in turn, the hits from each counted.
async fn arc_trial(ctx: &mut Ctx) -> Outcome {
    if !arena(ctx).await {
        return Outcome::Disconnected;
    }
    let f = ctx.feet();
    let (x, y, z) = (f[0] as f32 + 0.5, f[1], f[2] as f32 + 0.5);
    let mut lines = Vec::new();
    for angle in [0.0f32, 30.0, 45.0, 60.0, 75.0, 90.0, 110.0, 135.0, 180.0] {
        ctx.bot.client().command("kill @e[type=!player]");
        ctx.bot.client().command("effect @s instant_health 1 10");
        let _ = ctx.wait(10).await;
        // The look is yaw 0 (+z); the husk comes from `angle` round from it.
        let a = angle.to_radians();
        let (dx, dz) = (-a.sin(), a.cos());
        ctx.bot.client().command(&format!("tp @s {x:.1} {y} {z:.1}"));
        ctx.bot.client().command(&format!("summon husk {:.1} {y} {:.1}", x + 4.0 * dx, z + 4.0 * dz));
        let mut hp = ctx.bot.state().player.health;
        let mut hits = 0;
        for _ in 0..100 {
            apply(ctx, Move { yaw: 0.0, pitch: 0.0, shield: true, ..Move::default() });
            if ctx.step().await.is_err() {
                return Outcome::Disconnected;
            }
            let now = ctx.bot.state().player.health;
            if now < hp - 0.01 {
                hits += 1;
            }
            hp = now;
            if ctx.alive().is_err() {
                return Outcome::Failed("died".into());
            }
        }
        lines.push(format!("{angle:.0}: {hits}"));
    }
    release(ctx);
    ctx.say(&format!("shield arc (hits in 100 ticks by the husk's angle from the look, degrees): {}", lines.join(", ")));
    Outcome::Reached
}

/// The fight of a trial, its mobs summoned round (x, y, z).
async fn trial_fight(ctx: &mut Ctx, stage: &str, kinds: &[&str], x: i32, y: i32, z: i32) -> Outcome {
    let n = kinds.len();
    for (i, kind) in kinds.iter().enumerate() {
        let a = std::f32::consts::TAU * i as f32 / n as f32;
        let (sx, sz) = (x as f32 + 0.5 + 11.0 * a.cos(), z as f32 + 0.5 + 11.0 * a.sin());
        ctx.bot.client().command(&format!("summon {kind} {sx:.1} {y} {sz:.1}"));
    }
    // Not burnt by the day: the fight is what kills them (the trials are of the night's mobs).
    ctx.bot.client().command("effect @e[type=!player] fire_resistance 600 0 true");
    if ctx.wait(10).await.is_err() {
        return Outcome::Disconnected;
    }
    let mut seen: HashSet<u64> = foes(ctx).iter().map(|f| f.id).collect();
    let summoned = seen.len();
    let start_ids: Vec<u64> = seen.iter().copied().collect();
    crate::skills::equip_best(ctx, "sword").await;
    let start = ctx.tick();
    let mut hp = ctx.bot.state().player.health;
    let (mut hits, mut blasts, mut damage) = (0u32, 0u32, 0.0f32);
    let mut b = Brawl::default();
    ctx.guarded_draw = true;
    let outcome = loop {
        // The first days' trials are of staying alive (the mobs may outlast the player's hole).
        if stage.starts_with("combat-early") && ctx.tick() > start + 2400 {
            break Outcome::Reached;
        }
        if ctx.tick() > start + 6000 {
            break Outcome::Failed("out of time".into());
        }
        if ctx.alive().is_err() {
            break Outcome::Failed("died".into());
        }
        let now = ctx.bot.state().player.health;
        if now < hp - 0.01 {
            hits += 1;
            damage += hp - now;
            // A blast: a creeper gone at once from near the player.
            let by = nearest_kind(ctx);
            if by.as_deref() == Some("creeper") || hp - now > 6.0 {
                blasts += 1;
            }
            let t = ctx.tick();
            let near: Vec<String> = foes(ctx).iter().take(6).map(|f| format!("{}{}@{:.1}", f.kind, if f.fuse { "!" } else { "" }, f.dist)).collect();
            let me = ctx.me();
            let arrows: Vec<String> = ctx
                .bot
                .state()
                .entities
                .iter()
                .filter(|e| short(&e.kind).contains("arrow"))
                .map(|e| format!("{}@{:.1} v({:.2},{:.2},{:.2}) m({:.2},{:.2},{:.2})", short(&e.kind), e.distance_sq(&me).sqrt(), e.velocity.x, e.velocity.y, e.velocity.z, e.motion.x, e.motion.y, e.motion.z))
                .take(4)
                .collect();
            let yaw = ctx.bot.controls().map_or(0.0, |c| c.yaw);
            ctx.say(&format!("hit at t+{}: {:.1} hp lost while '{}' yaw {yaw:.0} (near: {}) arrows: [{}] incoming {:?}", t - start, hp - now, b.doing, near.join(" "), arrows.join("; "), incoming_arrow(ctx)));
            let _ = by;
        }
        hp = now;
        for f in foes(ctx) {
            seen.insert(f.id);
        }
        // The trial is of the mobs it summoned: done once they are all dead (others come by from the wild
        // round the arena and drew the fight out to its end).
        if !start_ids.is_empty() && start_ids.iter().all(|id| ctx.entity(*id).is_none()) {
            break Outcome::Reached;
        }
        let before = ctx.tick();
        match b.tick(ctx).await {
            Ok(true) if ctx.tick() == before => {
                if ctx.step().await.is_err() {
                    break Outcome::Disconnected;
                }
            }
            Ok(true) => {}
            Ok(false) => break Outcome::Reached,
            Err(SkillError::Disconnected) => break Outcome::Disconnected,
            Err(e) => break Outcome::Failed(e.to_string()),
        }
    };
    release(ctx);
    // (The summoned ones still alive; those come by from the wild are not the trial's.)
    let alive = start_ids.iter().filter(|id| ctx.entity(**id).is_some()).count();
    let kills = seen.len().saturating_sub(alive);
    let line = format!(
        "trial {stage}: {kills}/{} killed ({summoned} seen at the start), {hits} hits ({damage:.1} hp), {blasts} blasts, {} blows, {} ticks, {:.1} hp left",
        seen.len(),
        b.blows,
        ctx.tick() - start,
        ctx.bot.state().player.health
    );
    ctx.say(&line);
    match outcome {
        Outcome::Reached if stage.starts_with("combat-early") && hits <= 2 && blasts == 0 => Outcome::Reached,
        // In armor the trial is of coming through: every mob dead, the player alive (its hits told).
        Outcome::Reached if stage.ends_with("-iron") && alive == 0 => Outcome::Reached,
        Outcome::Reached if hits == 0 && blasts == 0 && alive == 0 => Outcome::Reached,
        Outcome::Reached => Outcome::Failed(format!("{hits} hits, {blasts} blasts")),
        o => o,
    }
}

/// The kind of the hostile nearest the player.
fn nearest_kind(ctx: &Ctx) -> Option<String> {
    let me = ctx.me();
    ctx.bot.state().entities.nearest(&me, |e| is_hostile(&e.kind)).map(|e| short(&e.kind).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_faces_the_way_minecraft_turns() {
        assert!((yaw_to(0.0, 1.0) - 0.0).abs() < 0.01);
        assert!((yaw_to(-1.0, 0.0) - 90.0).abs() < 0.01);
        assert!((yaw_to(1.0, 0.0) + 90.0).abs() < 0.01);
        assert!((angle_diff(170.0, -170.0) - 20.0).abs() < 0.01);
    }

    #[test]
    fn every_trial_names_its_mobs() {
        for s in crate::stages::STAGES.iter().filter(|s| s.id.starts_with("combat-") && s.id != "combat-arc") {
            assert!(trial_foes(s.id).is_some(), "{}", s.id);
        }
    }
}
