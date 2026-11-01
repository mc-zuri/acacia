//! Driving a horse (physics bots): the vehicle is simulated from the bot's controls and reported in the
//! seated input, as the vanilla client predicts the horse it rides. Physics: `acacia_physics::horse_tick`.
//! A correction of the horse resets it after the input it names and replays the inputs sent since, as the
//! client rewinds the vehicle it lent its history to.

use std::collections::VecDeque;

use acacia_client::proto::packets::PlayerAuthInput;
use acacia_client::proto::types::{MetadataFlags1, Vec2f, Vec3f};
use acacia_physics::{self as physics, HorseJump, PlayerState, RiderInput, Rules, TickOutput, WorldView};

use super::keys::{keys, report_jump, report_keys};
use crate::movement::VehicleCorrection;
use crate::state::Entity;
use crate::world::PhysicsWorld;
use crate::Bot;

/// Horse-like vehicles the bot can steer.
pub(crate) const HORSES: &[&str] = &["minecraft:horse", "minecraft:donkey", "minecraft:mule"];
/// Inputs kept for replaying after a correction.
const HISTORY: usize = 40;

/// Whether the rider steers this mount, as the server states it with the WASD-controlled flag (a tamed,
/// saddled horse). The client predicts only such a mount; any other (an untamed horse, one with no
/// saddle) the server moves, and the rider only follows it.
pub(crate) fn steered(e: &Entity) -> bool {
    e.metadata.flags().contains(MetadataFlags1::WASD_CONTROLLED)
}

/// The predicted horse of the current ride.
pub(crate) struct HorseSim {
    pub(crate) unique_id: i64,
    pub(crate) st: PlayerState,
    jump: HorseJump,
    /// The jump key was held on the last input.
    jump_held: bool,
    /// Input tick, the rider's controls and the horse and its jump after it, oldest first.
    history: VecDeque<(u64, RiderInput, PlayerState, HorseJump)>,
}

impl HorseSim {
    /// `e` (a horse the rider steers) starting at `feet`.
    pub(crate) fn of(unique_id: i64, e: &Entity, feet: [f32; 3], rules: Rules) -> Option<Self> {
        let &speed = e.attributes.get("minecraft:movement")?;
        let strength = e.attributes.get("minecraft:horse.jump_strength").copied().unwrap_or_default();
        tracing::debug!(speed, strength, ?feet, "driving a horse");
        Some(Self::new(unique_id, feet, e.yaw, speed, strength, rules))
    }

    /// A horse at `feet` facing `yaw`, of movement `speed` and jump `strength`.
    pub(crate) fn new(unique_id: i64, feet: [f32; 3], yaw: f32, speed: f32, strength: f32, rules: Rules) -> Self {
        let mut st = physics::horse(feet, yaw, speed);
        st.rules = rules;
        Self { unique_id, st, jump: HorseJump::new(strength), jump_held: false, history: VecDeque::new() }
    }

    /// Takes the server's horse after input `c.tick` and replays the inputs sent since; one the history no
    /// longer holds (or not yet) sets the horse as it is now.
    pub(crate) fn correct(&mut self, c: &VehicleCorrection, world: &impl WorldView) {
        let at = self.history.iter().position(|(tick, ..)| *tick == c.tick);
        let (mut st, mut jump) = at.map_or((self.st.clone(), self.jump), |i| (self.history[i].2.clone(), self.history[i].3));
        st.apply_correction(c.feet, c.delta, c.on_ground);
        // BDS also corrects a yaw gap alone; its easing then continues from the server's yaw.
        [st.pitch, st.yaw] = c.pitch_yaw;
        if let Some(i) = at {
            (self.history[i].2, self.history[i].3) = (st.clone(), jump);
            for (_, rider, after, jumped) in self.history.iter_mut().skip(i + 1) {
                physics::horse_tick(&mut st, &mut jump, rider, world);
                (*after, *jumped) = (st.clone(), jump);
            }
        }
        (self.st, self.jump) = (st, jump);
    }

    /// One input `tick` of the rider's controls: the horse's move, kept for a later correction.
    pub(crate) fn tick(&mut self, tick: u64, rider: RiderInput, world: &impl WorldView) -> TickOutput {
        let out = physics::horse_tick(&mut self.st, &mut self.jump, &rider, world);
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back((tick, rider, self.st.clone(), self.jump));
        out
    }

    /// Reports the jump key: whether it was held on the last input, and now `held`.
    pub(crate) fn report_jump(&mut self, input: &mut PlayerAuthInput, held: bool) {
        report_jump(input, held, std::mem::replace(&mut self.jump_held, held));
    }
}

impl Bot {
    /// Simulates the horse the bot drives for this tick and reports it in `input`: the horse's
    /// position, motion and rotation, and the rider's movement keys. False when not driving a horse.
    pub(super) fn drive_horse(&mut self, input: &mut PlayerAuthInput) -> bool {
        let Some(vehicle) = self.state.riding.vehicle.as_ref().filter(|v| v.driver) else { return false };
        if !vehicle.kind.as_deref().is_some_and(|k| HORSES.contains(&k)) {
            return false;
        }
        let (Some(world), Some(movement)) = (&self.world, &mut self.movement) else { return false };
        let (Some(view), Some(registry)) = (world.view(), world.registry()) else { return false };
        let world = PhysicsWorld { view, registry };
        let (unique_id, runtime_id) = (vehicle.unique_id, vehicle.runtime_id);
        let Some(e) = runtime_id.and_then(|id| self.state.entities.get(id)) else { return false };
        if !steered(e) {
            self.ride.horse = None;
            return false;
        }
        if self.ride.horse.as_ref().is_none_or(|h| h.unique_id != unique_id) {
            let at = vehicle.mounted_at.as_ref().unwrap_or(&e.position);
            let Some(horse) = HorseSim::of(unique_id, e, [at.x, at.y, at.z], movement.rules) else { return false };
            self.ride.horse = Some(horse);
        }
        let Some(horse) = self.ride.horse.as_mut() else { return false };
        if let Some(c) = movement.vehicle_correction.take() {
            horse.correct(&c, &world);
        }
        let c = movement.controls;
        let keys = keys(&c);
        let rider = RiderInput { move_vector: keys, yaw: c.yaw, pitch: c.pitch, jump: c.jump };
        let out = horse.tick(input.tick, rider, &world);
        tracing::trace!(tick = input.tick, pos = ?out.position, delta = ?out.delta, yaw = horse.st.yaw, pitch = horse.st.pitch, on_ground = horse.st.on_ground, ?keys, jump = c.jump, "horse input");
        horse.report_jump(input, c.jump);
        let [x, y, z] = out.position;
        let [ox, oy, oz] = self.ride.report_offset.take().unwrap_or([0.0; 3]);
        input.position = Vec3f { x: x + ox, y: y + oy, z: z + oz };
        let [dx, dy, dz] = out.delta;
        input.delta = Vec3f { x: dx, y: dy, z: dz };
        input.vehicle_rotation = Some(Vec2f { x: horse.st.pitch, z: horse.st.yaw });
        report_keys(input, keys);
        if let Some(id) = runtime_id {
            self.state.entities.set_pose(id, out.position, horse.st.yaw, horse.st.pitch);
        }
        true
    }
}

#[cfg(test)]
mod tests;
