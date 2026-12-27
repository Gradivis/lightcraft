//! What the Point Color samples compare (upstream issue #7058).
//!
//! A sample is a mean over a few pixels ([`crate::colorops::sample_at`]). Compared with it one pixel at a time, the noise
//! of a high ISO raw or a scan leaves the sample's range and comes back from one pixel to the next: the change comes out
//! speckled, and weaker the larger the picture, since a smaller one has less noise. So each pixel is compared by the
//! colour round it, its noise averaged out, at a size that goes with the photo and not with the output: a preview and a
//! full-size export select the same. Where that average isn't the pixel's own surface (an edge, a wire, a small lamp) a
//! smaller average decides, and where that isn't either, the pixel itself: the change follows edges and thin lines.
//!
//! Only the comparison changes; the pixel moved is the photo's own, so its noise stays as it was. A photo without
//! samples renders as before, bit for bit. The GPU port is `guide_k` (`map.wgsl`), over the `finish` kernel's own colours.

use lightcraft_color::perceptual::{lab_to_lch, lch_to_lab, oklab_from_2020, oklab_to_2020};
use lightcraft_develop::DevelopSettings;
use lightcraft_raster::{Plane, Rgb32f, blur};

use crate::Prepared;
use crate::colorops::{ColorInput, ColorOps, PointK};
use crate::finish::{FinishParams, Stop, finish_with};

/// The view the averages are sized for: they span the same part of the photo at every output size.
const REF_LONG: f64 = 2560.0;

/// Sigma of the wide average, in pixels of a [`REF_LONG`] view.
const SIGMA: f64 = 3.0;

/// How far apart ([`apart`]) two averages of one surface are at most: they count as different from half of this, and wholly
/// at all of it.
pub const SAME_SURFACE: f32 = 0.05;

/// With more noise than that allows for, they count as different from this many times what the small average is expected to
/// be off by, and wholly at twice as far.
pub const NOISE_MARGIN: f32 = 1.25;

/// Sigma of the wide average in output pixels, at `px_per_long` output pixels along the photo's long edge.
pub fn wide_sigma(px_per_long: f64) -> f32 {
    (SIGMA * px_per_long / REF_LONG) as f32
}

/// The small average is a square of `2 r + 1` output pixels: 3 across in a [`REF_LONG`] view.
pub fn near_radius(px_per_long: f64) -> usize {
    ((px_per_long / REF_LONG).round() as usize).clamp(1, 4)
}

/// The distance of two OkLab colours, lightness at half its weight as in a colour range mask.
#[inline]
fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d: [f32; 3] = std::array::from_fn(|c| a[c] - b[c]);
    (0.25 * d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

#[inline]
fn towards(from: [f32; 3], to: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|c| from[c] + (to[c] - from[c]) * t)
}

/// 0 where two averages up to `from` apart are of one surface, 1 where they are at least twice as far.
#[inline]
fn differs(a: [f32; 3], b: [f32; 3], from: f32) -> f32 {
    let t = (apart(a, b) / from - 1.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The colour each pixel of `lab` is compared by.
fn guide(lab: &Rgb32f, px_per_long: f64) -> Rgb32f {
    let (w, h) = (lab.width, lab.height);
    let wide = blur::gaussian(lab, wide_sigma(px_per_long));
    let r = near_radius(px_per_long);
    let k = 1.0 / ((2 * r + 1) * (2 * r + 1)) as f32;
    let mut out = Rgb32f::new(w, h);
    crate::for_rows(&mut out.data, w, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let mut near = [0.0f32; 3];
            let mut square = 0.0f32;
            for dy in 0..=2 * r {
                let line = (y + dy).saturating_sub(r).min(h - 1) * w;
                for dx in 0..=2 * r {
                    let q = lab.data[line + (x + dx).saturating_sub(r).min(w - 1)];
                    near = std::array::from_fn(|c| near[c] + q[c]);
                    square += apart(q, [0.0; 3]).powi(2);
                }
            }
            let near = near.map(|v| v * k);
            let (own, wide) = (lab.data[y * w + x], wide.data[y * w + x]);
            // (the error of a mean: the spread of what it is of, over the root of how many)
            let error = ((square * k - apart(near, [0.0; 3]).powi(2)).max(0.0) * k).sqrt();
            let fine = towards(near, own, differs(own, near, 0.5 * SAME_SURFACE));
            *px = towards(wide, fine, differs(near, wide, (0.5 * SAME_SURFACE).max(NOISE_MARGIN * error)));
        }
    });
    out
}

/// [`PointK::apply`] at a weight that isn't the colour's own.
#[inline]
fn shift(k: &PointK, [l, c, h]: [f32; 3], w: f32) -> [f32; 3] {
    use std::f32::consts::{PI, TAU};
    if w <= 0.0 {
        return [l, c, h];
    }
    let turn = (h - k.h + PI).rem_euclid(TAU) - PI;
    let c = c + w * k.var * (c - k.c);
    [l + w * (k.var * (l - k.l) + k.dl), (c * (1.0 + w * k.sat)).max(0.0), h + w * (k.var * turn + k.dh)]
}

/// The colour tools with Point Color samples among them, split where the samples act.
pub(crate) struct PointGuide {
    /// The mixer, which comes before the samples.
    mixer: craft_develop::colorops::ColorOps,
    /// What comes after them.
    after: craft_develop::colorops::ColorOps,
    /// OkLab, per output pixel.
    at: Vec<[f32; 3]>,
}

impl PointGuide {
    /// `None` without samples: [`ColorOps::apply`] then does all of it. `exact`: as in [`finish_with`].
    pub fn new(p: &Prepared, fp: &FinishParams, exact: bool) -> Option<PointGuide> {
        if fp.ops.points.is_empty() {
            return None;
        }
        let mut after = fp.ops.0.clone();
        after.points = Vec::new();
        after.mixer = false;
        Some(PointGuide { mixer: before_points(&fp.ops), after, at: seen(p, fp, exact) })
    }

    /// [`ColorOps::apply`] of output pixel `i`. The colour it is compared by goes through the samples too, so each
    /// sample sees what the ones before it made of the photo.
    #[inline]
    pub fn apply(&self, ops: &ColorOps, i: usize, rgb: [f32; 3], local_sat: f32, local_hue: f32) -> [f32; 3] {
        let mut lch = lab_to_lch(oklab_from_2020(self.mixer.apply(rgb, 0.0, 0.0)));
        let mut seen = lab_to_lch(self.at[i]);
        for k in &ops.points {
            let w = k.weight(seen[0], seen[1], seen[2]);
            lch = shift(k, lch, w);
            seen = shift(k, seen, w);
        }
        self.after.apply(oklab_to_2020(lch_to_lab(lch)), local_sat, local_hue)
    }
}

/// What every pixel is compared by, before any sample.
fn seen(p: &Prepared, fp: &FinishParams, exact: bool) -> Vec<[f32; 3]> {
    let mixer = before_points(&fp.ops);
    let data = finish_with(p, fp, exact, Stop::Color(ColorInput::Mixer), |_, _, rgb| oklab_from_2020(mixer.apply(rgb, 0.0, 0.0)));
    guide(&Rgb32f { width: p.img.width, height: p.img.height, data }, p.px_per_long).data
}

/// What a sample added after those in `fp` would compare, OkLab per output pixel.
pub(crate) fn compared(p: &Prepared, fp: &FinishParams) -> Vec<[f32; 3]> {
    let mut at = seen(p, fp, false);
    for lab in &mut at {
        *lab = lch_to_lab(after_samples(&fp.ops.points, lab_to_lch(*lab)));
    }
    at
}

/// A guide colour as the samples `ks` leave it.
fn after_samples(ks: &[PointK], lch: [f32; 3]) -> [f32; 3] {
    ks.iter().fold(lch, |lch, k| shift(k, lch, k.weight(lch[0], lch[1], lch[2])))
}

/// How much each pixel belongs to the range of sample `i` of `s`, for [`crate::Overlay::PointColorRange`]. Measured where
/// the sample acts, so what comes later (Vibrance, colour grading, a mask's colour, fitting a lamp into the output space)
/// neither hides a colour that is changed nor shows one that is not. `at`: the guide, OkLab per pixel of a `w` wide render.
pub fn range(at: &[[f32; 3]], w: usize, s: &DevelopSettings, i: usize) -> Option<Plane> {
    let resolved = |p| PointK::new(&crate::bridge::to_craft_point_color(p));
    let this = resolved(s.point_colors.get(i)?);
    let before: Vec<PointK> = s.point_colors.iter().take(i).filter(|p| !p.is_neutral()).map(resolved).collect();
    let mut out = Plane::new(w, at.len() / w.max(1));
    crate::for_rows(&mut out.data, w, |y, row| {
        for (v, lab) in row.iter_mut().zip(&at[y * w..]) {
            let [l, c, h] = after_samples(&before, lab_to_lch(*lab));
            *v = this.weight(l, c, h);
        }
    });
    Some(out)
}

/// [`range`] on the CPU render `p`.
pub(crate) fn range_of(p: &Prepared, fp: &FinishParams, s: &DevelopSettings, i: usize) -> Option<Plane> {
    s.point_colors.get(i)?;
    range(&seen(p, fp, false), p.img.width, s, i)
}

/// `ops` up to the samples: the mixer alone.
fn before_points(ops: &ColorOps) -> craft_develop::colorops::ColorOps {
    let mut mixer = ops.0.clone();
    mixer.points = Vec::new();
    (mixer.vibrance, mixer.saturation, mixer.bw, mixer.grading) = (0.0, 0.0, None, None);
    mixer
}

#[cfg(test)]
mod tests {
    use crate::{DeepSamples, OutputDepth, PixelWindow, RenderRequest, SourceInfo, render};
    use lightcraft_develop::{DevelopSettings, PointColor};
    use lightcraft_geom::Point;
    use lightcraft_raster::Rgb32f;

    const ORANGE: [f32; 3] = [0.40, 0.17, 0.07];
    const BLUE: [f32; 3] = [0.07, 0.15, 0.42];
    const W: usize = 2560;
    const H: usize = 640;

    /// Orange up to the middle, then blue, with a line of the other colour 3 pixels wide down each half, and noise of
    /// `noise` of each channel's own value.
    fn chart(noise: f32) -> Rgb32f {
        Rgb32f::from_fn(W, H, |x, y| {
            let line = (W / 4..W / 4 + 3).contains(&x) || (3 * W / 4..3 * W / 4 + 3).contains(&x);
            let c = if (x < W / 2) != line { ORANGE } else { BLUE };
            std::array::from_fn(|k| {
                let n = (x * 3 + y * 7919 * 3 + k).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let n = (n ^ (n >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 40;
                c[k] * (1.0 + noise * (n as f32 / (1 << 24) as f32 * 2.0 - 1.0))
            })
        })
    }

    /// The share of the orange's change every pixel gets, 0 to 1: it only darkens, by 0.2 of OkLab lightness.
    fn shares(src: &Rgb32f, req: &RenderRequest) -> Rgb32f {
        let info = SourceInfo::default();
        let plain = DevelopSettings::default();
        let [lum, chroma, hue] =
            crate::colorops::sample(&chart(0.0), &info, &plain, Point::new(0.1, 0.5), crate::colorops::ColorInput::Point).expect("a pick");
        let pick =
            PointColor { lum: f64::from(lum), chroma: f64::from(chroma), hue: f64::from(hue).to_degrees(), lum_shift: -100.0, ..Default::default() };
        let moved = DevelopSettings { point_colors: vec![pick], ..plain.clone() };
        let lightness = |s: &DevelopSettings| {
            let deep = render(src, &info, s, &RenderRequest { depth: OutputDepth::F32Linear, ..*req }).deep.expect("a float render");
            let DeepSamples::F32(v) = deep.samples else { panic!("not float") };
            let to_working = lightcraft_color::SRGB.to_space(&lightcraft_color::REC2020);
            let l = v.as_chunks::<3>().0.iter().map(|c| lightcraft_color::perceptual::oklab_from_2020(to_working.apply_f32(*c))[0]);
            (deep.width, deep.height, l.collect::<Vec<f32>>())
        };
        let ((width, height, a), (_, _, b)) = (lightness(&plain), lightness(&moved));
        Rgb32f { width, height, data: a.iter().zip(&b).map(|(a, b)| [(a - b) / 0.2; 3]).collect() }
    }

    /// Mean and spread over the columns `from..to` (fractions of the width).
    fn over(s: &Rgb32f, from: f64, to: f64) -> (f32, f32) {
        let at = |v: f64| (v * s.width as f64) as usize;
        let v: Vec<f32> = s.data.chunks(s.width).flat_map(|row| row[at(from)..at(to)].iter().map(|p| p[0])).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (mean, (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt())
    }

    #[test]
    fn noise_neither_speckles_the_change_nor_weakens_it_at_full_size() {
        let noisy = chart(0.4);
        let full = shares(&noisy, &RenderRequest::fit(W, H));
        let small = shares(&noisy, &RenderRequest::fit(W / 3, H / 3));
        let ((mean, spread), (preview, _)) = (over(&full, 0.02, 0.23), over(&small, 0.02, 0.23));
        assert!(mean > 0.9 && spread < 0.1, "the picked colour gets {mean} of its change, spread {spread}");
        assert!((mean - preview).abs() < 0.03, "{mean} at full size, {preview} in a preview");
        let (other, _) = over(&full, 0.52, 0.73);
        assert!(other < 0.01, "the other colour gets {other}");
    }

    #[test]
    fn the_change_stops_at_an_edge_and_follows_a_thin_line() {
        for noise in [0.0, 0.2] {
            let s = shares(&chart(noise), &RenderRequest::fit(W, H));
            let column = |x: usize| over(&s, (x as f64 + 0.1) / W as f64, (x as f64 + 1.1) / W as f64).0;
            for x in W / 2 - 12..W / 2 - 1 {
                assert!(column(x) > 0.85, "noise {noise}: {} at {} px inside the edge", column(x), W / 2 - x);
            }
            for x in W / 2 + 1..W / 2 + 12 {
                assert!(column(x) < 0.05, "noise {noise}: {} at {} px outside the edge", column(x), x - W / 2);
            }
            let (own, others) = (column(3 * W / 4 + 1), column(W / 4 + 1));
            assert!(own > 0.85 && others < 0.05, "noise {noise}: a line of the colour {own}, of the other {others}");
        }
    }

    /// The shown range is where a change lands, whatever comes after it: Vibrance, Saturation and grading move the finished
    /// colours, and Display P3 writes them as other numbers.
    #[test]
    fn the_shown_range_is_where_the_change_is_made() {
        use crate::{OutputSpace, Overlay};
        let src = chart(0.0);
        let info = SourceInfo::default();
        let mut s = DevelopSettings::default();
        (s.color.vibrance, s.color.saturation) = (60.0, -45.0);
        (s.grading.global.hue, s.grading.global.sat) = (200.0, 60.0);
        let [lum, chroma, hue] =
            crate::colorops::sample(&src, &info, &s, Point::new(0.1, 0.5), crate::colorops::ColorInput::Point).expect("a pick").map(f64::from);
        s.point_colors.push(PointColor { lum, chroma, hue: hue.to_degrees(), lum_shift: -60.0, ..Default::default() });
        for space in [OutputSpace::Srgb, OutputSpace::DisplayP3] {
            let req = RenderRequest { space, ..RenderRequest::fit(W, H) };
            let plain = DevelopSettings { point_colors: Vec::new(), ..s.clone() };
            let [before, after] = [&plain, &s].map(|s| render(&src, &info, s, &req).image);
            let shown = render(&src, &info, &s, &RenderRequest { overlay: Overlay::PointColorRange(0), ..req }).image;
            let (mut inside, mut outside) = (0, 0);
            for ((a, b), v) in before.data.iter().zip(&after.data).zip(&shown.data) {
                let colourful = |p: &[u8; 4]| p[..3].iter().max().unwrap_or(&0) - p[..3].iter().min().unwrap_or(&0);
                let moved = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
                // (what is in between is partly in the range, and partly grey)
                if moved > 25 {
                    inside += 1;
                    assert!((0..3).all(|c| a[c].abs_diff(v[c]) <= 4), "{space:?}: {a:?} is changed and shown as {v:?}");
                } else if moved <= 1 {
                    outside += 1;
                    assert!(colourful(v) <= 1, "{space:?}: {a:?} is not changed and shown as {v:?}");
                }
            }
            assert!(inside > W * H / 3 && outside > W * H / 3, "{inside} inside, {outside} outside");
        }
    }

    #[test]
    fn a_window_selects_as_the_whole_picture_does() {
        let noisy = chart(0.4);
        let whole = shares(&noisy, &RenderRequest::fit(W, H));
        let (x0, y0, margin) = (W / 2 - 200, 100, 16);
        let window = shares(&noisy, &RenderRequest { window: Some(PixelWindow { x: x0, y: y0, w: 400, h: 300 }), ..RenderRequest::fit(W, H) });
        assert_eq!((window.width, window.height), (400, 300));
        for y in margin..300 - margin {
            for x in margin..400 - margin {
                let (a, b) = (window.data[y * 400 + x][0], whole.data[(y0 + y) * W + x0 + x][0]);
                assert!((a - b).abs() < 0.01, "{x},{y}: {a} in the window, {b} in the whole");
            }
        }
    }
}
