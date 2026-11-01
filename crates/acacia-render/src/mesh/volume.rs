//! A section plus a one-block border copied out of the world, so meshing runs without locks.

use acacia_world::{BlockRegistry, SECTION_VOLUME, World};

use crate::look::Lighting;

/// Blocks of border on each side: smooth light looks two blocks out along a face's normal.
pub const BORDER: i32 = 2;
pub const SIDE: usize = 16 + 2 * BORDER as usize;
const CELLS: usize = SIDE * SIDE * SIDE;
/// Stands in for blocks of unloaded neighbour columns, sections not yet received, and below the
/// world (except under Java lighting, [`Volume::gather_lit`]): hides faces towards them, so an edge isn't drawn until its neighbour arrives (which
/// remeshes it).
pub const OCCLUDER: u32 = u32::MAX;

/// Biome id of cells whose biomes the server hasn't sent; tints like plains.
pub const NO_BIOME: u32 = u32::MAX;

pub struct Volume {
    /// World position of the section's first block.
    pub origin: [i32; 3],
    pub blocks: Box<[u32; CELLS]>,
    pub liquid: Box<[u32; CELLS]>,
    /// Reaches [`BLEND`] columns past the section, by [`biome_cell`].
    pub biomes: Box<[u32; BIOME_CELLS]>,
    /// In the Nether, whose faces Java shades differently.
    pub nether: bool,
}

/// Cell index for section-local coordinates in -BORDER..16 + BORDER.
#[inline]
pub fn cell(x: i32, y: i32, z: i32) -> usize {
    (((x + BORDER) as usize * SIDE) + (z + BORDER) as usize) * SIDE + (y + BORDER) as usize
}

/// The widest biome blend ([`crate::look::Look::biome_blend`]).
pub const BLEND: i32 = 2;
const BIOME_SIDE: usize = 16 + 2 * BLEND as usize;
const BIOME_CELLS: usize = BIOME_SIDE * BIOME_SIDE * SIDE;

/// Biome cell index for x and z in -BLEND..16 + BLEND, y in -BORDER..16 + BORDER.
#[inline]
pub(super) fn biome_cell(x: i32, y: i32, z: i32) -> usize {
    (((x + BLEND) as usize * BIOME_SIDE) + (z + BLEND) as usize) * SIDE + (y + BORDER) as usize
}

impl Volume {
    /// Every cell `block`, liquid 0, biome 0.
    pub fn filled(block: u32) -> Volume {
        Volume { origin: [0; 3], blocks: Box::new([block; CELLS]), liquid: Box::new([0; CELLS]), biomes: Box::new([0; BIOME_CELLS]), nether: false }
    }

    #[inline]
    pub fn block(&self, x: i32, y: i32, z: i32) -> u32 {
        self.blocks[cell(x, y, z)]
    }

    #[inline]
    pub fn liquid(&self, x: i32, y: i32, z: i32) -> u32 {
        self.liquid[cell(x, y, z)]
    }

    #[inline]
    pub fn biome(&self, x: i32, y: i32, z: i32) -> u32 {
        self.biomes[biome_cell(x, y, z)]
    }

    /// Copies section `section_y` (world y >> 4) of column `(cx, cz)` with its border. `None` when
    /// the column isn't loaded.
    pub fn gather(world: &World, cx: i32, section_y: i32, cz: i32) -> Option<Volume> {
        Volume::gather_lit(world, cx, section_y, cz, Lighting::Volume)
    }

    /// [`Volume::gather`] for a look lit by `lighting`: Java's level is `VOID_AIR` below the world,
    /// so faces towards it draw and its occlusion sees air.
    pub fn gather_lit(world: &World, cx: i32, section_y: i32, cz: i32, lighting: Lighting) -> Option<Volume> {
        world.get(cx, cz)?;
        let dim = world.dimension();
        let mut v = Volume {
            origin: [cx * 16, section_y * 16, cz * 16],
            blocks: Box::new([OCCLUDER; CELLS]),
            liquid: Box::new([dim.air; CELLS]),
            biomes: Box::new([NO_BIOME; BIOME_CELLS]),
            nether: crate::sky::Realm::of(&dim) == crate::sky::Realm::Nether,
        };
        let (mut blocks, mut liquid, mut biomes) =
            (Box::new([0; SECTION_VOLUME]), Box::new([0; SECTION_VOLUME]), Box::new([0; SECTION_VOLUME]));
        for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(shared) = world.get(cx + dx, cz + dz) else { continue };
                let chunk = shared.read();
                for dy in -1..=1 {
                    let index = section_y + dy - (dim.min_y >> 4);
                    let below = index < 0;
                    let present = !below && chunk.copy_section(index as usize, &mut blocks, &mut liquid);
                    if !present {
                        // Sections the server hasn't sent yet hide faces like unloaded columns do;
                        // their arrival remeshes the neighbours.
                        let void = below && lighting == Lighting::Volume;
                        let unknown = void || (!below && index < chunk.section_count() as i32 && !chunk.section_known(index as usize));
                        blocks.fill(if unknown { OCCLUDER } else { dim.air });
                        liquid.fill(dim.air);
                    }
                    if below || !chunk.copy_biomes(index as usize, &mut biomes) {
                        biomes.fill(NO_BIOME);
                    }
                    v.copy_part([&blocks, &liquid, &biomes], [dx, dy, dz]);
                }
            }
        }
        v.join_doors(world.registry());
        Some(v)
    }

    /// Gives each half of a door the states the other half holds, as the client draws a door: the lower half holds
    /// its direction and whether it is open, the upper half its hinge.
    fn join_doors(&mut self, registry: &BlockRegistry) {
        let blocks = self.blocks.clone();
        for x in 0..16 {
            for z in 0..16 {
                for y in 0..16 {
                    let at = cell(x, y, z);
                    let Some(own) = registry.get(blocks[at]) else { continue };
                    let Some(upper) = state_value(own.properties, "upper_block_bit") else { continue };
                    let other = blocks[cell(x, if upper == "1" { y - 1 } else { y + 1 }, z)];
                    let Some(other) = registry.get(other).filter(|o| o.name == own.name) else { continue };
                    if state_value(other.properties, "upper_block_bit") == Some(upper) {
                        continue;
                    }
                    let taken: &[&str] = if upper == "1" { &["open_bit", "minecraft:cardinal_direction", "direction"] } else { &["door_hinge_bit"] };
                    let properties: Vec<String> = own
                        .properties
                        .split(',')
                        .map(|pair| match pair.split_once('=') {
                            Some((key, _)) if taken.contains(&key) => state_value(other.properties, key).map_or(pair.to_owned(), |v| format!("{key}={v}")),
                            _ => pair.to_owned(),
                        })
                        .collect();
                    if let Some(joined) = registry.find(own.name, &properties.join(",")) {
                        self.blocks[at] = joined;
                    }
                }
            }
        }
    }

    /// Copies the part of a neighbouring section (offset -1..=1 per axis) that falls in the border.
    fn copy_part(&mut self, [blocks, liquid, biomes]: [&[u32; SECTION_VOLUME]; 3], offset: [i32; 3]) {
        let range = |o: i32, border: i32| match o {
            -1 => 16 - border..16,
            0 => 0..16,
            _ => 0..border,
        };
        let [ox, oy, oz] = offset;
        for x in range(ox, BLEND) {
            for z in range(oz, BLEND) {
                for y in range(oy, BORDER) {
                    let src = ((x << 8) | (z << 4) | y) as usize;
                    let at = [x + ox * 16, y + oy * 16, z + oz * 16];
                    self.biomes[biome_cell(at[0], at[1], at[2])] = biomes[src];
                    if range(ox, BORDER).contains(&x) && range(oz, BORDER).contains(&z) {
                        let dst = cell(at[0], at[1], at[2]);
                        self.blocks[dst] = blocks[src];
                        self.liquid[dst] = liquid[src];
                    }
                }
            }
        }
    }
}

/// The value of `key` in a state's `k=v,k=v` properties.
fn state_value<'a>(properties: &'a str, key: &str) -> Option<&'a str> {
    properties.split(',').find_map(|pair| pair.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_door_half_takes_the_states_the_other_half_holds() {
        let r = BlockRegistry::vanilla();
        let door = |props: &str| r.find("minecraft:wooden_door", props).unwrap();
        let lower = door("door_hinge_bit=0,minecraft:cardinal_direction=south,open_bit=1,upper_block_bit=0");
        let upper = door("door_hinge_bit=1,minecraft:cardinal_direction=north,open_bit=0,upper_block_bit=1");
        let mut v = Volume::filled(r.air_id());
        v.blocks[cell(3, 4, 5)] = lower;
        v.blocks[cell(3, 5, 5)] = upper;
        v.join_doors(r);
        assert_eq!(v.block(3, 4, 5), door("door_hinge_bit=1,minecraft:cardinal_direction=south,open_bit=1,upper_block_bit=0"));
        assert_eq!(v.block(3, 5, 5), door("door_hinge_bit=1,minecraft:cardinal_direction=south,open_bit=1,upper_block_bit=1"));
    }

    #[test]
    fn a_lone_door_half_keeps_its_states() {
        let r = BlockRegistry::vanilla();
        let upper = r.find("minecraft:wooden_door", "door_hinge_bit=1,minecraft:cardinal_direction=north,open_bit=0,upper_block_bit=1").unwrap();
        let mut v = Volume::filled(r.air_id());
        v.blocks[cell(3, 5, 5)] = upper;
        v.join_doors(r);
        assert_eq!(v.block(3, 5, 5), upper);
    }
}
