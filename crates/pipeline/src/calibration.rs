//! CAL1 (LightTable fork process V1012, temporary): the Calibration primaries as Camera Raw applies them, one matrix on
//! linear ProPhoto RGB before the tone map. Up to V1011 each Rec.2020 primary turns and scales in OkLCh
//! (`craft_develop::colorops::calibration_matrix`). The shadows tint is unchanged.
//!
//! The two constants are fitted: every slider alone, at ±50 and ±100, on a synthetic chart of 349 colours leaves 0.05 to
//! 0.11 Lab of a change of 4 to 14. That several sliders add up is an assumption. `docs/camera-raw-v1012.md` has the numbers.

use lightcraft_color::Mat3;
use lightcraft_develop::Calibration;

/// Hue +100 moves this much of a primary's lead over the next channel into that channel, and out of the one before.
pub const HUE: f64 = 0.33;
/// Saturation +100 moves this much of a primary's lead out of both other channels.
pub const SAT: f64 = 0.4;

/// The primaries on linear ProPhoto RGB, by rows. Each row adds up to 1, so greys stay.
pub fn prophoto_matrix(c: &Calibration) -> [[f64; 3]; 3] {
    let mut m = Mat3::IDENTITY.0;
    for (i, (hue, sat)) in c.primaries().into_iter().enumerate() {
        let (h, s) = (hue.clamp(-100.0, 100.0) / 100.0 * HUE, sat.clamp(-100.0, 100.0) / 100.0 * SAT);
        for (channel, k) in [((i + 1) % 3, h - s), ((i + 2) % 3, -h - s)] {
            m[channel][i] += k;
            m[channel][channel] -= k;
        }
    }
    m
}

/// [`prophoto_matrix`] on linear Rec.2020; `None` when every primary is at 0 or a value isn't finite.
pub fn matrix(c: &Calibration) -> Option<[[f32; 3]; 3]> {
    let values = c.primaries();
    if values.iter().all(|(h, s)| *h == 0.0 && *s == 0.0) || values.iter().any(|(h, s)| !(h.is_finite() && s.is_finite())) {
        return None;
    }
    let (to_pro, from_pro) = crate::light_v3::prophoto_matrices();
    let wide = |m: [[f32; 3]; 3]| Mat3(m.map(|r| r.map(f64::from)));
    let m = wide(from_pro).mul(&Mat3(prophoto_matrix(c))).mul(&wide(to_pro));
    Some(m.0.map(|r| r.map(|v| v as f32)))
}

#[cfg(test)]
#[path = "calibration_tests.rs"]
mod tests;
