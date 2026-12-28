//! HSL1 (LightTable fork process V1010, temporary): the colour mixer as Camera Raw applies it, in HSL on linear ProPhoto
//! RGB. Up to V1009 the mixer works in OkLCh (`craft_develop::colorops`), where Hue ±100 turns a band by 29 degrees at
//! most, and by less the less saturated the colour is: a preset that takes green to yellow barely moved a real lawn.
//!
//! Every constant is measured: hue charts (180 hues, 24 lightness and chroma steps) through Camera Raw one slider at a
//! time, at ±10, ±25, ±50 and ±100. `docs/colour-mixer.md` has the numbers.

use lightcraft_develop::Mixer;

/// ProPhoto HSV hue of each band's centre, degrees, in the order of [`Mixer::bands`].
pub const CENTRES: [f32; 8] = [0.0, 30.0, 55.0, 95.0, 160.0, 230.0, 275.0, 330.0];
/// Hue ±100 turns a band's centre by this much of the way to the next band's centre, but by [`HUE_MIN`] at least.
pub const HUE_REACH: f32 = 0.9;
/// Degrees.
pub const HUE_MIN: f32 = 30.0;
/// Saturation +100 takes the lowest channel, as a share of the highest, to the power `1 / (1 − SAT_UP)`.
pub const SAT_UP: f32 = 0.69;
/// The highest channel at which a raised Saturation has half its effect, so it leaves the noise of black alone.
pub const SAT_DARK: f32 = 0.012;
/// Luminance up to +100: log gain of the odds `x / (1 − x)` per unit of saturation and `lightness^LUM_POWER`.
pub const LUM_UP: f32 = 4.4;
pub const LUM_POWER: f32 = 0.69;
/// Luminance down: the same at small amounts, what −100 adds to it, and its power of the lightness.
pub const LUM_DOWN: (f32, f32) = (10.0, 3.4);
pub const LUM_DOWN_POWER: f32 = 0.85;
/// Luminance down counts white as this much short of 1, or its odds would never let it darken.
pub const LUM_DOWN_WHITE: f32 = 0.9;

/// The mixer resolved for the per-pixel stage (read by the GPU kernel).
#[derive(Clone, Debug, PartialEq)]
pub struct HslMixer {
    /// Turn of each band's centre, degrees.
    pub hue: [f32; 8],
    /// Saturation and Luminance, −1..1.
    pub sat: [f32; 8],
    pub lum: [f32; 8],
    to_pro: [[f32; 3]; 3],
    from_pro: [[f32; 3]; 3],
}

/// Weights of ProPhoto hue `h` (degrees, 0..360) over the bands: they add up to 1, a smoothstep from each centre to the next.
#[inline]
pub fn weights(h: f32) -> [f32; 8] {
    let mut w = [0.0; 8];
    let i = CENTRES.iter().rposition(|c| *c <= h).unwrap_or(0);
    let next = (i + 1) % 8;
    let t = ((h - CENTRES[i]) / (CENTRES[next] - CENTRES[i]).rem_euclid(360.0)).clamp(0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    w[i] = 1.0 - s;
    w[next] = s;
    w
}

/// HSV hue in degrees (0..360) of an RGB colour that is not grey.
#[inline]
pub(crate) fn hue([r, g, b]: [f32; 3], hi: f32, chroma: f32) -> f32 {
    let h = if hi == r {
        (g - b) / chroma
    } else if hi == g {
        2.0 + (b - r) / chroma
    } else {
        4.0 + (r - g) / chroma
    };
    let h = if h < 0.0 { h + 6.0 } else { h };
    (h * 60.0).min(359.999)
}

#[inline]
fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

impl HslMixer {
    pub fn new(m: &Mixer) -> HslMixer {
        let (to_pro, from_pro) = crate::light_v3::prophoto_matrices();
        let bands = m.bands();
        let amount = |v: f64| (v / 100.0).clamp(-1.0, 1.0) as f32;
        HslMixer {
            hue: std::array::from_fn(|i| {
                let a = amount(bands[i].hue);
                let next = if a < 0.0 { CENTRES[i] - CENTRES[(i + 7) % 8] } else { CENTRES[(i + 1) % 8] - CENTRES[i] };
                a * (HUE_REACH * next.rem_euclid(360.0)).max(HUE_MIN)
            }),
            sat: bands.map(|b| amount(b.sat)),
            lum: bands.map(|b| amount(b.lum)),
            to_pro,
            from_pro,
        }
    }

    /// [`weights`] of a linear Rec.2020 colour; `None` for black and grey, which belong to no band.
    pub fn band_weights(&self, rgb: [f32; 3]) -> Option<[f32; 8]> {
        let p = mul3(&self.to_pro, rgb);
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        (hi > 0.0 && hi - lo > 1e-6 * hi).then(|| weights(hue(p, hi, hi - lo)))
    }

    /// Display-linear Rec.2020 in and out. Colours of a band no slider moves come out as they went in.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let p = mul3(&self.to_pro, rgb);
        let (mut hi, mut lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        if !(hi > 0.0 && hi - lo > 1e-6 * hi) {
            return rgb;
        }
        let h = hue(p, hi, hi - lo);
        let w = weights(h);
        let mix = |row: &[f32; 8]| w.iter().zip(row).map(|(w, v)| w * v).sum::<f32>();
        let (dh, ds, dl) = (mix(&self.hue), mix(&self.sat), mix(&self.lum));
        if dh == 0.0 && ds == 0.0 && dl == 0.0 {
            return rgb;
        }
        if ds < 0.0 {
            // towards the grey half way between the highest and the lowest channel
            let (mid, half) = (0.5 * (hi + lo), 0.5 * (hi - lo) * (1.0 + ds));
            (hi, lo) = (mid + half, mid - half);
        } else if ds > 0.0 && lo > 0.0 {
            // the highest channel stays (a colour outside ProPhoto, `lo` below 0, is as saturated as it gets)
            lo = hi * (lo / hi).powf(1.0 / (1.0 - SAT_UP * ds * hi / (hi + SAT_DARK)));
        }
        if dl != 0.0 {
            // a gain of the odds, so white stays white and a darkened colour gets more saturated; above white (HDR,
            // highlights not fitted yet) the colour is scaled to white and back
            let top = hi.max(1.0);
            let (g, white) = if dl > 0.0 {
                (dl * LUM_UP * ((hi - lo) / hi).min(1.0) * hi.min(1.0).powf(LUM_POWER), 1.0)
            } else {
                let mid = (0.5 * (hi + lo)).clamp(0.0, 1.0);
                let sat = ((hi - lo) / (hi + lo).max(1e-6)).min(1.0);
                (dl * (LUM_DOWN.0 - LUM_DOWN.1 * dl) * sat * mid.powf(LUM_DOWN_POWER), LUM_DOWN_WHITE)
            };
            let g = g.exp();
            let odds = |x: f32| if x > 0.0 { x * g / (1.0 + (g - 1.0) * white * x / top) } else { x * g };
            (hi, lo) = (odds(hi), odds(lo));
        }
        // back from hue, highest and lowest channel
        let h = (h + dh).rem_euclid(360.0) / 60.0;
        let channel = |n: f32| {
            let k = (n + h) % 6.0;
            hi - (hi - lo) * k.min(4.0 - k).clamp(0.0, 1.0)
        };
        mul3(&self.from_pro, [channel(5.0), channel(3.0), channel(1.0)])
    }
}

#[cfg(test)]
#[path = "hsl_mixer_tests.rs"]
mod tests;
