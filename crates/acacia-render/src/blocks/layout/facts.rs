//! Facts about Bedrock blocks the resource pack does not hold (`data/bedrock/blocks.json`), from
//! the client's own exports: how each block is drawn (its tessellator shape, render layer and
//! tint), how its properties pack into the legacy data value that picks its textures, the
//! `blocks.json` keys its old names used, and the fence's boxes.

use std::sync::OnceLock;

use serde_json::Value;

static FACTS: OnceLock<Value> = OnceLock::new();

fn facts() -> &'static Value {
    FACTS.get_or_init(|| serde_json::from_str(include_str!("../../../data/bedrock/blocks.json")).expect("block facts parse"))
}

/// How the client draws a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Render {
    /// The tessellator shape (`Block`, `Stairs`, `CrossTexture`, ...).
    pub shape: String,
    /// `opaque`, `cutout`, `blend` or `invisible`.
    pub layer: String,
    /// `none`, a biome colour (`grass`, `foliage`, `birch`, `evergreen`, `dry`, `water`), `redstone` or `stem`.
    pub tint: String,
}

/// The legacy name a flattened block's facts are under, if it is one.
fn flattened<'a>(name: &str, props: &[(&str, &str)]) -> Option<&'a str> {
    let entry = facts().get("flattening")?.get(name)?;
    if let Some(name) = entry.as_str() {
        return Some(name);
    }
    let by = entry.get("by")?.as_str()?;
    let value = props.iter().find(|(k, _)| *k == by).map(|(_, v)| *v);
    value.and_then(|v| entry.get("map")?.get(v)?.as_str()).or_else(|| entry.get("default")?.as_str())
}

fn corrections(name: &str, into: &mut serde_json::Map<String, Value>) {
    let overrides = &facts()["overrides"];
    for pattern in overrides.get("patterns").and_then(Value::as_array).into_iter().flatten() {
        let matches = pattern.get("match").and_then(Value::as_str).is_some_and(|m| name.contains(m));
        if matches {
            into.extend(pattern.as_object().into_iter().flatten().filter(|(k, _)| *k != "match").map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    if let Some(own) = overrides.get("blocks").and_then(|b| b.get(name)).and_then(Value::as_object) {
        into.extend(own.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
}

pub fn render(name: &str, props: &[(&str, &str)]) -> Option<Render> {
    let family = flattened(name, props);
    let table = &facts()["render"];
    let found = table.get(name).or_else(|| family.and_then(|f| table.get(f)));
    let mut fixes = serde_json::Map::new();
    if let Some(family) = family {
        corrections(family, &mut fixes);
    }
    corrections(name, &mut fixes);
    if found.is_none() && fixes.is_empty() {
        return None;
    }
    let field = |key: &str, default: &str| {
        fixes.get(key).or_else(|| found?.get(key)).and_then(Value::as_str).unwrap_or(default).to_owned()
    };
    Some(Render { shape: field("shape", "Block"), layer: field("layer", "opaque"), tint: field("tint", "none") })
}

/// The legacy data value that indexes a state's textures: packed from its properties as the block's
/// layout says, else its place among the block's states.
pub fn legacy_data(name: &str, props: &[(&str, &str)], permutation: u32) -> u32 {
    let Some(layout) = facts()["layouts"].get(name) else { return permutation };
    let mut sorted: Vec<&(&str, &str)> = props.iter().collect();
    sorted.sort_by_key(|(k, _)| *k);
    let key = sorted.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",");
    if let Some(exact) = layout.get("exact").and_then(|e| e.get(&key)).and_then(Value::as_u64) {
        return exact as u32;
    }
    let (Some(order), Some(values)) = (layout.get("order").and_then(Value::as_array), layout.get("values")) else { return permutation };
    if order.len() != props.len() {
        return permutation;
    }
    let mut data = 0u32;
    for k in order.iter().filter_map(Value::as_str) {
        let Some(list) = values.get(k).and_then(Value::as_array) else { return permutation };
        let Some(value) = props.iter().find(|(p, _)| *p == k).map(|(_, v)| *v) else { return permutation };
        let Some(index) = list.iter().position(|v| v.as_str() == Some(value)) else { return permutation };
        data = (data << (list.len() as u32).next_power_of_two().trailing_zeros()) + index as u32;
    }
    data
}

/// The `blocks.json` keys a block's older names used, newest first.
pub fn legacy_keys(name: &str) -> Vec<&'static str> {
    facts()["legacy_keys"].get(name).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
}

/// The fence tessellator's boxes for a connection mask (bit 0 north, 1 east, 2 south, 3 west), in blocks.
pub fn fence(mask: u8) -> Vec<[f32; 6]> {
    let boxes = facts()["fence"].get(mask.to_string()).and_then(Value::as_array);
    boxes
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let b = b.as_array()?;
            let mut out = [0.0; 6];
            for (o, v) in out.iter_mut().zip(b) {
                *o = v.as_f64()? as f32;
            }
            Some(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_have_their_tessellator_shape_layer_and_tint() {
        let stairs = render("oak_stairs", &[]).unwrap();
        assert_eq!((stairs.shape.as_str(), stairs.layer.as_str()), ("Stairs", "opaque"));
        assert_eq!(render("oak_leaves", &[]).unwrap().layer, "cutout", "leaves are cut out");
        assert_eq!(render("short_grass", &[]).unwrap().tint, "grass");
        assert!(fence(0).len() == 1 && fence(1).len() > 1);
        // A button packs its pressed bit above its facing.
        assert_eq!(legacy_data("acacia_button", &[("button_pressed_bit", "1"), ("facing_direction", "2")], 0), 8 + 2);
    }
}
