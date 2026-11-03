//! What the player knows about the game: where items come from (blocks and the tool they need,
//! smelting, mobs), tool tiers, food, hostile mobs.

/// A tool tier: what a pickaxe (or other tool) of it can harvest.
pub type Tier = u8;
pub const HAND: Tier = 0;
pub const WOOD: Tier = 1;
pub const STONE: Tier = 2;
pub const IRON: Tier = 3;
pub const DIAMOND: Tier = 4;

pub fn id(name: &str) -> String {
    if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") }
}

pub fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// The tier of a tool item (`stone_pickaxe` → stone) and its kind (`pickaxe`).
pub fn tool(name: &str) -> Option<(&'static str, Tier)> {
    let name = short(name);
    let (material, kind) = name.rsplit_once('_')?;
    let kind: &'static str = match kind {
        "pickaxe" => "pickaxe",
        "axe" => "axe",
        "shovel" => "shovel",
        "sword" => "sword",
        "hoe" => "hoe",
        _ => return None,
    };
    let tier = match material {
        "wooden" | "golden" => WOOD,
        "stone" => STONE,
        "iron" => IRON,
        "diamond" | "netherite" => DIAMOND,
        _ => return None,
    };
    Some((kind, tier))
}

/// The tool item of a kind and tier.
pub fn tool_item(kind: &str, tier: Tier) -> String {
    let material = match tier {
        WOOD => "wooden",
        STONE => "stone",
        IRON => "iron",
        _ => "diamond",
    };
    id(&format!("{material}_{kind}"))
}

pub fn is_log(name: &str) -> bool {
    let n = short(name);
    (n.ends_with("_log") || n.ends_with("_wood")) && !n.starts_with("stripped_") || n == "crimson_stem" || n == "warped_stem"
}

/// The planks a log makes.
pub fn planks_of(log: &str) -> Option<String> {
    let n = short(log);
    let wood = n.strip_suffix("_log").or_else(|| n.strip_suffix("_wood")).or_else(|| n.strip_suffix("_stem"))?;
    Some(id(&format!("{wood}_planks")))
}

/// A block the player mines for an item: which blocks drop it and the pickaxe tier they need
/// (0 = any tool or the hand).
pub struct MineSource {
    pub blocks: fn(&str) -> bool,
    pub tier: Tier,
    /// The tool kind that is fastest (the pathfinder digs with whatever it has).
    pub tool: &'static str,
    /// The y level to look around when none is known.
    pub depth: Option<i32>,
}

/// Where an item is mined, if it is.
pub fn mine_source(item: &str) -> Option<MineSource> {
    let s = |blocks: fn(&str) -> bool, tier, tool, depth| Some(MineSource { blocks, tier, tool, depth });
    match short(item) {
        "cobblestone" => s(|b| matches!(short(b), "stone" | "cobblestone"), WOOD, "pickaxe", None),
        "cobbled_deepslate" => s(|b| matches!(short(b), "deepslate" | "cobbled_deepslate"), WOOD, "pickaxe", None),
        "coal" => s(|b| matches!(short(b), "coal_ore" | "deepslate_coal_ore"), WOOD, "pickaxe", Some(48)),
        "raw_iron" => s(|b| matches!(short(b), "iron_ore" | "deepslate_iron_ore"), STONE, "pickaxe", Some(16)),
        "raw_copper" => s(|b| matches!(short(b), "copper_ore" | "deepslate_copper_ore"), STONE, "pickaxe", Some(48)),
        "raw_gold" => s(|b| matches!(short(b), "gold_ore" | "deepslate_gold_ore"), IRON, "pickaxe", Some(-16)),
        "redstone" => s(|b| matches!(short(b), "redstone_ore" | "deepslate_redstone_ore" | "lit_redstone_ore" | "lit_deepslate_redstone_ore"), IRON, "pickaxe", Some(-58)),
        "lapis_lazuli" => s(|b| matches!(short(b), "lapis_ore" | "deepslate_lapis_ore"), STONE, "pickaxe", Some(0)),
        "diamond" => s(|b| matches!(short(b), "diamond_ore" | "deepslate_diamond_ore"), IRON, "pickaxe", Some(-58)),
        "emerald" => s(|b| matches!(short(b), "emerald_ore" | "deepslate_emerald_ore"), IRON, "pickaxe", Some(32)),
        "obsidian" => s(|b| short(b) == "obsidian", DIAMOND, "pickaxe", None),
        "dirt" => s(|b| matches!(short(b), "dirt" | "grass_block"), HAND, "shovel", None),
        "sand" => s(|b| short(b) == "sand", HAND, "shovel", None),
        "gravel" => s(|b| short(b) == "gravel", HAND, "shovel", None),
        "flint" => s(|b| short(b) == "gravel", HAND, "shovel", None),
        "sugar_cane" => s(|b| short(b) == "reeds" || short(b) == "sugar_cane", HAND, "", None),
        "wheat_seeds" => s(|b| matches!(short(b), "short_grass" | "tallgrass" | "tall_grass"), HAND, "", None),
        "netherrack" => s(|b| short(b) == "netherrack", WOOD, "pickaxe", None),
        "end_stone" => s(|b| short(b) == "end_stone", WOOD, "pickaxe", None),
        "quartz" => s(|b| short(b) == "quartz_ore", WOOD, "pickaxe", None),
        n if is_log(n) => s(is_log, HAND, "axe", None),
        _ => None,
    }
}

/// What a mined block drops (the item counted as gained).
pub fn drop_of(block: &str) -> String {
    let b = short(block);
    let drop = match b {
        "stone" => "cobblestone",
        "deepslate" => "cobbled_deepslate",
        "grass_block" | "dirt_with_roots" => "dirt",
        "coal_ore" | "deepslate_coal_ore" => "coal",
        "iron_ore" | "deepslate_iron_ore" => "raw_iron",
        "copper_ore" | "deepslate_copper_ore" => "raw_copper",
        "gold_ore" | "deepslate_gold_ore" => "raw_gold",
        "redstone_ore" | "deepslate_redstone_ore" | "lit_redstone_ore" | "lit_deepslate_redstone_ore" => "redstone",
        "lapis_ore" | "deepslate_lapis_ore" => "lapis_lazuli",
        "diamond_ore" | "deepslate_diamond_ore" => "diamond",
        "emerald_ore" | "deepslate_emerald_ore" => "emerald",
        "quartz_ore" => "quartz",
        "reeds" => "sugar_cane",
        "short_grass" | "tallgrass" | "tall_grass" => "wheat_seeds",
        other => other,
    };
    id(drop)
}

/// What smelts into an item.
pub fn smelt_source(item: &str) -> Option<&'static str> {
    Some(match short(item) {
        "iron_ingot" => "minecraft:raw_iron",
        "gold_ingot" => "minecraft:raw_gold",
        "copper_ingot" => "minecraft:raw_copper",
        "stone" => "minecraft:cobblestone",
        "glass" => "minecraft:sand",
        "cooked_beef" => "minecraft:beef",
        "cooked_porkchop" => "minecraft:porkchop",
        "cooked_mutton" => "minecraft:mutton",
        "cooked_chicken" => "minecraft:chicken",
        "cooked_rabbit" => "minecraft:rabbit",
        "charcoal" => "minecraft:oak_log",
        _ => return None,
    })
}

/// Fuel items by preference, and how many items one smelts.
pub const FUELS: [(&str, f32); 5] = [("minecraft:coal", 8.0), ("minecraft:charcoal", 8.0), ("minecraft:coal_block", 80.0), ("minecraft:lava_bucket", 100.0), ("planks", 1.5)];

/// Mobs that drop an item, for hunting.
pub fn mob_source(item: &str) -> Option<&'static [&'static str]> {
    Some(match short(item) {
        "beef" | "leather" => &["minecraft:cow", "minecraft:mooshroom"],
        "porkchop" => &["minecraft:pig"],
        "mutton" | "white_wool" => &["minecraft:sheep"],
        "chicken" | "feather" => &["minecraft:chicken"],
        "rabbit" | "rabbit_hide" => &["minecraft:rabbit"],
        "string" => &["minecraft:spider", "minecraft:cave_spider"],
        "gunpowder" => &["minecraft:creeper"],
        "bone" | "arrow" => &["minecraft:skeleton"],
        "ender_pearl" => &["minecraft:enderman"],
        "blaze_rod" => &["minecraft:blaze"],
        "ghast_tear" => &["minecraft:ghast"],
        _ => return None,
    })
}

/// Animals hunted for food.
pub const FOOD_ANIMALS: [&str; 5] = ["minecraft:cow", "minecraft:pig", "minecraft:sheep", "minecraft:chicken", "minecraft:mooshroom"];

/// Food points an item restores (the bar's halves).
pub fn food_points(item: &str) -> u32 {
    match short(item) {
        "cooked_beef" | "cooked_porkchop" => 8,
        "cooked_mutton" | "cooked_salmon" | "golden_carrot" | "baked_potato" | "bread" | "cooked_chicken" | "cooked_rabbit" => 6,
        "cooked_cod" | "beef" | "porkchop" => 5,
        "apple" | "carrot" | "rabbit_stew" => 4,
        "mutton" | "chicken" | "melon_slice" | "sweet_berries" | "glow_berries" | "cookie" => 2,
        "golden_apple" | "enchanted_golden_apple" => 4,
        _ => 0,
    }
}

/// Raw food worth cooking before eating.
pub fn cooked_of(item: &str) -> Option<String> {
    let n = short(item);
    matches!(n, "beef" | "porkchop" | "mutton" | "chicken" | "rabbit").then(|| id(&format!("cooked_{n}")))
}

/// Mobs that attack the player.
pub fn is_hostile(kind: &str) -> bool {
    // (Bedrock's newer mobs keep a version on their name: `zombie_villager_v2`.)
    matches!(
        short(kind).trim_end_matches("_v2"),
        "zombie" | "husk" | "drowned" | "zombie_villager" | "skeleton" | "stray" | "bogged" | "spider" | "cave_spider" | "creeper"
            | "witch" | "slime" | "phantom" | "pillager" | "vindicator" | "silverfish" | "blaze" | "wither_skeleton" | "magma_cube"
            | "ghast" | "hoglin" | "piglin_brute" | "zoglin" | "endermite" | "guardian" | "breeze" | "shulker" | "ravager" | "evoker"
            | "vex" | "enderman"
    )
}

/// An enchantment's name by its Bedrock id.
pub fn enchantment_name(id: i16) -> &'static str {
    const NAMES: [&str; 40] = [
        "protection", "fire_protection", "feather_falling", "blast_protection", "projectile_protection", "thorns", "respiration",
        "depth_strider", "aqua_affinity", "sharpness", "smite", "bane_of_arthropods", "knockback", "fire_aspect", "looting",
        "efficiency", "silk_touch", "unbreaking", "fortune", "power", "punch", "flame", "infinity", "luck_of_the_sea", "lure",
        "frost_walker", "mending", "binding", "vanishing", "impaling", "riptide", "loyalty", "channeling", "multishot",
        "piercing", "quick_charge", "soul_speed", "swift_sneak", "wind_burst", "density",
    ];
    usize::try_from(id).ok().and_then(|i| NAMES.get(i)).copied().unwrap_or("enchantment")
}

/// Armor slot of a worn item (0 head .. 3 feet), with its tier.
pub fn armor(name: &str) -> Option<(usize, Tier)> {
    let n = short(name);
    let (material, piece) = n.rsplit_once('_')?;
    let slot = match piece {
        "helmet" => 0,
        "chestplate" => 1,
        "leggings" => 2,
        "boots" => 3,
        _ => return None,
    };
    let tier = match material {
        "leather" => WOOD,
        "chainmail" | "golden" => STONE,
        "iron" => IRON,
        "diamond" | "netherite" => DIAMOND,
        _ => return None,
    };
    Some((slot, tier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_versioned_mob_name_is_still_hostile() {
        assert!(is_hostile("minecraft:zombie_villager_v2"));
        assert!(!is_hostile("minecraft:villager_v2"));
    }

    #[test]
    fn tools_and_tiers() {
        assert_eq!(tool("minecraft:stone_pickaxe"), Some(("pickaxe", STONE)));
        assert_eq!(tool("minecraft:stick"), None);
        assert_eq!(tool_item("pickaxe", IRON), "minecraft:iron_pickaxe");
    }

    #[test]
    fn logs_and_planks() {
        assert!(is_log("minecraft:oak_log"));
        assert!(!is_log("minecraft:stripped_oak_log"));
        assert_eq!(planks_of("minecraft:dark_oak_log").as_deref(), Some("minecraft:dark_oak_planks"));
        assert_eq!(planks_of("minecraft:crimson_stem").as_deref(), Some("minecraft:crimson_planks"));
    }

    #[test]
    fn sources() {
        assert_eq!(mine_source("minecraft:raw_iron").map(|s| s.tier), Some(STONE));
        assert!((mine_source("minecraft:diamond").unwrap().blocks)("minecraft:deepslate_diamond_ore"));
        assert_eq!(drop_of("minecraft:stone"), "minecraft:cobblestone");
        assert_eq!(smelt_source("minecraft:iron_ingot"), Some("minecraft:raw_iron"));
        assert_eq!(armor("minecraft:iron_chestplate"), Some((1, IRON)));
    }
}
