//! BW1 (LightTable fork process V1012, temporary): the B&W mix as Camera Raw applies it, on scene light before the tone map: a
//! weighted sum of linear ProPhoto RGB, moved by the bands of the colour mixer ([`crate::hsl_mixer`]) in proportion to how far
//! apart a colour's highest and lowest channel are.
//!
//! It is a choice of the photo's (`BwMix::camera_raw`), off unless a photo or a preset states it: without it a mix renders as it
//! always did, OkLab lightness and up to a quarter of it per band, so black and white looks made on that stay.
//!
//! The constants are fitted to a synthetic chart through Camera Raw, every band at 0 and one at a time at ±50;
//! `docs/camera-raw-v1012.md` has the numbers.

use lightcraft_develop::{BwMix, DevelopSettings, Process};

/// What each ProPhoto channel adds to the grey with every band at 0.
pub const CHANNELS: [f32; 3] = [0.286, 0.65, 0.064];
/// What a band at +100 adds: this much of the distance between the highest and the lowest channel.
const UP: [f32; 8] = [1.72, 1.88, 2.12, 2.1, 1.83, 1.54, 1.58, 1.47];
/// What a band at −100 takes: the grey falls by e to the power of this much of that distance, as a share of the grey.
const DOWN: [f32; 8] = [1.96, 2.55, 3.17, 2.59, 2.64, 1.85, 1.71, 1.95];

/// The mix resolved for the per-pixel stage (read by the GPU kernel).
#[derive(Clone, Debug, PartialEq)]
pub struct BwMixer {
    /// Per band, [`UP`] or [`DOWN`] (then below 0) times its amount.
    pub mix: [f32; 8],
    to_pro: [[f32; 3]; 3],
}

/// Whether `s` renders in black and white by this mix.
pub fn applies(s: &DevelopSettings) -> bool {
    s.bw_mix.camera_raw && s.process.process() >= Process::V1012 && crate::colorops::is_bw(s)
}

impl BwMixer {
    pub fn new(m: &BwMix) -> BwMixer {
        let bands = m.bands().map(|v| (v / 100.0).clamp(-1.0, 1.0) as f32);
        let mix = std::array::from_fn(|i| bands[i] * if bands[i] > 0.0 { UP[i] } else { DOWN[i] });
        BwMixer { mix, to_pro: crate::light_v3::prophoto_matrices().0 }
    }

    /// Scene-linear Rec.2020 in, its grey out.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        // (a channel below zero, noise or a colour outside ProPhoto, has no light to add)
        let p = self.to_pro.map(|r| (r[0] * rgb[0] + r[1] * rgb[1] + r[2] * rgb[2]).max(0.0));
        let grey = CHANNELS[0] * p[0] + CHANNELS[1] * p[1] + CHANNELS[2] * p[2];
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        let apart = hi - lo;
        // (next to 0 the grey rounds to 0 before the highest channel does, and 0 / 0 is no number)
        if !(hi > 1e-30 && apart > 1e-6 * hi) {
            return [grey; 3];
        }
        let weights = crate::hsl_mixer::weights(crate::hsl_mixer::hue(p, hi, apart));
        let (mut up, mut down) = (0.0, 0.0);
        for (w, m) in weights.iter().zip(self.mix) {
            up += w * m.max(0.0);
            down += w * m.min(0.0);
        }
        [(grey + up * apart) * (down * apart / grey).exp(); 3]
    }
}

#[cfg(test)]
#[path = "bw_mix_tests.rs"]
mod tests;
