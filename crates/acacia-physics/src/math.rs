//! Bit-exact float routines: mgl32 vector helpers and Minecraft's sine table as Linux BDS and the client build it.

use std::sync::OnceLock;

pub type Vec3 = [f32; 3];
pub type BlockPos = [i32; 3];

pub(crate) const PI32: f32 = std::f32::consts::PI;

static BDS_TABLE: OnceLock<Box<[f32]>> = OnceLock::new();
static CLIENT_TABLE: OnceLock<Box<[f32]>> = OnceLock::new();

/// Whose float sine and cosine the simulation takes: the platforms' `sinf`/`cosf` differ by an ulp here and there,
/// which an off-axis move or sprint jump shows, and each builds Minecraft's sine table with its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trig {
    /// Linux BDS: glibc's routines (`sinf.rs`). Its table was dumped from a live BDS 1.26.52.3 and matched in all
    /// 65536 entries; strict BDS corrects a position an ulp off, so a bot on it moves by these.
    #[default]
    LinuxBds,
    /// The vanilla Windows client from 1.26.20: AMD win-libm's FMA3 routines (`client_sincos.rs`), whose table
    /// differs from glibc's in 872 entries, and the sprint jump's sine read at the index of the degrees
    /// (the client's own).
    Client,
}

/// Whose rules the movement follows where the vanilla client and strict Linux BDS differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rules {
    /// Predict what strict Linux BDS computes, which corrects a position an ulp off: where the bot plays.
    #[default]
    LinuxBds,
    /// Do as the vanilla Windows client does (1.26.20 and later), to reproduce its recordings.
    Client,
}

impl Rules {
    /// Whose sine and cosine.
    pub fn trig(self) -> Trig {
        match self {
            Rules::LinuxBds => Trig::LinuxBds,
            Rules::Client => Trig::Client,
        }
    }
}

impl Trig {
    pub fn sinf(self, x: f32) -> f32 {
        match self {
            Trig::LinuxBds => crate::sinf::sinf(x),
            Trig::Client => crate::client_sincos::sinf(x),
        }
    }

    pub fn cosf(self, x: f32) -> f32 {
        match self {
            Trig::LinuxBds => crate::sinf::cosf(x),
            Trig::Client => crate::client_sincos::cosf(x),
        }
    }

    /// Minecraft's sine table, `sinf(i / 10430.378f)` for the 65536 steps of a turn.
    fn table(self) -> &'static [f32] {
        let cell = match self {
            Trig::LinuxBds => &BDS_TABLE,
            Trig::Client => &CLIENT_TABLE,
        };
        cell.get_or_init(|| (0..65536).map(|i| self.sinf(i as f32 / 10430.378)).collect())
    }

    /// The table's entry `index`, wrapped to the turn.
    pub fn table_entry(self, index: i32) -> f32 {
        // Truncated through a signed 32-bit integer, then wrapped to 16 bits.
        self.table()[(index as u16) as usize]
    }

    /// The table sine of an angle in radians.
    pub fn table_sin(self, v: f32) -> f32 {
        self.table_entry((v * 10430.378) as i32)
    }

    /// The table cosine of an angle in radians: the quarter turn is added before the index is truncated.
    pub fn table_cos(self, v: f32) -> f32 {
        self.table_entry((v * 10430.378 + 16384.0) as i32)
    }
}

/// BDS's wrap of a received yaw, in its f32 order: the `+ 180` rounds onto a grid two ulps coarse near ±53°, which
/// can move the angle across a sine-table step (strict BDS: predicts every 2026-10-28 cruise correction in four
/// traced flights; `course-human-linux` trace mismatches 8 → 6). Pitch is not wrapped (wrapping it adds corrections).
pub fn wrap_degrees(a: f32) -> f32 {
    let w = (a + 180.0) % 360.0;
    (if w < 0.0 { w + 360.0 } else { w }) + -180.0
}

pub fn clamp(v: f32, min: f32, max: f32) -> f32 {
    if v < min { min } else { v.min(max) }
}

pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: Vec3, s: f32) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn len_sqr(a: Vec3) -> f32 {
    a[0] * a[0] + a[1] * a[1] + a[2] * a[2]
}

pub fn len(a: Vec3) -> f32 {
    len_sqr(a).sqrt()
}

pub fn hz_dist_sqr(a: Vec3) -> f32 {
    a[0] * a[0] + a[2] * a[2]
}

/// `v.floor() as i32`, NaN and saturation included; baseline x86-64 compiles `f32::floor` to a libm call.
#[inline]
pub fn floor_i32(v: f32) -> i32 {
    let t = v as i32;
    t.saturating_sub((v < t as f32) as i32)
}

/// `v.ceil() as i32`, as [`floor_i32`].
#[inline]
pub fn ceil_i32(v: f32) -> i32 {
    let t = v as i32;
    t.saturating_add((v > t as f32) as i32)
}

pub fn block_pos(v: Vec3) -> BlockPos {
    v.map(floor_i32)
}

pub fn pos_vec(p: BlockPos) -> Vec3 {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

#[cfg(test)]
mod tests {
    use super::{ceil_i32, floor_i32};

    #[test]
    fn floor_and_ceil_i32_match_std() {
        let edges = [0.0, -0.0, 0.5, -0.5, 1.0, -1.0, -1e-7, 63.999_996, -64.000_01, 3e9, -3e9, 2_147_483_648.0, -2_147_483_904.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
        let sweep = (-20_000..20_000).map(|i| i as f32 * 0.003_7 - 0.25);
        for v in edges.into_iter().chain(sweep) {
            assert_eq!(floor_i32(v), v.floor() as i32, "floor {v}");
            assert_eq!(ceil_i32(v), v.ceil() as i32, "ceil {v}");
        }
    }
}
