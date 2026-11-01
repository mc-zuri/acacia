//! Bedrock blocks laid out as the client draws them: each block's tessellator shape ([`facts`])
//! drawn from its states' boxes and the resource pack's textures ([`resolve`]) as Java-format
//! models ([`shapes`]), baked to faces ([`element`]).

pub mod element;
pub mod facts;
pub mod resolve;
pub mod shapes;

use std::collections::HashMap;

use acacia_world::{BlockRegistry, BlockState};

use element::{Baked, DIRS, bake};
use resolve::{Resolver, StateFaces, canonical, door_wood, drawn, texture_pick};
use shapes::{Ctx, State, generate};

use super::Tint;
use crate::assets::Pack;

/// How a state is drawn.
pub struct Laid {
    pub faces: Vec<Baked>,
    /// `opaque`, `cutout`, `blend` or `invisible`.
    pub layer: String,
    /// What its tinted faces take.
    pub tint: Tint,
    /// Two crossed planes the mesher draws its own way, of this image, tinted or not.
    pub cross: Option<(String, bool)>,
}

/// A block's tint by its client tint method; redstone dust and stems by their state.
fn tint_of(method: &str, props: &[(&str, &str)]) -> Tint {
    let number = |key: &str| props.iter().find(|(k, _)| *k == key).and_then(|(_, v)| v.parse::<u8>().ok());
    match method {
        "grass" => Tint::Grass,
        "foliage" => Tint::Foliage,
        "birch" => Tint::Birch,
        "evergreen" => Tint::Spruce,
        "dry" => Tint::DryFoliage,
        "water" => Tint::Water,
        "redstone" => Tint::Fixed(super::tint::redstone(number("redstone_signal").unwrap_or(0))),
        "stem" => {
            let growth = number("growth").unwrap_or(7).min(7);
            Tint::Fixed([growth * 32, 255 - growth * 8, growth * 4])
        }
        hex => hex_colour(hex).map_or(Tint::None, Tint::Fixed),
    }
}

fn hex_colour(hex: &str) -> Option<[u8; 3]> {
    let hex = hex.trim_start_matches('#');
    let value = u32::from_str_radix(hex.get(..6)?, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

fn props_of(state: &BlockState) -> Vec<(&'static str, &'static str)> {
    state.properties.split(',').filter_map(|p| p.split_once('=')).collect()
}

/// How every state of the registry is drawn, by runtime id; `None` for a state the layout leaves to
/// the caller (one that draws as an entity model or a liquid). `grey` says whether an image is grey,
/// which a tint colours.
pub fn lay_out(registry: &BlockRegistry, pack: &Pack, skip: impl Fn(&BlockState) -> bool, grey: &mut dyn FnMut(&str) -> bool) -> Vec<Option<Laid>> {
    let resolver = Resolver { pack };
    // Images the client tints whatever the biome.
    let fixed: HashMap<String, String> = pack
        .terrain_entries()
        .flat_map(|(_, entry)| entry.get("textures").into_iter().flat_map(|t| t.as_array().cloned().unwrap_or_else(|| vec![t.clone()])))
        .filter_map(|t| Some((t.get("path")?.as_str()?.to_owned(), t.get("tint_color")?.as_str()?.to_owned())))
        .collect();
    let has_image = |path: &str| resolver.has_image(path);
    let mut out: Vec<Option<Laid>> = (0..registry.len()).map(|_| None).collect();
    let mut id = 0u32;
    while (id as usize) < registry.len() {
        let name = registry.get(id).expect("id below len").name;
        let group: Vec<u32> = (id..registry.len() as u32).take_while(|i| registry.get(*i).is_some_and(|s| s.name == name)).collect();
        id += group.len() as u32;
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let states: Vec<&BlockState> = group.iter().map(|i| registry.get(*i).expect("in group")).collect();
        let props: Vec<Vec<(&str, &str)>> = states.iter().map(|s| props_of(s)).collect();
        let renders: Vec<Option<facts::Render>> = props.iter().map(|p| facts::render(short, p)).collect();
        let datas: Vec<u32> = props.iter().enumerate().map(|(i, p)| facts::legacy_data(short, p, i as u32)).collect();
        let resolved: Vec<StateFaces> =
            props.iter().zip(&datas).map(|(p, d)| StateFaces { props: p.clone(), data: *d, faces: resolver.resolve(short, *d, p) }).collect();
        let shape = renders.first().and_then(|r| r.as_ref()).map_or("", |r| r.shape.as_str());
        let shared = canonical(&resolved, shape, texture_pick(short));
        for (i, state) in states.iter().enumerate() {
            if skip(state) {
                continue;
            }
            let Some(render) = &renders[i] else { continue };
            let Some(mut faces) = shared[i].clone() else { continue };
            if render.shape == "Door" {
                faces = door_wood(short, faces, has_image);
            }
            let faces = drawn(short, &props[i], &render.shape, faces, has_image);
            let method = faces.iter().find_map(|f| fixed.get(f)).cloned().or_else(|| (render.tint != "none").then(|| render.tint.clone()));
            let tint_faces = method.as_ref().map(|_| DIRS.map(|d| grey(&faces[d.index()])));
            let tinted: Vec<(String, bool)> = faces.iter().map(|f| (f.clone(), method.is_some() && grey(f))).collect();
            let tints = |path: &str| tinted.iter().any(|(f, t)| f == path && *t);
            let collision: Vec<[f32; 6]> = state.boxes.iter().map(|b| [b.min[0], b.min[1], b.min[2], b.max[0], b.max[1], b.max[2]]).collect();
            let outline = state.selection.first().map(|b| [b.min[0], b.min[1], b.min[2], b.max[0], b.max[1], b.max[2]]);
            let laid_state = State { name: short, props: &props[i], collision: &collision, outline };
            let ctx = Ctx { shape: &render.shape, faces: &faces, tint_faces, tints: &tints, has_image: &has_image };
            let models = generate(&laid_state, &ctx);
            let cross = match models.as_slice() {
                [model] if shapes::is_cross(model) => model.texture("cross").map(|t| (t.to_owned(), tints(t))),
                _ => None,
            };
            let faces = models.iter().flat_map(bake).collect();
            let tint = method.as_deref().map_or(Tint::None, |m| tint_of(m, &props[i]));
            out[group[i] as usize] = Some(Laid { faces, layer: render.layer.clone(), tint, cross });
        }
    }
    out
}
