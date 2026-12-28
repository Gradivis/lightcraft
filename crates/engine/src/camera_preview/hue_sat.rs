use super::mono::to_prophoto;
use super::pairs::{displayed, luma};
use super::{CameraLook, CameraTone, HsvTable, Mat3, ToneMap, luminance_2020};
use lightcraft_raw::profile::HsvTableApply;

/// [`HueSat::apply`] restores the luminance in full only if the table kept at least this share of it. A colour
/// the table darkens to [`NO_LUMINANCE_KEPT`] or less (only near-black noise, whose channels go negative) keeps
/// its colour; in between the two are blended, so noisy shadows show no step.
pub(super) const MIN_LUMINANCE_KEPT: f32 = 0.25;

pub(super) const NO_LUMINANCE_KEPT: f32 = 0.15;

/// How much of the table's colour a pixel gets when the table kept `share` of its luminance: 0 up to
/// [`NO_LUMINANCE_KEPT`], 1 from [`MIN_LUMINANCE_KEPT`], a smoothstep between.
pub(super) fn restore_weight(share: f32) -> f32 {
    if !share.is_finite() {
        return 0.0;
    }
    let t = ((share - NO_LUMINANCE_KEPT) / (MIN_LUMINANCE_KEPT - NO_LUMINANCE_KEPT)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A fitted [`CameraLook::hue_sat`] table, ready to apply to linear Rec.2020 pixels. It changes
/// hue and saturation only: luminance is restored, the camera tone curve owns it.
pub(crate) struct HueSat<'a> {
    table: &'a HsvTable,
    pub(super) to: [[f32; 3]; 3],
    pub(super) from: [[f32; 3]; 3],
}

impl<'a> HueSat<'a> {
    pub fn new(table: &'a HsvTable) -> Option<HueSat<'a>> {
        let to = to_prophoto();
        Some(HueSat { table, to: to.to_f32(), from: to.inverse()?.to_f32() })
    }

    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mul = |m: &[[f32; 3]; 3], v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]) };
        let out = mul(&self.from, self.table.apply(mul(&self.to, rgb)));
        let (before, after) = (luminance_2020(rgb), luminance_2020(out));
        // restoring the luminance divides by the table's: near black, where noise makes some channels
        // negative, the table can bring it close to 0, and the gain would turn the pixel white (#820)
        if before <= 0.0 || after <= 0.0 || !out.iter().all(|v| v.is_finite()) {
            return rgb;
        }
        let w = restore_weight(after / before);
        if w >= 1.0 {
            return out.map(|v| v * before / after);
        }
        if w <= 0.0 {
            return rgb;
        }
        std::array::from_fn(|i| rgb[i] + (out[i] * before / after - rgb[i]) * w)
    }

    /// [`Self::apply`] to `N` pixels at once (`rgb[channel][lane]`), bit for bit, through
    /// [`HsvTable::apply_lanes`], with the guards as selects.
    #[inline]
    pub fn apply_lanes<const N: usize>(&self, rgb: [[f32; N]; 3]) -> [[f32; N]; 3] {
        let mul = |m: &[[f32; 3]; 3], v: &[[f32; N]; 3]| {
            let mut out = [[0.0f32; N]; 3];
            for (row, out) in m.iter().zip(&mut out) {
                for l in 0..N {
                    out[l] = row[0] * v[0][l] + row[1] * v[1][l] + row[2] * v[2][l];
                }
            }
            out
        };
        let out = mul(&self.from, &self.table.apply_lanes(mul(&self.to, &rgb)));
        let mut restored = rgb;
        for l in 0..N {
            let (input, out) = ([rgb[0][l], rgb[1][l], rgb[2][l]], [out[0][l], out[1][l], out[2][l]]);
            let (before, after) = (luminance_2020(input), luminance_2020(out));
            let untouched = (before <= 0.0) | (after <= 0.0) | !(out[0].is_finite() & out[1].is_finite() & out[2].is_finite());
            let w = restore_weight(after / before);
            for (c, restored) in restored.iter_mut().enumerate() {
                let full = out[c] * before / after;
                let blend = input[c] + (full - input[c]) * w;
                // (`w >= 1` and `w <= 0` exclude each other)
                restored[l] = if untouched | (w <= 0.0) {
                    input[c]
                } else if w >= 1.0 {
                    full
                } else {
                    blend
                };
            }
        }
        restored
    }
}

/// HSV hue (degrees) and saturation; `None` for black or non-finite colours.
pub(super) fn hue_saturation(p: [f64; 3]) -> Option<(f64, f64)> {
    let max = p[0].max(p[1]).max(p[2]);
    let min = p[0].min(p[1]).min(p[2]);
    if !(max.is_finite() && min.is_finite()) || max <= 0.0 {
        return None;
    }
    let d = max - min;
    if d <= 0.0 {
        return Some((0.0, 0.0));
    }
    let h = if max == p[0] {
        ((p[1] - p[2]) / d).rem_euclid(6.0)
    } else if max == p[1] {
        (p[2] - p[0]) / d + 2.0
    } else {
        (p[0] - p[1]) / d + 4.0
    };
    Some((h * 60.0, d / max))
}

/// Table resolution: 5° hue steps (a coarser grid blurred the lime shirt into neighbouring browns
/// that want the opposite shift), saturation 0, 0.25 … 1. Value is not an axis: tone is fitted separately.
const TABLE_HUES: usize = 72;

const TABLE_SATS: usize = 5;

/// Value levels (sRGB-encoded, as DNG tables with encoding 1): cameras turn dark yellows toward
/// orange but bright yellow-greens toward green, which one shift per hue averages away.
const TABLE_VALS: usize = 5;

/// Kernel widths around each table node (hue in degrees, saturation, encoded value).
const KERNEL_HUE: f64 = 2.5;

const KERNEL_SAT: f64 = 0.15;

const KERNEL_VAL: f64 = 0.12;

/// Kernel weight at which a node keeps half of its estimate; sparse nodes shrink to identity.
const SHRINK_WEIGHT: f64 = 5.0;

/// Fit hue shifts and saturation scales of the training pairs left after `matrix`, per (hue,
/// saturation) node, kernel-weighted and shrunk toward identity where the photo has few samples.
/// Saturation 0 stays identity, so neutrals are never tinted.
pub(super) fn fit_hue_sat(pairs: &[([f64; 3], [f64; 3])], matrix: &Mat3) -> Option<HsvTable> {
    let to = to_prophoto();
    let samples: Vec<(f64, f64, f64, f64, f64)> = pairs
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 3 != 0)
        .filter_map(|(_, (x, y))| {
            let p = to.apply(matrix.apply(*x));
            let (hp, sp) = hue_saturation(p)?;
            let value = f64::from(lightcraft_color::transfer::linear_to_srgb(p[0].max(p[1]).max(p[2]).min(1.0) as f32));
            let (ht, st) = hue_saturation(to.apply(*y))?;
            // hue is meaningless near neutral
            if sp < 0.08 || st < 0.02 {
                return None;
            }
            let shift = ((ht - hp + 180.0).rem_euclid(360.0) - 180.0).clamp(-30.0, 30.0);
            let log_scale = (st / sp).ln().clamp(-0.7, 0.7);
            Some((hp, sp.min(1.0), value, shift, log_scale))
        })
        .collect();
    if samples.len() < 64 {
        return None;
    }
    // Samples by table hue step: a node only looks at hues within its kernel's reach.
    let step = 360.0 / TABLE_HUES as f64;
    let mut by_hue: Vec<Vec<(f64, f64, f64, f64, f64)>> = vec![Vec::new(); TABLE_HUES];
    for sample in samples {
        if let Some(bin) = by_hue.get_mut(((sample.0.rem_euclid(360.0) / step) as usize).min(TABLE_HUES - 1)) {
            bin.push(sample);
        }
    }
    let reach = (4.0 * KERNEL_HUE / step).ceil() as usize + 1;
    use rayon::prelude::*;
    let data: Vec<[f32; 3]> = (0..TABLE_VALS * TABLE_HUES * TABLE_SATS)
        .into_par_iter()
        .map(|index| {
            let (v, h, s) = (index / (TABLE_HUES * TABLE_SATS), index / TABLE_SATS % TABLE_HUES, index % TABLE_SATS);
            if s == 0 {
                return [0.0, 1.0, 1.0];
            }
            let (val, hue, sat) = (v as f64 / (TABLE_VALS - 1) as f64, h as f64 * step, s as f64 / (TABLE_SATS - 1) as f64);
            let (mut weight, mut shift, mut log_scale) = (0.0, 0.0, 0.0);
            for offset in 0..=2 * reach {
                let Some(bin) = by_hue.get((h + TABLE_HUES * 2 + offset - reach) % TABLE_HUES) else { continue };
                for &(hp, sp, vp, dh, ls) in bin {
                    let dhue = (hp - hue + 180.0).rem_euclid(360.0) - 180.0;
                    if dhue.abs() > 4.0 * KERNEL_HUE {
                        continue;
                    }
                    let d2 = (dhue / KERNEL_HUE).powi(2) + ((sp - sat) / KERNEL_SAT).powi(2) + ((vp - val) / KERNEL_VAL).powi(2);
                    let k = (-0.5 * d2).exp() * sp;
                    weight += k;
                    shift += k * dh;
                    log_scale += k * ls;
                }
            }
            if weight <= 0.0 {
                return [0.0, 1.0, 1.0];
            }
            let shrink = 1.0 / (weight + SHRINK_WEIGHT);
            [(shift * shrink) as f32, (log_scale * shrink).exp() as f32, 1.0]
        })
        .collect();
    data.iter().all(|e| e.iter().all(|v| v.is_finite())).then_some(HsvTable {
        hue_divisions: TABLE_HUES,
        sat_divisions: TABLE_SATS,
        val_divisions: TABLE_VALS,
        data,
        srgb_value: true,
    })
}

/// CP2 (LightTable fork, temporary): a camera JPEG pixel teaches the second-generation table only when it lies inside
/// sRGB, away from where the JPEG clipped: brightest channel at most this (sRGB-encoded) …
const INTERIOR_MAX: f64 = 0.92;

/// … and an sRGB saturation (`1 - min / max`, encoded) at most this.
const INTERIOR_SATURATION: f64 = 0.9;

/// The table's sRGB saturation (as [`INTERIOR_SATURATION`], above 1 outside sRGB) over which a node relaxes to identity.
const EDGE_RAMP: (f64, f64) = (0.85, 1.0);

/// Table hues (ProPhoto HSV, degrees) held back towards identity ([`SKIN_HOLD`]), fully between the inner pair, not at all
/// outside the outer: skin. The fades are five nodes long: sunlit skin and sunset skies lie at 20° to 30°, where a
/// one-node fade gave a pixel the whole boost of the reds or none of it, so their grain came out as red specks (see
/// [`skin_hue_step`]).
const SKIN_HUES: [f64; 4] = [0.0, 25.0, 70.0, 95.0];

/// How much of the camera's own change of skin colour the table gives up. Held whole (until 2026-12-28) the measured
/// matrix alone can render skin grey-olive; not held it takes all of the camera JPEG's red.
const SKIN_HOLD: f64 = 0.5;

/// Width (standard deviation, degrees) of the table's last smoothing over hue: the fit's own node to node differences are
/// steps too.
const HUE_SMOOTHING: f64 = 6.0;

/// sRGB saturation of a linear sRGB colour, encoded: 0 grey, 1 on the edge of the gamut, above 1 outside it.
fn srgb_saturation(lin: [f64; 3]) -> Option<f64> {
    let (max, min) = (lin[0].max(lin[1]).max(lin[2]), lin[0].min(lin[1]).min(lin[2]));
    if !(max > 0.0 && min.is_finite()) {
        return None;
    }
    let ratio = min / max;
    Some(if ratio < 0.0 { 1.0 - ratio } else { 1.0 - f64::from(lightcraft_color::transfer::linear_to_srgb(ratio as f32)) })
}

/// The `pairs` whose camera JPEG pixel (linear Rec.2020) lies inside sRGB, away from where the JPEG clipped.
fn interior(pairs: &[([f64; 3], [f64; 3])]) -> Vec<([f64; 3], [f64; 3])> {
    use lightcraft_color::{REC2020, SRGB};
    let to_srgb = SRGB.from_xyz().mul(&REC2020.to_xyz());
    pairs
        .iter()
        .filter(|(_, y)| {
            let lin = to_srgb.apply(*y);
            let max = lin[0].max(lin[1]).max(lin[2]);
            f64::from(lightcraft_color::transfer::linear_to_srgb(max as f32)) <= INTERIOR_MAX
                && srgb_saturation(lin).is_some_and(|s| s <= INTERIOR_SATURATION)
        })
        .copied()
        .collect()
}

fn smoothstep(lo: f64, hi: f64, x: f64) -> f64 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// CP2: the hue/saturation table of a second-generation camera profile, after the camera's measured `matrix`. Fitted
/// ([`fit_hue_sat`]) only on the pairs whose camera JPEG pixel lies inside sRGB (the JPEG clips saturated colour onto
/// the sRGB edge, which taught the first generation to pull such reds down), then relaxed to identity towards the sRGB
/// edge and beyond it (keeping, on the edge, the saturation boost of the colour just inside), and in part at skin hues of
/// low and middle saturation ([`SKIN_HOLD`]), and smoothed over hue.
pub(crate) fn fit_hue_sat_interior(pairs: &[([f64; 3], [f64; 3])], matrix: &Mat3) -> Option<HsvTable> {
    use lightcraft_color::{D50, D65, PROPHOTO, SRGB, bradford};
    let inside = interior(pairs);
    let mut table = fit_hue_sat(&inside, matrix)?;
    let prophoto_to_srgb = SRGB.from_xyz().mul(&bradford(D50, D65)).mul(&PROPHOTO.to_xyz());
    let (hues, sats) = (table.hue_divisions, table.sat_divisions);
    let mut lifted = vec![None; table.data.len()];
    for (index, entry) in table.data.iter_mut().enumerate() {
        let (h, s) = (index / sats % hues, index % sats);
        let (hue, sat) = (h as f64 * 360.0 / hues as f64, s as f64 / (sats - 1).max(1) as f64);
        let edge = srgb_saturation(prophoto_to_srgb.apply(hsv_to_rgb(hue, sat))).map_or(1.0, |e| smoothstep(EDGE_RAMP.0, EDGE_RAMP.1, e));
        let skin_hue = smoothstep(SKIN_HUES[0], SKIN_HUES[1], hue) * (1.0 - smoothstep(SKIN_HUES[2], SKIN_HUES[3], hue));
        let skin = SKIN_HOLD * skin_hue * (1.0 - smoothstep(0.5, 1.0, sat));
        let keep = ((1.0 - edge) * (1.0 - skin)) as f32;
        *entry = [entry[0] * keep, 1.0 + (entry[1] - 1.0) * keep, 1.0 + (entry[2] - 1.0) * keep];
        // on the edge itself a colour keeps the saturation boost of the one less saturated (Canon's saturated reds
        // inside sRGB), never a cut: the JPEG gives no evidence there, and identity left LED reds short of colour
        if edge >= 1.0 && s > 0 {
            lifted[index] = Some(index - 1);
        }
    }
    for (index, from) in lifted.into_iter().enumerate() {
        if let Some(from) = from {
            let boost = table.data[from][1].max(1.0);
            table.data[index][1] = table.data[index][1].max(boost);
        }
    }
    smooth_over_hue(&mut table);
    Some(table)
}

/// Each entry of `table` becomes the mean of its hue neighbours, Gaussian of [`HUE_SMOOTHING`]; the scales by their logarithm.
fn smooth_over_hue(table: &mut HsvTable) {
    let (hues, sats) = (table.hue_divisions, table.sat_divisions);
    let degrees = 360.0 / hues as f64;
    let reach = (4.0 * HUE_SMOOTHING / degrees).ceil() as usize;
    let weights: Vec<f64> = (0..=2 * reach).map(|k| (-0.5 * ((k as f64 - reach as f64) * degrees / HUE_SMOOTHING).powi(2)).exp()).collect();
    let total: f64 = weights.iter().sum();
    let from = table.data.clone();
    for (index, entry) in table.data.iter_mut().enumerate() {
        let (v, h, s) = (index / (hues * sats), index / sats % hues, index % sats);
        let mean = |of: &dyn Fn([f32; 3]) -> f64| {
            let sum: f64 = weights.iter().enumerate().map(|(k, w)| w * of(from[(v * hues + (h + hues * 2 + k - reach) % hues) * sats + s])).sum();
            sum / total
        };
        let scale = |c: usize| mean(&move |e| f64::from(e[c]).ln()).exp() as f32;
        *entry = [mean(&|e| f64::from(e[0])) as f32, scale(1), scale(2)];
    }
}

/// Hues over which [`skin_hue_step`] looks, from the first up through 0° to the second: skin and warm skies, and the way there.
const STEP_HUES: (f64, f64) = (350.0, 110.0);

/// The largest change of `table`'s saturation scale between neighbouring hues ([`STEP_HUES`]) at one saturation and value,
/// per 5° of hue, and the hue it starts at. Smooth skin or sky lying on a large one comes out speckled.
pub(crate) fn skin_hue_step(table: &HsvTable) -> (f32, f64) {
    let (hues, sats) = (table.hue_divisions, table.sat_divisions);
    let degrees = 360.0 / hues as f64;
    let scale = |v: usize, h: usize, s: usize| table.data[(v * hues + h % hues) * sats + s][1];
    let mut largest = (0.0, 0.0);
    for h in (0..hues).filter(|h| !(STEP_HUES.1..STEP_HUES.0).contains(&(*h as f64 * degrees))) {
        for (v, s) in (0..table.val_divisions).flat_map(|v| (0..sats).map(move |s| (v, s))) {
            let step = (scale(v, h + 1, s) - scale(v, h, s)).abs() * (5.0 / degrees) as f32;
            if step > largest.0 {
                largest = (step, h as f64 * degrees);
            }
        }
    }
    largest
}

/// RGB of HSV `hue` (degrees) and `sat` at value 1.
fn hsv_to_rgb(hue: f64, sat: f64) -> [f64; 3] {
    let channel = |n: f64| {
        let k = (n + hue / 60.0).rem_euclid(6.0);
        1.0 - sat * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [channel(5.0), channel(3.0), channel(1.0)]
}

/// Kernel width of the chroma curve's nodes (display luminance) and the weight at which a node
/// keeps half of its estimate.
const CHROMA_KERNEL: f64 = 0.08;

const CHROMA_SHRINK: f64 = 2.0;

/// The look's tone curve with a chroma-by-display-luminance curve fitted to `pairs` (two thirds
/// train, one third held out), when that lowers the held-out error. Colourfulness is compared as
/// the distance from neutral of luminance-normalised RGB.
pub(super) fn fit_chroma(pairs: &[([f64; 3], [f64; 3])], look: &CameraLook) -> Option<CameraTone> {
    let correction = look.hue_sat.as_ref().and_then(HueSat::new);
    let scene = |x: &[f64; 3]| {
        let p = look.matrix.apply(*x);
        correction.as_ref().map_or(p, |c| c.apply(p.map(|v| v as f32)).map(f64::from))
    };
    let tone = ToneMap::camera(&look.tone, 0.0, 0.0, 0.0);
    let predict = |x: &[f64; 3]| displayed(scene(x), &tone);
    let chroma = |p: [f64; 3]| {
        let y = luma(p);
        (y > 0.0).then(|| p.iter().map(|v| (v / y - 1.0).powi(2)).sum::<f64>().sqrt())
    };
    let samples: Vec<(f64, f64, f64)> = pairs
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 3 != 0)
        .filter_map(|(_, (x, y))| {
            let p = predict(x);
            let (cp, cy) = (chroma(p)?, chroma(*y)?);
            (cp > 0.05).then(|| (luma(p), cp, (cy.max(1e-3) / cp).ln().clamp(0.05f64.ln(), 2.5f64.ln())))
        })
        .collect();
    if samples.len() < 64 {
        return None;
    }
    let mut curve = [1.0f32; lightcraft_pipeline::tone::CHROMA_N];
    for (j, node) in curve.iter_mut().enumerate() {
        let at = j as f64 / (lightcraft_pipeline::tone::CHROMA_N - 1) as f64;
        let (mut weight, mut sum) = (0.0, 0.0);
        for &(o, cp, log_ratio) in &samples {
            let k = (-0.5 * ((o - at) / CHROMA_KERNEL).powi(2)).exp() * cp;
            weight += k;
            sum += k * log_ratio;
        }
        *node = (sum / (weight + CHROMA_SHRINK)).exp() as f32;
    }
    let fitted = look.tone.with_chroma(curve)?;
    let with = ToneMap::camera(&fitted, 0.0, 0.0, 0.0);
    let error = |map: &ToneMap| -> f64 {
        pairs
            .iter()
            .step_by(3)
            .map(|(x, y)| {
                let p = displayed(scene(x), map);
                (0..3).map(|c| (p[c] - y[c]).powi(2)).sum::<f64>()
            })
            .sum()
    };
    let (before, after) = (error(&tone), error(&with));
    if lightcraft_pipeline::profiling() {
        eprintln!("[profile] ARW chroma curve {curve:?}: held-out error {before:.4} -> {after:.4}");
    }
    (after.is_finite() && after < before).then_some(fitted)
}

/// CP2: display luminance over which the second-generation chroma curve is held at identity or above.
const CHROMA_CAP_RAMP: (f64, f64) = (0.4, 0.6);

/// CP2 (LightTable fork, temporary): `look`'s chroma curve refitted ([`fit_chroma`]) on the `pairs` whose camera JPEG
/// pixel lies inside sRGB, then held at identity or above over the bright end ([`CHROMA_CAP_RAMP`]): where the JPEG
/// clipped or bleached a colour it taught the curve to take colour out that the scene had, which the first generation
/// imitates. Without enough such pairs the curve is the identity.
pub(super) fn fit_chroma_interior(pairs: &[([f64; 3], [f64; 3])], look: &CameraLook) -> Option<CameraTone> {
    let inside = interior(pairs);
    let plain = CameraLook { tone: look.tone.with_chroma([1.0; lightcraft_pipeline::tone::CHROMA_N])?, ..look.clone() };
    let fitted = fit_chroma(&inside, &plain).unwrap_or(plain.tone);
    let mut curve = *fitted.chroma();
    for (j, node) in curve.iter_mut().enumerate() {
        let at = j as f64 / (lightcraft_pipeline::tone::CHROMA_N - 1) as f64;
        let hold = smoothstep(CHROMA_CAP_RAMP.0, CHROMA_CAP_RAMP.1, at) as f32;
        *node += (node.max(1.0) - *node) * hold;
    }
    fitted.with_chroma(curve)
}

#[cfg(test)]
mod cp2_tests {
    use super::*;

    /// A second-generation table fitted to an invented camera whose JPEG raises the saturation of every colour by 1.4.
    fn vivid_camera_table() -> HsvTable {
        let from = to_prophoto().inverse().unwrap();
        let mut pairs = Vec::new();
        for hue in 0..360 {
            for sat in 1..=16 {
                for value in 1..=8 {
                    let (sat, value) = (0.04 * f64::from(sat), 0.08 * f64::from(value));
                    let colour = |s: f64| from.apply(hsv_to_rgb(f64::from(hue), s).map(|v| v * value));
                    pairs.push((colour(sat), colour(sat * 1.4)));
                }
            }
        }
        fit_hue_sat_interior(&pairs, &Mat3::IDENTITY).unwrap()
    }

    /// CP2: the way from the reds' boost to untouched skin and on to the yellow-greens is gradual: no saturation step
    /// over 0.12 between neighbouring hues. A one-node fade splits smooth skin.
    #[test]
    fn interior_table_fades_into_skin_without_a_saturation_step() {
        let table = vivid_camera_table();
        let boost = (0..TABLE_VALS).map(|v| table.data[(v * TABLE_HUES + 70) * TABLE_SATS + 2][1]).fold(0.0, f32::max);
        assert!(boost > 1.3, "the reds' boost (350°) is learnt: {boost}");
        let (step, hue) = skin_hue_step(&table);
        assert!(step <= 0.12, "saturation step {step:.3} at hue {hue}");
    }

    /// CP2: skin takes part of the camera's own boost (1.4 here): with none of it skin can be grey-olive, with all of it too
    /// red; and the reds past the fade keep it whole.
    #[test]
    fn interior_table_gives_skin_part_of_the_cameras_colour() {
        let table = &vivid_camera_table();
        let entry = |hue: usize| (1..TABLE_VALS - 1).map(move |v| table.data[(v * TABLE_HUES + hue / 5) * TABLE_SATS + 2][1]);
        for hue in [30, 45, 65] {
            assert!(entry(hue).all(|s| (1.12..1.26).contains(&s)), "hue {hue}: {:?}", entry(hue).collect::<Vec<_>>());
        }
        assert!(entry(340).all(|s| s > 1.25), "{:?}", entry(340).collect::<Vec<_>>());
    }

    /// [`skin_hue_step`] finds a step on either side of skin and across 0°, scales it to 5°, and ignores other hues.
    #[test]
    fn skin_hue_step_finds_the_step() {
        let table = |divisions: usize, from: f64, to: f64| HsvTable {
            hue_divisions: divisions,
            sat_divisions: 2,
            val_divisions: 1,
            data: (0..divisions * 2)
                .map(|i| {
                    let hue = (i / 2) as f64 * 360.0 / divisions as f64;
                    [0.0, if i % 2 == 1 && (from..to).contains(&hue) { 1.3 } else { 1.0 }, 1.0]
                })
                .collect(),
            srgb_value: false,
        };
        for (from, to, at) in [(0.0, 180.0, 355.0), (180.0, 360.0, 355.0), (100.0, 200.0, 95.0)] {
            let (step, hue) = skin_hue_step(&table(72, from, to));
            assert!((step - 0.3).abs() < 1e-4 && hue == at, "{from}..{to}: {step} at {hue}");
        }
        assert!((skin_hue_step(&table(36, 30.0, 200.0)).0 - 0.15).abs() < 1e-4, "10° nodes: half as steep");
        assert_eq!(skin_hue_step(&table(72, 200.0, 300.0)).0, 0.0);
    }

    /// CP2: smooth red skin at the table's skin edge (hue 26°, give or take a few with the raw's
    /// grain) keeps its smoothness: the table may not turn the grain into red specks.
    #[test]
    fn interior_table_does_not_speckle_red_skin() {
        let table = vivid_camera_table();
        let look = HueSat::new(&table).unwrap();
        let from = to_prophoto().inverse().unwrap();
        // distance from neutral of the luminance-normalised colour
        let chroma = |p: [f32; 3]| {
            let y = luminance_2020(p);
            p.iter().map(|v| (f64::from(v / y) - 1.0).powi(2)).sum::<f64>().sqrt()
        };
        // relative to the mean: a colour made stronger evenly is not speckled by it
        let spread = |v: &[f64]| {
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt() / mean
        };
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for i in 0..4000 {
            let grain = |k: usize| ((i * k) % 1009) as f64 / 1009.0 - 0.5;
            let colour = hsv_to_rgb(26.0 + 7.0 * grain(7), 0.5 + 0.03 * grain(13)).map(|v| 0.35 * v);
            let pixel = from.apply(colour).map(|v| v as f32);
            before.push(chroma(pixel));
            after.push(chroma(look.apply(pixel)));
        }
        let gain = spread(&after) / spread(&before);
        assert!(gain <= 1.35, "speckle gain {gain:.3}");
    }

    /// CP2: a camera JPEG that bleaches saturated reds and clips them onto the sRGB edge teaches the first-generation chroma curve to take
    /// colour out of them; the second generation learns only from the colours inside sRGB, so it leaves them alone.
    #[test]
    fn interior_chroma_curve_ignores_what_the_jpeg_clipped() {
        let tone = lightcraft_pipeline::tone::default_raw_camera_tone().unwrap();
        let look = CameraLook { matrix: Mat3::IDENTITY, tone, hue_sat: None, base_anchor: None };
        let map = ToneMap::camera(&look.tone, 0.0, 0.0, 0.0);
        let srgb = lightcraft_color::SRGB.from_xyz().mul(&lightcraft_color::REC2020.to_xyz());
        let back = srgb.inverse().unwrap();
        let pairs: Vec<_> = (0..6000)
            .map(|i| {
                let f = |k: usize| ((i * k) % 409) as f64 / 409.0;
                // narrow-band reds past sRGB among ordinary colours
                let scene = if i % 2 == 0 {
                    [0.05 + 0.4 * f(3), 0.004 * f(5), 0.006 * f(11)]
                } else {
                    [0.03 + 0.2 * f(7), 0.03 + 0.2 * f(13), 0.03 + 0.2 * f(17)]
                };
                // the camera bleaches the reds past sRGB (they stay past it) and clips them onto its edge
                let shown = displayed(scene, &map);
                let o = luma(shown);
                let shown = if i % 2 == 0 { shown.map(|v| o + (v - o) * 0.7) } else { shown };
                let jpeg = back.apply(srgb.apply(shown).map(|v| v.clamp(0.0, 1.0)));
                (scene, jpeg)
            })
            .collect();
        let first = fit_chroma(&pairs, &look).expect("the clipped reds teach a curve");
        assert!(first.chroma().iter().any(|k| *k < 0.9), "{:?}", first.chroma());
        let second = fit_chroma_interior(&pairs, &look).unwrap();
        assert!(second.chroma().iter().all(|k| *k > 0.97), "{:?}", second.chroma());
    }
}
