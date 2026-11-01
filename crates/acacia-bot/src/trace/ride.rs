//! A replayed client's seated inputs (`Rules::Client`): while it rides, the seated input the bot's riding layer
//! builds (`riding::input`), its vehicle where the client draws it; and where it lands when it leaves.

use acacia_client::proto::packets::{PlayerAuthInput, PlayerAuthInputInputMode};
use acacia_client::proto::types::Vec3f;
use acacia_physics::{Aabb, BlockPhysics, Traversal, Vec3, WorldView};

use crate::movement::{Controls, Idle, EYE_HEIGHT};
use crate::riding::input::{apply_seat, Seat};
use crate::movement::VehicleCorrection;
use crate::riding::keys::{keys, report_jump, report_keys, report_paddles};
use acacia_physics::Rules;

/// Horse-like vehicles the client steers (as `riding::horse`).
const HORSES: &[&str] = &["minecraft:horse", "minecraft:donkey", "minecraft:mule"];
/// Boats the client steers.
const BOATS: &[&str] = &["minecraft:boat", "minecraft:chest_boat"];
use crate::state::GameState;

use super::follow::{Follower, PACKET_OFFSET_NS, TICK_NS};

/// Below this squared horizontal move the vehicle counts as standing still.
const STATIONARY: f32 = 0.000_098_01;

/// The seated state of a replayed ride.
#[derive(Default)]
pub(super) struct Rider {
    idle: Option<Idle>,
    seated: u32,
    /// The vehicle where the client draws it: (runtime id, position, the server's it heads for, steps left).
    drawn: Option<(u64, Vec3, Vec3, u32)>,
    /// The drawn position before the last step: the way the vehicle moves, which a dismount looks to.
    drawn_prev: Option<Vec3>,
    /// The drawn positions of the last two ticks: the client seats its rider where it drew the vehicle two ticks
    /// before (recorded: the reported seat is the drawn position of two inputs back, to the bit).
    seated_at: std::collections::VecDeque<Vec3>,
    /// The player left by itself: no seated input until the server's link ends the ride.
    left: bool,
    /// The boat the player left, a solid the player stands on: its runtime id, the client's following of it (which
    /// starts where the client's simulation left it), and the server's moves (position, completed) and motions since
    /// the last input.
    left_boat: Option<(u64, Follower, Vec<(Vec3, bool, bool)>)>,
    /// The last seat the server gave the player: the client keeps it for a vehicle that gives none (a minecart sits
    /// at the boat's 1.02001 of before).
    last_seat: Option<Vec3f>,
    /// Every entity the server moves, as the client follows it (by runtime id), with the server's moves and motions
    /// since the last input: a horse the player mounts starts its prediction where the client drew it.
    followed: std::collections::HashMap<u64, (Follower, Vec<(Vec3, bool, bool)>)>,
    /// The horse the player steers, as the client predicts it: (unique id, its state, its jump, the jump key held).
    horse: Option<(i64, acacia_physics::PlayerState, acacia_physics::HorseJump, bool)>,
    /// The boat the player steers, as the client predicts it: (unique id, the boat).
    boat: Option<(i64, acacia_physics::ClientBoat)>,
}

impl Rider {
    /// Whether a ride is under way (the player has not left it).
    pub(super) fn riding(&self) -> bool {
        self.idle.is_some() && !self.left
    }

    /// The seated input of a tick after input `last_tick`, or `None` when the player rides nothing (or left).
    pub(super) fn tick(
        &mut self,
        state: &GameState,
        last_tick: u64,
        controls: &Controls,
        mode: PlayerAuthInputInputMode,
        world: &impl WorldView,
        correction: Option<VehicleCorrection>,
        rules: Rules,
        rolls: &[u32],
        reported: Vec3,
    ) -> Option<PlayerAuthInput> {
        if let Some(offset) = &state.riding.seat_offset {
            self.last_seat = Some(offset.clone());
        }
        let Some(mut seat) = Seat::of(state) else {
            *self = Self { last_seat: self.last_seat.take(), left_boat: self.left_boat.take(), ..Self::default() };
            return None;
        };
        if self.left {
            return None;
        }
        let idle = self.idle.get_or_insert_with(|| Idle::continuing(last_tick));
        let mut input = idle.tick_facing(&state.player, controls.yaw, controls.pitch, true)?;
        if seat.predicted.is_none()
            && let Some(vehicle) = state.riding.vehicle.as_ref()
            && let Some(id) = vehicle.runtime_id
            && let Some(e) = state.entities.get(id)
            && let Some(offset) = self.last_seat.clone()
        {
            let drawn = self.draw(id, [e.position.x, e.position.y, e.position.z]);
            self.seated_at.push_back(drawn);
            let pos = if self.seated_at.len() > 2 { self.seated_at.pop_front().unwrap_or(drawn) } else { self.seated_at[0] };
            seat.position = Vec3f { x: pos[0] + offset.x, y: pos[1] + offset.y, z: pos[2] + offset.z };
        }
        apply_seat(&mut input, &seat, self.seated == 0);
        self.seated += 1;
        if !self.drive_horse(state, &mut input, controls, world, correction.clone(), rules) && !self.drive_boat(state, &mut input, controls, world, rolls, reported) {
            report_keys(&mut input, cooked(keys(controls)));
        }
        // A keyboard client reports its sprint key riding too (recorded: SprintDown and Sprinting).
        if mode == PlayerAuthInputInputMode::Mouse && controls.sprint {
            input.input_data.extend([acacia_client::proto::types::InputData::SprintDown, acacia_client::proto::types::InputData::Sprinting]);
        }
        input.input_mode = mode;
        crate::movement::sort_flags(&mut input.input_data);
        Some(input)
    }

    /// The player leaves its vehicle by itself (the client's Interact LeaveVehicle): where the client puts it, the
    /// first free spot around the vehicle's block with a floor and room for the player, else where it sat.
    /// The seated inputs end.
    pub(super) fn leave(&mut self, state: &GameState, world: &impl WorldView) -> Option<Vec3> {
        let state_vehicle_id = state.riding.vehicle.as_ref().and_then(|v| v.runtime_id).and_then(|id| {
            state.entities.get(id).map(|e| (id, [e.position.x, e.position.y, e.position.z]))
        });
        // (a horse or boat the client steers is where its simulation has it, else where the client draws the vehicle)
        let offset = self.last_seat.clone().unwrap_or(Vec3f { x: 0.0, y: 0.0, z: 0.0 });
        let seated = |p: Vec3| [p[0] + offset.x, p[1] + offset.y - EYE_HEIGHT, p[2] + offset.z];
        let (pos, prev, sat) = match (&self.horse, &self.boat) {
            (Some((_, st, ..)), _) => (st.pos, st.last_pos, seated(st.last_pos)),
            (_, Some((_, boat))) => (boat.pos, boat.pos_prev, seated(boat.pos_prev)),
            _ => {
                let (_, pos, ..) = self.drawn?;
                let sat = self.seated_at.front().copied().map_or(seated(pos), seated);
                (pos, self.drawn_prev.unwrap_or(pos), sat)
            }
        };
        let seat = [pos[0] + offset.x, pos[1] + offset.y, pos[2] + offset.z];
        self.left = true;
        // (the client reset its history the last tick it simulated the boat)
        let now = self.idle.as_ref().map_or(0, |i| i.last_tick() as i64 * TICK_NS);
        self.left_boat = match (&self.boat, state_vehicle_id) {
            (Some((_, b)), Some((id, _))) => Some((id, Follower::resumed(b.pos, b.on_ground, now), Vec::new())),
            _ => None,
        };
        Some(dismount_feet(world, pos, prev, seat).unwrap_or_else(|| stay(sat)))
    }

    /// The horse the player steers, simulated from its keys as the client predicts it and reported in the input
    /// (as the bot's `riding::horse`). False when the player steers no horse.
    fn drive_horse(
        &mut self,
        state: &GameState,
        input: &mut PlayerAuthInput,
        c: &Controls,
        world: &impl WorldView,
        correction: Option<VehicleCorrection>,
        rules: Rules,
    ) -> bool {
        let Some(vehicle) = state.riding.vehicle.as_ref().filter(|v| v.driver) else { return false };
        if !vehicle.kind.as_deref().is_some_and(|k| HORSES.contains(&k)) {
            return false;
        }
        let Some(e) = vehicle.runtime_id.and_then(|id| state.entities.get(id)) else { return false };
        if !crate::riding::steered(e) {
            self.horse = None;
            return false;
        }
        if self.horse.as_ref().is_none_or(|h| h.0 != vehicle.unique_id) {
            let Some(&speed) = e.attributes.get("minecraft:movement") else { return false };
            let strength = e.attributes.get("minecraft:horse.jump_strength").copied().unwrap_or_default();
            let drawn = vehicle.runtime_id.and_then(|id| self.followed.get(&id)).map(|(f, _)| f.pos);
            let mut st = acacia_physics::horse(drawn.unwrap_or([e.position.x, e.position.y, e.position.z]), e.yaw, speed);
            st.rules = rules;
            self.horse = Some((vehicle.unique_id, st, acacia_physics::HorseJump::new(strength), false));
        }
        let Some((_, st, jump, held)) = self.horse.as_mut() else { return false };
        if let Some(c) = correction {
            st.apply_correction(c.feet, c.delta, c.on_ground);
            [st.pitch, st.yaw] = c.pitch_yaw;
        }
        let keys = keys(c);
        let rider = acacia_physics::RiderInput { move_vector: keys, yaw: c.yaw, pitch: c.pitch, jump: c.jump };
        let out = acacia_physics::horse_tick(st, jump, &rider, world);
        report_jump(input, c.jump, std::mem::replace(held, c.jump));
        let [x, y, z] = out.position;
        input.position = Vec3f { x, y, z };
        let [dx, dy, dz] = out.delta;
        input.delta = Vec3f { x: dx, y: dy, z: dz };
        input.vehicle_rotation = Some(acacia_client::proto::types::Vec2f { x: st.pitch, z: st.yaw });
        report_keys(input, keys);
        true
    }

    /// The boat the player steers, simulated as the client predicts it (`acacia_physics::ClientBoat`) with the big-wave
    /// words it drew this tick, and reported in the input. False when the player steers no boat.
    /// The boat starts where the client's first ridden input reports it, at rest: the client's own model of the boat
    /// it drew before boarding put it there, which the recording says only so
    /// seeds it).
    fn drive_boat(&mut self, state: &GameState, input: &mut PlayerAuthInput, c: &Controls, world: &impl WorldView, rolls: &[u32], reported: Vec3) -> bool {
        let Some(vehicle) = state.riding.vehicle.as_ref().filter(|v| v.driver) else { return false };
        if !vehicle.kind.as_deref().is_some_and(|k| BOATS.contains(&k)) {
            return false;
        }
        if self.boat.as_ref().is_none_or(|b| b.0 != vehicle.unique_id) {
            let Some(e) = vehicle.runtime_id.and_then(|id| state.entities.get(id)) else { return false };
            self.boat = Some((vehicle.unique_id, acacia_physics::ClientBoat::new(reported, e.yaw, 0.0)));
        }
        let Some((_, boat)) = self.boat.as_mut() else { return false };
        let held = cooked(keys(c));
        // (a word w is the uniform draw w * 2^-32)
        let roll = rolls.first().map_or(acacia_physics::CALM_ROLL, |&w| (f64::from(w) * 2f64.powi(-32)) as f32);
        // (the up key pushes fully forward whatever the move vector)
        boat.tick(world, held, c.forward > 0.0, roll);
        input.position = Vec3f { x: boat.pos[0], y: boat.pos[1], z: boat.pos[2] };
        input.delta = Vec3f { x: boat.vel[0], y: boat.vel[1], z: boat.vel[2] };
        input.vehicle_rotation = Some(acacia_client::proto::types::Vec2f { x: 0.0, z: boat.yaw });
        report_keys(input, held);
        report_paddles(input, held[0]);
        true
    }

    /// The solid boxes of the vehicles the player left: a boat stays where the client had it (minecraft-bedrock-replay-
    /// tests: "a boat it steered stays where the engine had it").
    pub(super) fn left_solids(&mut self, state: &GameState, tick: u64) -> Vec<Aabb> {
        let Some((id, follower, events)) = self.left_boat.as_mut() else { return Vec::new() };
        if state.entities.get(*id).is_none() {
            self.left_boat = None;
            return Vec::new();
        }
        // The server's moves since the last input, stamped half a tick before this one, then the colliders as the
        // tick gathers them (before its step), then the step and the lerp.
        let now = tick as i64 * TICK_NS;
        for (v, full, motion) in events.drain(..) {
            if motion {
                follower.add_motion(v, now - PACKET_OFFSET_NS);
            } else {
                follower.add_move(v, full, now - PACKET_OFFSET_NS);
            }
        }
        let pos = follower.pos;
        let (w, floor) = (acacia_physics::CLIENT_BOAT_WIDTH * 0.5, pos[1] - acacia_physics::CLIENT_BOAT_HEIGHT_OFFSET);
        let bb = Aabb::new(pos[0] - w, floor, pos[2] - w, pos[0] + w, floor + acacia_physics::CLIENT_BOAT_HEIGHT, pos[2] + w);
        follower.tick(now);
        vec![bb]
    }

    /// The server moved (to `pos`; `full`: its force-completion bit) or set the motion of entity `id`.
    pub(super) fn entity_event(&mut self, id: u64, v: Vec3, full: bool, motion: bool) {
        if let Some((left, _, events)) = self.left_boat.as_mut()
            && *left == id
        {
            events.push((v, full, motion));
        }
        if !motion || self.followed.contains_key(&id) {
            self.followed.entry(id).or_insert_with(|| (Follower::resumed(v, true, 0), Vec::new())).1.push((v, full, motion));
        }
    }

    /// The client's following of the entities the server moves, for the tick of input `tick`: the moves since the last
    /// input, then the step and the lerp. A vehicle the player rides is the client's to place: the server's moves of it
    /// are dropped.
    pub(super) fn follow(&mut self, state: &GameState, tick: u64) {
        let ridden = state.riding.vehicle.as_ref().and_then(|v| v.runtime_id);
        let now = tick as i64 * TICK_NS;
        self.followed.retain(|id, _| state.entities.get(*id).is_some());
        for (id, (follower, events)) in &mut self.followed {
            if Some(*id) == ridden {
                events.clear();
                continue;
            }
            for (v, full, motion) in events.drain(..) {
                if motion {
                    follower.add_motion(v, now - PACKET_OFFSET_NS);
                } else {
                    follower.add_move(v, full, now - PACKET_OFFSET_NS);
                }
            }
            follower.tick(now);
        }
    }

    /// Steps the drawn vehicle a tick toward the server's position (MovementInterpolation, as
    /// `state::DolphinFollower`): toward the position it had, then taking the newest.
    fn draw(&mut self, id: u64, server: Vec3) -> Vec3 {
        let (_, pos, to, steps) = self.drawn.get_or_insert((id, server, server, 0));
        self.drawn_prev = Some(*pos);
        if *steps > 0 {
            if *steps == 1 {
                *pos = *to;
            } else {
                let t = 1.0 / *steps as f32;
                pos[2] += (to[2] - pos[2]) * t;
                pos[0] += (to[0] - pos[0]) * t;
                pos[1] += (to[1] - pos[1]) * t;
            }
            *steps -= 1;
        }
        if *to != server {
            (*to, *steps) = (server, 3);
        }
        *pos
    }
}

/// The client's move vector of the keys: two held share the length (W+A: -0.70710677, 0.70710677).
fn cooked(keys: [f32; 2]) -> [f32; 2] {
    let length = keys[0].hypot(keys[1]);
    if length > 1.0 { keys.map(|k| k / length) } else { keys }
}

/// Where a rider with no spot to step to lands: the centre of its box where it sat at the start of the last tick, its
/// eye 0.001 above the centre plus the eye height (recorded: a boat in water).
fn stay(feet: Vec3) -> Vec3 {
    let (w, height) = (0.3f32, 1.8f32);
    let centre = |min: f32, max: f32| (max - min) * 0.5 + min;
    let eye = (centre(feet[1], feet[1] + height) + EYE_HEIGHT) + 0.001;
    [centre(feet[0] - w, feet[0] + w), eye - EYE_HEIGHT, centre(feet[2] - w, feet[2] + w)]
}

/// A block a player can be placed in though it has a shape: a ladder, a vine, scaffolding.
fn passable(b: &BlockPhysics) -> bool {
    b.climbable || b.traversal == Traversal::Scaffolding
}

/// The union of a block's collision boxes in world space, or `None` without any.
fn bounds(world: &impl WorldView, [x, y, z]: [i32; 3]) -> Option<Aabb> {
    let mut boxes = Vec::new();
    world.block_collisions([x, y, z], &mut boxes);
    boxes.iter().map(|b| b.translate([x as f32, y as f32, z as f32])).reduce(|a, b| Aabb {
        min: [a.min[0].min(b.min[0]), a.min[1].min(b.min[1]), a.min[2].min(b.min[2])],
        max: [a.max[0].max(b.max[0]), a.max[1].max(b.max[1]), a.max[2].max(b.max[2])],
    })
}

/// The rise of the floor under a cell: a low block in it, else the top of the block below; `None` for a full block
/// or nothing below.
fn floor_clearance(world: &impl WorldView, [x, y, z]: [i32; 3]) -> Option<f32> {
    if let Some(here) = bounds(world, [x, y, z]) {
        let top = here.max[1] - y as f32;
        if top < 1.0 {
            return Some(top);
        }
        if !passable(&world.block([x, y, z])) {
            return None;
        }
    }
    let under = bounds(world, [x, y - 1, z])?;
    if passable(&world.block([x, y - 1, z])) {
        return None;
    }
    let rise = under.max[1] - y as f32;
    (rise >= 0.0).then_some(rise)
}

/// Whether the player's box (0.6 by 1.8) stands at `feet` without meeting a solid block.
fn fits_at(world: &impl WorldView, feet: Vec3) -> bool {
    let half = 0.3;
    let body = Aabb::new(feet[0] - half, feet[1], feet[2] - half, half + feet[0], 1.8 + feet[1], feet[2] + half);
    let floor = |v: f32| v.floor() as i32;
    for x in floor(body.min[0])..=floor(body.max[0]) {
        for y in floor(body.min[1])..=floor(body.max[1]) {
            for z in floor(body.min[2])..=floor(body.max[2]) {
                let Some(b) = bounds(world, [x, y, z]) else { continue };
                let overlaps = (0..3).all(|i| body.min[i] < b.max[i] && body.max[i] > b.min[i]);
                if overlaps && !passable(&world.block([x, y, z])) {
                    return false;
                }
            }
        }
    }
    true
}

/// Where the client puts a rider leaving by itself: the seat moved to the first spot around the vehicle's block with
/// a floor and room, 0.001 above the floor; `None` with none.
fn dismount_feet(world: &impl WorldView, pos: Vec3, prev: Vec3, seat: Vec3) -> Option<Vec3> {
    let floored = pos.map(f32::floor);
    let anchor = [floored[0] + 0.5, floored[1], floored[2] + 0.5];
    let (dx, dz) = (pos[0] - prev[0], pos[2] - prev[2]);
    let (forward, side) = if dz * dz + dx * dx <= STATIONARY || (dz * dz + dx * dx).is_nan() {
        ([-1.0f32, 0.0], [0.0f32, -1.0])
    } else {
        let keep_x = if dz.abs() < dx.abs() { dx } else { 0.0 };
        let keep_z = if dx.abs() <= dz.abs() { dz } else { 0.0 };
        let inv = 1.0 / (keep_z * keep_z + keep_x * keep_x).sqrt();
        let f = [keep_x * inv, keep_z * inv];
        (f, [-f[1], f[0]])
    };
    let around = [
        side,
        [-side[0], -side[1]],
        [side[0] - forward[0], side[1] - forward[1]],
        [-side[0] - forward[0], -side[1] - forward[1]],
        [side[0] + forward[0], side[1] + forward[1]],
        [forward[0] - side[0], forward[1] - side[1]],
        [-forward[0], -forward[1]],
        forward,
    ];
    for level in [0.0f32, 1.0, -1.0] {
        for step in around {
            let at = [anchor[0] + step[0], anchor[1] + level, anchor[2] + step[1]];
            let Some(rise) = floor_clearance(world, at.map(|v| v.floor() as i32)) else { continue };
            if fits_at(world, [at[0], at[1] + rise, at[2]]) {
                return Some([seat[0] + step[0], ((floored[1] + rise) + level) + 0.001, seat[2] + step[1]]);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use acacia_physics::test_world::{TestBlock, TestWorld};

    /// A rider leaving a still vehicle on open ground steps off to the north (the side of a vehicle facing west),
    /// 0.001 above the floor.
    #[test]
    fn a_rider_steps_off_a_still_vehicle_to_its_side() {
        let mut w = TestWorld::new();
        w.fill(Some(TestBlock::Stone), [-4, -1, -4], [4, -1, 4]);
        let feet = dismount_feet(&w, [0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.5, 0.85, 0.5]);
        assert_eq!(feet, Some([0.5, 0.001, -0.5]));
    }

    /// Blocked on every side and a level up and down, there is no spot: it stays where it sat, its box's centre with
    /// the eye 0.001 up (recorded: eye 13.862729 from a seat at feet 11.341719).
    #[test]
    fn a_rider_with_nowhere_to_step_stays_seated() {
        let mut w = TestWorld::new();
        w.fill(Some(TestBlock::Stone), [-4, -2, -4], [4, 2, 4]);
        w.fill(None, [0, 0, 0], [0, 1, 0]);
        assert_eq!(dismount_feet(&w, [0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.5, 0.85 + EYE_HEIGHT, 0.5]), None);
        let feet = stay([6.866_223, 11.341_719, 34.025_463]);
        assert_eq!(feet[1] + EYE_HEIGHT, 13.862_729);
    }

    /// The drawn vehicle moves toward a new server position a third, half the rest, then there, from the tick after
    /// it arrives.
    #[test]
    fn the_drawn_vehicle_trails_the_server() {
        let mut r = Rider::default();
        assert_eq!(r.draw(1, [0.0; 3]), [0.0; 3]);
        assert_eq!(r.draw(1, [0.0, 0.0, 3.0]), [0.0; 3]);
        assert_eq!(r.draw(1, [0.0, 0.0, 3.0])[2], 1.0);
        assert_eq!(r.draw(1, [0.0, 0.0, 3.0])[2], 2.0);
        assert_eq!(r.draw(1, [0.0, 0.0, 3.0])[2], 3.0);
    }
}
