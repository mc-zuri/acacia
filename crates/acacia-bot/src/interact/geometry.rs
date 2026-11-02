//! Faces, reach and aim points.

use acacia_physics::{BlockPos, Vec3};

use crate::state::Entity;

/// Attack/interact reach from the eye to the nearest point of the hitbox. Oomph allows 2.9 to a box grown by 0.1
/// from its own simulated eye; the rest is margin for that eye's drift (research/anticheat-interaction-checks.md).
pub const ENTITY_REACH: f32 = 2.8;
/// Block reach from the eye to the block's centre: what an act may ask for. The vanilla client's own rule, under
/// every anticheat's (research/anticheat-interaction-checks.md) and BDS's 7.2 to the corner
/// (docs/confirmed-actions.md). Callers plan with less (the builder: `build::reach`).
pub const BLOCK_REACH: f32 = 5.7;

/// Player hitbox; used for entities missing from [`HITBOXES`].
const ENTITY_WIDTH: f32 = 0.6;
const ENTITY_HEIGHT: f32 = 1.8;
/// Collision boxes (width, height) of the game's entities, from its entity definitions, and how far
/// their wire position sits above the box's bottom (BDS: a boat resting on the ground reports
/// y + 0.375). Aiming at a player-sized box over a boat looked past it; a click on the dragon's body
/// was measured to a point in its middle, out of reach from anywhere a player can stand.
const HITBOXES: &[(&str, f32, f32, f32)] = &[
    ("minecraft:allay", 0.35, 0.6, 0.0),
    ("minecraft:armadillo", 0.7, 0.65, 0.0),
    ("minecraft:armor_stand", 0.5, 1.975, 0.0),
    ("minecraft:axolotl", 0.75, 0.42, 0.0),
    ("minecraft:bat", 0.5, 0.9, 0.0),
    ("minecraft:bee", 0.55, 0.5, 0.0),
    ("minecraft:blaze", 0.5, 1.8, 0.0),
    ("minecraft:boat", 1.4, 0.455, 0.375),
    ("minecraft:bogged", 0.6, 1.9, 0.0),
    ("minecraft:breeze", 0.6, 1.77, 0.0),
    ("minecraft:camel", 1.7, 2.375, 0.0),
    ("minecraft:camel_husk", 1.7, 2.375, 0.0),
    ("minecraft:cat", 0.6, 0.7, 0.0),
    ("minecraft:cave_spider", 0.7, 0.5, 0.0),
    ("minecraft:chest_boat", 1.4, 0.455, 0.375),
    ("minecraft:chicken", 0.6, 0.8, 0.0),
    ("minecraft:cod", 0.6, 0.3, 0.0),
    ("minecraft:copper_golem", 0.6, 0.98, 0.0),
    ("minecraft:cow", 0.9, 1.3, 0.0),
    ("minecraft:creaking", 0.9, 2.7, 0.0),
    ("minecraft:creeper", 0.6, 1.8, 0.0),
    ("minecraft:dolphin", 0.9, 0.6, 0.0),
    ("minecraft:donkey", 1.4, 1.6, 0.0),
    ("minecraft:drowned", 0.6, 1.9, 0.0),
    ("minecraft:elder_guardian", 1.99, 1.99, 0.0),
    ("minecraft:ender_crystal", 2.0, 2.0, 0.0),
    ("minecraft:ender_dragon", 13.0, 4.0, 0.0),
    ("minecraft:enderman", 0.6, 2.9, 0.0),
    ("minecraft:endermite", 0.4, 0.3, 0.0),
    ("minecraft:evocation_illager", 0.6, 1.9, 0.0),
    ("minecraft:fox", 0.6, 0.7, 0.0),
    ("minecraft:frog", 0.5, 0.55, 0.0),
    ("minecraft:ghast", 4.02, 4.0, 0.0),
    ("minecraft:glow_squid", 0.8, 0.8, 0.0),
    ("minecraft:goat", 0.9, 1.3, 0.0),
    ("minecraft:guardian", 0.85, 0.85, 0.0),
    ("minecraft:happy_ghast", 4.0, 4.0, 0.0),
    ("minecraft:hoglin", 1.4, 1.4, 0.0),
    ("minecraft:horse", 1.4, 1.6, 0.0),
    ("minecraft:husk", 0.6, 1.9, 0.0),
    ("minecraft:iron_golem", 1.4, 2.9, 0.0),
    ("minecraft:llama", 0.9, 1.87, 0.0),
    ("minecraft:magma_cube", 2.08, 2.08, 0.0),
    ("minecraft:minecart", 0.98, 0.7, 0.0),
    ("minecraft:mooshroom", 0.9, 1.3, 0.0),
    ("minecraft:mule", 1.4, 1.6, 0.0),
    ("minecraft:nautilus", 0.875, 0.95, 0.0),
    ("minecraft:npc", 0.6, 2.1, 0.0),
    ("minecraft:ocelot", 0.6, 0.7, 0.0),
    ("minecraft:panda", 1.3, 1.25, 0.0),
    ("minecraft:parched", 0.6, 1.9, 0.0),
    ("minecraft:parrot", 0.5, 1.0, 0.0),
    ("minecraft:phantom", 0.9, 0.5, 0.0),
    ("minecraft:pig", 0.9, 0.9, 0.0),
    ("minecraft:piglin", 0.6, 1.9, 0.0),
    ("minecraft:piglin_brute", 0.6, 1.9, 0.0),
    ("minecraft:pillager", 0.6, 1.9, 0.0),
    ("minecraft:polar_bear", 1.4, 1.4, 0.0),
    ("minecraft:pufferfish", 0.8, 0.8, 0.0),
    ("minecraft:rabbit", 0.81666666, 1.0, 0.0),
    ("minecraft:ravager", 1.95, 2.2, 0.0),
    ("minecraft:salmon", 0.5, 0.5, 0.0),
    ("minecraft:sheep", 0.9, 1.3, 0.0),
    ("minecraft:silverfish", 0.4, 0.3, 0.0),
    ("minecraft:skeleton", 0.6, 1.9, 0.0),
    ("minecraft:skeleton_horse", 1.4, 1.6, 0.0),
    ("minecraft:slime", 2.08, 2.08, 0.0),
    ("minecraft:sniffer", 1.9, 1.75, 0.0),
    ("minecraft:snow_golem", 0.4, 1.8, 0.0),
    ("minecraft:spider", 1.4, 0.9, 0.0),
    ("minecraft:squid", 0.8, 0.8, 0.0),
    ("minecraft:stray", 0.6, 1.9, 0.0),
    ("minecraft:strider", 0.9, 1.7, 0.0),
    ("minecraft:sulfur_cube", 0.98, 0.98, 0.0),
    ("minecraft:tadpole", 0.8, 0.6, 0.0),
    ("minecraft:trader_llama", 0.9, 1.87, 0.0),
    ("minecraft:tropicalfish", 0.4, 0.4, 0.0),
    ("minecraft:turtle", 1.2, 0.4, 0.0),
    ("minecraft:vex", 0.4, 0.8, 0.0),
    ("minecraft:villager", 0.6, 1.9, 0.0),
    ("minecraft:villager_v2", 0.6, 1.9, 0.0),
    ("minecraft:vindicator", 0.6, 1.9, 0.0),
    ("minecraft:wandering_trader", 0.6, 1.9, 0.0),
    ("minecraft:warden", 0.9, 2.9, 0.0),
    ("minecraft:witch", 0.6, 1.9, 0.0),
    ("minecraft:wither", 1.0, 3.0, 0.0),
    ("minecraft:wither_skeleton", 0.72, 2.01, 0.0),
    ("minecraft:wolf", 0.6, 0.8, 0.0),
    ("minecraft:zoglin", 1.4, 1.4, 0.0),
    ("minecraft:zombie", 0.6, 1.9, 0.0),
    ("minecraft:zombie_horse", 1.4, 1.6, 0.0),
    ("minecraft:zombie_nautilus", 0.875, 0.95, 0.0),
    ("minecraft:zombie_pigman", 0.6, 1.9, 0.0),
    ("minecraft:zombie_villager", 0.6, 1.9, 0.0),
    ("minecraft:zombie_villager_v2", 0.6, 1.9, 0.0),
];

/// Block face, numbered as on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Face {
    Down = 0,
    Up = 1,
    /// -Z
    North = 2,
    /// +Z
    South = 3,
    /// -X
    West = 4,
    /// +X
    East = 5,
}

impl Face {
    pub const ALL: [Face; 6] = [Face::Down, Face::Up, Face::North, Face::South, Face::West, Face::East];

    /// The face numbered `n` on the wire (as `acacia_world::ray::RayHit::face`); out of range is `Up`.
    pub fn from_wire(n: u8) -> Face {
        Face::ALL.get(usize::from(n)).copied().unwrap_or(Face::Up)
    }

    pub fn offset(self) -> BlockPos {
        match self {
            Face::Down => [0, -1, 0],
            Face::Up => [0, 1, 0],
            Face::North => [0, 0, -1],
            Face::South => [0, 0, 1],
            Face::West => [-1, 0, 0],
            Face::East => [1, 0, 0],
        }
    }

    /// The block this face touches: where a block placed against it goes.
    pub fn adjacent(self, pos: BlockPos) -> BlockPos {
        let o = self.offset();
        [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
    }

    /// Centre of the face, relative to the block's minimum corner (the `click_pos` vanilla sends).
    pub fn click_offset(self) -> Vec3 {
        let o = self.offset();
        [0.5 + 0.5 * o[0] as f32, 0.5 + 0.5 * o[1] as f32, 0.5 + 0.5 * o[2] as f32]
    }
}

pub(crate) fn block_min(pos: BlockPos) -> Vec3 {
    [pos[0] as f32, pos[1] as f32, pos[2] as f32]
}

pub(crate) fn block_center(pos: BlockPos) -> Vec3 {
    [pos[0] as f32 + 0.5, pos[1] as f32 + 0.5, pos[2] as f32 + 0.5]
}

/// World position of the centre of `face` of the block at `pos`.
pub(crate) fn face_point(pos: BlockPos, face: Face) -> Vec3 {
    let (m, c) = (block_min(pos), face.click_offset());
    [m[0] + c[0], m[1] + c[1], m[2] + c[2]]
}

/// `point` relative to the block's minimum corner (a `click_pos`).
pub(crate) fn relative(pos: BlockPos, point: Vec3) -> Vec3 {
    let m = block_min(pos);
    [point[0] - m[0], point[1] - m[1], point[2] - m[2]]
}

/// Distance from `p` to the nearest point of the box.
pub(crate) fn distance_to_box(p: Vec3, min: Vec3, max: Vec3) -> f32 {
    (0..3).map(|i| (min[i] - p[i]).max(p[i] - max[i]).max(0.0).powi(2)).sum::<f32>().sqrt()
}

/// Distance from `eye` to the block's centre, what [`BLOCK_REACH`] limits.
pub(crate) fn block_distance(eye: Vec3, pos: BlockPos) -> f32 {
    let c = block_center(pos);
    (0..3).map(|i| (c[i] - eye[i]).powi(2)).sum::<f32>().sqrt()
}

/// Where the ray from `origin` along `dir` (need not be normalised) enters the box: the distance in
/// units of `dir` and the entry axis. `None` if it misses; `(0, _)` if `origin` is inside.
pub(crate) fn ray_box(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<(f32, usize)> {
    let (mut t_in, mut t_out, mut axis) = (f32::NEG_INFINITY, f32::INFINITY, 1);
    for i in 0..3 {
        if dir[i].abs() < 1e-9 {
            if origin[i] < min[i] || origin[i] > max[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[i] - origin[i]) / dir[i], (max[i] - origin[i]) / dir[i]);
        let (near, far) = if a < b { (a, b) } else { (b, a) };
        if near > t_in {
            (t_in, axis) = (near, i);
        }
        t_out = t_out.min(far);
    }
    (t_in <= t_out && t_out >= 0.0).then_some((t_in.max(0.0), axis))
}

/// The face a ray from `eye` towards the block's centre enters through.
pub fn facing_face(eye: Vec3, pos: BlockPos) -> Face {
    let (min, c) = (block_min(pos), block_center(pos));
    let dir = [c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]];
    match ray_box(eye, dir, min, [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0]) {
        Some((t, axis)) if t > 0.0 => match (axis, dir[axis] > 0.0) {
            (0, true) => Face::West,
            (0, false) => Face::East,
            (1, true) => Face::Down,
            (2, true) => Face::North,
            (2, false) => Face::South,
            _ => Face::Up,
        },
        _ => Face::Up,
    }
}

/// Assumed hitbox of a tracked entity.
pub(crate) fn entity_box(entity: &Entity) -> (Vec3, Vec3) {
    let f = entity.feet();
    let (width, height, lift) = HITBOXES
        .iter()
        .find(|(kind, ..)| *kind == entity.kind)
        .map_or((ENTITY_WIDTH, ENTITY_HEIGHT, 0.0), |&(_, w, h, lift)| (w, h, lift));
    let (h, y) = (width / 2.0, f.y - lift);
    ([f.x - h, y, f.z - h], [f.x + h, y + height, f.z + h])
}

/// Distance from `eye` to the nearest point of the entity's hitbox: what reach checks measure.
pub(crate) fn entity_distance(eye: Vec3, entity: &Entity) -> f32 {
    let (min, max) = entity_box(entity);
    distance_to_box(eye, min, max)
}

/// Aim points in the hitbox, centre first, each with where the ray from `eye` towards it enters the box.
pub(crate) fn entity_aims(eye: Vec3, entity: &Entity) -> impl Iterator<Item = (Vec3, Vec3)> {
    let (min, max) = entity_box(entity);
    let at = move |fx: f32, fy: f32, fz: f32| -> Vec3 { [min[0] + (max[0] - min[0]) * fx, min[1] + (max[1] - min[1]) * fy, min[2] + (max[2] - min[2]) * fz] };
    let points = [at(0.5, 0.5, 0.5), at(0.5, 0.8, 0.5), at(0.5, 0.2, 0.5), at(0.25, 0.5, 0.25), at(0.75, 0.5, 0.75), at(0.25, 0.5, 0.75), at(0.75, 0.5, 0.25)];
    points.into_iter().map(move |aim| {
        let dir = [aim[0] - eye[0], aim[1] - eye[1], aim[2] - eye[2]];
        let t = ray_box(eye, dir, min, max).map_or(1.0, |(t, _)| t);
        (aim, [eye[0] + dir[0] * t, eye[1] + dir[1] * t, eye[2] + dir[2] * t])
    })
}
