//! A replayed client's seated inputs (`Rules::Client`): while it rides, the seated input the bot's riding layer
//! builds (`riding::input`), its vehicle where the client draws it; and where it lands when it leaves.

use acacia_client::proto::packets::{PlayerAuthInput, PlayerAuthInputInputMode};
use acacia_client::proto::types::Vec3f;
use acacia_physics::{Aabb, BlockPhysics, Traversal, Vec3, WorldView};

use crate::movement::{Controls, Idle, EYE_HEIGHT};
use crate::riding::input::{apply_seat, Seat};
use crate::movement::VehicleCorrection;
use crate::riding::keys::{keys, report_jump, report_keys};
use acacia_physics::Rules;

/// Horse-like vehicles the client steers (as `riding::horse`).
const HORSES: &[&str] = &["minecraft:horse", "minecraft:donkey", "minecraft:mule"];
use crate::state::GameState;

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
    /// The last seat the server gave the player: the client keeps it for a vehicle that gives none (a minecart sits
    /// at the boat's 1.02001 of before).
    last_seat: Option<Vec3f>,
    /// The horse the player steers, as the client predicts it: (unique id, its state, its jump, the jump key held).
    horse: Option<(i64, acacia_physics::PlayerState, acacia_physics::HorseJump, bool)>,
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
    ) -> Option<PlayerAuthInput> {
        if let Some(offset) = &state.riding.seat_offset {
            self.last_seat = Some(offset.clone());
        }
        let Some(mut seat) = Seat::of(state) else {
            *self = Self { last_seat: self.last_seat.take(), ..Self::default() };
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
        if !self.drive_horse(state, &mut input, controls, world, correction, rules) {
            report_keys(&mut input, keys(controls));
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
    pub(super) fn leave(&mut self, world: &impl WorldView) -> Option<Vec3> {
        // (a horse the client steers is where its simulation has it, else where the client draws the vehicle)
        let (pos, prev) = match &self.horse {
            Some((_, st, ..)) => (st.pos, st.last_pos),
            None => {
                let (_, pos, ..) = self.drawn?;
                (pos, self.drawn_prev.unwrap_or(pos))
            }
        };
        let offset = self.last_seat.clone().unwrap_or(Vec3f { x: 0.0, y: 0.0, z: 0.0 });
        let seat = [pos[0] + offset.x, pos[1] + offset.y, pos[2] + offset.z];
        self.left = true;
        Some(dismount_feet(world, pos, prev, seat))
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
        if self.horse.as_ref().is_none_or(|h| h.0 != vehicle.unique_id) {
            let Some(e) = vehicle.runtime_id.and_then(|id| state.entities.get(id)) else { return false };
            let Some(&speed) = e.attributes.get("minecraft:movement") else { return false };
            let strength = e.attributes.get("minecraft:horse.jump_strength").copied().unwrap_or_default();
            let mut st = acacia_physics::horse([e.position.x, e.position.y, e.position.z], e.yaw, speed);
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
/// a floor and room, 0.001 above the floor; with none, where it sat.
fn dismount_feet(world: &impl WorldView, pos: Vec3, prev: Vec3, seat: Vec3) -> Vec3 {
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
                return [seat[0] + step[0], ((floored[1] + rise) + level) + 0.001, seat[2] + step[1]];
            }
        }
    }
    [seat[0], seat[1] - EYE_HEIGHT, seat[2]]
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
        assert_eq!(feet, [0.5, 0.001, -0.5]);
    }

    /// Blocked on every side and a level up and down, it stays where it sat.
    #[test]
    fn a_rider_with_nowhere_to_step_stays_seated() {
        let mut w = TestWorld::new();
        w.fill(Some(TestBlock::Stone), [-4, -2, -4], [4, 2, 4]);
        w.fill(None, [0, 0, 0], [0, 1, 0]);
        let feet = dismount_feet(&w, [0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.5, 0.85 + EYE_HEIGHT, 0.5]);
        assert_eq!(feet, [0.5, 0.85, 0.5]);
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
