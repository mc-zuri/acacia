//! Pure velocity helpers of bedsim `simulation.go` (move relative, jump, glide, landing).

use crate::aabb::Aabb;
use crate::constants::*;
use crate::math::{PI32, Rules, Trig, Vec3};
use crate::state::PlayerState;
use crate::world::{BlockPhysics, Bounce};

/// Applies the input impulse as acceleration at `speed`.
pub(crate) fn move_relative(st: &mut PlayerState, speed: f32) {
    let i = st.impulse;
    let mut force = i[1] * i[1] + i[0] * i[0];
    if force >= 1e-4 {
        force = speed / force.sqrt().max(1.0);
        let mf = i[1] * force;
        let ms = i[0] * force;
        // libm sinf/cosf, not the lookup table; op order as BDS and the client, see DESIGN.md "Off-axis ulp corrections".
        let yaw = st.yaw * (PI32 / 180.0);
        let (sin, cos) = (st.rules.trig().sinf(yaw), st.rules.trig().cosf(yaw));
        let mut v = st.vel;
        v[0] += ms * cos - mf * sin;
        v[2] += ms * sin + mf * cos;
        st.set_vel(v);
    }
}

/// Velocity change of an accepted jump; sprinting adds the table-based forward boost. The client reads the
/// boost's sine at the index of the degrees (`yaw * 182.04443`), its cosine at the radians'; acacia's BDS rule reads
/// both at the radians'.
pub fn jump_impulse(mut v: Vec3, jump_height: f32, yaw: f32, sprinting: bool, trig: Trig) -> Vec3 {
    v[1] = jump_height.max(v[1]);
    if sprinting {
        let f = yaw * 0.017453292;
        let sin = match trig {
            Trig::LinuxBds => trig.table_sin(f),
            Trig::Client => trig.table_entry((yaw * 182.044_43) as i32),
        };
        v[0] -= sin * 0.2;
        v[2] += trig.table_cos(f) * 0.2;
    }
    v
}

/// Levitation's vertical speed (before the land's 0.98): the client damps it to 0.8 and adds 0.01 a level, in that
/// f32 order, on land, in liquids and gliding alike (recorded: the other order levitates an ulp
/// apart on most ticks otherwise). acacia's BDS form eases it a fifth of the way to 0.05 a level, as Java does; no
/// BDS trace levitates to say which order BDS takes.
pub(crate) fn levitate(vy: f32, amplifier: i32, rules: Rules) -> f32 {
    let level = (amplifier + 1) as f32;
    if rules == Rules::Client {
        vy * GLIDE_LEVITATION_DAMP + GLIDE_LEVITATION_PER_LEVEL * level
    } else {
        vy + (LEVITATION_GRAVITY_MULTIPLIER * level - vy) * 0.2
    }
}

/// Post-move friction on a horizontal axis: an axis within f32 epsilon (2^-23) of zero is scaled by 0 instead,
/// which stops it but keeps its sign, as the vanilla client does (the sign
/// shows in `PlayerAuthInput.delta`, walking at yaw ±90 reports z -0).
pub(crate) fn apply_friction(v: f32, factor: f32) -> f32 {
    (if v.abs() <= f32::EPSILON { 0.0 } else { factor }) * v
}

pub(crate) fn attempt_knockback(st: &mut PlayerState) {
    if let Some(k) = st.knockback {
        st.set_vel(k);
    }
}

pub(crate) fn effective_gravity(st: &PlayerState, v: Vec3) -> f32 {
    if st.slow_falling && v[1] < 0.0 { SLOW_FALLING_GRAVITY } else { st.gravity }
}

pub(crate) fn update_fall_distance(st: &mut PlayerState, old_y: f32) {
    let dy = st.pos[1] - old_y;
    if dy < 0.0 && !st.on_ground {
        st.fall_distance -= dy;
    } else if dy > 0.0 {
        st.fall_distance = 0.0;
    }
    if st.on_ground && st.fall_distance > 0.0 {
        st.fall_distance = 0.0;
    }
}

/// Whether the box lies over the supporting block's collision shape (`boxes`, block-local) in x and z (BDS;
/// honey's shape is inset 1/16); the look-back lookup can return a block the player has already walked off.
pub(crate) fn over_supporting_block(st: &PlayerState, boxes: &[Aabb]) -> bool {
    let (Some(p), bb) = (st.supporting_block, st.bounding_box()) else { return false };
    let (x, z) = (p[0] as f32, p[2] as f32);
    boxes.iter().any(|b| bb.max[0] > x + b.min[0] && bb.min[0] < x + b.max[0] && bb.max[2] > z + b.min[2] && bb.min[2] < z + b.max[2])
}

/// Slime and honey slow the walk by the vertical speed at the end of the tick (BDS step-on: landing ticks too,
/// and any downward speed; bedsim uses the pre-collision speed on level ticks only, |vy| < 0.1).
pub(crate) fn walk_on_block(st: &mut PlayerState, under: &BlockPhysics, final_vy: f32) {
    if !st.on_ground || st.sneaking {
        return;
    }
    let mut v = st.vel;
    if (under.bounce == Bounce::Slime || under.honey) && final_vy < 0.1 {
        let d = 0.4 + final_vy.abs() * 0.2;
        v[0] *= d;
        v[2] *= d;
    }
    st.set_vel(v);
}

fn land_on_block(st: &mut PlayerState, old: Vec3, under: &BlockPhysics, gravity: f32) {
    let mut v = st.vel;
    // A bounce stages the block's restitution, which the client adds to the whole velocity: x and z gain +0, which
    // turns a -0 +0.
    let mut restituted = false;
    v[1] = if old[1] >= 0.0 || st.pressing_sneak {
        0.0
    } else {
        match under.bounce {
            // BDS `ComputeBlockRestitutionSystem`: no bounce below this downward speed, just above a standing
            // player's 0.0784 (a step down onto slime, a slow sink in water; on a bed too, vanilla client).
            Bounce::Slime | Bounce::Bed if -old[1] < MIN_BOUNCE_SPEED => 0.0,
            Bounce::Slime if st.rules == Rules::LinuxBds => {
                // BDS bounces with the speed at impact, accelerated by the medium's gravity over the distance
                // fallen this tick (st.vel holds the collided motion); bedsim uses the start-of-tick speed.
                let impact = (old[1] * old[1] + 2.0 * gravity * -st.vel[1]).sqrt();
                SLIME_BOUNCE_MULTIPLIER * -impact
            }
            bounce @ (Bounce::Slime | Bounce::Bed) => {
                // The client bounces with the speed the tick started with; on land, the tick's gravity is then
                // corrected for the part of the fall spent reaching the block (`bounce_gravity`). Strict BDS does
                // so on a bed (fuzz), the client on slime too (recorded).
                st.bounce = Some((old[1], st.vel[1]));
                restituted = st.rules == Rules::Client;
                let multiplier = if bounce == Bounce::Slime { SLIME_BOUNCE_MULTIPLIER } else { BED_BOUNCE_MULTIPLIER };
                multiplier * old[1]
            }
            Bounce::None => 0.0,
        }
    };
    if restituted {
        v[0] += 0.0;
        v[2] += 0.0;
    }
    st.set_vel(v);
}

/// The vertical speed after gravity on a tick that bounced on a bed (or, as the client, slime) on land, before the 0.98 drag: the vanilla
/// client's restitution gravity correction, from the speed the tick started
/// with (`pre`) and the distance it fell (`post`). Its f32 order is the client's.
pub(crate) fn bounce_gravity(gravity: f32, (pre, post): (f32, f32), vy: f32) -> f32 {
    let travelled = ((gravity + gravity) * post.abs() + pre * pre).sqrt();
    let overshoot = ((pre.abs() - travelled) / -gravity).abs();
    gravity * (pre.signum() * (1.0 - overshoot)) + vy
}

pub(crate) fn set_post_collision_motion(st: &mut PlayerState, old: Vec3, old_on_ground: bool, under: &BlockPhysics, gravity: f32) {
    if !old_on_ground && st.collide_y {
        land_on_block(st, old, under, gravity);
    } else if st.collide_y {
        let mut v = st.vel;
        v[1] = 0.0;
        st.set_vel(v);
    }
    let mut v = st.vel;
    if st.collide_x {
        v[0] = 0.0;
    }
    if st.collide_z {
        v[2] = 0.0;
    }
    st.set_vel(v);
}

/// Fraction of a sine-table step a glide's look indices keep from a step edge ([`steady_glide_look`]).
const GLIDE_INDEX_MARGIN: f32 = 0.05;

/// The glide look nearest (`yaw`, `pitch`) whose sine-table indices in [`simulate_glide`] all sit
/// `GLIDE_INDEX_MARGIN` inside a step. Strict BDS can land an ulp or two off the sent angle; at a step edge that turns
/// the heading a whole step (1e-4 rad) and draws a correction. [`crate::math::wrap_degrees`] is one such rounding;
/// with it mirrored and no guard, 8 live 800/600 flights still drew 6 corrections, and mirroring glideTravelVelocity's
/// look rebuild or wrapping pitch made it worse (2026-10-28). Moves an angle by at most half a step, 0.0027 degrees.
pub fn steady_glide_look(yaw: f32, pitch: f32) -> (f32, f32) {
    let radians = PI32 / 180.0;
    let yaw_indices = |y: f32| {
        let a = -(y * radians) - PI32;
        [a * 10430.378, a * 10430.378 + 16384.0]
    };
    let pitch_indices = |p: f32| {
        let b = p * radians;
        [-b * 10430.378, -b * 10430.378 + 16384.0, b * 10430.378, b * 10430.378 + 16384.0]
    };
    (steady_angle(yaw, yaw_indices), steady_angle(pitch, pitch_indices))
}

fn steady_angle<const N: usize>(angle: f32, indices: impl Fn(f32) -> [f32; N]) -> f32 {
    let step = 1.0 / (10430.378 * (PI32 / 180.0));
    let clear = |a: f32| indices(a).iter().all(|i| {
        let f = i - i.floor();
        f.min(1.0 - f) >= GLIDE_INDEX_MARGIN
    });
    (0..=25)
        .flat_map(|k| [k as f32 * 0.02 * step, -(k as f32) * 0.02 * step])
        .map(|d| angle + d)
        .find(|&a| clear(a))
        .unwrap_or(angle)
}

/// Elytra flight acceleration as BDS computes it (docs/research/riding-fishing-elytra.md): the look vector
/// from -pitch, its true horizontal length, gravity in BDS's form.
pub(crate) fn simulate_glide(st: &mut PlayerState) {
    if st.vel[1] > GLIDE_FALL_DISTANCE_VELOCITY_THRESHOLD {
        st.fall_distance = 1.0;
    }
    if st.rules == Rules::Client {
        return client_glide(st);
    }
    let radians = PI32 / 180.0;
    let (yaw, pitch) = (st.yaw * radians, st.pitch * radians);
    let yaw_cos = st.rules.trig().table_cos(-yaw - PI32);
    let yaw_sin = st.rules.trig().table_sin(-yaw - PI32);
    // The table index of cos(-p) can differ from cos(p)'s by one step.
    let look_pitch_cos = st.rules.trig().table_cos(-pitch);
    let look = [yaw_sin * -look_pitch_cos, st.rules.trig().table_sin(-pitch), yaw_cos * -look_pitch_cos];
    let pitch_cos = st.rules.trig().table_cos(pitch);

    let mut v = st.vel;
    let vel_hz = (v[0] * v[0] + v[2] * v[2]).sqrt();
    let look_hz_sq = look[0] * look[0] + look[2] * look[2];
    let look_hz = look_hz_sq.sqrt();
    let sqr_pitch_cos = pitch_cos * pitch_cos;
    let gravity = if st.slow_falling { SLOW_FALLING_GRAVITY } else { st.gravity };
    v[1] -= (0.75 * sqr_pitch_cos + -1.0) * -gravity;
    if v[1] < 0.0 && look_hz_sq > 0.0 {
        let y_accel = v[1] * -0.1 * sqr_pitch_cos;
        v[1] += y_accel;
        v[0] += look[0] * y_accel / look_hz;
        v[2] += look[2] * y_accel / look_hz;
    }
    // BDS has no horizontal guard here; looking straight up would divide by zero.
    if pitch < 0.0 && look_hz_sq > 0.0 {
        let y_accel = vel_hz * -st.rules.trig().table_sin(pitch) * 0.04;
        v[1] += y_accel * 3.2;
        v[0] -= look[0] * y_accel / look_hz;
        v[2] -= look[2] * y_accel / look_hz;
    }
    if look_hz_sq > 0.0 {
        v[0] += (look[0] / look_hz * vel_hz - v[0]) * 0.1;
        v[2] += (look[2] / look_hz * vel_hz - v[2]) * 0.1;
    }
    if st.glide_boost_ticks > 0 {
        for i in 0..3 {
            v[i] += (look[i] * 0.1) + (((look[i] * 1.5) - v[i]) * 0.5);
        }
    }
    v[0] *= 0.99;
    v[1] *= 0.98;
    v[2] *= 0.99;
    st.set_vel(v);
}

/// The client's glide tick from 1.26.20, operation for operation: the lift from the
/// pitch's cosine and the look's length, fall speed traded for forward speed while descending, the nose-down dive,
/// steering a tenth of the way toward the entry speed along the look, the firework boost, then the drag. The look
/// is the table's direction of the rotation.
fn client_glide(st: &mut PlayerState) {
    let trig = st.rules.trig();
    let yaw_radians = st.yaw * -0.017_453_292 + -PI32;
    let pitch_radians = -0.017_453_292 * st.pitch;
    let neg_cos_pitch = -trig.table_cos(pitch_radians);
    let look = [neg_cos_pitch * trig.table_sin(yaw_radians), trig.table_sin(pitch_radians), trig.table_cos(yaw_radians) * neg_cos_pitch];
    let [mut dx, mut dy, mut dz] = st.vel;
    let entry_speed = (dx * dx + dz * dz).sqrt();
    let rad_pitch = st.pitch * 0.017_453_292;
    let horizontal_sq = look[0] * look[0] + look[2] * look[2];
    let len_xz = horizontal_sq.sqrt();
    let len = (look[0] * look[0] + look[1] * look[1] + look[2] * look[2]).sqrt();
    let cos_pitch = trig.table_cos(rad_pitch);
    let lift = (1.0f32).min(len / 0.4) * cos_pitch * cos_pitch;
    let gravity = if st.slow_falling { -SLOW_FALLING_GRAVITY } else { -st.gravity };
    dy -= (0.75 * lift + -1.0) * gravity;
    if horizontal_sq > 0.0 && dy < 0.0 {
        let traded = lift * (-0.1 * dy);
        dx += look[0] * traded / len_xz;
        dz += look[2] * traded / len_xz;
        dy += traded;
    }
    if rad_pitch < 0.0 {
        let dive = trig.table_sin(rad_pitch) * entry_speed * -0.04;
        dx -= look[0] * dive / len_xz;
        dz -= dive * look[2] / len_xz;
        dy += 3.2 * dive;
    }
    if horizontal_sq > 0.0 {
        dx += (look[0] / len_xz * entry_speed - dx) * 0.1;
        dz += (look[2] / len_xz * entry_speed - dz) * 0.1;
    }
    if st.glide_boost_ticks > 0 {
        let boost_z = (look[2] * 1.5 - dz) * 0.5 + look[2] * 0.1;
        let boost_y = (look[1] * 1.5 - dy) * 0.5 + look[1] * 0.1;
        dx += (1.5 * look[0] - dx) * 0.5 + look[0] * 0.1;
        dy += boost_y;
        dz += boost_z;
    }
    st.set_vel([dx * 0.99, dy * 0.98, dz * 0.99]);
}

/// Sprint stall: the dominant requested axis barely moved.
pub(crate) fn sprint_movement_blocked(requested: Vec3, actual: Vec3) -> bool {
    const MIN_MOVEMENT: f32 = 0.00005;
    let (x, z) = (requested[0].abs(), requested[2].abs());
    (x > z && actual[0].abs() < MIN_MOVEMENT) || (z > x && actual[2].abs() < MIN_MOVEMENT)
}

#[cfg(test)]
mod tests {
    use super::{apply_friction, steady_glide_look};

    /// An axis within 2^-23 of zero stops but keeps its sign (the client reports z -0 walking at yaw 90); one
    /// just over it takes the friction.
    #[test]
    fn friction_stops_a_vanishing_axis_keeping_its_sign() {
        let (stopped, kept) = (apply_friction(-3e-9, 0.546), apply_friction(3e-9, 0.546));
        assert!(stopped == 0.0 && stopped.is_sign_negative() && kept == 0.0 && kept.is_sign_positive());
        assert_eq!(apply_friction(f32::EPSILON, 0.546), 0.0);
        let over = f32::EPSILON * 2.0;
        assert_eq!(apply_friction(over, 0.546), over * 0.546);
    }

    #[test]
    fn steady_glide_look_moves_only_edge_angles() {
        // Sent on the 2026-10-28 corrected tick: yaw index 9671.998, two ulps under a step edge.
        let (yaw, pitch) = steady_glide_look(-53.129_875, -6.0);
        assert_ne!(yaw, -53.129_875);
        assert!((yaw + 53.129_875).abs() < 0.003, "{yaw}");
        assert_eq!(pitch, -6.0);
        assert_eq!(steady_glide_look(-53.1, 12.5), (-53.1, 12.5));
    }
}
