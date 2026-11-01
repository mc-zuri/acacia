//! Which images a state's faces show: from `blocks.json` and `terrain_texture.json`, a texture
//! list indexed by the state's legacy data value, as the client reads them.

use serde_json::Value;

use super::element::DIRS;
use super::facts;
use crate::assets::Pack;

/// Image paths per face, in [`DIRS`] order: down, up, north, south, west, east.
pub type Faces = [String; 6];

const MISSING_TILE: &str = "missing_tile";

/// A terrain texture's image at a data value: the listed entry, else the first.
pub fn terrain_path(entry: &Value, data: u32) -> Option<String> {
    let mut t = entry.get("textures")?;
    if let Some(list) = t.as_array() {
        t = list.get(data as usize).or(list.first())?;
    }
    if let Some(first) = t.get("variations").and_then(Value::as_array).and_then(|v| v.first()) {
        t = first;
    }
    t.as_str().or_else(|| t.get("path")?.as_str()).map(str::to_owned)
}

/// A `blocks.json` entry's texture key per face; a lone string is every face's.
fn face_keys(textures: &Value) -> Option<[String; 6]> {
    if let Some(all) = textures.as_str() {
        return Some(std::array::from_fn(|_| all.to_owned()));
    }
    let map = textures.as_object()?;
    let get = |k: &str| map.get(k).and_then(Value::as_str);
    let any = map.values().find_map(Value::as_str)?;
    Some(DIRS.map(|d| {
        let name = super::element::name_of(d);
        let vertical = matches!(name, "up" | "down");
        let picked = if vertical { get(name).or(get("side")).or(get("up")).or(get("down")) } else { get(name).or(get("side")) };
        picked.unwrap_or(any).to_owned()
    }))
}

/// Blocks whose textures the client picks in code.
enum Hardcoded {
    /// Another `blocks.json` key.
    Key(&'static str),
    /// A terrain texture per value of a property.
    ByProperty(&'static str, &'static [&'static str]),
    /// An image for when nothing else resolves.
    Fallback(&'static str),
    /// One image for every face.
    Path(&'static str),
    /// Terrain textures per face.
    Terrain([&'static str; 6]),
    /// The texture list's entry, fixed.
    Index(u32),
    /// The texture list's entry by a property's value, in a given order of its values.
    IndexBy(&'static str, &'static [&'static str]),
}

fn hardcoded(name: &str) -> Option<Hardcoded> {
    use Hardcoded::*;
    Some(match name {
        "iron_chain" => Key("chain"),
        "mangrove_propagule_hanging" => Key("mangrove_propagule"),
        "shelf_mushroom" => ByProperty("growth", &["shelf_mushroom_small", "shelf_mushroom_large"]),
        "end_portal" | "end_gateway" => Fallback("textures/environment/end_sky"),
        "piston_arm_collision" | "sticky_piston_arm_collision" => Path("textures/blocks/piston_inner"),
        "lever" => Terrain(["lever", "lever", "lever", "lever", "lever", "lever_particle"]),
        "unpowered_repeater" | "unpowered_comparator" => Index(0),
        "powered_repeater" | "powered_comparator" => Index(1),
        "barrel" => IndexBy("open_bit", &[]),
        "pointed_dripstone" => IndexBy("hanging", &["1", "0"]),
        _ => return None,
    })
}

/// The property a block's textures are picked by in code, which says nothing else about its look.
pub fn texture_pick(name: &str) -> Option<&'static str> {
    match hardcoded(name)? {
        Hardcoded::IndexBy(by, _) | Hardcoded::ByProperty(by, _) => Some(by),
        _ => None,
    }
}

pub struct Resolver<'a> {
    pub pack: &'a Pack,
}

impl Resolver<'_> {
    pub fn has_image(&self, path: &str) -> bool {
        self.pack.image_file(path).is_some()
    }

    fn block_faces(&self, key: &str, data: u32) -> Option<Faces> {
        let keys = face_keys(self.pack.block_entry(key)?.get("textures")?)?;
        let paths: Vec<String> = keys.iter().map(|k| terrain_path(self.pack.terrain_entry(k)?, data)).collect::<Option<_>>()?;
        paths.try_into().ok()
    }

    fn terrain(&self, key: &str, data: u32) -> Option<String> {
        terrain_path(self.pack.terrain_entry(key)?, data)
    }

    /// The images of a state's faces; the missing tile when the pack has none.
    pub fn resolve(&self, name: &str, data: u32, props: &[(&str, &str)]) -> Option<Faces> {
        let all = |path: String| std::array::from_fn(|_| path.clone());
        let prop = |key: &str| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let hard = hardcoded(name);
        let data = match &hard {
            Some(Hardcoded::Index(i)) => *i,
            Some(Hardcoded::IndexBy(by, order)) => {
                let value = prop(by).unwrap_or("0");
                if order.is_empty() { value.parse().unwrap_or(0) } else { order.iter().position(|v| *v == value).unwrap_or(0) as u32 }
            }
            _ => data,
        };
        match &hard {
            Some(Hardcoded::ByProperty(by, keys)) => {
                let key = prop(by).and_then(|v| v.parse::<usize>().ok()).and_then(|i| keys.get(i)).unwrap_or(&keys[0]);
                if let Some(path) = self.terrain(key, 0) {
                    return Some(all(path));
                }
            }
            Some(Hardcoded::Path(path)) if self.has_image(path) => return Some(all((*path).to_owned())),
            Some(Hardcoded::Terrain(keys)) => {
                let faces: Option<Vec<String>> = keys.iter().map(|k| self.terrain(k, 0)).collect();
                if let Some(faces) = faces.and_then(|f| f.try_into().ok()) {
                    return Some(faces);
                }
            }
            _ => {}
        }
        let mut candidates = vec![name];
        if let Some(Hardcoded::Key(key)) = &hard {
            candidates.push(key);
        }
        for key in &candidates {
            if let Some(faces) = self.block_faces(key, data) {
                return Some(faces);
            }
        }
        if let Some(own) = self.terrain(name, data) {
            return Some(all(own));
        }
        let legacy = facts::legacy_keys(name);
        for key in legacy.iter().filter(|k| **k != name) {
            if let Some(faces) = self.block_faces(key, data) {
                return Some(faces);
            }
            candidates.push(key);
        }
        for key in &candidates[1..] {
            if let Some(path) = self.terrain(key, data) {
                return Some(all(path));
            }
        }
        if let Some(Hardcoded::Fallback(path)) = &hard
            && self.has_image(path)
        {
            return Some(all((*path).to_owned()));
        }
        self.terrain(MISSING_TILE, 0).map(all)
    }
}

/// Properties that say how a block stands, not which textures it shows.
const NON_TEXTURE: &[&str] = &[
    "minecraft:cardinal_direction", "minecraft:facing_direction", "facing_direction", "direction", "weirdo_direction",
    "upside_down_bit", "minecraft:corner", "pillar_axis", "persistent_bit", "update_bit", "redstone_signal",
    "button_pressed_bit", "door_hinge_bit", "open_bit", "minecraft:vertical_half", "torch_facing_direction",
    "rail_direction", "rail_data_bit", "ground_sign_direction", "orientation", "in_wall_bit", "attached_bit",
    "coral_direction", "stability", "stability_check", "minecraft:block_face", "vine_direction_bits",
    "multi_face_direction_bits", "wall_post_bit", "head_piece_bit", "occupied_bit", "toggle_bit", "attachment",
    "minecraft:connection_north", "minecraft:connection_east", "minecraft:connection_south", "minecraft:connection_west",
    "wall_connection_type_north", "wall_connection_type_east", "wall_connection_type_south", "wall_connection_type_west",
];

/// One state of a block, for [`canonical`].
pub struct StateFaces<'a> {
    pub props: Vec<(&'a str, &'a str)>,
    pub data: u32,
    pub faces: Option<Faces>,
}

/// The images each state of a block shows. A block's data value indexes its textures only where
/// its properties pick them; where the textures follow none of them (a stair's facing does not
/// change its planks), every state takes the first state's.
pub fn canonical(states: &[StateFaces], shape: &str, pick: Option<&str>) -> Vec<Option<Faces>> {
    let with: Vec<&StateFaces> = states.iter().filter(|s| s.faces.is_some()).collect();
    let Some(first) = with.iter().min_by_key(|s| s.data) else { return states.iter().map(|_| None).collect() };
    let base = first.faces.clone();
    let candidates: Vec<&str> = first
        .props
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| Some(*k) == pick || (!NON_TEXTURE.contains(k) && !(shape == "Door" && *k == "upper_block_bit")))
        .collect();
    if candidates.is_empty() {
        return states.iter().map(|_| base.clone()).collect();
    }
    fn value<'a>(s: &StateFaces<'a>, k: &str) -> &'a str {
        s.props.iter().find(|(p, _)| *p == k).map_or("", |(_, v)| *v)
    }
    let function_of = |props: &[&str]| {
        let mut seen: Vec<(Vec<&str>, &Faces)> = Vec::new();
        for s in &with {
            let key: Vec<&str> = props.iter().map(|p| value(s, p)).collect();
            let faces = s.faces.as_ref().expect("with faces");
            match seen.iter().find(|(k, _)| *k == key) {
                Some((_, f)) if *f != faces => return false,
                Some(_) => {}
                None => seen.push((key, faces)),
            }
        }
        true
    };
    let mut distinct: Vec<&Faces> = with.iter().filter_map(|s| s.faces.as_ref()).collect();
    distinct.dedup();
    let mut own = distinct.iter().all(|f| *f == distinct[0]);
    for i in 0..candidates.len() {
        if own {
            break;
        }
        own = function_of(&[candidates[i]]);
        for j in i + 1..candidates.len() {
            if own {
                break;
            }
            own = function_of(&[candidates[i], candidates[j]]);
        }
    }
    if own {
        return states.iter().map(|s| s.faces.clone().or_else(|| base.clone())).collect();
    }
    let types: Vec<&str> = candidates.iter().copied().filter(|k| k.ends_with("_type") || k.ends_with("_color") || k.starts_with("color")).collect();
    if !types.is_empty() {
        let key = |s: &StateFaces| types.iter().map(|t| value(s, t).to_owned()).collect::<Vec<String>>();
        return states
            .iter()
            .map(|s| with.iter().filter(|w| key(w) == key(s)).min_by_key(|w| w.data).and_then(|w| w.faces.clone()).or_else(|| base.clone()))
            .collect();
    }
    states.iter().map(|_| base.clone()).collect()
}

/// A door's own wood images, where the pack has them.
pub fn door_wood(name: &str, faces: Faces, has_image: impl Fn(&str) -> bool) -> Faces {
    let Some(wood) = name.strip_suffix("_door") else { return faces };
    if name == "wooden_door" {
        return faces;
    }
    faces.map(|p| {
        let own = p.replace("/door_wood_", &format!("/door_{wood}_"));
        if own != p && has_image(&own) { own } else { p }
    })
}

const LEGACY_DOORS: &[(&str, &str)] =
    &[("wooden_door", "wood"), ("spruce_door", "spruce"), ("birch_door", "birch"), ("jungle_door", "jungle"), ("acacia_door", "acacia"), ("dark_oak_door", "dark_oak"), ("iron_door", "iron")];

/// Shapes drawn as two crossed planes of one image.
pub const CROSS_SHAPES: &[&str] = &[
    "CrossTexture", "DoublesidedWideCrossTexture", "DoublesidedDoublePlant", "Seagrass", "Kelp", "WeepingVine", "TwistingVine",
    "CaveVine", "SweetBerryBush", "MangrovePropagule", "BambooSapling", "Eyeblossom", "FireflyBush", "PitcherPlant", "PitcherCrop",
    "CoralFan", "Fire", "Stem", "SporeBlossom",
];

/// The images a shape draws with, from its block's faces: one face's for shapes of one image.
pub fn drawn(name: &str, props: &[(&str, &str)], shape: &str, faces: Faces, has_image: impl Fn(&str) -> bool) -> Faces {
    let prop = |key: &str| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let all = |i: usize| -> Faces { std::array::from_fn(|_| faces[i].clone()) };
    match shape {
        "Torch" | "Lantern" | "Vine" | "MultifaceBlock" | "Ladder" | "FenceGate" | "DoublesidedRows" => all(2),
        "Rail" => {
            let curved = prop("rail_direction").and_then(|d| d.parse::<u8>().ok()).unwrap_or(0) >= 6;
            all(if curved || prop("rail_data_bit") == Some("1") { 1 } else { 0 })
        }
        "Lilypad" | "FlowerBed" | "PaleMossCarpet" => all(1),
        "Door" => {
            let half = if prop("upper_block_bit") == Some("1") { "upper" } else { "lower" };
            let legacy = LEGACY_DOORS.iter().find(|(n, _)| *n == name).map(|(_, wood)| format!("textures/blocks/door_{wood}_{half}"));
            match legacy.filter(|l| has_image(l)) {
                Some(path) => std::array::from_fn(|_| path.clone()),
                None => all(if half == "upper" { 2 } else { 0 }),
            }
        }
        s if CROSS_SHAPES.contains(&s) => match prop("upper_block_bit") {
            Some(bit) => all(if bit == "1" { 1 } else { 0 }),
            None => all(2),
        },
        _ => faces,
    }
}
