//! The tracked entities a player collides with (see `acacia_physics::WithEntities`).

use acacia_physics::{Aabb, Vec3};

use super::{Entities, Entity};

/// Kinds solid to a player on strict BDS, with the height their wire position sits above their box bottom.
/// Minecarts are not: a player walks through one with no correction (drill `entity_drill`).
const SOLID: &[(&str, f32)] = &[("minecraft:boat", 0.375), ("minecraft:chest_boat", 0.375)];

impl Entity {
    /// The collision box a player meets, for the kinds solid to players.
    pub fn solid_box(&self) -> Option<Aabb> {
        let &(_, lift) = SOLID.iter().find(|(k, _)| *k == self.kind)?;
        let (w, h) = self.metadata.bounding_box()?;
        let (r, p) = (w * 0.5, &self.position);
        let y = p.y - lift;
        Some(Aabb::new(p.x - r, y, p.z - r, p.x + r, y + h, p.z + r))
    }
}

impl Entity {
    /// A dolphin's box, for Dolphin's Grace: its width and height from its data (0.9 by 0.6 without), the floor at its
    /// position.
    pub fn dolphin_box(&self) -> Option<Aabb> {
        if self.kind != "minecraft:dolphin" {
            return None;
        }
        let (w, h) = self.metadata.bounding_box().unwrap_or((0.9, 0.6));
        let (r, p) = (w * 0.5, &self.position);
        Some(Aabb::new(p.x - r, p.y, p.z - r, p.x + r, p.y + h, p.z + r))
    }
}

/// Where the client draws the dolphins: each moves toward the newest position the server sent over three ticks
/// (its movement interpolation), so a swimming dolphin trails its
/// server position by a couple of ticks: a tick steps toward the position it had, then takes the newest.
#[derive(Debug, Default)]
pub struct DolphinFollower {
    /// By runtime id: (where the client has it, the server's position it heads for, steps left).
    dolphins: std::collections::HashMap<u64, (Vec3, Vec3, u32)>,
}

impl DolphinFollower {
    /// Steps the dolphins a tick and returns their boxes within `reach` blocks of `feet`.
    pub fn step(&mut self, entities: &Entities, feet: Vec3, reach: f32) -> Vec<Aabb> {
        let mut boxes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for e in entities.iter() {
            let Some(server) = e.dolphin_box() else { continue };
            seen.insert(e.runtime_id);
            let target = [e.position.x, e.position.y, e.position.z];
            let (pos, to, steps) = self.dolphins.entry(e.runtime_id).or_insert((target, target, 0));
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
            // A position the server sent since takes from the next tick (recorded: the client found the
            // dolphin on its look only so).
            if *to != target {
                (*to, *steps) = (target, 3);
            }
            let shift = [pos[0] - target[0], pos[1] - target[1], pos[2] - target[2]];
            let b = server.translate(shift);
            if (0..3).all(|i| b.min[i] - reach <= feet[i] && feet[i] <= b.max[i] + reach) {
                boxes.push(b);
            }
        }
        self.dolphins.retain(|id, _| seen.contains(id));
        boxes
    }
}

impl Entities {
    /// The dolphins' boxes within `reach` blocks of `feet`, where the server has them.
    pub fn dolphin_boxes(&self, feet: Vec3, reach: f32) -> Vec<Aabb> {
        let near = |b: &Aabb| (0..3).all(|i| b.min[i] - reach <= feet[i] && feet[i] <= b.max[i] + reach);
        self.iter().filter_map(Entity::dolphin_box).filter(near).collect()
    }

    /// Solid entity boxes within `reach` blocks of `feet` (horizontally and vertically).
    pub fn solid_boxes(&self, feet: Vec3, reach: f32) -> Vec<Aabb> {
        let near = |b: &Aabb| (0..3).all(|i| b.min[i] - reach <= feet[i] && feet[i] <= b.max[i] + reach);
        self.iter().filter_map(Entity::solid_box).filter(near).collect()
    }
}
