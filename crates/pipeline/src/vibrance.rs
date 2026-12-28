//! VIB1 (LightTable fork process V1011, temporary): Vibrance as Camera Raw applies it. It keeps the hue of linear ProPhoto
//! RGB and moves a colour's HSV saturation and its highest channel, by amounts that depend on both. Up to V1010 a negative
//! Vibrance reaches only pale colours (`craft_develop::colorops`): at -20 it did 40 % of Camera Raw's change.
//!
//! The coefficients are fitted to 440 colours through Camera Raw 18 at 12 amounts; `docs/color-grading.md` has the numbers.

/// `[amount^1..3][root of the highest channel ^0..2][saturation ^0..1]`.
type Terms = [[[f32; 2]; 3]; 3];

/// Log of what the saturation is multiplied by, and of what the highest channel is (times saturation and the room to
/// white), below 0 and above.
const SAT_DOWN: Terms = [
    [[-1.8176, 1.2792], [1.4890, -0.1178], [-1.2108, -0.7788]],
    [[-0.4845, 0.3138], [0.9147, -0.5137], [0.0167, -0.0840]],
    [[-1.2678, 1.1806], [0.0329, 0.1238], [0.0875, 0.6789]],
];
const PEAK_DOWN: Terms = [
    [[-1.3784, 1.4775], [-2.1705, -0.3924], [1.8462, 1.6121]],
    [[-0.3019, 0.6206], [-1.3536, -0.4160], [1.2448, 0.9902]],
    [[0.0040, 0.2634], [-1.0461, -0.4189], [0.9604, 0.7214]],
];
const SAT_UP: Terms = [
    [[0.7339, -0.8429], [0.5020, -0.0230], [-0.8885, 0.7562]],
    [[0.2636, -0.3952], [0.2600, -0.1480], [-0.4876, 0.4829]],
    [[0.0767, -0.1395], [0.1927, -0.1497], [-0.2660, 0.3976]],
];
const PEAK_UP: Terms = [
    [[0.3418, -0.3214], [0.3588, 0.1007], [-0.3197, -0.2899]],
    [[0.0451, -0.1316], [0.1644, 0.1172], [-0.2178, -0.1467]],
    [[0.0016, -0.0355], [0.1236, 0.1346], [-0.1562, -0.0817]],
];

/// A raised Vibrance spares reds and skin: how much at amount 0, and by how much less at 100.
const SPARE: (f32, f32) = (0.863, 0.365);
/// ProPhoto HSV hues: spared in full between the first two, not at all past the outer ones.
pub const SPARED: [f32; 4] = [-85.0, 5.0, 15.0, 60.0];

/// Vibrance resolved for the per-pixel stage (read by the GPU kernel).
#[derive(Clone, Debug, PartialEq)]
pub struct Vibrance {
    pub up: bool,
    /// `[root of the highest channel ^0..2][saturation ^0..1]`, flat.
    pub sat: [f32; 6],
    pub peak: [f32; 6],
    /// How much of the change [`SPARED`] hues are spared.
    pub spare: f32,
    to_pro: [[f32; 3]; 3],
    from_pro: [[f32; 3]; 3],
}

#[inline]
fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

#[inline]
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Vibrance {
    /// `amount` −1..1; `None` at 0.
    pub fn new(amount: f32) -> Option<Vibrance> {
        if amount == 0.0 {
            return None;
        }
        let (up, a) = (amount > 0.0, amount.abs().min(1.0));
        let at = |t: &Terms| std::array::from_fn(|i| a * (t[0][i / 2][i % 2] + a * (t[1][i / 2][i % 2] + a * t[2][i / 2][i % 2])));
        let (to_pro, from_pro) = crate::light_v3::prophoto_matrices();
        let (sat, peak) = if up { (at(&SAT_UP), at(&PEAK_UP)) } else { (at(&SAT_DOWN), at(&PEAK_DOWN)) };
        Some(Vibrance { up, sat, peak, spare: if up { SPARE.0 - SPARE.1 * a } else { 0.0 }, to_pro, from_pro })
    }

    /// [`Vibrance::apply`] on OkLCh.
    pub(crate) fn apply_lch(&self, lch: [f32; 3]) -> [f32; 3] {
        use lightcraft_color::perceptual::{lab_to_lch, lch_to_lab, oklab_from_2020, oklab_to_2020};
        lab_to_lch(oklab_from_2020(self.apply(oklab_to_2020(lch_to_lab(lch)))))
    }

    /// Display-linear Rec.2020 in and out.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let p = mul3(&self.to_pro, rgb);
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        let chroma = hi - lo;
        if !(hi > 0.0 && chroma > 1e-6 * hi) {
            return rgb;
        }
        let own = chroma / hi;
        let (e, s) = (hi.min(1.0).sqrt(), own.min(1.0));
        let poly = |k: &[f32; 6]| k[0] + k[1] * s + e * (k[2] + k[3] * s + e * (k[4] + k[5] * s));
        let (mut sat, mut peak) = (poly(&self.sat), s * (1.0 - e * e) * poly(&self.peak));
        if self.up {
            let h = crate::hsl_mixer::hue(p, hi, chroma);
            let h = if h > 180.0 { h - 360.0 } else { h };
            let spared = if h < SPARED[1] {
                1.0 - smooth((SPARED[1] - h) / (SPARED[1] - SPARED[0]))
            } else {
                1.0 - smooth((h - SPARED[2]) / (SPARED[3] - SPARED[2]))
            };
            let w = 1.0 - self.spare * spared;
            (sat, peak) = (sat.max(0.0) * w, peak.max(0.0) * w.sqrt());
        } else {
            (sat, peak) = (sat.min(0.0), peak.min(0.0));
        }
        // (a colour outside ProPhoto, `own` over 1, gets no further out)
        let (hi1, k) = (hi * peak.exp(), (own * sat.exp()).min(own.max(1.0)) / chroma);
        mul3(&self.from_pro, p.map(|v| hi1 * (1.0 - k * (hi - v))))
    }
}

#[cfg(test)]
#[path = "vibrance_tests.rs"]
mod tests;
