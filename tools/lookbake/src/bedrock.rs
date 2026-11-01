//! The Bedrock look drawn from a layout of every Bedrock block state in Java's block model format
//! (`blocks_states.json`, `blocks_models.json` and the images under `blocks/`), as the client lays
//! the blocks out. States the layout leaves out, liquids and blocks drawn as entity models keep the
//! renderer's own rules.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use acacia_render::assets::Pack;
use acacia_render::assets::flipbook;
use acacia_render::blocks::{self, Fluid, Layer, RenderBlock, Shape, Tint};
use acacia_render::lookpack::state_key;
use acacia_render::{Look, LookPack};
use acacia_world::BlockRegistry;
use serde_json::{Map, Value};

use crate::block::overlaid;
use crate::blockstate;
use crate::download::Error;
use crate::java::Baker;
use crate::mapping::JavaState;
use crate::model::Models;
use crate::textures::Textures;

/// What became of the vanilla registry's states.
#[derive(Default)]
pub struct Report {
    /// Drawn from the layout.
    pub laid_out: usize,
    /// States kept with the renderer's rules, by why.
    pub kept: BTreeMap<&'static str, usize>,
    pub missing_textures: Vec<String>,
}

pub fn bake_look(pack: &Pack, layout: &Path) -> Result<(LookPack, Report), Error> {
    let read = |file: &str| -> Result<Value, Error> { Ok(serde_json::from_slice(&std::fs::read(layout.join(file))?)?) };
    let (states, models) = (read("blocks_states.json")?, read("blocks_models.json")?);
    let files: Map<String, Value> = models.as_object().into_iter().flatten().map(|(id, model)| (format!("block/{id}"), model.clone())).collect();
    // The pack names animated textures by their terrain name; the layout's images by file name.
    let flipbooks: HashMap<String, flipbook::Flipbook> = flipbook::load(pack.root())
        .into_iter()
        .filter_map(|(tile, book)| Some((pack.texture(&tile)?.path.rsplit('/').next()?.to_owned(), book)))
        .collect();
    let mut baker = Baker { models: Models::preloaded(&files), textures: Textures::bedrock(layout.join("blocks"), flipbooks) };

    let (mut look, _) = LookPack::bake_bedrock(pack, Look::BEDROCK);
    let registry = BlockRegistry::vanilla();
    let mut report = Report::default();
    for id in 0..registry.len() as u32 {
        let state = registry.get(id).expect("id below len");
        let key = state_key(state);
        let base = look.block(&key).expect("the Bedrock bake covers the registry").clone();
        let name = state.name.strip_prefix("minecraft:").unwrap_or(state.name);
        let why = match () {
            _ if base.fluid != Fluid::None => Some("liquid"),
            _ if blocks::model::classify(state).is_some() => Some("drawn as a block entity"),
            _ if states.get(name).is_none() => Some("not in the layout"),
            _ => None,
        };
        if let Some(why) = why {
            *report.kept.entry(why).or_default() += 1;
            continue;
        }
        let mut java = JavaState::parse(&format!("{}[{}]", state.name, state.properties));
        // A block entity's values (a piston's extension) are the block entity's to draw: the block
        // takes the first the layout lists.
        java.properties.extend(block_entity_defaults(&states[name]));
        // Redstone dust is laid out by its connections, which its states do not hold.
        if keys(&states[name]).iter().any(|key| java.property(key).is_none()) {
            *report.kept.entry("laid out by properties the state lacks").or_default() += 1;
            continue;
        }
        let drawn = blockstate::drawn(&states[name], &java);
        if baker.first_faces(&drawn).is_empty() {
            report.laid_out += 1;
            look.set_block(key, RenderBlock { shape: Shape::None, layer: Layer::Invisible, occludes: false, shades: false, ..base });
            continue;
        }
        // A face over another (the grass block's side overlay) is the renderer's to draw.
        if overlaid(&baker.first_faces(&drawn)) {
            *report.kept.entry("overlaid faces").or_default() += 1;
            continue;
        }
        // Tinted faces take the colour the renderer's rules give the block.
        let tint = base.tint.into_iter().find(|t| *t != Tint::None).unwrap_or(Tint::None);
        match baker.block(&base, &drawn, &|_| tint, base.offset, state.light_emission > 0, &mut look.atlas) {
            Ok(block) => {
                report.laid_out += 1;
                look.set_block(key, block);
            }
            Err(why) => *report.kept.entry(why).or_default() += 1,
        }
    }
    look.compact();
    report.missing_textures = baker.textures.missing.into_iter().collect();
    Ok((look, report))
}

/// The property names a blockstate file picks by: its variants' keys and its multipart conditions'.
pub(crate) fn keys(file: &Value) -> Vec<String> {
    fn condition(c: &Value, out: &mut Vec<String>) {
        for (key, value) in c.as_object().into_iter().flatten() {
            match value.as_array() {
                Some(any) if key == "OR" || key == "AND" => any.iter().for_each(|c| condition(c, out)),
                _ => out.push(key.clone()),
            }
        }
    }
    let mut out = Vec::new();
    for key in file.get("variants").and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
        out.extend(key.split(',').filter_map(|p| p.split_once('=')).map(|(k, _)| k.to_owned()));
    }
    for part in file.get("multipart").and_then(Value::as_array).into_iter().flatten() {
        part.get("when").into_iter().for_each(|c| condition(c, &mut out));
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// For each `block_entity.` key: `0` or `none` where the variants list it (a fresh block entity's), else the first they list.
pub(crate) fn block_entity_defaults(file: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for key in file.get("variants").and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
        for (k, v) in key.split(',').filter_map(|p| p.split_once('=')).filter(|(k, _)| k.starts_with("block_entity.")) {
            match out.iter_mut().find(|(seen, _)| seen == k) {
                Some(seen) if v == "0" || v == "none" => seen.1 = v.to_owned(),
                Some(_) => {}
                None => out.push((k.to_owned(), v.to_owned())),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_layout_names_the_properties_it_picks_by_and_block_entity_values_default_to_the_first() {
        let piston = json!({ "variants": { "facing_direction=0,block_entity.Progress=0": {}, "facing_direction=0,block_entity.Progress=1": {} } });
        assert_eq!(keys(&piston), ["block_entity.Progress", "facing_direction"]);
        assert_eq!(block_entity_defaults(&piston), [("block_entity.Progress".to_owned(), "0".to_owned())]);
        let head = json!({ "variants": { "block_entity.Rotation=-112.5": {}, "block_entity.Rotation=0": {} } });
        assert_eq!(block_entity_defaults(&head), [("block_entity.Rotation".to_owned(), "0".to_owned())]);
        let dust = json!({ "multipart": [{ "when": { "OR": [{ "redstone_signal": "0", "minecraft:connection_north": "side" }] } }] });
        assert_eq!(keys(&dust), ["minecraft:connection_north", "redstone_signal"]);
    }
}
