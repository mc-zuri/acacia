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

pub static STAGES: [Stage; 8] = [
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
    Stage { id: "nether", reached: &["wood", "stone", "food", "bed", "iron", "diamonds"], kit: NETHER_KIT, until: "nether" },
    Stage { id: "eyes", reached: &["wood", "stone", "food", "bed", "iron", "diamonds", "nether"], kit: EYES_KIT, until: "eyes" },
    Stage { id: "dragon", reached: &["wood", "stone", "food", "bed", "iron", "diamonds", "nether", "eyes"], kit: DRAGON_KIT, until: "end" },
    Stage { id: "full", reached: &[], kit: &[], until: "end" },
];

/// Diamond tools, iron armor and a shield, food, blocks, a bow: what the diamonds milestone leaves.
macro_rules! late_kit {
    ($($extra:expr),* $(,)?) => {
        &[
            // Iron armor, enchanted by the bot at a table of its own (`@enchant`, at the kit's end),
            // as the diamonds stage's enchanting leaves it.
            "give @s iron_helmet", "give @s iron_chestplate", "give @s iron_leggings", "give @s iron_boots",
            "give @s enchanting_table", "give @s bookshelf 15", "give @s lapis_lazuli 64", "xp 100L @s",
            "replaceitem entity @s slot.weapon.offhand 0 shield",
            "give @s diamond_pickaxe",
            "give @s diamond_sword",
            "give @s iron_axe",
            "give @s iron_shovel",
            "give @s bow",
            "give @s arrow 64",
            "give @s arrow 64",
            "give @s cooked_beef 64",
            "give @s cobblestone 64",
            "give @s cobblestone 64",
            "give @s crafting_table",
            "give @s furnace",
            "give @s bed",
            "give @s water_bucket",
            "give @s oak_log 32",
            "give @s iron_ingot 16",
            "give @s oak_boat",
            $($extra),*
        ]
    };
}

const NETHER_KIT: &[&str] = late_kit!("give @s obsidian 10", "give @s flint_and_steel", "give @s golden_apple 4", "@enchant", "give @s golden_boots", "@wear minecraft:golden_boots feet");
const EYES_KIT: &[&str] = late_kit!("give @s blaze_rod 12", "give @s ender_pearl 16", "give @s ender_pearl 8", "@enchant", "give @s golden_boots", "@wear minecraft:golden_boots feet");
const DRAGON_KIT: &[&str] = late_kit!("clear @s bed", "give @s diamond_chestplate", "give @s diamond_leggings", "give @s diamond_boots", "give @s cobblestone 64", "give @s cobblestone 64", "give @s golden_apple 12", "@enchant", "replaceitem entity @s slot.armor.head 0 carved_pumpkin", "execute in the_end run tp @s 0 100 30", "spreadplayers 0 30 0 4 @s", "effect @s slow_falling 10 0", "effect @s resistance 20 4");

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

/// What stands for `@enchant` in a kit given again after a death: the same gear enchanted at once
/// by command (each piece put in the hand, enchanted, worn), so the player is back in the fight
/// without another round at the table; the first kit enchants for real.
pub fn quick_enchant(stage: &str) -> Vec<String> {
    let armor: &[(&str, &str)] = match stage {
        "dragon" => &[("diamond_chestplate", "chest"), ("diamond_leggings", "legs"), ("diamond_boots", "feet")],
        _ => &[("iron_helmet", "head"), ("iron_chestplate", "chest"), ("iron_leggings", "legs"), ("iron_boots", "feet")],
    };
    let mut out = Vec::new();
    for (item, slot) in armor {
        out.push(format!("replaceitem entity @s slot.hotbar 0 {item}"));
        out.push("enchant @s protection 4".to_owned());
        if *slot == "feet" {
            out.push("enchant @s feather_falling 4".to_owned());
        }
        out.push(format!("@wear minecraft:{item} {slot}"));
    }
    for c in ["replaceitem entity @s slot.hotbar 0 diamond_sword", "enchant @s sharpness 5", "replaceitem entity @s slot.hotbar 1 bow", "give @s arrow 64"] {
        out.push(c.to_owned());
    }
    out
}
