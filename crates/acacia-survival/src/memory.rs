//! What a run remembers about its world, saved as `memory.json` with each milestone.

use serde::{Deserialize, Serialize};

/// A block in a dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub at: [i32; 3],
    pub dimension: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Death {
    pub tick: u64,
    pub at: [i32; 3],
    pub dimension: i32,
    pub cause: String,
}

/// A search's square spiral: round where, and the leg it is on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Search {
    pub start: Option<[i32; 3]>,
    pub leg: u32,
}

/// A chest of the storage room (a double chest, by one of its halves) and what it held when last opened.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chest {
    pub at: [i32; 3],
    /// What it is for (`wood`, `stone`, `ores`, `food`, `drops`, `gear`, `misc`).
    pub role: String,
    pub contents: Vec<(String, u32)>,
    /// Its slots, 54 for a double chest; how many were taken when last opened.
    #[serde(default)]
    pub slots_used: u32,
}

/// The home base: a house in a row of rooms (living, storage, enchanting) from `origin`, the lowest
/// north-west corner of its floor, along +x; and what stands in and round it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Base {
    pub origin: [i32; 3],
    /// Rooms finished.
    #[serde(default)]
    pub built: Vec<String>,
    #[serde(default)]
    pub chests: Vec<Chest>,
    #[serde(default)]
    pub bed: Option<[i32; 3]>,
    #[serde(default)]
    pub table: Option<[i32; 3]>,
    #[serde(default)]
    pub furnace: Option<[i32; 3]>,
    /// The wheat field's water, at its middle.
    #[serde(default)]
    pub farm: Option<[i32; 3]>,
    /// The animal pen's middle.
    #[serde(default)]
    pub pen: Option<[i32; 3]>,
    /// The grounds round the house lit (torches on a grid about it).
    #[serde(default)]
    pub grounds_lit: bool,
    /// Sugar cane planted.
    #[serde(default)]
    pub cane: Vec<[i32; 3]>,
}

impl Base {
    pub fn has(&self, room: &str) -> bool {
        self.built.iter().any(|r| r == room)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    /// Where the player respawns (its bed, else the world spawn it first stood on).
    pub home: Option<Place>,
    /// Crafting tables and furnaces it placed.
    pub tables: Vec<Place>,
    pub furnaces: Vec<Place>,
    /// The overworld side and the nether side of its portal.
    pub portal: Option<Place>,
    pub nether_portal: Option<Place>,
    /// Where a portal frame was begun (its lower corner), to finish it rather than start anew.
    pub portal_site: Option<Place>,
    /// The nether fortress found.
    pub fortress: Option<Place>,
    /// The stronghold's end portal frame found.
    pub stronghold: Option<Place>,
    /// Strongholds whose portal cannot open (frames gone: a cave or another structure through it).
    #[serde(default)]
    pub broken_strongholds: Vec<[i32; 3]>,
    /// Each search's spiral (a fortress, a warped forest): where it goes round, and its next leg.
    #[serde(default)]
    pub searches: std::collections::HashMap<String, Search>,
    /// A warped forest found (its nylium), where endermen are many.
    #[serde(default)]
    pub warped: Option<Place>,
    /// The shield's craft refused (its recipe would not take the bag's planks): the iron milestone is had
    /// without one.
    #[serde(default)]
    pub no_shield: bool,
    /// Where witches were seen (a swamp hut's): no home near them.
    #[serde(default)]
    pub witches: Vec<[i32; 3]>,
    /// Where the player first stood (the world's spawn).
    #[serde(default)]
    pub spawn: Option<[i32; 3]>,
    /// The branch mine: its staircase, levels and every cell dug.
    #[serde(default)]
    pub mine: Option<crate::mine::Mine>,
    /// The home base: its house, storage, farms.
    #[serde(default)]
    pub base: Option<Base>,
    pub deaths: Vec<Death>,
    /// Milestones reached, in order.
    pub reached: Vec<String>,
}

impl Memory {
    pub fn load(path: &std::path::Path) -> Option<Memory> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    pub fn save(&self, path: &std::path::Path) {
        let _ = std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default());
    }

    pub fn reached(&self, id: &str) -> bool {
        self.reached.iter().any(|r| r == id)
    }
}
