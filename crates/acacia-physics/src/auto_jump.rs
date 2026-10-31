//! The vanilla client's auto jump (its option, on in the recorded clients): after the move, a player standing,
//! not sneaking and not swimming, with a move input, looks ahead along the way it goes and asks for a jump on the next
//! tick when a step 0.5 to 1.2 high stands in the way (Player::checkNeedAutoJump, from 1.21.0). `Rules::Client` only.
//!
//! The negated comparisons are the client's: a NaN takes their side.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use crate::aabb::Aabb;
use crate::math::{PI32, floor_i32};
use crate::state::PlayerState;
use crate::world::WorldView;

const STEP: f32 = 1.2;
const LOWEST: f32 = 0.5;
const KNEE: f32 = 0.51;
const STILL: f32 = 0.001;
const FACING: f32 = -0.15;
const SEGMENT_EPSILON: f32 = 1e-4;

/// Strict overlap, as the client's box test.
fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    (0..3).all(|i| a.min[i] < b.max[i] && a.max[i] > b.min[i])
}

/// The union of a block's collision boxes in world space, or `None` without any.
fn block_bounds<W: WorldView + ?Sized>(w: &W, [x, y, z]: [i32; 3]) -> Option<Aabb> {
    let mut boxes = Vec::new();
    w.block_collisions([x, y, z], &mut boxes);
    if boxes.is_empty() {
        return None;
    }
    let (fx, fy, fz) = (x as f32, y as f32, z as f32);
    let mut out = Aabb { min: [f32::MAX; 3], max: [-f32::MAX; 3] };
    for b in &boxes {
        out.min[0] = (b.min[0] + fx).min(out.min[0]);
        out.min[1] = (b.min[1] + fy).min(out.min[1]);
        out.min[2] = (b.min[2] + fz).min(out.min[2]);
        out.max[0] = (b.max[0] + fx).max(out.max[0]);
        out.max[1] = (b.max[1] + fy).max(out.max[1]);
        out.max[2] = (b.max[2] + fz).max(out.max[2]);
    }
    (out.min[0] < out.max[0] && out.min[1] < out.max[1] && out.min[2] < out.max[2]).then_some(out)
}

/// Whether the segment from `a` to `b` touches the box: the separating axis test, in the client's operand order.
fn segment_intersects(bx: &Aabb, a: [f32; 3], b: [f32; 3]) -> bool {
    let half_x = (b[0] - a[0]) * 0.5;
    let half_y = (b[1] - a[1]) * 0.5;
    let mid_x = (a[0] + half_x) - (bx.max[0] + bx.min[0]) * 0.5;
    let mid_y = (a[1] + half_y) - (bx.max[1] + bx.min[1]) * 0.5;
    let extent_x = (bx.max[0] - bx.min[0]) * 0.5;
    let extent_y = (bx.max[1] - bx.min[1]) * 0.5;
    let (abs_x, abs_y) = (half_x.abs(), half_y.abs());
    if mid_x.abs() > abs_x + extent_x || mid_y.abs() > abs_y + extent_y {
        return false;
    }
    let half_z = (b[2] - a[2]) * 0.5;
    let extent_z = (bx.max[2] - bx.min[2]) * 0.5;
    let mid_z = (a[2] + half_z) - (bx.max[2] + bx.min[2]) * 0.5;
    let abs_z = half_z.abs();
    if mid_z.abs() > abs_z + extent_z {
        return false;
    }
    if (half_y * mid_z - mid_y * half_z).abs() > (abs_y * extent_z + extent_y * abs_z) + SEGMENT_EPSILON {
        return false;
    }
    if (half_z * mid_x - half_x * mid_z).abs() > (abs_z * extent_x + abs_x * extent_z) + SEGMENT_EPSILON {
        return false;
    }
    (half_x * mid_y - half_y * mid_x).abs() <= (abs_x * extent_y + abs_y * extent_x) + SEGMENT_EPSILON
}

/// The collision boxes in `query` as the client's fetchAABBs lists them: x, then z, then y, a cell beyond every face.
fn fetch_boxes<W: WorldView + ?Sized>(w: &W, query: &Aabb) -> Vec<Aabb> {
    let mut out = Vec::new();
    let mut local = Vec::new();
    for x in floor_i32(query.min[0]) - 1..=floor_i32(query.max[0]) + 1 {
        for z in floor_i32(query.min[2]) - 1..=floor_i32(query.max[2]) + 1 {
            for y in floor_i32(query.min[1]) - 1..=floor_i32(query.max[1]) + 1 {
                local.clear();
                w.block_collisions([x, y, z], &mut local);
                let (fx, fy, fz) = (x as f32, y as f32, z as f32);
                for s in &local {
                    let b = Aabb { min: [s.min[0] + fx, s.min[1] + fy, s.min[2] + fz], max: [s.max[0] + fx, s.max[1] + fy, s.max[2] + fz] };
                    if overlaps(&b, query) {
                        out.push(b);
                    }
                }
            }
        }
    }
    out
}

/// Whether the client asks for a jump on the next tick, after this tick's move with `move_vector`.
pub(crate) fn need_auto_jump<W: WorldView + ?Sized>(w: &W, st: &PlayerState, move_vector: [f32; 2]) -> bool {
    if !st.auto_jump || !st.on_ground || st.sneaking || st.swimming || move_vector == [0.0, 0.0] {
        return false;
    }
    let bb = st.bounding_box();
    let pos = st.pos;
    let min_y = bb.min[1];
    let speed = st.movement_speed;
    let to_x = st.vel[0] + pos[0];
    let to_z = st.vel[2] + pos[2];
    let mut dir_x = to_x - pos[0];
    let mut dir_z = to_z - pos[2];
    let mut length_sq = dir_x * dir_x + dir_z * dir_z;
    if !(length_sq > STILL) {
        // Barely moving: the move input by the speed, turned by the yaw (libm sinf / cosf).
        let (input_x, input_z) = (move_vector[0] * speed, move_vector[1] * speed);
        let radians = st.yaw * 0.017_453_292;
        let trig = st.rules.trig();
        let (sin, cos) = (trig.sinf(radians), trig.cosf(radians));
        dir_x = input_x * cos - input_z * sin;
        dir_z = input_x * sin + input_z * cos;
        length_sq = dir_z * dir_z + dir_x * dir_x;
        if !(length_sq > STILL) {
            return false;
        }
    }
    let length = length_sq.sqrt();
    let inverse = 1.0 / length;
    let (normal_x, normal_z) = (dir_x * inverse, inverse * dir_z);
    // The look direction, by the sine table.
    let trig = st.rules.trig();
    let yaw_radians = st.yaw * -0.017_453_292 + -PI32;
    let pitch_radians = -0.017_453_292 * st.pitch;
    let neg_cos_pitch = -trig.table_cos(pitch_radians);
    let (forward_x, forward_z) = (neg_cos_pitch * trig.table_sin(yaw_radians), trig.table_cos(yaw_radians) * neg_cos_pitch);
    if FACING > forward_z * normal_z + forward_x * normal_x {
        return false;
    }
    let (head_x, head_y, head_z) = (floor_i32(pos[0]), floor_i32(bb.max[1]), floor_i32(pos[2]));
    if block_bounds(w, [head_x, head_y, head_z]).is_some() || block_bounds(w, [head_x, head_y + 1, head_z]).is_some() {
        return false;
    }
    let slow = speed * 7.0;
    let reach = if length > slow { length } else { slow };
    let ahead_z = to_z + normal_z * reach;
    let ahead_x = to_x + normal_x * reach;
    let width = bb.max[0] - bb.min[0];
    let height = bb.max[1] - bb.min[1];
    let (low_x, high_x) = (ahead_x.min(pos[0]), ahead_x.max(pos[0]));
    let (low_z, high_z) = (ahead_z.min(pos[2]), ahead_z.max(pos[2]));
    let sweep = Aabb {
        min: [high_x.min(low_x) - width, min_y, high_z.min(low_z) - width],
        max: [width + high_x.max(low_x), height + min_y, width + high_z.max(low_z)],
    };
    let (start_y, end_y) = (min_y + KNEE, min_y + KNEE);
    let half_width = width * 0.5;
    let side_z = normal_x * half_width;
    let side_x = half_width * (0.0 - normal_z);
    for b in fetch_boxes(w, &sweep) {
        let left = segment_intersects(&b, [pos[0] - side_x, start_y, pos[2] - side_z], [ahead_x - side_x, end_y, ahead_z - side_z]);
        let right = segment_intersects(&b, [pos[0] + side_x, start_y, pos[2] + side_z], [ahead_x + side_x, end_y, side_z + ahead_z]);
        if !left && !right {
            continue;
        }
        let mut top = b.max[1];
        let cell_x = floor_i32(b.min[0] + (b.max[0] - b.min[0]) * 0.5);
        let cell_y = floor_i32(b.min[1] + (b.max[1] - b.min[1]) * 0.5);
        let cell_z = floor_i32((b.max[2] - b.min[2]) * 0.5 + b.min[2]);
        for up in 1..=2 {
            let Some(above) = block_bounds(w, [cell_x, cell_y + up, cell_z]) else { continue };
            top = above.max[1];
            if top - min_y > STEP {
                return false;
            }
        }
        let rise = top - min_y;
        return !(STEP < rise) && !(rise <= LOWEST);
    }
    false
}
