//! A boat the vanilla client steers, as it predicts it (`Rules::Client`, 1.26.20 and later): the paddles from the
//! rider's input, the
//! friction of what the boat is in or on, the turn and thrust, the move through the blocks, the bubble columns, then
//! the buoyancy, whose wave timer draws the big-wave roll from the client's random generator (a uniform draw the
//! caller gives: a recording logs the words it drew).
//!
//! Not yet ported: a flowing liquid's push and honey's slide.
//!
//! The negated comparisons are the client's: a NaN takes their side.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use crate::aabb::Aabb;
use crate::body::collide_box;
use crate::math::{Trig, Vec3};
use crate::world::{LiquidKind, WorldView};

/// The boat's box and the height of its position above the box's floor.
pub const CLIENT_BOAT_WIDTH: f32 = 1.4;
pub const CLIENT_BOAT_HEIGHT: f32 = 0.455;
pub const CLIENT_BOAT_HEIGHT_OFFSET: f32 = 0.375;
const WATER_FRICTION: f32 = 0.9;
const AIR_FRICTION: f32 = 0.9;
const OUT_OF_CONTROL_LIMIT: i32 = 24;
const BIG_WAVE_PROBABILITY: f32 = 0.03;
const BIG_WAVE_SPEED: f64 = 10.0;
/// A roll over every big-wave probability: no wave.
pub const CALM_ROLL: f32 = 0.999_999_94;

/// One paddle: its force, the tick of its last stroke (-1: none), and its row time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Paddle {
    force: f32,
    last_stroke_tick: i32,
    row_time: f32,
}

impl Paddle {
    const NEW: Self = Self { force: 0.0, last_stroke_tick: -1, row_time: 0.0 };

    /// Driven by a force: three times it, a stroke at most every 10 ticks; between strokes the force eases 0.1 off.
    fn with_force(&mut self, tick: i32, force: f32) {
        if force == 0.0 {
            self.force = force;
            return;
        }
        let scaled = 3.0 * force;
        if tick.wrapping_sub(self.last_stroke_tick) >= 10 {
            self.force = scaled;
            self.last_stroke_tick = tick;
            return;
        }
        let eased = scaled.abs() + -0.1;
        let magnitude = if eased < 0.0 { 0.0 } else { eased };
        self.force = if force < 0.0 { -magnitude } else { magnitude };
    }
}

/// A boat the client steers.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientBoat {
    /// Its position (the box's floor plus the height offset), velocity and yaw (degrees).
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    /// Its position before its last move.
    pub pos_prev: Vec3,
    pub on_ground: bool,
    /// Its collision box as the moves left it (`None`: built from the position).
    bb: Option<Aabb>,
    y_rot_d: f32,
    out_of_control_ticks: i32,
    paddles: [Paddle; 2],
    local_tick: i32,
    /// The wave timer (a double, as the client's).
    timer: f64,
}

impl ClientBoat {
    /// A boat at `pos` with `yaw`, at rest, turning at `angular_velocity` (the link's).
    pub fn new(pos: Vec3, yaw: f32, angular_velocity: f32) -> Self {
        Self {
            pos,
            vel: [0.0; 3],
            yaw,
            pos_prev: pos,
            on_ground: false,
            bb: None,
            y_rot_d: angular_velocity,
            out_of_control_ticks: 0,
            paddles: [Paddle::NEW; 2],
            local_tick: 0,
            timer: 0.0,
        }
    }

    /// The paddle forces this tick (left, right): what the input packet's paddling flags report.
    pub fn paddling(&self) -> [bool; 2] {
        [self.paddles[0].force != 0.0, self.paddles[1].force != 0.0]
    }

    /// Its collision box, which a player collides with once off it.
    pub fn bounding_box(&self) -> Aabb {
        self.box_now()
    }

    fn box_now(&self) -> Aabb {
        self.bb.unwrap_or_else(|| {
            let w = CLIENT_BOAT_WIDTH * 0.5;
            let floor = self.pos[1] - CLIENT_BOAT_HEIGHT_OFFSET;
            Aabb::new(self.pos[0] - w, floor, self.pos[2] - w, self.pos[0] + w, floor + CLIENT_BOAT_HEIGHT, self.pos[2] + w)
        })
    }

    /// One tick: `mv` the rider's move vector (strafe, forward), `up` its up key, `roll` the big-wave draw in [0, 1).
    pub fn tick<W: WorldView + ?Sized>(&mut self, world: &W, mv: [f32; 2], up: bool, roll: f32) {
        self.pos_prev = self.pos;
        // The paddles.
        let tick = self.local_tick;
        let [left, right] = paddle_forces(mv, up);
        self.paddles[0].with_force(tick, left);
        self.paddles[1].with_force(tick, right);
        self.local_tick += 1;
        // The friction of what it is in or on.
        let friction = boat_friction(world, self.pos, self.on_ground);
        self.vel[0] *= friction.inv;
        self.vel[2] *= friction.inv;
        self.y_rot_d *= friction.inv;
        if friction.floating {
            self.out_of_control_ticks = 0;
        } else if friction.resurfacing {
            self.out_of_control_ticks += 1;
        }
        if self.out_of_control_ticks <= OUT_OF_CONTROL_LIMIT {
            self.control(&friction);
        }
        self.move_through(world);
        self.bubble_columns(world);
        self.advance_timer(roll);
        let request = float_request(world, self.pos);
        self.vel[1] = (self.vel[1] + -0.04) * 0.98;
        self.vel[1] = self.float(request, self.vel[1]);
    }

    /// The paddles' turn and thrust (none in the air; the left paddle turns right), a sharper turn from a near
    /// standstill, the yaw, and the thrust along the new heading; the horizontal velocity takes the friction again.
    fn control(&mut self, friction: &Friction) {
        let mut turn = 0.0f32;
        let mut thrust = 0.0f32;
        for (i, paddle) in self.paddles.iter_mut().enumerate() {
            let angle = paddle.force * 0.01375;
            if angle == 0.0 {
                paddle.row_time = 0.0;
                paddle.last_stroke_tick = -1;
                continue;
            }
            if !friction.in_air {
                turn += (if i == 0 { 3.0 } else { -3.0 }) * angle;
                thrust += angle;
            }
            let row_time = angle + paddle.row_time;
            paddle.row_time = if row_time > 1000.0 { row_time + -1000.0 } else { row_time };
        }
        let v = self.vel;
        let speed_sq = v[2] * v[2] + v[0] * v[0];
        if 0.010_000_001 > speed_sq && turn != 0.0 {
            turn *= 1.6;
            thrust *= friction.inv;
        }
        self.y_rot_d = ((turn * 10.0) + self.y_rot_d) * friction.inv;
        self.yaw += self.y_rot_d;
        let heading = 90.0 - self.yaw;
        let radians = heading * 0.017_453_292;
        let (sine, cosine) = (Trig::Client.sinf(radians), Trig::Client.cosf(radians));
        let along_x = thrust * sine + 0.0 * cosine;
        let along_z = thrust * cosine - 0.0 * sine;
        self.vel[0] = (along_x + self.vel[0]) * friction.inv;
        self.vel[1] += 0.0;
        self.vel[2] = (along_z + self.vel[2]) * friction.inv;
    }

    /// The move through the blocks: capped, clamped to 16, swept without stepping up; a blocked axis stops.
    fn move_through<W: WorldView + ?Sized>(&mut self, world: &W) {
        let mut requested = self.vel;
        if requested.iter().any(|v| v.abs() > 500.0) {
            requested = [0.0; 3];
        }
        let length = (requested[0] * requested[0] + requested[1] * requested[1] + requested[2] * requested[2]).sqrt();
        if length > 16.0 {
            requested = requested.map(|v| v * (16.0 / length));
        }
        let bb = self.box_now();
        let applied = collide_box(world, &bb, requested);
        let moved = bb.translate(applied);
        self.bb = Some(moved);
        self.pos = [(moved.min[0] + moved.max[0]) * 0.5, moved.min[1] + CLIENT_BOAT_HEIGHT_OFFSET, (moved.min[2] + moved.max[2]) * 0.5];
        let blocked = [applied[0] != requested[0], applied[1] != requested[1], applied[2] != requested[2]];
        self.on_ground = blocked[1] && requested[1] < 0.0;
        for i in 0..3 {
            if blocked[i] {
                self.vel[i] = 0.0;
            }
        }
    }

    /// The bubble columns the moved boat is in (its box grown by half a block), each with no air above it: a downward
    /// one pulls it down 0.03 (to -0.3), an upward one lifts it 0.06 (to 0.7).
    fn bubble_columns<W: WorldView + ?Sized>(&mut self, world: &W) {
        let bb = self.box_now().grow(0.5);
        let floor = |v: f32| v.floor() as i32;
        for x in floor(bb.min[0] + 0.001)..=floor(bb.max[0] - 0.001) {
            for y in floor(bb.min[1] + 0.001)..=floor(bb.max[1] - 0.001) {
                for z in floor(bb.min[2] + 0.001)..=floor(bb.max[2] - 0.001) {
                    let Some(column) = world.block([x, y, z]).bubble_column else { continue };
                    if world.block([x, y + 1, z]).air {
                        continue;
                    }
                    let vy = self.vel[1];
                    self.vel[1] = if column.downward { (-0.3f32).max(vy + -0.03) } else { (0.7f32).min(vy + 0.06) };
                }
            }
        }
    }

    /// The wave timer's step: faster with the horizontal speed, ten times on a big wave (a roll at or under its
    /// probability); worked in double, its twentieth narrowed to float.
    fn advance_timer(&mut self, roll: f32) {
        let speed = (self.vel[2] * self.vel[2] + self.vel[0] * self.vel[0]).sqrt();
        let mut step = f64::from(speed) * 30.0 + 1.0;
        if !(BIG_WAVE_PROBABILITY < roll) {
            step *= BIG_WAVE_SPEED;
        }
        self.timer += f64::from((step * 0.050_000_000_745_058_06) as f32);
    }

    /// The float: the velocity keeps 0.7 and rises at most 0.05 toward the lift that brings the boat to the surface
    /// less the wave; unchanged where nothing floats it.
    fn float(&self, request: FloatRequest, vy: f32) -> f32 {
        let (surface, wave) = if request.can_float {
            let fraction = self.pos[1] - self.pos[1].floor();
            let raw = ((1.0 - fraction) * 0.9) + 0.1;
            let surface = if raw > 1.0 {
                1.0
            } else if raw > 0.0 {
                raw
            } else {
                0.0
            };
            if surface == 0.0 {
                return vy;
            }
            (surface, ((self.timer.sin() as f32) + 1.0) * 0.035)
        } else if request.need_to_resurface {
            (1.0, 0.0)
        } else {
            return vy;
        };
        let damped = vy * 0.7;
        let lift = ((surface - wave) + -0.1) * 0.15;
        let ceiling = damped + 0.05;
        if lift < ceiling { lift } else { ceiling }
    }
}

/// The paddle forces a move asks for: the forward push (full with the up key) split between the paddles by the
/// strafe, a backward push at -0.15 with the strafe mirrored.
fn paddle_forces([strafe, forward]: [f32; 2], up: bool) -> [f32; 2] {
    let forward = if up { 1.0 } else { forward };
    let clamped = forward.clamp(-1.0, 1.0);
    let mut magnitude = (clamped * clamped + strafe * strafe).sqrt();
    let signed = if clamped < 0.0 { -strafe } else { strafe };
    if clamped < 0.0 {
        magnitude *= -0.15;
    }
    let left = if signed > 1.0 {
        0.0
    } else if signed > 0.0 {
        1.0 - signed
    } else {
        1.0
    };
    let right = if signed > 0.0 { 1.0 } else { signed.max(-1.0) + 1.0 };
    [magnitude * left, magnitude * right]
}

/// What the boat is in or on.
struct Friction {
    inv: f32,
    in_air: bool,
    floating: bool,
    resurfacing: bool,
}

/// The height of a water cell's surface: the top of the cell less the share the water does not fill.
fn surface_height(world: &(impl WorldView + ?Sized), [x, y, z]: [i32; 3]) -> f32 {
    let scaled = match world.block([x, y, z]).liquid {
        Some(l) if !l.falling && l.depth < 8 => f32::from(9 - l.depth),
        _ => 1.0,
    };
    (y + 1) as f32 - (scaled / 9.0 + -0.111_111_11)
}

fn water<W: WorldView + ?Sized>(world: &W, cell: [i32; 3]) -> bool {
    world.block(cell).liquid.is_some_and(|l| l.kind == LiquidKind::Water)
}

/// Water a boat floats in: a bubble column is not.
fn floats_in<W: WorldView + ?Sized>(world: &W, cell: [i32; 3]) -> bool {
    water(world, cell) && world.block(cell).bubble_column.is_none()
}

fn ground_friction<W: WorldView + ?Sized>(world: &W, cell: [i32; 3]) -> f32 {
    let b = world.block(cell);
    if b.air { AIR_FRICTION } else { b.friction }
}

/// The friction of the boat at `pos`: water it floats on or has to resurface from, else on the ground the friction of
/// the block it is on (the block in its cell when that has a collision shape, else the one below), else in the air none.
fn boat_friction<W: WorldView + ?Sized>(world: &W, pos: Vec3, on_ground: bool) -> Friction {
    let [x, y, z] = pos.map(|v| v.floor() as i32);
    let (here, above, below) = ([x, y, z], [x, y + 1, z], [x, y - 1, z]);
    let water_friction = |floating, resurfacing| Friction { inv: WATER_FRICTION, in_air: false, floating, resurfacing };
    if floats_in(world, here) && !floats_in(world, above) && surface_height(world, here) > pos[1] {
        return water_friction(true, false);
    }
    if floats_in(world, here) && floats_in(world, above) {
        return water_friction(false, true);
    }
    let block = world.block(here);
    if !water(world, here) && !block.air {
        if !on_ground {
            return Friction { inv: 1.0, in_air: true, floating: false, resurfacing: false };
        }
        let mut shapes = Vec::new();
        world.block_collisions(here, &mut shapes);
        let solid = shapes.iter().any(|s| s.min[0] < s.max[0] && s.min[1] < s.max[1] && s.min[2] < s.max[2]);
        return Friction { inv: ground_friction(world, if solid { here } else { below }), in_air: false, floating: false, resurfacing: false };
    }
    if !water(world, here) {
        if on_ground {
            return Friction { inv: ground_friction(world, below), in_air: false, floating: false, resurfacing: false };
        }
        if !water(world, below) {
            return Friction { inv: 1.0, in_air: true, floating: false, resurfacing: false };
        }
    }
    water_friction(false, false)
}

#[derive(Clone, Copy)]
struct FloatRequest {
    can_float: bool,
    need_to_resurface: bool,
}

/// Whether the boat at `pos` floats (in water, below its surface, no water above) or has to resurface (water above).
fn float_request<W: WorldView + ?Sized>(world: &W, pos: Vec3) -> FloatRequest {
    let [x, y, z] = pos.map(|v| v.floor() as i32);
    let inside = water(world, [x, y, z]);
    let overhead = water(world, [x, y + 1, z]);
    let surface = surface_height(world, [x, y, z]);
    FloatRequest { can_float: surface > pos[1] && inside && !overhead, need_to_resurface: inside && overhead }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_world::{TestBlock, TestWorld};
    use crate::world::Liquid;

    /// The paddle forces: forward splits evenly, a turn takes the inner paddle's share, the up key pushes fully
    /// forward, backward rows at -0.15.
    #[test]
    fn paddle_forces_split_the_push() {
        assert_eq!(paddle_forces([0.0, 1.0], false), [1.0, 1.0]);
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let [left, right] = paddle_forces([-h, h], true);
        assert_eq!(left, (1.0f32 + h * h).sqrt());
        assert_eq!(right, (1.0f32 + h * h).sqrt() * (-h + 1.0));
        assert_eq!(paddle_forces([0.0, -1.0], false), [-0.15, -0.15]);
    }

    fn pool() -> TestWorld {
        let mut w = TestWorld::new();
        w.fill(Some(TestBlock::Stone), [-16, -1, -16], [16, -1, 16]);
        let water = Liquid { kind: LiquidKind::Water, depth: 8, falling: false };
        w.fill(Some(TestBlock::Liquid(water)), [-16, 0, -16], [16, 0, 16]);
        w
    }

    /// Paddled forward on still water, the boat floats and pushes along its heading, 90 - yaw degrees (yaw 0: +x, a boat's
    /// yaw a quarter turn off a player's).
    #[test]
    fn a_paddled_boat_floats_and_goes_forward() {
        let w = pool();
        let mut boat = ClientBoat::new([0.5, 0.9, 0.5], 0.0, 0.0);
        for _ in 0..40 {
            boat.tick(&w, [0.0, 1.0], true, CALM_ROLL);
        }
        assert!(boat.pos[0] > 2.0 && boat.vel[0] > 0.0, "{:?}", boat.pos);
        assert!((0.5..1.5).contains(&boat.pos[1]), "{:?}", boat.pos);
        assert!(boat.paddling() == [true, true]);
    }

    /// A big wave (a roll at or under 0.03) steps the wave timer ten times as far.
    #[test]
    fn a_big_wave_steps_the_timer_ten_times() {
        let mut calm = ClientBoat::new([0.5, 0.9, 0.5], 0.0, 0.0);
        let mut big = calm.clone();
        calm.advance_timer(CALM_ROLL);
        big.advance_timer(0.0);
        assert_eq!(calm.timer, f64::from(0.05f32));
        assert_eq!(big.timer, f64::from(0.5f32));
    }
}
