//! `lookbake bedrock-check`: every block state as a look draws it against a layout that lays Bedrock
//! states out as the client does (Java-format `blocks_states.json` and `blocks_models.json`, with
//! the images under `blocks/`). Each state is drawn alone in air: its block faces as the mesher
//! makes them, and a block entity's model as the renderer places and poses it. Faces are paired
//! by their corners, then the texels both read at points inside each face are compared.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use acacia_render::assets::image::Texture;
use acacia_render::biome::BiomeColors;
use acacia_render::block_models::BlockModels;
use acacia_render::blocks::model::BlockData;
use acacia_render::entity::EntityModels;
use acacia_render::mesh::drawn::{DrawnFace, drawn_faces};
use acacia_render::mesh::quad::DIRS;
use acacia_render::mesh::volume::cell;
use acacia_render::mesh::{Volume, mesh_section};
use acacia_render::LookPack;
use acacia_world::BlockRegistry;
use glam::{DVec3, Mat4, Vec3};
use serde_json::{Map, Value};

use crate::blockstate;
use crate::download::Error;
use crate::mapping::JavaState;
use crate::model::bake::{BakedFace, bake};
use crate::model::Models;

/// Points sampled across each face, per side: off texel edges, where rounding would pick either texel.
const SAMPLES: [f32; 3] = [0.22, 0.53, 0.84];
/// Channels agree within this.
const COLOUR_SLACK: i32 = 6;

/// An image, sampled by texel.
struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Image {
    fn of(texture: &Texture) -> Image {
        Image { width: 16, height: 16, rgba: texture.rgba.to_vec() }
    }

    /// A block image (a 16 by 16 tile, or a strip of them) reads as its first frame, as the atlas has
    /// it; anything else (an entity's image) as it is.
    fn load(path: &Path) -> Option<Image> {
        let raw = image::open(path).ok()?.into_rgba8();
        let (width, height) = raw.dimensions();
        if width == 16 && height % 16 == 0 {
            return Texture::load(path, false).ok().map(|t| Image::of(&t));
        }
        Some(Image { width, height, rgba: raw.into_raw() })
    }

    fn texel(&self, [u, v]: [f32; 2]) -> [u8; 4] {
        let x = (u.rem_euclid(self.width as f32) as u32).min(self.width - 1);
        let y = (v.rem_euclid(self.height as f32) as u32).min(self.height - 1);
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// One drawn quad: corners in 1/16 block from the block's corner, counter-clockwise from the front
/// when `facing` is known, and the texels of `image` at each.
struct Face {
    corners: [[f32; 3]; 4],
    uv: [[f32; 2]; 4],
    image: usize,
    facing: Option<[f32; 3]>,
    texture: String,
    /// The colour its texels are multiplied by before they are compared: ours where the layout's image is
    /// a tinted copy, which the layout draws without a tint of its own.
    tint: Option<[u8; 3]>,
}

#[derive(Default)]
struct Images {
    list: Vec<Image>,
    by_key: HashMap<String, Option<usize>>,
}

impl Images {
    fn get(&mut self, key: &str, load: impl FnOnce() -> Option<Image>) -> Option<usize> {
        if let Some(known) = self.by_key.get(key) {
            return *known;
        }
        let index = load().map(|image| {
            self.list.push(image);
            self.list.len() - 1
        });
        self.by_key.insert(key.to_owned(), index);
        index
    }
}

#[derive(Default)]
struct Block {
    states: usize,
    /// States compared, and those whose faces all pair and read the same texels.
    compared: usize,
    same: usize,
    /// Faces only the layout draws, only the look draws, and paired faces reading other texels.
    theirs_only: usize,
    ours_only: usize,
    texels: usize,
    /// Not compared, by why.
    skipped: BTreeMap<&'static str, usize>,
    example: Option<String>,
}

/// `layout` is a version directory of the layout (`blocks_states.json`, `blocks_models.json`, `blocks/`).
pub fn print(look: &LookPack, layout: &Path) -> Result<(), Error> {
    let read = |file: &str| -> Result<Value, Error> { Ok(serde_json::from_slice(&std::fs::read(layout.join(file))?)?) };
    let (states, models_json) = (read("blocks_states.json")?, read("blocks_models.json")?);
    let files: Map<String, Value> = models_json.as_object().into_iter().flatten().map(|(id, model)| (format!("block/{id}"), model.clone())).collect();
    let mut models = Models::preloaded(&files);
    let images_dir = layout.join("blocks");
    let mut images = Images::default();
    let entity_models = Arc::new(EntityModels::load(look.files()));

    let registry = BlockRegistry::vanilla_arc();
    let table = look.block_table(&registry);
    let air = registry.air_id();
    let mut blocks: BTreeMap<String, Block> = BTreeMap::new();
    for id in 0..registry.len() as u32 {
        let state = registry.get(id).expect("id below len");
        let name = state.name.strip_prefix("minecraft:").unwrap_or(state.name).to_owned();
        let block = blocks.entry(name.clone()).or_default();
        block.states += 1;
        let Some(file) = states.get(&name) else {
            *block.skipped.entry("not in the layout").or_default() += 1;
            continue;
        };
        if state.is_liquid() {
            *block.skipped.entry("liquid").or_default() += 1;
            continue;
        }
        let mut java = JavaState::parse(&format!("{}[{}]", state.name, state.properties));
        let defaults = block_entity_defaults(file);
        java.properties.extend(defaults.iter().cloned());
        if keys(file).iter().any(|key| java.property(key).is_none()) {
            *block.skipped.entry("laid out by properties the state lacks").or_default() += 1;
            continue;
        }
        // A bed's head piece draws the whole bed; its foot nothing.
        let bed = (name == "bed").then(|| (java.property("head_piece_bit") == Some("1"), java.property("direction").and_then(|d| d.parse::<u8>().ok()).unwrap_or(0)));
        if bed.is_some_and(|(head, _)| !head) {
            *block.skipped.entry("drawn by its head piece").or_default() += 1;
            continue;
        }
        block.compared += 1;

        let mut theirs: Vec<Face> = Vec::new();
        for placed in blockstate::drawn(file, &java).first() {
            for f in bake(&models.resolve(&placed.model), placed) {
                let Some(image) = images.get(&f.texture, || {
                    let name = f.texture.rsplit('/').next().unwrap_or(&f.texture);
                    ["png", "tga"].iter().find_map(|ext| Image::load(&images_dir.join(format!("{name}.{ext}"))))
                }) else {
                    continue;
                };
                theirs.push(their_face(&f, image, &images.list[image]));
            }
        }

        if let Some((_, direction)) = bed {
            // The foot is a block behind the head: direction 0 faces south, 1 west, 2 north, 3 east.
            let behind = [[0.0, 0.0, -16.0], [16.0, 0.0, 0.0], [0.0, 0.0, 16.0], [-16.0, 0.0, 0.0]][usize::from(direction % 4)];
            let foot = JavaState { properties: java.properties.iter().map(|(k, v)| (k.clone(), if k == "head_piece_bit" { "0".into() } else { v.clone() })).collect(), ..java.clone() };
            for placed in blockstate::drawn(file, &foot).first() {
                for f in bake(&models.resolve(&placed.model), placed) {
                    let name = f.texture.rsplit('/').next().unwrap_or(&f.texture).to_owned();
                    let Some(image) = images.get(&f.texture, || ["png", "tga"].iter().find_map(|ext| Image::load(&images_dir.join(format!("{name}.{ext}"))))) else { continue };
                    let mut face = their_face(&f, image, &images.list[image]);
                    face.corners = face.corners.map(|c| [c[0] + behind[0], c[1] + behind[1], c[2] + behind[2]]);
                    theirs.push(face);
                }
            }
        }
        let ours: Vec<Face> = match &table.get(id).model {
            Some(model) => {
                let data = block_data(&defaults);
                entity_faces(&entity_models, model.clone(), data, &mut images)
            }
            None => {
                let mut volume = Volume::filled(air);
                volume.liquid.fill(air);
                volume.blocks[cell(8, 8, 8)] = id;
                let mesh = mesh_section(&volume, &table, &BiomeColors::default());
                drawn_faces(&mesh, [0; 3])
                    .iter()
                    .filter_map(|f| {
                        let image = images.get(&format!("#layer{}", f.texture), || look.atlas.layers.get(usize::from(f.texture)).map(Image::of))?;
                        Some(block_face(f, image))
                    })
                    .collect()
            }
        };

        // A face with no area (a bone scaled to nothing) draws nothing.
        let flat = |f: &Face| {
            let n = normal(f.corners[0], f.corners[1], f.corners[3]);
            dot(n, n) < 1e-6
        };
        let ours: Vec<Face> = ours.into_iter().filter(|f| !flat(f)).collect();
        let theirs: Vec<Face> = theirs.into_iter().filter(|f| !flat(f)).collect();
        // Each side's faces sampled at points across them, as a renderer would: what the other side draws
        // under each point, facing the same way, must read the same texel there. Faces back to back on
        // one side (the seam between a model's parts) are inside it and draw nothing seen.
        let (mut ours_only, mut texels, mut theirs_only) = (Vec::new(), Vec::new(), Vec::new());
        for face in &ours {
            let (mut missing, mut wrong) = (0, 0);
            for (p, uv) in samples(face) {
                let mine = images.list[face.image].texel(uv);
                // Where the layout's image is a tinted copy, ours is compared tinted.
                let under: Vec<([u8; 4], [u8; 4])> = theirs
                    .iter()
                    .filter(|t| facing_alike(face, t))
                    .filter_map(|t| {
                        let texel = images.list[t.image].texel(at(t, p)?);
                        Some((texel, if pre_tinted(&t.texture) { tinted(mine, face.tint) } else { mine }))
                    })
                    .collect();
                match () {
                    _ if under.is_empty() && clear(mine) => {}
                    _ if under.is_empty() => missing += 1,
                    _ if under.iter().any(|(theirs, mine)| same_texel(*mine, *theirs)) => {}
                    _ => wrong += 1,
                }
            }
            if missing > 1 {
                ours_only.push((face.texture.clone(), face.corners[0]));
            } else if wrong > 1 {
                texels.push(face.texture.clone());
            }
        }
        for t in &theirs {
            let uncovered = samples(t)
                .filter(|(p, uv)| !clear(images.list[t.image].texel(*uv)) && !seam(&theirs, t, *p))
                .filter(|(p, _)| !ours.iter().any(|o| facing_alike(o, t) && at(o, *p).is_some()))
                .count();
            if uncovered > 1 {
                theirs_only.push(t.texture.clone());
            }
        }
        if theirs_only.is_empty() && ours_only.is_empty() && texels.is_empty() {
            block.same += 1;
            continue;
        }
        (block.theirs_only, block.ours_only, block.texels) = (block.theirs_only + theirs_only.len(), block.ours_only + ours_only.len(), block.texels + texels.len());
        block.example.get_or_insert_with(|| {
            format!("[{}] ours {} faces, theirs only {:?}, ours only {:?}, texels differ {:?}", state.properties, ours.len(), theirs_only, ours_only, texels)
        });
    }

    let (mut states_total, mut compared, mut same, mut differing) = (0, 0, 0, 0);
    let mut skipped: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
    for (name, b) in &blocks {
        (states_total, compared, same) = (states_total + b.states, compared + b.compared, same + b.same);
        for why in b.skipped.keys() {
            skipped.entry(why).or_default().push(name);
        }
        if b.same < b.compared {
            differing += 1;
            println!("DIFF\t{name}\t{}/{} states\ttheirs only {}\tours only {}\ttexels {}\t{}", b.compared - b.same, b.states, b.theirs_only, b.ours_only, b.texels, b.example.as_deref().unwrap_or(""));
        }
    }
    for (why, names) in &skipped {
        println!("SKIPPED\t{why}\t{} blocks\t{names:?}", names.len());
    }
    println!("SUMMARY\t{same}/{compared} states compared draw as the layout draws them ({states_total} states, {} not compared); {differing} of {} blocks differ", states_total - compared, blocks.len());
    Ok(())
}

/// What the block entity holds by the layout's `block_entity.` values.
fn block_data(values: &[(String, String)]) -> BlockData {
    let value = |key: &str| values.iter().find(|(k, _)| k.strip_prefix("block_entity.") == Some(key)).map(|(_, v)| v.as_str());
    BlockData {
        color: value("color").and_then(|v| v.parse().ok()),
        rotation: value("Rotation").and_then(|v| v.parse().ok()),
        facing: value("facing").and_then(|v| v.parse().ok()),
        ..BlockData::default()
    }
}

fn their_face(f: &BakedFace, image: usize, picture: &Image) -> Face {
    // A model's texture coordinates run 0..16 across its image, whatever its size.
    let scale = [picture.width as f32 / 16.0, picture.height as f32 / 16.0];
    Face {
        corners: f.positions,
        uv: f.uvs.map(|[u, v]| [u * scale[0], v * scale[1]]),
        image,
        facing: Some(normal(f.positions[0], f.positions[1], f.positions[3])),
        texture: f.texture.clone(),
        tint: None,
    }
}

fn block_face(f: &DrawnFace, image: usize) -> Face {
    let corners = f.corners.map(|c| c.map(|v| v as f32 / 16.0 - 128.0));
    // An axis face faces its kind's way; a model face by its corners; a cross plane's way is not kept.
    let facing = match f.kind {
        Some(kind) if kind < 6 => Some(DIRS[kind as usize].map(|v| v as f32)),
        Some(_) => None,
        None => Some(normal(corners[0], corners[1], corners[3])),
    };
    Face { corners, uv: f.uv, image, facing, texture: format!("layer {}", f.texture), tint: f.tint }
}

/// The faces a block entity's model draws, placed and posed as the renderer does, for a block at the origin.
fn entity_faces(models: &Arc<EntityModels>, model: Arc<acacia_render::blocks::model::BlockModel>, data: BlockData, images: &mut Images) -> Vec<Face> {
    let mut placed = BlockModels::default();
    placed.set_models(models.clone());
    placed.set_data(Arc::new(HashMap::from([([0, 0, 0], data)])));
    placed.set_section((0, 0, 0), vec![([0, 0, 0], model)]);
    let mut out = Vec::new();
    for instance in placed.near(DVec3::ZERO, 8.0, 0.0) {
        // As the entity pass draws it: model space faces -z, mirrored in z, then turned.
        let body = Mat4::from_translation(instance.position.as_vec3())
            * Mat4::from_rotation_y(-instance.yaw.to_radians())
            * Mat4::from_scale(Vec3::new(instance.scale, instance.scale, -instance.scale));
        for layer in instance.layers.iter() {
            let Some(entity) = models.models().get(layer.model as usize) else { continue };
            let mesh = &entity.mesh;
            let skin = mesh.skin(&instance.pose);
            let texture_key = match &instance.skin {
                Some(skin) => format!("#skin{:p}", Arc::as_ptr(skin)),
                None => format!("#entity{}", layer.textures[0]),
            };
            let image = images.get(&texture_key, || match &instance.skin {
                Some(skin) => Some(Image { width: skin.width, height: skin.height, rgba: skin.rgba.clone() }),
                None => {
                    let path: PathBuf = models.textures().get(layer.textures[0] as usize)?.clone();
                    let raw = image::open(&path).ok()?.into_rgba8();
                    let (width, height) = raw.dimensions();
                    Some(Image { width, height, rgba: raw.into_raw() })
                }
            });
            let Some(image) = image else { continue };
            let (width, height) = (images.list[image].width as f32, images.list[image].height as f32);
            // Six vertices a face: corners 0, 1, 2 then 0, 2, 3.
            for quad in mesh.vertices.as_chunks::<6>().0 {
                let at = |v: &acacia_render::entity::bake::Vertex| {
                    let p = body * skin[v.bone as usize] * Vec3::from(v.position).extend(1.0);
                    (p.truncate() * 16.0).to_array()
                };
                let corners = [at(&quad[0]), at(&quad[1]), at(&quad[2]), at(&quad[5])];
                let uv = [&quad[0], &quad[1], &quad[2], &quad[5]].map(|v| [v.uv[0] * width, v.uv[1] * height]);
                out.push(Face { corners, uv, image, facing: None, texture: texture_key.clone(), tint: None });
            }
        }
    }
    out
}

/// The points sampled across a face, with the texel each reads.
fn samples(face: &Face) -> impl Iterator<Item = ([f32; 3], [f32; 2])> + '_ {
    let c = &face.corners;
    SAMPLES.into_iter().flat_map(move |s| SAMPLES.map(|r| (across(c[0], c[1], c[3], s, r), across(face.uv[0], face.uv[1], face.uv[3], s, r))))
}

/// The texel `face` reads at `p`, when `p` is on it.
fn at(face: &Face, p: [f32; 3]) -> Option<[f32; 2]> {
    let c = &face.corners;
    let (s, t) = locate(c[0], c[1], c[3], p);
    let q = across(c[0], c[1], c[3], s, t);
    let off = [0, 1, 2].map(|i| q[i] - p[i]);
    let inside = (-1e-3..=1.0 + 1e-3).contains(&s) && (-1e-3..=1.0 + 1e-3).contains(&t);
    (inside && dot(off, off) < 0.05 * 0.05).then(|| across(face.uv[0], face.uv[1], face.uv[3], s, t))
}

/// Both face the same way, or one's way is not known.
fn facing_alike(a: &Face, b: &Face) -> bool {
    a.facing.zip(b.facing).is_none_or(|(x, y)| dot(x, y) > 0.0)
}

/// `p` of `face` has another of `faces` against it, facing the other way.
fn seam(faces: &[Face], face: &Face, p: [f32; 3]) -> bool {
    faces.iter().any(|f| face.facing.zip(f.facing).is_some_and(|(x, y)| dot(x, y) < 0.0) && at(f, p).is_some())
}

/// The layout's image is a copy of a texture with a tint baked in: its name ends in the colour.
fn pre_tinted(texture: &str) -> bool {
    texture.rsplit_once('_').is_some_and(|(_, hex)| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn tinted(texel: [u8; 4], tint: Option<[u8; 3]>) -> [u8; 4] {
    let Some(c) = tint else { return texel };
    let [r, g, b] = [0, 1, 2].map(|i| (u16::from(texel[i]) * u16::from(c[i]) / 255) as u8);
    [r, g, b, texel[3]]
}

fn clear(texel: [u8; 4]) -> bool {
    texel[3] < 128
}

/// The point at `(s, t)` across a parallelogram given by corners 0, 1 and 3.
fn across<const N: usize>(c0: [f32; N], c1: [f32; N], c3: [f32; N], s: f32, t: f32) -> [f32; N] {
    std::array::from_fn(|i| c0[i] + s * (c1[i] - c0[i]) + t * (c3[i] - c0[i]))
}

/// `(s, t)` of the point of a parallelogram nearest `p`.
fn locate(c0: [f32; 3], c1: [f32; 3], c3: [f32; 3], p: [f32; 3]) -> (f32, f32) {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (e1, e2, d) = (sub(c1, c0), sub(c3, c0), sub(p, c0));
    let (a, b, c) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let (r1, r2) = (dot(d, e1), dot(d, e2));
    let det = (a * c - b * b).max(1e-9);
    ((r1 * c - r2 * b) / det, (a * r2 - b * r1) / det)
}

fn normal(c0: [f32; 3], c1: [f32; 3], c3: [f32; 3]) -> [f32; 3] {
    let (a, b) = ([0, 1, 2].map(|i| c1[i] - c0[i]), [0, 1, 2].map(|i| c3[i] - c0[i]));
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn same_texel(a: [u8; 4], b: [u8; 4]) -> bool {
    let (clear_a, clear_b) = (a[3] < 128, b[3] < 128);
    clear_a && clear_b || clear_a == clear_b && (0..3).all(|i| (i32::from(a[i]) - i32::from(b[i])).abs() <= COLOUR_SLACK)
}

/// The property names a blockstate file picks by: its variants' keys and its multipart conditions'.
fn keys(file: &Value) -> Vec<String> {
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
fn block_entity_defaults(file: &Value) -> Vec<(String, String)> {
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
