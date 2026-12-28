//! GRADE1 (LightTable fork process V1011, temporary): Color Grading as Camera Raw applies it, one tone curve per channel
//! of linear ProPhoto RGB. Up to V1010 the wheels add an OkLab offset (`craft_develop::colorops`): their hue is an sRGB
//! hue, the shadows wheel ends before the midtones, and Blending 100 weakens the tint that Camera Raw makes stronger.
//!
//! Every constant is fitted to 176 grey ramps (500 levels each) through Camera Raw 18; `docs/color-grading.md` has the
//! measurements and what the fit leaves.

use lightcraft_develop::{ColorGrading, Wheel};

/// Intervals of the curve tables, even in the root of the channel.
pub const N: usize = 512;

/// Luminance of linear ProPhoto RGB. The shadows and highlights wheels tint around it.
const LUMA: [f64; 3] = [0.2880402, 0.7118741, 0.0000857];
/// The global and midtones wheels move linear 0.5 by this much at Saturation 100 and at Luminance 100.
const MID_SAT: f64 = 0.14;
const MID_LUM: f64 = 0.12;
/// How much slower than its number Blending mixes the wide masks in: `b / (b + BLEND (1 - b))`.
const BLEND: f64 = 2.3224;
/// Balance ±100 moves the pivot this far from encoded 0.5.
const BALANCE: f64 = 0.4;

/// What the shadows and the highlights wheel have of their own; highlights are read from white down.
struct Side {
    /// Gain at the wheel's own end per unit of saturation and of tint, and what Blending 100 adds to it.
    sat: f64,
    blend: f64,
    /// The gain of a channel stays over `-low` and under `high`; what is cut off goes to the other two.
    low: f64,
    high: f64,
    /// Gain per unit of Luminance towards the wheel's own end.
    lum: f64,
    /// Shape of the narrow and of the wide mask.
    narrow: f64,
    wide: f64,
    /// How the size of the gain bends the curve.
    bend: f64,
    shoulder: (f64, f64),
}

const SHADOWS: Side = Side {
    sat: 2.18,
    blend: 0.1259,
    low: 0.9541,
    high: f64::INFINITY,
    lum: 0.9594,
    narrow: 0.8028,
    wide: 0.0966,
    bend: 0.5176,
    shoulder: (0.0848, 0.1594),
};
const HIGHLIGHTS: Side =
    Side { sat: 1.8881, blend: 0.133, low: 0.7236, high: 1.334, lum: 0.9057, narrow: 1.1157, wide: 0.295, bend: 0.8966, shoulder: (0.4532, -0.0691) };

fn decode(e: f64) -> f64 {
    if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
}

/// The pure RGB colour of an HSV hue (degrees).
fn pure(hue: f64) -> [f64; 3] {
    [0.0, 4.0, 2.0].map(|o| (((hue / 60.0 + o).rem_euclid(6.0) - 3.0).abs() - 1.0).clamp(0.0, 1.0))
}

/// Black and white stay, linear 0.5 goes to `0.5 + a`.
fn through(x: f64, a: f64) -> f64 {
    let k = (0.5 + a) / (0.5 - a);
    x * k / (1.0 + (k - 1.0) * x)
}

/// Blending and Balance, resolved.
struct Masks {
    pivot: f64,
    wide: f64,
    /// 0 up to Blending 50, 1 at 100.
    strong: f64,
}

impl Masks {
    fn new(blending: f64, balance: f64) -> Masks {
        let b = (blending / 100.0).clamp(0.0, 1.0);
        Masks {
            pivot: decode(0.5 - BALANCE * (balance / 100.0).clamp(-1.0, 1.0)),
            wide: b / (b + BLEND * (1.0 - b)),
            strong: ((b - 0.5).max(0.0) / 0.5).powi(2),
        }
    }

    /// 0 at black, 0.5 at the pivot, 1 at white.
    fn at(&self, x: f64) -> f64 {
        let (x, w) = (x * (1.0 - self.pivot), (1.0 - x) * self.pivot);
        x / (x + w)
    }

    fn side(&self, s: &Side, v: f64) -> f64 {
        let (q, low) = (4.0 * v * (1.0 - v), (1.0 - 2.0 * v).max(0.0));
        self.wide * (1.0 - v) * (1.0 + s.wide * v * (1.0 - v)) + (1.0 - self.wide) * low * low * (1.0 + s.narrow * q * low)
    }

    fn mid(&self, v: f64) -> f64 {
        let q = 4.0 * v * (1.0 - v);
        self.wide * q + (1.0 - self.wide) * q * q
    }
}

/// The shadows or the highlights wheel: per channel its gain at the wheel's own end (-1 for none left), and Luminance away
/// from that end, 0..1.
struct SideWheel {
    side: &'static Side,
    gain: [f64; 3],
    lift: f64,
    shadows: bool,
}

impl SideWheel {
    fn new(w: &Wheel, m: &Masks, shadows: bool) -> SideWheel {
        let side = if shadows { &SHADOWS } else { &HIGHLIGHTS };
        let sign = if shadows { 1.0 } else { -1.0 };
        let tint = pure(w.hue);
        let luma: f64 = tint.iter().zip(LUMA).map(|(t, y)| t * y).sum();
        let amount = sign * side.sat * (w.sat / 100.0).clamp(0.0, 1.0) * (1.0 + side.blend * m.strong);
        let mut gain = tint.map(|t| amount * (t - luma));
        let low = gain.iter().cloned().fold(f64::INFINITY, f64::min);
        gain = gain.map(|g| g + (-side.low - low).max(0.0));
        let high = gain.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        gain = gain.map(|g| g - (high - side.high).max(0.0));
        let lum = sign * (w.lum / 100.0).clamp(-1.0, 1.0);
        gain = gain.map(|g| (1.0 + g) * (1.0 + side.lum * lum.min(0.0)) - 1.0);
        SideWheel { side, gain, lift: lum.max(0.0), shadows }
    }

    fn apply(&self, m: &Masks, c: usize, x: f64) -> f64 {
        let (s, k, l) = (self.side, self.gain[c], self.lift);
        let v = m.at(x);
        let (u, v) = if self.shadows { (x, v) } else { (1.0 - x, 1.0 - v) };
        let mask = m.side(s, v);
        let shoulder = (s.shoulder.0 + s.shoulder.1 * m.wide) * 4.0 * v * (1.0 - v);
        let gain = k * mask * (1.0 - u) / (1.0 + s.bend * k * u) * (1.0 + shoulder * k);
        let lift = if l == 0.0 {
            0.0
        } else if self.shadows {
            l * (0.0042 + 0.0066 * l) + x.powf(0.75) * (1.0 - 0.7877 * x) * l * (0.4551 - 0.0643 * l)
        } else {
            x * l * (0.2272 - 0.01 * l + u * (0.349 - 0.0715 * l))
        };
        let up = u * gain + mask * lift * (1.0 + gain);
        if self.shadows { x + up } else { x - up }
    }
}

/// The wheels of [`ColorGrading`] resolved for the per-pixel stage (read by the GPU kernel): per linear ProPhoto channel
/// what is added to it, at `sqrt(channel) = i / N`.
#[derive(Clone, Debug, PartialEq)]
pub struct GradeCurves {
    pub add: [Vec<f32>; 3],
    to_pro: [[f32; 3]; 3],
    from_pro: [[f32; 3]; 3],
}

#[inline]
fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

impl GradeCurves {
    /// `None` when no wheel does anything.
    pub fn new(g: &ColorGrading) -> Option<GradeCurves> {
        let on = |w: &Wheel| w.sat != 0.0 || w.lum != 0.0;
        if ![&g.shadows, &g.midtones, &g.highlights, &g.global].into_iter().any(on) {
            return None;
        }
        let m = Masks::new(g.blending, g.balance);
        let side = |w: &Wheel, shadows| on(w).then(|| SideWheel::new(w, &m, shadows));
        let (shadows, highlights) = (side(&g.shadows, true), side(&g.highlights, false));
        let even = |w: &Wheel, c: usize, x: f64| {
            let sat = MID_SAT * (w.sat / 100.0).clamp(0.0, 1.0) * (2.0 * pure(w.hue)[c] - 1.0);
            through(through(x, sat), MID_LUM * (w.lum / 100.0).clamp(-1.0, 1.0))
        };
        let curve = |c: usize, x: f64| {
            // Camera Raw's order: each wheel's masks read what the ones before it made
            let mut y = x;
            if let Some(w) = &shadows {
                y = w.apply(&m, c, y).clamp(0.0, 1.0);
            }
            if on(&g.midtones) {
                y += m.mid(m.at(y)) * (even(&g.midtones, c, y) - y);
            }
            if let Some(w) = &highlights {
                y = w.apply(&m, c, y).clamp(0.0, 1.0);
            }
            if on(&g.global) { even(&g.global, c, y) } else { y }
        };
        let (to_pro, from_pro) = crate::light_v3::prophoto_matrices();
        let add = std::array::from_fn(|c| {
            (0..=N)
                .map(|i| {
                    let x = (i as f64 / N as f64).powi(2);
                    (curve(c, x) - x) as f32
                })
                .collect()
        });
        Some(GradeCurves { add, to_pro, from_pro })
    }

    /// One linear ProPhoto channel. Past black and white it moves as black and white do.
    #[inline]
    pub fn channel(&self, c: usize, x: f32) -> f32 {
        let t = x.clamp(0.0, 1.0).sqrt() * N as f32;
        let i = (t as usize).min(N - 1);
        let (a, b) = (self.add[c][i], self.add[c][i + 1]);
        x + a + (b - a) * (t - i as f32)
    }

    /// Display-linear Rec.2020 in and out.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let p = mul3(&self.to_pro, rgb);
        mul3(&self.from_pro, std::array::from_fn(|c| self.channel(c, p[c])))
    }
}

#[cfg(test)]
#[path = "grade_curves_tests.rs"]
mod tests;
