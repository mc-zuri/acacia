//! Rails, which the pack gives images and no shape: a sheet a pixel over the floor, or a slope up to
//! the next block, turned the way `rail_direction` runs.

use std::sync::Arc;

use super::shape::ModelFace;
use super::{Material, Tint};

/// The image a rail shows: the curved one on a curve, the powered one when powered.
pub(super) fn texture(name: &str, direction: u8, powered: bool) -> &'static str {
    match (name, powered) {
        ("golden_rail", false) => "rail_golden",
        ("golden_rail", true) => "rail_golden_powered",
        ("detector_rail", false) => "rail_detector",
        ("detector_rail", true) => "rail_detector_powered",
        ("activator_rail", false) => "rail_activator",
        ("activator_rail", true) => "rail_activator_powered",
        _ if direction >= 6 => "rail_normal_turned",
        _ => "rail_normal",
    }
}

/// `direction` is `rail_direction`: 0 north-south, 1 east-west, 2..=5 rising east, west, north, south,
/// 6..=9 curving south-east, south-west, north-west, north-east. The image runs north-south and
/// its curve joins south and east.
pub(super) fn faces(direction: u8, texture: u16) -> Arc<[ModelFace]> {
    let (rises, turns) = match direction {
        1 => (false, 1),
        2 => (true, 1),
        3 => (true, 3),
        4 => (true, 0),
        5 => (true, 2),
        6..=9 => (false, direction - 6),
        _ => (false, 0),
    };
    // Its north edge is a block higher on a slope.
    let north = if rises { 17.0 } else { 1.0 };
    let up = [[0.0, 1.0, 16.0], [16.0, 1.0, 16.0], [0.0, north, 0.0]];
    let down = [[0.0, north, 0.0], [16.0, north, 0.0], [0.0, 1.0, 16.0]];
    // Corner 0 at the image's bottom left.
    let sheet = |corners: [[f32; 3]; 3], uv| ModelFace {
        corners: corners.map(|c| turned(c, turns)),
        uv,
        texture,
        tint: Tint::None,
        material: Material::Cutout,
        shade: None,
        ambient_occlusion: false,
        cull: None,
    };
    Arc::new([sheet(up, [[0.0, 16.0], [16.0, 16.0], [0.0, 0.0]]), sheet(down, [[0.0, 0.0], [16.0, 0.0], [0.0, 16.0]])])
}

/// A point turned clockwise seen from above, a quarter at a time, about the block's middle.
fn turned([x, y, z]: [f32; 3], turns: u8) -> [f32; 3] {
    (0..turns).fold([x, y, z], |[x, y, z], _| [16.0 - z, y, x])
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    fn normal(f: &ModelFace) -> Vec3 {
        let [c0, c1, c3] = f.corners.map(Vec3::from);
        (c1 - c0).cross(c3 - c0).normalize()
    }

    #[test]
    fn a_rail_runs_and_rises_the_way_its_direction_says() {
        // The image's top edge (v 0) is where the rail leads: north when straight, east turned.
        let top = |direction| faces(direction, 1)[0].corners[2];
        assert_eq!(top(0), [0.0, 1.0, 0.0]);
        assert_eq!(top(1), [16.0, 1.0, 0.0]);
        // Rising east, the east edge is a block up; rising south, the south edge.
        let high = |direction: u8| faces(direction, 1)[0].corners.iter().filter(|c| c[1] == 17.0).map(|c| [c[0], c[2]]).collect::<Vec<_>>();
        assert!(high(2).iter().all(|c| c[0] == 16.0) && high(3).iter().all(|c| c[0] == 0.0));
        assert!(high(4).iter().all(|c| c[1] == 0.0) && high(5).iter().all(|c| c[1] == 16.0));
        // The top sheet faces up, the bottom one down, whichever way it is turned.
        for direction in 0..10 {
            let [top, bottom] = [0, 1].map(|i| normal(&faces(direction, 1)[i]));
            assert!(top.y > 0.5 && bottom.y < -0.5, "{direction}: {top} {bottom}");
        }
        assert_eq!(texture("rail", 7, false), "rail_normal_turned");
        assert_eq!(texture("golden_rail", 0, true), "rail_golden_powered");
    }
}

