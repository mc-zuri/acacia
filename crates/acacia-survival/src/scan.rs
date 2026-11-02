//! An index of the blocks worth finding (logs, ores, stations, lava, portals) in the loaded world,
//! kept up to date from the world's change feed: a column or section that arrives or changes is
//! scanned again, nothing else. Blocks behind walls count: the server sends whole chunks.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use acacia_bot::Bot;
use acacia_world::{BlockRegistry, ChunkChange, World};

use crate::knowledge::{is_log, short};

const SECTION: usize = 16 * 16 * 16;

/// Whether a block is indexed.
pub fn wanted(name: &str) -> bool {
    let n = short(name);
    is_log(n)
        || n.ends_with("_ore")
        || n.ends_with("_bed")
        || matches!(
            n,
            "crafting_table" | "furnace" | "lit_furnace" | "chest" | "lava" | "flowing_lava" | "obsidian" | "reeds" | "portal"
                | "end_portal_frame" | "end_portal" | "mob_spawner" | "nether_brick" | "warped_nylium" | "ancient_debris" | "crying_obsidian"
                | "bedrock" | "end_gateway"
        )
}

pub struct Scanner {
    world: Option<Arc<World>>,
    changes: Option<Receiver<ChunkChange>>,
    /// Runtime id → indexed name.
    names: Vec<Option<&'static str>>,
    /// (chunk x, section y, chunk z) → indexed blocks in it.
    sections: HashMap<(i32, i32, i32), Vec<(&'static str, [i32; 3])>>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self { world: None, changes: None, names: Vec::new(), sections: HashMap::new() }
    }
}

impl Scanner {
    /// Catches up with the world: follows the bot to a new dimension's world, scans what changed.
    pub fn poll(&mut self, bot: &Bot) {
        let Some(world) = bot.world().and_then(|w| w.view()).map(|v| v.world().clone()) else { return };
        if self.world.as_ref().is_none_or(|w| !Arc::ptr_eq(w, &world)) {
            self.names = names(world.registry());
            self.sections.clear();
            self.changes = Some(world.subscribe());
            for (x, z) in world.chunk_positions() {
                self.scan_column(&world, x, z);
            }
            self.world = Some(world.clone());
        }
        let Some(changes) = &self.changes else { return };
        let pending: Vec<ChunkChange> = changes.try_iter().collect();
        for change in pending {
            match change {
                ChunkChange::Column { x, z } => self.scan_column(&world, x, z),
                ChunkChange::Section { x, section_y, z } => self.scan_section(&world, x, section_y, z),
                ChunkChange::Block { x, y, z } => self.scan_block(&world, x, y, z),
            }
        }
    }

    fn scan_column(&mut self, world: &World, x: i32, z: i32) {
        let Some(chunk) = world.get(x, z) else {
            self.sections.retain(|(cx, _, cz), _| (*cx, *cz) != (x, z));
            return;
        };
        let min = world.dimension().min_y >> 4;
        let count = chunk.read().section_count() as i32;
        for sy in min..min + count {
            self.scan_section(world, x, sy, z);
        }
    }

    fn scan_section(&mut self, world: &World, x: i32, sy: i32, z: i32) {
        let key = (x, sy, z);
        self.sections.remove(&key);
        let Some(chunk) = world.get(x, z) else { return };
        let chunk = chunk.read();
        let index = (sy - (world.dimension().min_y >> 4)) as usize;
        if let Some(uniform) = chunk.section_uniform(index) {
            if self.name(uniform).is_none() {
                return;
            }
        }
        let mut blocks = Box::new([0u32; SECTION]);
        let mut liquid = Box::new([0u32; SECTION]);
        if !chunk.copy_section(index, &mut blocks, &mut liquid) {
            return;
        }
        let mut found = Vec::new();
        for (i, id) in blocks.iter().chain(liquid.iter()).enumerate() {
            if let Some(name) = self.name(*id) {
                let i = i % SECTION;
                let (bx, bz, by) = ((i >> 8) as i32, ((i >> 4) & 15) as i32, (i & 15) as i32);
                found.push((name, [x * 16 + bx, sy * 16 + by, z * 16 + bz]));
            }
        }
        if !found.is_empty() {
            self.sections.insert(key, found);
        }
    }

    fn scan_block(&mut self, world: &World, x: i32, y: i32, z: i32) {
        let key = (x >> 4, y >> 4, z >> 4);
        let list = self.sections.entry(key).or_default();
        list.retain(|(_, p)| *p != [x, y, z]);
        if let Some(chunk) = world.get(x >> 4, z >> 4) {
            let chunk = chunk.read();
            for id in [chunk.block(x, y, z), chunk.liquid(x, y, z)] {
                if let Some(name) = self.names.get(id as usize).copied().flatten() {
                    list.push((name, [x, y, z]));
                }
            }
        }
        if list.is_empty() {
            self.sections.remove(&key);
        }
    }

    fn name(&self, id: u32) -> Option<&'static str> {
        self.names.get(id as usize).copied().flatten()
    }

    /// The indexed blocks matching `pred`, nearest to `from` first, within `range`, skipping `skip`.
    pub fn nearest(&self, from: [i32; 3], range: i32, pred: impl Fn(&str) -> bool, skip: impl Fn([i32; 3]) -> bool) -> Vec<([i32; 3], &'static str)> {
        let (cx, cz) = (from[0] >> 4, from[2] >> 4);
        let chunks = range / 16 + 1;
        let mut out: Vec<([i32; 3], &'static str)> = self
            .sections
            .iter()
            .filter(|((x, _, z), _)| (x - cx).abs() <= chunks && (z - cz).abs() <= chunks)
            .flat_map(|(_, list)| list.iter())
            .filter(|(name, p)| pred(name) && dist2(*p, from) <= range * range && !skip(*p))
            .map(|(name, p)| (*p, *name))
            .collect();
        out.sort_by_key(|(p, _)| dist2(*p, from));
        out
    }

    /// How many indexed blocks there are (for the status line).
    pub fn len(&self) -> usize {
        self.sections.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
}

fn names(registry: &BlockRegistry) -> Vec<Option<&'static str>> {
    (0..registry.len() as u32).map(|id| registry.get(id).map(|s| s.name).filter(|n| wanted(n))).collect()
}

pub fn dist2(a: [i32; 3], b: [i32; 3]) -> i32 {
    (a[0] - b[0]).pow(2) + (a[1] - b[1]).pow(2) + (a[2] - b[2]).pow(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_wants_what_progress_needs() {
        assert!(wanted("minecraft:oak_log"));
        assert!(wanted("minecraft:deepslate_diamond_ore"));
        assert!(wanted("minecraft:lava"));
        assert!(!wanted("minecraft:stone"));
        assert!(!wanted("minecraft:air"));
    }
}
