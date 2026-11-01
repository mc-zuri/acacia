//! Per-runtime-id render data: shape, render layer, texture-array layer and tint per face.

pub mod cull;
mod facing;
pub mod fluid;
pub mod layout;
pub mod light;
pub mod model;
pub mod placed;
pub mod shape;
pub mod tint;

use std::sync::Arc;

use acacia_world::{BlockRegistry, BlockState};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::assets::Pack;
use crate::assets::flipbook::{Animation, Atlas};
use crate::assets::image::{Alpha, Texture};
pub use cull::{Cull, Skip};
pub use fluid::FluidRules;
pub use shape::{Box16, ModelFace, Shape, short_name};
pub use light::{FaceShapes, LightFacts};
pub use tint::Tint;

/// How a face's texture alpha is used; the value is the shader's material index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Material {
    /// Alpha ignored.
    Opaque = 0,
    /// Texels below half alpha are discarded.
    Cutout = 1,
    Blend = 2,
    /// Opaque; alpha is the tint mask (grass block sides).
    Overlay = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layer {
    Invisible,
    /// Opaque and cutout, depth-written.
    Solid,
    Translucent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fluid {
    None,
    Water,
    Lava,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderBlock {
    pub shape: Shape,
    pub layer: Layer,
    /// Texture-array layer per face ([`crate::assets::FACE_NAMES`] order).
    pub textures: [u16; 6],
    pub tint: [Tint; 6],
    pub material: [Material; 6],
    /// How each face's texture lies ([`crate::mesh::quad::turned`]).
    pub turns: [u8; 6],
    /// Alternatives chosen by where the block is. Neighbours see this block, whichever is drawn.
    pub random: Option<Arc<placed::Random>>,
    /// Model faces are shifted by it.
    pub offset: Option<placed::Offset>,
    /// Full opaque cube: hides neighbour faces and darkens ambient occlusion.
    pub occludes: bool,
    /// Darkens the ambient occlusion of faces around it. Java's leaves do without occluding.
    pub shades: bool,
    /// Faces against the same block are hidden (glass seams); leaves keep them like fancy leaves.
    pub cull_same: bool,
    pub fluid: Fluid,
    /// Liquid surface height in 1/16 block.
    pub fluid_height: u8,
    /// What the liquid mesher reads of the state; the Java look bakes Java's.
    pub fluid_rules: FluidRules,
    /// Drawn as an entity model; the shape is then [`Shape::None`]. Follows from the state, so a
    /// look pack does not store it.
    #[serde(skip)]
    pub model: Option<Arc<model::BlockModel>>,
    pub light: LightFacts,
    /// Java's face culling against neighbours; `None` keeps the renderer's own ([`Self::occludes`],
    /// [`Self::cull_same`]).
    #[serde(default)]
    pub cull: Option<Cull>,
}

pub struct BlockTable {
    blocks: Vec<RenderBlock>,
    fallback: RenderBlock,
    /// [`crate::look::Look::biome_blend`] of the look the table draws.
    pub biome_blend: u8,
    /// [`crate::look::Look::lighting`] of the look the table draws.
    pub lighting: crate::look::Lighting,
    /// What [`LightFacts::shape`] indexes (from 1).
    pub light_shapes: Arc<[FaceShapes]>,
}

/// What [`BlockTable::build`] could not resolve, for diagnostics.
#[derive(Debug, Default)]
pub struct BuildReport {
    pub blocks_without_textures: Vec<&'static str>,
    pub missing_images: Vec<String>,
}

/// Blocks whose textures have alpha even though the block is a solid cube in the game.
const CUTOUT_CUBES: &[&str] = &["leaves", "glass", "spawner", "ice", "roots", "scaffolding", "cobweb", "grate", "vault", "beacon", "chorus"];
const TRANSLUCENT: &[&str] = &["stained_glass", "slime", "honey_block"];

impl BlockTable {
    /// Returns the table and the texture array it indexes.
    pub fn build(registry: &BlockRegistry, pack: &Pack) -> (BlockTable, Atlas, BuildReport) {
        let mut textures = Textures::new(pack);
        let mut report = BuildReport::default();
        // Entity models and liquids are drawn their own way.
        let own_way = |state: &BlockState| model::classify(state).is_some() || state.is_liquid();
        let mut laid = layout::lay_out(registry, pack, own_way, &mut |path| textures.is_grey(path));
        let blocks = (0..registry.len() as u32)
            .map(|id| {
                let state = registry.get(id).expect("id below len");
                if let Some(laid) = laid[id as usize].take() {
                    return laid_block(state, laid, &mut textures);
                }
                let faces = face_names(pack, state);
                if faces.is_none() && classify_needs_texture(state) {
                    report.blocks_without_textures.push(state.name);
                }
                build_block(state, faces, &mut textures)
            })
            .collect();
        report.blocks_without_textures.dedup();
        report.missing_images = textures.missing;
        let fallback = BlockTable::cube(0);
        (BlockTable { blocks, fallback, biome_blend: 1, lighting: Default::default(), light_shapes: Arc::default() }, textures.atlas, report)
    }

    /// One block per runtime id.
    pub fn from_blocks(blocks: Vec<RenderBlock>) -> BlockTable {
        BlockTable { blocks, fallback: BlockTable::cube(0), biome_blend: 1, lighting: Default::default(), light_shapes: Arc::default() }
    }

    /// Runtime ids past the registry (unknown custom blocks) render as a missing-texture cube.
    pub fn get(&self, id: u32) -> &RenderBlock {
        self.blocks.get(id as usize).unwrap_or(&self.fallback)
    }

    pub(crate) fn cube(texture: u16) -> RenderBlock {
        RenderBlock {
            shape: Shape::Cube,
            layer: Layer::Solid,
            textures: [texture; 6],
            tint: [Tint::None; 6],
            material: [Material::Opaque; 6],
            turns: [0; 6],
            random: None,
            offset: None,
            occludes: true,
            shades: true,
            cull_same: true,
            fluid: Fluid::None,
            fluid_height: 0,
            fluid_rules: FluidRules::CUBE,
            model: None,
            cull: None,
            light: LightFacts { solid_render: true, full_collision: true, dampening: 15, dark: true, ambient_occlusion: true, ..LightFacts::default() },
        }
    }
}

fn classify_needs_texture(state: &BlockState) -> bool {
    model::classify(state).is_none() && shape::classify(state) != Shape::None
}

fn face_names(pack: &Pack, state: &BlockState) -> Option<[String; 6]> {
    let name = short_name(state.name);
    // blocks.json lags renames; some blocks only have a terrain texture of their own name.
    let faces = pack
        .block_faces(name)
        .or_else(|| match name {
            "grass_block" => pack.block_faces("grass"),
            "iron_chain" => pack.block_faces("chain"),
            _ => None,
        })
        .or_else(|| pack.texture(name).map(|_| std::array::from_fn(|_| name.to_owned())))?;
    Some(facing::orient(lit(faces, state), state))
}

/// A powered repeater or comparator, or an open barrel, takes the second image its texture lists.
fn lit(faces: [String; 6], state: &BlockState) -> [String; 6] {
    let on = short_name(state.name).starts_with("powered_") || state.property("output_lit_bit") == Some("1") || state.property("open_bit") == Some("1");
    faces.map(|f| match f.as_str() {
        "repeater_up" | "comparator_up" | "barrel_top" if on => format!("{f}#1"),
        _ => f,
    })
}

fn build_block(state: &BlockState, faces: Option<[String; 6]>, textures: &mut Textures) -> RenderBlock {
    let name = short_name(state.name);
    let model = model::classify(state).map(Arc::new);
    let shape = if model.is_some() { Shape::None } else { shape::classify(state) };
    let resolved = match faces {
        Some(f) if shape != Shape::None => f.map(|t| textures.resolve(&t)),
        _ => [Resolved::MISSING; 6],
    };
    let fluid = match () {
        _ if state.is_water() => Fluid::Water,
        _ if state.is_lava() => Fluid::Lava,
        _ => Fluid::None,
    };
    let translucent = fluid == Fluid::Water || TRANSLUCENT.iter().any(|t| name.contains(t)) || matches!(name, "ice" | "portal");
    let cutout_cube = CUTOUT_CUBES.iter().any(|c| name.contains(c));
    let layer = match shape {
        Shape::None => Layer::Invisible,
        _ if translucent => Layer::Translucent,
        _ => Layer::Solid,
    };
    let material = resolved.map(|r| match () {
        _ if r.overlay => Material::Overlay,
        _ if layer == Layer::Translucent => Material::Blend,
        _ if shape == Shape::Cube && !cutout_cube => Material::Opaque,
        _ if fluid == Fluid::Lava || r.alpha == Alpha::Opaque => Material::Opaque,
        _ => Material::Cutout,
    });
    let occludes = shape == Shape::Cube && layer == Layer::Solid && material.iter().all(|m| matches!(m, Material::Opaque | Material::Overlay));
    RenderBlock {
        shape,
        layer,
        textures: resolved.map(|r| r.layer),
        tint: tint::faces(state),
        material,
        turns: facing::turns(state),
        random: None,
        offset: None,
        occludes,
        shades: occludes,
        cull_same: !name.ends_with("leaves"),
        fluid,
        fluid_height: (state.fluid_height() * 16.0).round() as u8,
        fluid_rules: FluidRules::of(state),
        model,
        cull: None,
        // Bedrock's own, until a Java bake replaces them.
        light: LightFacts {
            emission: state.light_emission,
            dampening: state.light_filter,
            solid_render: occludes,
            full_collision: state.is_full_cube(),
            emissive: false,
            dark: occludes,
            ambient_occlusion: state.light_emission == 0,
            shape: 0,
        },
    }
}

/// A state the layout draws: as a cube the mesher can merge when its faces are a full block's, else as its faces.
fn laid_block(state: &BlockState, laid: layout::Laid, textures: &mut Textures) -> RenderBlock {
    use layout::element::{DIRS, Dir};
    let layer = match laid.layer.as_str() {
        _ if laid.faces.is_empty() => Layer::Invisible,
        "invisible" => Layer::Invisible,
        "blend" => Layer::Translucent,
        _ => Layer::Solid,
    };
    let faces: Vec<ModelFace> = laid
        .faces
        .iter()
        .map(|f| {
            let r = textures.resolve_path(&f.texture);
            let material = match () {
                _ if r.overlay => Material::Overlay,
                _ if layer == Layer::Translucent => Material::Blend,
                _ if laid.layer == "cutout" => Material::Cutout,
                _ => Material::Opaque,
            };
            ModelFace {
                corners: [f.corners[0], f.corners[1], f.corners[3]],
                uv: [f.uv[0], f.uv[1], f.uv[3]],
                texture: r.layer,
                tint: if f.tint || r.overlay { laid.tint } else { Tint::None },
                material,
                shade: f.shade.map(Dir::face),
                ambient_occlusion: f.ao && f.shade.is_some(),
                cull: f.cull.map(Dir::face),
            }
        })
        .collect();
    // A full block's six faces, each its side's and lying as a cube face can, draw as a cube.
    let side_of = |dir: Dir| laid.faces.iter().position(|f| f.cull == Some(dir) && f.shade == Some(dir) && covers(f, dir));
    let cube = (layer != Layer::Invisible && laid.faces.len() == 6)
        .then(|| DIRS.map(|d| side_of(d).and_then(|i| Some((i, cube_turn(&laid.faces[i], d)?)))))
        .filter(|sides| sides.iter().all(Option::is_some));
    let mut block = RenderBlock {
        shape: Shape::None,
        layer,
        textures: [0; 6],
        tint: [Tint::None; 6],
        material: [Material::Opaque; 6],
        turns: [0; 6],
        random: None,
        offset: None,
        occludes: false,
        shades: false,
        cull_same: !short_name(state.name).ends_with("leaves"),
        fluid: Fluid::None,
        fluid_height: (state.fluid_height() * 16.0).round() as u8,
        fluid_rules: FluidRules::of(state),
        model: None,
        cull: None,
        light: LightFacts::default(),
    };
    if let Some((image, tinted)) = &laid.cross {
        let r = textures.resolve_path(image);
        (block.shape, block.textures, block.material) = (Shape::Cross, [r.layer; 6], [Material::Cutout; 6]);
        block.tint = [if *tinted { laid.tint } else { Tint::None }; 6];
        block.light = LightFacts { emission: state.light_emission, dampening: state.light_filter, ambient_occlusion: state.light_emission == 0, ..LightFacts::default() };
        return block;
    }
    match cube {
        Some(sides) => {
            for (dir, side) in DIRS.iter().zip(sides) {
                let (i, turn) = side.expect("every side");
                let at = usize::from(dir.face());
                (block.textures[at], block.tint[at], block.material[at], block.turns[at]) = (faces[i].texture, faces[i].tint, faces[i].material, turn);
            }
            block.shape = Shape::Cube;
        }
        None if layer != Layer::Invisible => block.shape = Shape::Model(faces.into()),
        None => {}
    }
    block.occludes = block.shape == Shape::Cube && layer == Layer::Solid && block.material.iter().all(|m| matches!(m, Material::Opaque | Material::Overlay));
    block.shades = block.occludes;
    block.light = LightFacts {
        emission: state.light_emission,
        dampening: state.light_filter,
        solid_render: block.occludes,
        full_collision: state.is_full_cube(),
        emissive: false,
        dark: block.occludes,
        ambient_occlusion: state.light_emission == 0,
        shape: 0,
    };
    block
}

/// The face fills its side of the block.
fn covers(f: &layout::element::Baked, dir: layout::element::Dir) -> bool {
    let plane = if matches!(dir.face(), 0 | 2 | 4) { 16.0 } else { 0.0 };
    let on_corner = |v: f32| v.abs() < 1e-3 || (v - 16.0).abs() < 1e-3;
    f.corners.iter().all(|p| (p[dir.axis()] - plane).abs() < 1e-3 && p.iter().all(|v| on_corner(*v)))
}

/// The turn ([`crate::mesh::quad::turned`]) that lays a cube face's texture where the baked face has it.
fn cube_turn(f: &layout::element::Baked, dir: layout::element::Dir) -> Option<u8> {
    use layout::element::Dir;
    // Where a point of the side reads the texture when it lies unturned.
    let project = |[x, y, z]: [f32; 3]| match dir {
        Dir::Down => [x, 16.0 - z],
        Dir::Up => [x, z],
        Dir::North => [16.0 - x, 16.0 - y],
        Dir::South => [x, 16.0 - y],
        Dir::West => [z, 16.0 - y],
        Dir::East => [16.0 - z, 16.0 - y],
    };
    (0..8).find(|turn| {
        f.corners.iter().zip(&f.uv).all(|(p, uv)| {
            let [u, v] = crate::mesh::quad::turned(*turn, project(*p));
            (u - uv[0]).abs() < 1e-3 && (v - uv[1]).abs() < 1e-3
        })
    })
}

#[derive(Clone, Copy)]
struct Resolved {
    layer: u16,
    alpha: Alpha,
    overlay: bool,
}

impl Resolved {
    const MISSING: Resolved = Resolved { layer: 0, alpha: Alpha::Opaque, overlay: false };
}

/// Loads each distinct image once into the texture-array layer list.
struct Textures<'a> {
    pack: &'a Pack,
    atlas: Atlas,
    by_name: FxHashMap<String, Resolved>,
    missing: Vec<String>,
}

impl<'a> Textures<'a> {
    fn new(pack: &'a Pack) -> Self {
        let atlas = Atlas { layers: vec![Texture::missing()], animations: Vec::new() };
        Textures { pack, atlas, by_name: FxHashMap::default(), missing: Vec::new() }
    }

    fn resolve(&mut self, texture_name: &str) -> Resolved {
        if let Some(r) = self.by_name.get(texture_name) {
            return *r;
        }
        let r = self.load(texture_name).unwrap_or_else(|| {
            self.missing.push(texture_name.to_owned());
            Resolved::MISSING
        });
        self.by_name.insert(texture_name.to_owned(), r);
        r
    }

    /// An image by its path in the pack (`textures/blocks/stone`), animated as the pack's flipbooks say.
    fn resolve_path(&mut self, path: &str) -> Resolved {
        let key = format!("path:{path}");
        if let Some(r) = self.by_name.get(&key) {
            return *r;
        }
        let r = self.load_path(path).unwrap_or_else(|| {
            self.missing.push(path.to_owned());
            Resolved::MISSING
        });
        self.by_name.insert(key, r);
        r
    }

    fn load_path(&mut self, path: &str) -> Option<Resolved> {
        let file = self.pack.image_file(path)?;
        // The terrain texture whose image it is: its flipbook and whether it is drawn as quarters.
        let entry = self.pack.terrain_entries().find_map(|(name, _)| self.pack.texture(name).filter(|t| t.path == path).map(|t| (name.clone(), t)));
        let quad = entry.as_ref().is_some_and(|(_, t)| t.quad);
        // An image some terrain texture lists with an overlay colour keeps its tint mask in its alpha.
        let overlay = self.pack.terrain_entries().any(|(_, e)| {
            let list = e.get("textures").map(|t| t.as_array().cloned().unwrap_or_else(|| vec![t.clone()])).unwrap_or_default();
            list.iter().any(|t| t.get("path").and_then(serde_json::Value::as_str) == Some(path) && t.get("overlay_color").is_some())
        });
        let layer = self.atlas.layers.len() as u16;
        let warn = |e: &crate::Error| tracing::warn!(%e, "texture");
        let image = match entry.as_ref().and_then(|(name, _)| self.pack.flipbook(name)) {
            Some(book) => {
                let strip = Texture::load_frames(&file, quad).inspect_err(warn).ok()?;
                let still = strip.first()?.clone();
                let animation = Animation::new(layer, strip, book);
                let first = animation.as_ref().map_or(still, |a| a.at(0));
                self.atlas.animations.extend(animation);
                first
            }
            None => Texture::load(&file, quad).inspect_err(warn).ok()?,
        };
        let r = Resolved { layer, alpha: image.alpha(), overlay };
        self.atlas.layers.push(image);
        Some(r)
    }

    /// The image is grey on average, which a tint colours.
    fn is_grey(&mut self, path: &str) -> bool {
        let r = self.resolve_path(path);
        if r.layer == 0 {
            return false;
        }
        let pixels = self.atlas.layers[usize::from(r.layer)].rgba.as_chunks::<4>().0;
        let (sum, n) = pixels.iter().filter(|p| p[3] >= 16).fold((0.0f32, 0u32), |(sum, n), p| {
            let (max, min) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            (sum + if max == 0 { 0.0 } else { f32::from(max - min) / f32::from(max) }, n + 1)
        });
        n > 0 && sum / (n as f32) < 0.12
    }

    fn load(&mut self, texture_name: &str) -> Option<Resolved> {
        let tex = self.pack.texture(texture_name)?;
        let file = self.pack.image_file(&tex.path)?;
        let layer = self.atlas.layers.len() as u16;
        let warn = |e: &crate::Error| tracing::warn!(%e, "texture");
        let image = match self.pack.flipbook(texture_name) {
            Some(book) => {
                let strip = Texture::load_frames(&file, tex.quad).inspect_err(warn).ok()?;
                let still = strip.first()?.clone();
                let animation = Animation::new(layer, strip, book);
                let first = animation.as_ref().map_or(still, |a| a.at(0));
                self.atlas.animations.extend(animation);
                first
            }
            None => Texture::load(&file, tex.quad).inspect_err(warn).ok()?,
        };
        let r = Resolved { layer, alpha: image.alpha(), overlay: tex.overlay };
        self.atlas.layers.push(image);
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_powered_repeater_or_an_open_barrel_takes_its_lit_image() {
        let registry = BlockRegistry::vanilla();
        let faces = |name: &str, props: &str, texture: &str| {
            let state = registry.get(registry.find(name, props).unwrap()).unwrap();
            lit(std::array::from_fn(|_| texture.to_owned()), state)[0].clone()
        };
        let repeater = registry.states_of("minecraft:powered_repeater").next().unwrap().1.properties;
        assert_eq!(faces("minecraft:powered_repeater", repeater, "repeater_up"), "repeater_up#1");
        let repeater = registry.states_of("minecraft:unpowered_repeater").next().unwrap().1.properties;
        assert_eq!(faces("minecraft:unpowered_repeater", repeater, "repeater_up"), "repeater_up");
        assert_eq!(faces("minecraft:barrel", "facing_direction=1,open_bit=1", "barrel_top"), "barrel_top#1");
        assert_eq!(faces("minecraft:barrel", "facing_direction=1,open_bit=0", "barrel_top"), "barrel_top");
        assert_eq!(faces("minecraft:barrel", "facing_direction=1,open_bit=1", "barrel_side"), "barrel_side");
    }
}
