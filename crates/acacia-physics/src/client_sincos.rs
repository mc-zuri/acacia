//! The vanilla Windows client's `sinf` and `cosf` (from 1.26.20): AMD win-libm's FMA3 path, every double operation
//! kept and each fused multiply-add a double multiply, then an add (checked against the client on every float32
//! below 2^23). The client builds its sine table with them too ([`crate::Trig::Client`]).
//!
//! Source: <https://github.com/amd/win-libm> (commit 6121d02aef0c775947d5dc655d7fc4ccfe2144ab), `sinf.asm`
//! (`Lsinf_fma3`), `cosf.asm` (`Lcosf_fma3`), `Lsincosf_array.asm`. MIT License, Copyright (c) 2002-2019 Advanced
//! Micro Devices, Inc.

const PI_BY_4: f64 = f64::from_bits(0x3fe9_21fb_5444_2d18);
const TWO_TO_MINUS_7: f64 = 1.0 / 128.0;
const TWO_TO_MINUS_13: f64 = 1.0 / 8192.0;
/// From 2^23 radians the routines reduce by the bits of 2/pi, not ported: no yaw is that large.
const LARGE: f64 = 8_388_608.0;

const TWO_BY_PI: f64 = f64::from_bits(0x3fe4_5f30_6dc9_c883);
const PI_BY_2_1: f64 = f64::from_bits(0x3ff9_21fb_5440_0000);
const PI_BY_2_1_TAIL: f64 = f64::from_bits(0x3dd0_b461_1a62_6331);
const ONE_SIXTH: f64 = f64::from_bits(0x3fc5_5555_5555_5555);

// sin x = x + x^3 (S1 + S2 x^2 + S3 x^4 + S4 x^6), cos x = 1 - x^2 / 2 + x^4 (C1 + C2 x^2 + C3 x^4 + C4 x^6)
const S1: f64 = f64::from_bits(0xbfc5_5555_5555_5555);
const S2: f64 = f64::from_bits(0x3f81_1111_1111_1111);
const S3: f64 = f64::from_bits(0xbf2a_01a0_1a01_a01a);
const S4: f64 = f64::from_bits(0x3ec7_1de3_a556_c734);
const C1: f64 = f64::from_bits(0x3fa5_5555_5555_5555);
const C2: f64 = f64::from_bits(0xbf56_c16c_16c1_6c16);
const C3: f64 = f64::from_bits(0x3efa_01a0_1a01_a019);
const C4: f64 = f64::from_bits(0xbe92_7e4f_b778_9f5c);

fn sin_pi_by_4(x: f64) -> f64 {
    let x2 = x * x;
    (((x2 * S4 + S3) * x2 + S2) * x2 + S1) * (x * x2) + x
}

fn cos_pi_by_4(x: f64) -> f64 {
    let x2 = x * x;
    (((x2 * C4 + C3) * x2 + C2) * x2 + C1) * (x2 * x2) + (1.0 - x2 * 0.5)
}

/// |x| less n pi/2 (n the nearest integer, pi/2 in two parts), and n's quarter turn.
fn reduce(ax: f64) -> (f64, u32) {
    let n = (ax * TWO_BY_PI + 0.5).trunc();
    ((ax - n * PI_BY_2_1) - n * PI_BY_2_1_TAIL, (n as u32) & 3)
}

/// The client's sine of a float32 angle in radians.
pub fn sinf(y: f32) -> f32 {
    let x = f64::from(y);
    let ax = x.abs();
    if ax <= PI_BY_4 {
        if ax >= TWO_TO_MINUS_7 {
            return sin_pi_by_4(x) as f32;
        }
        if ax >= TWO_TO_MINUS_13 {
            return (x - x * x * x * ONE_SIXTH) as f32;
        }
        return y;
    }
    if ax >= LARGE {
        return y.sin();
    }
    let (r, region) = reduce(ax);
    let result = if region & 1 == 1 { cos_pi_by_4(r) } else { sin_pi_by_4(r) };
    (if (region >= 2) != (x < 0.0) { -result } else { result }) as f32
}

/// The client's cosine of a float32 angle in radians.
pub fn cosf(y: f32) -> f32 {
    let x = f64::from(y);
    let ax = x.abs();
    if ax <= PI_BY_4 {
        if ax >= TWO_TO_MINUS_7 {
            return cos_pi_by_4(x) as f32;
        }
        if ax >= TWO_TO_MINUS_13 {
            return (1.0 - x * 0.5 * x) as f32;
        }
        return 1.0;
    }
    if ax >= LARGE {
        return y.cos();
    }
    let (r, region) = reduce(ax);
    let result = if region & 1 == 1 { sin_pi_by_4(r) } else { cos_pi_by_4(r) };
    (if region == 1 || region == 2 { -result } else { result }) as f32
}

