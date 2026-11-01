//! The loaded sections' block models ([`crate::blocks::model`]) as entity instances.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{DVec3, EulerRot, IVec3, Mat3, Quat, Vec3};
use rustc_hash::FxHashMap;

use crate::banner::{self, Banner};
use crate::blocks::model::{BlockData, BlockModel, Kind};
use crate::entity::{BonePose, EntityInstance, EntityModels, Layer, Pose, Skin};
use crate::sign_text::{self, SignTextMap};
use crate::workers::SectionKey;

/// Block entity data by block position.
pub type BlockDataMap = HashMap<[i32; 3], BlockData>;

/// A section's block models by position within the section.
pub type SectionModels = Vec<([u8; 3], Arc<BlockModel>)>;

/// Ticks a chest's lid takes to open or shut.
const LID_TICKS: f64 = 10.0;

/// A chest's lid: whether it is opening, and how far open it is (0 shut, 1 open).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Lid {
    open: bool,
    openness: f64,
}

#[derive(Default)]
pub struct BlockModels {
    sections: FxHashMap<SectionKey, SectionModels>,
    data: Arc<BlockDataMap>,
    models: Arc<EntityModels>,
    instances: Vec<EntityInstance>,
    text: Arc<SignTextMap>,
    signs: Vec<sign_text::Placed>,
    /// Each distinct banner's composed texture in the models' pack; `None` when it has no base image.
    banners: HashMap<Arc<Banner>, Option<Arc<Skin>>>,
    /// The banners among `instances`, each with its place's phase in ticks (see [`sway`]).
    swaying: Vec<(usize, i32)>,
    /// The chests' lids that are open or shutting, by block position.
    lids: FxHashMap<[i32; 3], Lid>,
    /// The chests among `instances`, with their block and a double chest's other half.
    lidded: Vec<(usize, [i32; 3], Option<[i32; 3]>)>,
    /// The shulker boxes among `instances`, with their block and facing.
    shulkers: Vec<(usize, [i32; 3], u8)>,
    /// The ticks of the last [`Self::near`], which the lids move from.
    last_ticks: Option<f64>,
    stale: bool,
}

impl BlockModels {
    /// Replaces a section's models; an empty list forgets the section.
    pub fn set_section(&mut self, key: SectionKey, models: SectionModels) {
        self.stale |= match models.is_empty() {
            true => self.sections.remove(&key).is_some(),
            false => {
                self.sections.insert(key, models);
                true
            }
        };
    }

    pub fn clear(&mut self) {
        self.sections.clear();
        self.stale = true;
    }

    pub fn set_data(&mut self, data: Arc<BlockDataMap>) {
        self.data = data;
        self.stale = true;
    }

    pub fn set_models(&mut self, models: Arc<EntityModels>) {
        self.models = models;
        self.banners.clear();
        self.stale = true;
    }

    pub fn set_sign_text(&mut self, text: Arc<SignTextMap>) {
        self.text = text;
        self.stale = true;
    }

    /// The chest at `pos` opened (anyone has it open) or shut, as the server's block event says.
    pub fn set_lid(&mut self, pos: [i32; 3], open: bool) {
        self.lids.entry(pos).or_insert(Lid { open, openness: 0.0 }).open = open;
    }

    /// The loaded signs' text, as of the last [`Self::near`].
    pub fn sign_text(&self) -> &[sign_text::Placed] {
        &self.signs
    }

    /// Instances within `reach` blocks of `camera`, the banners swaying as at `ticks`.
    pub fn near(&mut self, camera: DVec3, reach: f64, ticks: f64) -> impl Iterator<Item = &EntityInstance> {
        if std::mem::take(&mut self.stale) {
            self.rebuild();
        }
        for &(index, phase) in &self.swaying {
            self.instances[index].pose.0[0].rotation[0] = sway(phase, ticks);
        }
        self.move_lids(ticks);
        self.instances.iter().filter(move |e| e.position.distance_squared(camera) < reach * reach)
    }

    /// Opens and shuts the lids by the ticks since the last frame; a lid turns open eased as `1 - (1 - t)^3`.
    fn move_lids(&mut self, ticks: f64) {
        let step = (ticks - self.last_ticks.unwrap_or(ticks)).clamp(0.0, LID_TICKS) / LID_TICKS;
        self.last_ticks = Some(ticks);
        for lid in self.lids.values_mut() {
            lid.openness = (lid.openness + if lid.open { step } else { -step }).clamp(0.0, 1.0);
        }
        let openness = |pos: &[i32; 3]| self.lids.get(pos).map_or(0.0, |lid| lid.openness);
        for &(index, pos, other) in &self.lidded {
            let open = openness(&pos).max(other.as_ref().map_or(0.0, openness));
            self.instances[index].pose.turn("lid", [lid_angle(open), 0.0, 0.0]);
        }
        for &(index, pos, facing) in &self.shulkers {
            self.instances[index].pose = shulker_pose(facing, openness(&pos));
        }
        self.lids.retain(|_, lid| lid.open || lid.openness > 0.0);
    }

    fn rebuild(&mut self) {
        let mut layers: HashMap<(&str, String), Option<Arc<[Layer]>>> = HashMap::new();
        let mut banners = std::mem::take(&mut self.banners);
        let mut flag = |banner: Arc<Banner>| {
            let compose = |b: &Arc<Banner>| {
                let image = banner::compose(&self.models.root, b)?;
                Some(Arc::new(Skin { width: image.width(), height: image.height(), rgba: image.into_raw(), mesh: None }))
            };
            banners.entry(banner).or_insert_with_key(compose).clone()
        };
        self.instances.clear();
        self.signs.clear();
        self.swaying.clear();
        self.lidded.clear();
        self.shulkers.clear();
        for (&(cx, sy, cz), models) in &self.sections {
            for (local, model) in models {
                let pos = IVec3::new(cx, sy, cz) * 16 + IVec3::from(local.map(i32::from));
                if let Some((text, faces)) = self.text.get(&pos.to_array()).zip(sign_text::transforms(model)) {
                    self.signs.push(sign_text::Placed { block: pos, faces, text: text.clone() });
                }
                let Some(placed) = model.place(pos, self.data.get(&pos.to_array())) else { continue };
                let look = layers.entry((placed.geometry, placed.texture)).or_insert_with_key(|(geometry, texture)| self.models.block_layers(geometry, texture));
                let Some(layers) = look.clone() else { continue };
                let skin = placed.banner.and_then(&mut flag);
                let mut pose = Pose::default();
                if placed.geometry.contains("banner") {
                    self.swaying.push((self.instances.len(), pos.x * 7 + pos.y * 9 + pos.z * 13));
                    pose.0.push(BonePose { bone: "flag".into(), rotation: [0.0; 3], position: [0.0; 3], scale: [1.0; 3] });
                }
                let instance = EntityInstance { layers, skin, position: placed.position, yaw: placed.yaw, scale: 1.0, pose, frame: None, hurt: false, white: 0.0, glint: None };
                let with = placed.with.and_then(|(geometry, texture)| self.models.block_layers(geometry, texture));
                self.instances.extend(with.map(|layers| EntityInstance { layers, skin: None, ..instance.clone() }));
                match model.kind {
                    Kind::Chest => {
                        let other = self.data.get(&pos.to_array()).and_then(|d| d.pair).map(|([x, z], _)| [x, pos.y, z]);
                        self.lidded.push((self.instances.len(), pos.to_array(), other));
                    }
                    Kind::ShulkerBox => {
                        let facing = self.data.get(&pos.to_array()).and_then(|d| d.facing).unwrap_or(1);
                        let open = self.lids.get(&pos.to_array()).map_or(0.0, |lid| lid.openness);
                        self.shulkers.push((self.instances.len(), pos.to_array(), facing));
                        self.instances.push(EntityInstance { pose: shulker_pose(facing, open), ..instance });
                        continue;
                    }
                    _ => {}
                }
                self.instances.push(instance);
            }
        }
        self.banners = banners;
    }
}

/// Degrees the lid bone turns about x at `openness` (0..1): a quarter turn, eased as `1 - (1 - t)^3`.
fn lid_angle(openness: f64) -> f32 {
    (-90.0 * (1.0 - (1.0 - openness).powi(3))) as f32
}

/// A shulker box's pose: its shell turned about the block's centre so its lid faces `facing` (0 down, 1 up, 2 north,
/// 3 south, 4 west, 5 east), the lid risen half a block and turned three quarters round at `openness` (0..1, eased as
/// `1 - (1 - t)^3`), and the head not drawn.
pub(crate) fn shulker_pose(facing: u8, openness: f64) -> Pose {
    use std::f32::consts::FRAC_PI_2;
    let turn = match facing {
        0 => Mat3::from_rotation_x(2.0 * FRAC_PI_2),
        2 => Mat3::from_rotation_x(-FRAC_PI_2),
        3 => Mat3::from_rotation_x(FRAC_PI_2),
        4 => Mat3::from_rotation_z(FRAC_PI_2),
        5 => Mat3::from_rotation_z(-FRAC_PI_2),
        _ => Mat3::IDENTITY,
    };
    let eased = (1.0 - (1.0 - openness).powi(3)) as f32;
    let centre = Vec3::new(0.0, 8.0, 0.0);
    // A bone at the origin turned by `r` about the box's centre and moved by `lift`, as the pose's degrees and pixels.
    let bone = |name: &str, r: Mat3, lift: f32| {
        let (z, y, x) = Quat::from_mat3(&r).to_euler(EulerRot::ZYX);
        let position = centre - r * centre + Vec3::new(0.0, lift, 0.0);
        BonePose { bone: name.into(), rotation: [-x.to_degrees(), y.to_degrees(), -z.to_degrees()], position: position.to_array(), scale: [1.0; 3] }
    };
    let spin = Mat3::from_rotation_y((270.0 * eased).to_radians());
    let head = BonePose { bone: "head".into(), rotation: [0.0; 3], position: [0.0; 3], scale: [0.0; 3] };
    // The lid and the head hang from the base, so they turn with it.
    Pose::bones(vec![bone("base", turn, 0.0), bone("lid", spin, 8.0 * eased), head])
}

/// Degrees a banner's flag swings from its rest tilt: Java's `BannerRenderer`, a 100-tick cycle
/// of ±1.8° offset by the block's place.
fn sway(phase: i32, ticks: f64) -> f32 {
    let cycle = (f64::from(phase) + ticks).rem_euclid(100.0) / 100.0;
    (1.8 * (std::f64::consts::TAU * cycle).cos()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bare() -> EntityInstance {
        EntityInstance { layers: Arc::from([]), skin: None, position: DVec3::ZERO, yaw: 0.0, scale: 1.0, pose: Pose::default(), frame: None, hurt: false, white: 0.0, glint: None }
    }

    /// A lid opens over 10 ticks, eased, and a double chest opens when either half is open; shut, it is forgotten.
    #[test]
    fn a_chest_lid_opens_and_shuts_over_ten_ticks() {
        let mut models = BlockModels::default();
        models.instances = vec![bare(), bare()];
        models.lidded = vec![(0, [1, 64, 1], None), (1, [5, 64, 1], Some([6, 64, 1]))];
        let angle = |m: &BlockModels, i: usize| m.instances[i].pose.get("lid").map_or(0.0, |b| b.rotation[0]);
        models.set_lid([1, 64, 1], true);
        models.set_lid([6, 64, 1], true);
        models.move_lids(0.0);
        assert_eq!((angle(&models, 0), angle(&models, 1)), (0.0, 0.0));
        models.move_lids(5.0);
        assert!((angle(&models, 0) - lid_angle(0.5)).abs() < 1e-5 && angle(&models, 0) < -45.0);
        models.move_lids(10.0);
        assert_eq!((angle(&models, 0), angle(&models, 1)), (-90.0, -90.0));
        models.set_lid([1, 64, 1], false);
        models.move_lids(20.0);
        assert_eq!(angle(&models, 0), 0.0);
        assert!(!models.lids.contains_key(&[1, 64, 1]) && models.lids.contains_key(&[6, 64, 1]));
    }

    /// A shulker box's shell turns about the block's centre to face its `facing`, and its lid rises half a block open.
    #[test]
    fn a_shulker_box_faces_its_facing_and_its_lid_rises() {
        let source = r#"{"format_version": "1.12.0", "minecraft:geometry": [{"description": {"identifier": "geometry.shulker.v1.8", "texture_width": 64, "texture_height": 64},
            "bones": [{"name": "lid", "parent": "base", "pivot": [0, 0, 0], "cubes": [{"origin": [-8, 4, -8], "size": [16, 12, 16], "uv": [0, 0]}]},
                      {"name": "base", "pivot": [0, 0, 0], "cubes": [{"origin": [-8, 0, -8], "size": [16, 8, 16], "uv": [0, 28]}]},
                      {"name": "head", "parent": "base", "pivot": [0, 12, 0], "cubes": [{"origin": [-3, 6, -3], "size": [6, 6, 6], "uv": [0, 52]}]}]}]}"#;
        let geometry = crate::entity::geometry::parse(source);
        let mesh = crate::entity::bake::bake(&geometry["geometry.shulker.v1.8"]);
        let bone = |name: &str| mesh.bones.iter().position(|b| b == name).unwrap();
        let at = |facing, open, name, p: [f32; 3]| mesh.skin(&shulker_pose(facing, open))[bone(name)].transform_point3(Vec3::from(p) / 16.0) * 16.0;
        let near = |a: Vec3, b: [f32; 3]| (a - Vec3::from(b)).length() < 1e-3;
        assert!(near(at(1, 0.0, "lid", [0.0, 16.0, 0.0]), [0.0, 16.0, 0.0]));
        assert!(near(at(1, 1.0, "lid", [0.0, 16.0, 0.0]), [0.0, 24.0, 0.0]));
        assert!(near(at(0, 0.0, "base", [0.0, 0.0, 0.0]), [0.0, 16.0, 0.0]));
        // Facing down, the shut lid's top is at the floor.
        assert!(near(at(0, 0.0, "lid", [0.0, 16.0, 0.0]), [0.0, 0.0, 0.0]));
        assert!(near(at(2, 0.0, "lid", [0.0, 16.0, 0.0]), [0.0, 8.0, -8.0]));
        assert!(near(at(5, 1.0, "lid", [0.0, 16.0, 0.0]), [16.0, 8.0, 0.0]));
        assert!(near(at(1, 0.0, "head", [0.0, 12.0, 0.0]), [0.0, 12.0, 0.0]) && near(at(1, 0.0, "head", [3.0, 6.0, 3.0]), [0.0, 12.0, 0.0]));
    }

    #[test]
    fn a_banner_sways_over_a_hundred_ticks_out_of_step_with_its_neighbour() {
        assert!((sway(0, 0.0) - 1.8).abs() < 1e-5 && (sway(0, 50.0) + 1.8).abs() < 1e-5 && (sway(0, 100.0) - 1.8).abs() < 1e-5);
        assert!((sway(7, 43.0) + 1.8).abs() < 1e-5 && (sway(-7, 7.0) - 1.8).abs() < 1e-5);
    }
}
