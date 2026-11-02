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
