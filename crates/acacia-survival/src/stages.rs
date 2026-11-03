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

pub static STAGES: [Stage; 21] = [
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
            "@base stone",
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
            "@base iron",
        ],
        until: "diamonds",
    },
    Stage { id: "nether", reached: &["wood", "stone", "food", "bed", "iron", "diamonds"], kit: NETHER_KIT, until: "nether" },
    Stage { id: "eyes", reached: &["wood", "stone", "food", "bed", "iron", "diamonds", "nether"], kit: EYES_KIT, until: "eyes" },
    Stage { id: "dragon", reached: &["wood", "stone", "food", "bed", "iron", "diamonds", "nether", "eyes"], kit: DRAGON_KIT, until: "end" },
    Stage { id: "full", reached: &[], kit: &[], until: "end" },
    // Fights in an arena (crate::combat::trial): the kit a sword, a shield and a bow; the mobs summoned.
    Stage { id: "combat-zombie", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-skeleton", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-creeper", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-spider", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-witch", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-pack", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-group", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-horde", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-group-iron", reached: ALL_BUT_END, kit: IRON_COMBAT_KIT, until: "end" },
    Stage { id: "combat-horde-iron", reached: ALL_BUT_END, kit: IRON_COMBAT_KIT, until: "end" },
    Stage { id: "combat-arc", reached: ALL_BUT_END, kit: COMBAT_KIT, until: "end" },
    Stage { id: "combat-early-pack", reached: ALL_BUT_END, kit: EARLY_KIT, until: "end" },
    Stage { id: "combat-early-group", reached: ALL_BUT_END, kit: EARLY_KIT, until: "end" },
];

const ALL_BUT_END: &[&str] = &["wood", "stone", "food", "bed", "iron", "diamonds", "nether", "eyes"];

/// A sharp sword, a shield in the off hand, a bow, food; no armor (every hit counts).
const COMBAT_KIT: &[&str] = &[
    "clear @s",
    "replaceitem entity @s slot.weapon.offhand 0 shield",
    "@select 1",
    "replaceitem entity @s slot.hotbar 1 bow",
    "enchant @s power 5",
    "enchant @s infinity 1",
    "@select 0",
    "replaceitem entity @s slot.hotbar 0 diamond_sword",
    "enchant @s sharpness 5",
    "give @s arrow 16",
    "give @s cooked_beef 16",
    "give @s cobblestone 64",
];

/// What the player has once it has iron: its armor, an iron sword, a shield, a plain bow.
const IRON_COMBAT_KIT: &[&str] = &[
    "clear @s",
    "replaceitem entity @s slot.armor.head 0 iron_helmet",
    "replaceitem entity @s slot.armor.chest 0 iron_chestplate",
    "replaceitem entity @s slot.armor.legs 0 iron_leggings",
    "replaceitem entity @s slot.armor.feet 0 iron_boots",
    "replaceitem entity @s slot.weapon.offhand 0 shield",
    "@select 0",
    "replaceitem entity @s slot.hotbar 0 iron_sword",
    "replaceitem entity @s slot.hotbar 1 bow",
    "give @s arrow 64",
    "give @s cooked_beef 16",
    "give @s cobblestone 64",
];

/// The first days' gear: a stone sword, blocks, food; no shield, no bow, no armor.
const EARLY_KIT: &[&str] = &["clear @s", "@select 0", "replaceitem entity @s slot.hotbar 0 stone_sword", "give @s stone_pickaxe", "give @s cobblestone 64", "give @s cooked_beef 16"];

/// Diamond tools, iron armor and a shield, food, blocks, a bow: what the diamonds milestone leaves.
macro_rules! late_kit {
    ($($extra:expr),* $(,)?) => {
        &[
            // Armor, sword, bow and pickaxe come enchanted with the stage's `@gear` (best_gear).
            "replaceitem entity @s slot.weapon.offhand 0 shield",
            "give @s iron_axe",
            "give @s iron_shovel",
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

const NETHER_KIT: &[&str] = late_kit!("@base diamonds", "give @s obsidian 10", "give @s flint_and_steel", "give @s golden_apple 8", "@gear diamond");
const EYES_KIT: &[&str] = late_kit!("@base diamonds", "give @s blaze_rod 12", "give @s ender_pearl 16", "give @s ender_pearl 8", "@gear diamond");
const DRAGON_KIT: &[&str] = late_kit!("clear @s bed", "give @s cobblestone 64", "give @s cobblestone 64", "give @s golden_apple 12", "@gear diamond", "replaceitem entity @s slot.armor.head 0 carved_pumpkin", "execute in the_end run tp @s 0 100 30", "spreadplayers 0 30 0 4 @s", "effect @s slow_falling 10 0", "effect @s resistance 20 4");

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

/// The enchanted gear a kit's `@gear <tier>` gives: each piece put in a hotbar slot of its own, that
/// slot selected (`/enchant` takes the item in hand), enchanted with the best a slot takes, and armor put
/// on. Both tiers go with golden boots (piglins leave a player in gold alone).
pub fn best_gear(tier: &str) -> Vec<String> {
    const ARMOR: &[&str] = &["protection 4", "unbreaking 3", "mending 1"];
    let pieces: [(&str, &str, &[&str]); 4] = if tier == "diamond" {
        [
            // A helmet, not the pumpkin: in the nether an enderman has to be stared at to come for its
            // pearl (the dragon's kit puts the pumpkin on over it). Golden boots: piglins leave a player in
            // gold alone.
            ("diamond_helmet", "head", &["respiration 3", "aqua_affinity 1"]),
            ("diamond_chestplate", "chest", &[]),
            ("diamond_leggings", "legs", &[]),
            ("golden_boots", "feet", &["feather_falling 4", "depth_strider 3"]),
        ]
    } else {
        [
            ("iron_helmet", "head", &["respiration 3", "aqua_affinity 1"]),
            ("iron_chestplate", "chest", &[]),
            ("iron_leggings", "legs", &[]),
            ("golden_boots", "feet", &["feather_falling 4", "depth_strider 3"]),
        ]
    };
    let mut out = vec!["@select 0".to_owned()];
    for (item, slot, extra) in pieces {
        out.push(format!("replaceitem entity @s slot.hotbar 0 {item}"));
        // A pumpkin takes no enchantment (it is for the endermen); the dragon's head goes without.
        if item != "carved_pumpkin" {
            for e in ARMOR.iter().chain(extra) {
                out.push(format!("enchant @s {e}"));
            }
        }
        out.push(format!("@wear minecraft:{item} {slot}"));
    }
    let tools: [(u8, &str, &[&str]); 3] = [
        (0, "diamond_sword", &["sharpness 5", "unbreaking 3", "looting 3", "fire_aspect 2", "mending 1"]),
        (1, "bow", &["power 5", "unbreaking 3", "infinity 1", "flame 1"]),
        // No efficiency: with it netherrack breaks at once, and an instant break the server times
        // otherwise (the player off the ground) is refused, the same block again and again.
        (2, "diamond_pickaxe", &["unbreaking 3", "fortune 3", "mending 1"]),
    ];
    for (slot, item, enchants) in tools {
        out.push(format!("@select {slot}"));
        out.push(format!("replaceitem entity @s slot.hotbar {slot} {item}"));
        for e in enchants {
            out.push(format!("enchant @s {e}"));
        }
    }
    out.push("@select 0".to_owned());
    out
}

/// What stands for `@enchant` in a kit given again after a death/// What stands for `@enchant` in a kit given again after a death: the same gear enchanted at once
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
