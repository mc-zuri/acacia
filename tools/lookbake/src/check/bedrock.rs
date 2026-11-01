//! `lookbake bedrock-check`: every block state as the Bedrock look draws it against a reference that
//! lays Bedrock states out as the client does (Java-format `blocks_states.json` and
//! `blocks_models.json`, with the images under `blocks/`). Each state is meshed alone in air; faces
//! are paired by their corners, then the texels both read at points inside each face are compared.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use acacia_render::assets::image::Texture;
use acacia_render::biome::BiomeColors;
use acacia_render::mesh::drawn::{DrawnFace, drawn_faces};
use acacia_render::mesh::volume::cell;
use acacia_render::mesh::{Volume, mesh_section};
use acacia_render::LookPack;
use acacia_world::BlockRegistry;
use serde_json::Value;

use crate::blockstate;
use crate::download::Error;
use crate::mapping::JavaState;
use crate::model::bake::{BakedFace, bake};
use crate::model::Models;

/// Corners agree within this, in 1/256 block.
const SLACK: i32 = 4;
/// Points sampled across each face, per side: off texel edges, where rounding would pick either texel.
const SAMPLES: [f32; 3] = [0.22, 0.53, 0.84];
/// Channels agree within this.
const COLOUR_SLACK: i32 = 6;

#[derive(Default)]
struct Block {
    states: usize,
    /// States whose faces all pair and read the same texels.
    same: usize,
    /// Faces only the reference draws, only acacia draws, and paired faces reading other texels.
    theirs_only: usize,
    ours_only: usize,
    texels: usize,
    /// Drawn as an entity model, not as block faces.
    entity_model: usize,
    no_reference: usize,
    example: Option<String>,
}

struct Images {
    dir: PathBuf,
    loaded: HashMap<String, Option<Texture>>,
}

impl Images {
    fn get(&mut self, id: &str) -> Option<&Texture> {
        let dir = &self.dir;
        self.loaded
            .entry(id.to_owned())
            .or_insert_with(|| {
                let name = id.rsplit('/').next().unwrap_or(id);
                ["png", "tga"].iter().find_map(|ext| Texture::load(&dir.join(format!("{name}.{ext}")), false).ok())
            })
            .as_ref()
    }
}

/// `reference` is a version directory of the reference data (`blocks_states.json`, `blocks_models.json`, `blocks/`).
pub fn print(look: &LookPack, reference: &Path) -> Result<(), Error> {
    let states: Value = serde_json::from_slice(&std::fs::read(reference.join("blocks_states.json"))?)?;
    let models_json: Value = serde_json::from_slice(&std::fs::read(reference.join("blocks_models.json"))?)?;
    // The model reader takes one file per model.
    let assets = std::env::temp_dir().join("acacia-bedrock-reference");
    std::fs::create_dir_all(assets.join("models/block"))?;
    for (id, model) in models_json.as_object().into_iter().flatten() {
        std::fs::write(assets.join(format!("models/block/{id}.json")), serde_json::to_vec(model)?)?;
    }
    let mut models = Models::new(assets);
    let mut images = Images { dir: reference.join("blocks"), loaded: HashMap::new() };

    let registry = BlockRegistry::vanilla_arc();
    let table = look.block_table(&registry);
    let air = registry.air_id();
    let mut blocks: BTreeMap<String, Block> = BTreeMap::new();
    for id in 0..registry.len() as u32 {
        let state = registry.get(id).expect("id below len");
        let name = state.name.strip_prefix("minecraft:").unwrap_or(state.name).to_owned();
        let block = blocks.entry(name.clone()).or_default();
        block.states += 1;
        if state.is_liquid() {
            block.same += 1;
            continue;
        }
        if table.get(id).model.is_some() {
            block.entity_model += 1;
            continue;
        }
        let Some(file) = states.get(&name) else {
            block.no_reference += 1;
            continue;
        };
        let java = JavaState::parse(&format!("{}[{}]", state.name, state.properties));
        let mut theirs: Vec<BakedFace> = Vec::new();
        for placed in blockstate::drawn(file, &java).first() {
            theirs.extend(bake(&models.resolve(&placed.model), placed));
        }

        let mut volume = Volume::filled(air);
        volume.liquid.fill(air);
        volume.blocks[cell(8, 8, 8)] = id;
        let mesh = mesh_section(&volume, &table, &BiomeColors::default());
        let ours: Vec<DrawnFace> = drawn_faces(&mesh, [0; 3])
            .into_iter()
            .map(|mut f| {
                f.corners = f.corners.map(|c| c.map(|v| v - 8 * 256));
                f
            })
            .collect();

        let mut left: Vec<Option<BakedFace>> = theirs.into_iter().map(Some).collect();
        let (mut ours_only, mut texels) = (Vec::new(), Vec::new());
        for face in &ours {
            // A sheet drawn both ways has two faces on the same corners: the one facing the same way
            // pairs, or where which way ours faces is not stored, the one reading the closest texels.
            let facing = our_normal(face);
            let mut wrong = |t: &BakedFace| same_texels(face, t, &look.atlas.layers, &mut images);
            let mut best: Option<(usize, usize)> = None;
            for (i, t) in left.iter().enumerate() {
                let Some(t) = t.as_ref().filter(|t| same_corners(&face.corners, &corners_256(t))) else { continue };
                if facing.is_some_and(|n| dot(n, normal(t.positions[0], t.positions[1], t.positions[3])) <= 0.0) {
                    continue;
                }
                let w = wrong(t);
                if best.is_none_or(|(_, b)| w < b) {
                    best = Some((i, w));
                }
            }
            match best {
                Some((i, w)) => {
                    let t = left[i].take().expect("unpaired");
                    if w > 1 {
                        texels.push(t.texture);
                    }
                }
                None => ours_only.push(face.corners[0]),
            }
        }
        let theirs_only: Vec<String> = left.into_iter().flatten().map(|t| t.texture).collect();
        if theirs_only.is_empty() && ours_only.is_empty() && texels.is_empty() {
            block.same += 1;
            continue;
        }
        (block.theirs_only, block.ours_only, block.texels) = (block.theirs_only + theirs_only.len(), block.ours_only + ours_only.len(), block.texels + texels.len());
        block.example.get_or_insert_with(|| {
            format!("[{}] ours {} faces, theirs only {:?}, ours only at {:?}, texels differ {:?}", state.properties, ours.len(), theirs_only, ours_only, texels)
        });
    }

    let (mut same, mut total, mut differing) = (0, 0, 0);
    for (name, b) in &blocks {
        total += b.states;
        same += b.same + b.entity_model;
        if b.same + b.entity_model + b.no_reference < b.states {
            differing += 1;
            println!("DIFF\t{name}\t{}/{} states\ttheirs only {}\tours only {}\ttexels {}\t{}", b.states - b.same - b.entity_model - b.no_reference, b.states, b.theirs_only, b.ours_only, b.texels, b.example.as_deref().unwrap_or(""));
        }
    }
    let entity: Vec<&String> = blocks.iter().filter(|(_, b)| b.entity_model > 0).map(|(n, _)| n).collect();
    let missing: Vec<&String> = blocks.iter().filter(|(_, b)| b.no_reference > 0).map(|(n, _)| n).collect();
    println!("ENTITY_MODEL\t{}\t{entity:?}", entity.len());
    println!("NO_REFERENCE\t{}\t{missing:?}", missing.len());
    println!("SUMMARY\t{same}/{total} states drawn as the reference draws them; {differing} of {} blocks differ", blocks.len());
    Ok(())
}

fn corners_256(face: &BakedFace) -> [[i32; 3]; 4] {
    face.positions.map(|p| p.map(|v| (v * 16.0).round() as i32))
}

fn same_corners(a: &[[i32; 3]; 4], b: &[[i32; 3]; 4]) -> bool {
    let close = |p: &[i32; 3], q: &[i32; 3]| p.iter().zip(q).all(|(x, y)| (x - y).abs() <= SLACK);
    a.iter().all(|p| b.iter().any(|q| close(p, q))) && b.iter().all(|q| a.iter().any(|p| close(p, q)))
}

/// The point at `(s, t)` across a parallelogram given by corners 0, 1 and 3.
fn across<const N: usize>(c0: [f32; N], c1: [f32; N], c3: [f32; N], s: f32, t: f32) -> [f32; N] {
    std::array::from_fn(|i| c0[i] + s * (c1[i] - c0[i]) + t * (c3[i] - c0[i]))
}

/// `(s, t)` of the point of a parallelogram nearest `p`.
fn locate(c0: [f32; 3], c1: [f32; 3], c3: [f32; 3], p: [f32; 3]) -> (f32, f32) {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2, d) = (sub(c1, c0), sub(c3, c0), sub(p, c0));
    let (a, b, c) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let (r1, r2) = (dot(d, e1), dot(d, e2));
    let det = (a * c - b * b).max(1e-9);
    ((r1 * c - r2 * b) / det, (a * r2 - b * r1) / det)
}

fn texel(image: &Texture, [u, v]: [f32; 2]) -> [u8; 4] {
    let (x, y) = (u.rem_euclid(16.0) as usize % 16, v.rem_euclid(16.0) as usize % 16);
    let i = (y * 16 + x) * 4;
    [image.rgba[i], image.rgba[i + 1], image.rgba[i + 2], image.rgba[i + 3]]
}

fn same_texel(a: [u8; 4], b: [u8; 4]) -> bool {
    let (clear_a, clear_b) = (a[3] < 128, b[3] < 128);
    clear_a && clear_b || clear_a == clear_b && (0..3).all(|i| (i32::from(a[i]) - i32::from(b[i])).abs() <= COLOUR_SLACK)
}

fn normal(c0: [f32; 3], c1: [f32; 3], c3: [f32; 3]) -> [f32; 3] {
    let (a, b) = ([0, 1, 2].map(|i| c1[i] - c0[i]), [0, 1, 2].map(|i| c3[i] - c0[i]));
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Which way a drawn face faces: an axis face by its kind, a model face by its corners; a cross plane's is not stored.
fn our_normal(face: &DrawnFace) -> Option<[f32; 3]> {
    match face.kind {
        Some(kind) if kind < 6 => Some(acacia_render::mesh::quad::DIRS[kind as usize].map(|v| v as f32)),
        Some(_) => None,
        None => {
            let c = face.corners.map(|c| c.map(|v| v as f32));
            Some(normal(c[0], c[1], c[3]))
        }
    }
}

/// How many of the sampled points read other texels.
fn same_texels(ours: &DrawnFace, theirs: &BakedFace, layers: &[Texture], images: &mut Images) -> usize {
    let (Some(our_image), Some(their_image)) = (layers.get(usize::from(ours.texture)), images.get(&theirs.texture)) else { return SAMPLES.len() * SAMPLES.len() };
    let o = ours.corners.map(|c| c.map(|v| v as f32 / 16.0));
    let (t, tuv) = (theirs.positions, theirs.uvs);
    let mut wrong = 0;
    for s in SAMPLES {
        for r in SAMPLES {
            let p = across(o[0], o[1], o[3], s, r);
            let our_uv = across(ours.uv[0], ours.uv[1], ours.uv[3], s, r);
            let (ts, tr) = locate(t[0], t[1], t[3], p);
            let their_uv = across(tuv[0], tuv[1], tuv[3], ts, tr);
            if !same_texel(texel(our_image, our_uv), texel(their_image, their_uv)) {
                wrong += 1;
            }
        }
    }
    wrong
}

