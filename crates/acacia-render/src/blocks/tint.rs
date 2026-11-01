//! Biome-tinted blocks. Which blocks take the grass/foliage/water colour is hard-coded in vanilla.

use acacia_world::BlockState;

use crate::biome::BiomeTint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Tint {
    #[default]
    None,
    Grass,
    Foliage,
    DryFoliage,
    Water,
    /// Birch and spruce leaves ignore the biome.
    Birch,
    Spruce,
    /// One sRGB colour everywhere (lily pads, stems, redstone wire).
    Fixed([u8; 3]),
}

const GRASS: &[&str] = &["short_grass", "tall_grass", "fern", "large_fern", "tallgrass", "double_plant", "reeds", "sugar_cane", "bush"];
const UNTINTED_LEAVES: &[&str] = &["cherry", "azalea", "pale_oak"];

impl Tint {
    /// sRGB multiplier, `None` for untinted faces. Grass can also depend on the column
    /// ([`BiomeTint::grass_at`]).
    pub fn color(self, biome: &BiomeTint) -> Option<[u8; 3]> {
        match self {
            Tint::None => None,
            Tint::Grass => Some(biome.grass),
            Tint::Foliage => Some(biome.foliage),
            Tint::DryFoliage => Some(biome.dry_foliage),
            Tint::Water => Some(biome.water),
            Tint::Birch => Some([0x80, 0xA7, 0x55]),
            Tint::Spruce => Some([0x61, 0x99, 0x61]),
            Tint::Fixed(color) => Some(color),
        }
    }

    /// What the shader needs to know: 0 untinted, 1 tinted, 3 water (biome opacity).
    pub fn shader_kind(self) -> u32 {
        match self {
            Tint::None => 0,
            Tint::Water => 3,
            _ => 1,
        }
    }
}

/// Tint for each face in [`crate::assets::FACE_NAMES`] order.
pub fn faces(state: &BlockState) -> [Tint; 6] {
    let all = |t| [t; 6];
    let name = state.name.strip_prefix("minecraft:").unwrap_or(state.name);
    match name {
        "water" | "flowing_water" => all(Tint::Water),
        "redstone_wire" => all(Tint::Fixed(redstone(state.property("redstone_signal").and_then(|p| p.parse().ok()).unwrap_or(0)))),
        // Sides only tint where their overlay alpha says (see Material::Overlay); the bottom is dirt.
        "grass_block" | "grass" => [Tint::Grass, Tint::Grass, Tint::Grass, Tint::None, Tint::Grass, Tint::Grass],
        n if GRASS.contains(&n) => all(Tint::Grass),
        "vine" => all(Tint::Foliage),
        "birch_leaves" => all(Tint::Birch),
        "spruce_leaves" => all(Tint::Spruce),
        n if n.ends_with("leaves") && !UNTINTED_LEAVES.iter().any(|u| n.contains(u)) => all(Tint::Foliage),
        _ => all(Tint::None),
    }
}

/// Redstone dust's colour at a signal strength.
pub fn redstone(power: u8) -> [u8; 3] {
    let f = f32::from(power.min(15)) / 15.0;
    let red = f * 0.6 + if power > 0 { 0.4 } else { 0.3 };
    let green = (f * f * 0.7 - 0.5).clamp(0.0, 1.0);
    let blue = (f * f * 0.6 - 0.7).clamp(0.0, 1.0);
    [red, green, blue].map(|c| (c * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use acacia_world::BlockRegistry;

    use super::*;

    #[test]
    fn redstone_dust_is_tinted_by_its_signal() {
        let registry = BlockRegistry::vanilla();
        let dust = |signal: &str| faces(registry.get(registry.find("minecraft:redstone_wire", &format!("redstone_signal={signal}")).unwrap()).unwrap())[2];
        assert_eq!(dust("0"), Tint::Fixed(redstone(0)));
        assert_eq!(dust("15"), Tint::Fixed(redstone(15)));
        assert_eq!(redstone(15)[0], 255);
        assert_ne!(redstone(0), redstone(1));
    }
}
