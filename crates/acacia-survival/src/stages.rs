//! Stages: a session that starts part way through the game, with the kit the milestones before it
//! would have left, so each stretch of the game is played and checked on its own.

/// One stage.
pub struct Stage {
    pub id: &'static str,
    /// Milestones counted as reached at the start.
    pub reached: &'static [&'static str],
    /// Commands (run by the player, an operator) that give the kit.
    pub kit: &'static [&'static str],
    /// The milestone the stage plays for by default.
    pub until: &'static str,
}

const IRON_ARMOR: [&str; 4] = [
    "replaceitem entity @s slot.armor.head 0 iron_helmet",
    "replaceitem entity @s slot.armor.chest 0 iron_chestplate",
    "replaceitem entity @s slot.armor.legs 0 iron_leggings",
    "replaceitem entity @s slot.armor.feet 0 iron_boots",
];

pub static STAGES: [Stage; 5] = [
    Stage { id: "fresh", reached: &[], kit: &[], until: "iron" },
    Stage { id: "stone", reached: &["wood"], kit: &["give @s wooden_pickaxe", "give @s wooden_axe", "give @s crafting_table", "give @s oak_log 64", "give @s oak_log 64"], until: "iron" },
    Stage {
        id: "iron",
        reached: &["wood", "stone", "food", "bed"],
        kit: &[
            "give @s stone_pickaxe",
            "give @s stone_sword",
            "give @s stone_axe",
            "give @s stone_shovel",
            "give @s furnace",
            "give @s crafting_table",
            "give @s oak_log 64",
            "give @s oak_log 64",
            "give @s oak_log 64",
            "give @s oak_log 64",
            "give @s oak_log 64",
            "give @s coal 64",
            "give @s cooked_beef 32",
            "give @s bed",
        ],
        until: "diamonds",
    },
    Stage {
        id: "diamonds",
        reached: &["wood", "stone", "food", "bed", "iron"],
        kit: &[
            IRON_ARMOR[0],
            IRON_ARMOR[1],
            IRON_ARMOR[2],
            IRON_ARMOR[3],
            "replaceitem entity @s slot.weapon.offhand 0 shield",
            "give @s iron_pickaxe",
            "give @s iron_sword",
            "give @s iron_axe",
            "give @s iron_shovel",
            "give @s bucket",
            "give @s furnace",
            "give @s crafting_table",
            "give @s iron_ingot 64",
            "give @s iron_ingot 64",
            "give @s iron_ingot 64",
            "give @s iron_ingot 64",
            "give @s iron_ingot 64",
            "give @s coal 64",
            "give @s oak_log 64",
            "give @s cobblestone 64",
            "give @s cooked_beef 32",
            "give @s bed",
        ],
        until: "diamonds",
    },
    Stage { id: "full", reached: &[], kit: &[], until: "diamonds" },
];

pub fn stage(id: &str) -> Option<&'static Stage> {
    STAGES.iter().find(|s| s.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::milestones::milestone;

    #[test]
    fn stages_name_real_milestones() {
        for s in &STAGES {
            assert!(milestone(s.until).is_some(), "{}", s.until);
            for r in s.reached {
                assert!(milestone(r).is_some(), "{r}");
            }
        }
    }
}
