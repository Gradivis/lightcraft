//! Separable resampling with precomputed filter weights.
//!
//! [`Filter::Lanczos3Held`] is Lanczos-3 for scene-linear pictures. Plain Lanczos-3 has negative lobes, and
//! in linear light a lamp or the sun is many times brighter than what is next to it: a lobe over it takes
//! more than the pixel has, which draws a dark rim round the light (Mitchell's weaker lobes do it too, from a
//! few stops over the surroundings). Two limits per output pixel and channel, in each of the two passes:
//!
//! - a tap past one output pixel away (in the lobes) counts in full up to [`LOBE_LIMIT`] times the weighted mean of the
//!   taps within it; past that it falls back towards the mean, so a light the pixel does not cover hardly changes it.
//!   Ordinary texture stays under the limit and keeps the whole filter;
//! - the result stays within the range of the samples up to one output pixel away, so a hard edge neither
//!   overshoots nor undershoots.
//!
//! It sharpens brightness only. What keeps the finest detail keeps the finest noise, and a photo's colour noise shrunk with
//! it showed as red and blue specks in smooth skies that Mitchell averages away, while the eye reads next to no detail from
//! colour at that size. So [`resize`] takes the colour of an RGB picture from [`Filter::Bilinear`] (a tent as wide as the
//! reduction, without lobes, so without coloured rims either) and lays it on ([`Pixel::with_colour_of`]).

use std::ops::Range;

use crate::{Image, par_rows};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Box,
    Bilinear,
    Mitchell,
    Lanczos3,
    /// Lanczos-3 without its rims at hard edges and round lights, for brightness; colour is averaged (see the module docs).
    Lanczos3Held,
}

impl Filter {
    fn support(self) -> f32 {
        match self {
            Filter::Box => 0.5,
            Filter::Bilinear => 1.0,
            Filter::Mitchell => 2.0,
            Filter::Lanczos3 | Filter::Lanczos3Held => 3.0,
        }
    }
    /// The filter's weight at distance `x` (pixels of the source).
    pub(crate) fn eval(self, x: f32) -> f32 {
        let x = x.abs();
        match self {
            Filter::Box => {
                if x <= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Filter::Bilinear => (1.0 - x).max(0.0),
            Filter::Mitchell => {
                let (b, c) = (1.0 / 3.0, 1.0 / 3.0);
                if x < 1.0 {
                    ((12.0 - 9.0 * b - 6.0 * c) * x * x * x + (-18.0 + 12.0 * b + 6.0 * c) * x * x + (6.0 - 2.0 * b)) / 6.0
                } else if x < 2.0 {
                    ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + (8.0 * b + 24.0 * c)) / 6.0
                } else {
                    0.0
                }
            }
            Filter::Lanczos3 | Filter::Lanczos3Held => {
                if x == 1.0 || x == 2.0 {
                    0.0
                } else if x < 1e-6 {
                    1.0
                } else if x < 3.0 {
                    let px = std::f32::consts::PI * x;
                    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
                } else {
                    0.0
                }
            }
        }
    }
}

/// Contributions for each output coordinate: (first source index, weights) — the exact taps
/// [`resize`] uses (GPU kernels upload these tables). [`Filter::Lanczos3Held`] also needs [`near_taps`].
pub fn weights(src: usize, dst: usize, filter: Filter) -> Vec<(usize, Vec<f32>)> {
    let scale = src as f32 / dst as f32;
    let fscale = scale.max(1.0);
    let support = filter.support() * fscale;
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale;
            let lo = ((center - support).floor() as isize).max(0) as usize;
            let hi = ((center + support).ceil() as usize).min(src);
            let mut w: Vec<f32> = (lo..hi).map(|j| filter.eval((j as f32 + 0.5 - center) / fscale)).collect();
            let sum: f32 = w.iter().sum();
            if sum.abs() > 1e-8 {
                w.iter_mut().for_each(|v| *v /= sum);
            } else if !w.is_empty() {
                let n = w.len() as f32;
                w.iter_mut().for_each(|v| *v = 1.0 / n);
            }
            (lo, w)
        })
        .collect()
}

/// How many times the mean of the middle of the kernel a tap of [`Filter::Lanczos3Held`]'s lobes may be and still count in
/// full. Lower takes detail from contrasty texture, higher leaves more of the rim on it.
pub const LOBE_LIMIT: f32 = 4.0;

/// The taps up to one output pixel away from each output coordinate, as ranges of its [`weights`]: what holds
/// [`Filter::Lanczos3Held`].
pub fn near_taps(src: usize, dst: usize) -> Vec<Range<usize>> {
    let scale = src as f32 / dst as f32;
    // (a little over, so that taps exactly one pixel away are in on both sides for every output pixel)
    let reach = scale.max(1.0) * 1.001;
    weights(src, dst, Filter::Lanczos3Held)
        .iter()
        .enumerate()
        .map(|(i, (lo, w))| {
            let center = (i as f32 + 0.5) * scale;
            let near = |k: &usize| ((lo + k) as f32 + 0.5 - center).abs() <= reach;
            let first = (0..w.len()).find(near).unwrap_or(0);
            first..first + (first..w.len()).take_while(near).count()
        })
        .collect()
}

/// What a lobe tap `s` counts as beside near taps of mean `mean`.
#[inline]
fn lobe_tap(s: f32, mean: f32) -> f32 {
    let limit = mean.max(mean * LOBE_LIMIT);
    if s <= limit {
        s
    } else if mean > 0.0 {
        mean + (limit - mean) * (limit / s)
    } else {
        mean
    }
}

/// Pixel types that can be resampled (linear combination).
pub trait Pixel: Copy + Default + Send + Sync {
    fn zero() -> Self;
    fn madd(self, o: Self, w: f32) -> Self;
    /// `f` of the two pixels' values, channel by channel.
    fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self;
    /// This pixel's brightness with the colour of another; itself where a pixel has no colour.
    fn with_colour_of(self, _colour: Self) -> Self {
        self
    }
}

/// How soon [`Pixel::with_colour_of`] stops scaling a colour with its brightness: the weights, beside the square of the
/// colour's own brightness, of the square of the change and of that of the noise seen in the colour; then how many times
/// further above zero than its lowest channel is below the strongest one may be for all of that to count as noise; and by how
/// many times as much as the strongest channel, or the brightness, moved the scaling may move that channel (unless another
/// would end up below zero).
pub const COLOUR_FADE: [f32; 4] = [0.25, 16.0, 6.0, 1.5];

/// Linear Rec.2020 `p` with the colour of `colour`: `colour` scaled with the brightness, and what is still missing of the
/// brightness of `p` added as grey.
///
/// A colour well clear of black is scaled by the ratio of the two brightnesses (within a sixteenth for a change of up to a
/// half, and closer the smaller it is). Round black both are noise, their ratio is anything at all, and scaling by it would
/// multiply the colour noise by a random factor from pixel to pixel; so the scale goes back to 1 as the brightness gets small
/// beside the change in it, or beside the noise. All of them shrink together with the exposure, so no level of noise is assumed,
/// and the scale has no steps.
///
/// The noise shows as a channel below zero. But a clean colour outside Rec.2020 (a blue or cyan LED) has one too, and must keep
/// its detail: there it is a small part of the strongest channel, or `p` is the same colour, only darker or lighter. Noise has
/// neither, so it is counted for no more than both allow. (The brightness can't tell: a strong blue has next to none.)
///
/// For the same reason a little noise in the red and green of a strong blue is a large part of its brightness, and scaling by that
/// would put it into the blue many times over. So the strongest channel is moved by little more than it moved in `p`, or than the
/// brightness did where that is more. Clean detail moves it by as much as the scaling does, and is kept.
///
/// Nor is a channel taken below zero in a colour that has none there (fine dark stripes on a saturated light). In one that has,
/// noise, it may get twice as far below: held to where it was, noise would be cut back on that side alone and tint black. This
/// comes last, and may take the strongest channel down further than the limit above.
#[inline]
fn colour_on(p: [f32; 3], colour: [f32; 3]) -> [f32; 3] {
    let luma = |p: [f32; 3]| 0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2];
    let (to, from) = (luma(p), luma(colour));
    let least = colour[0].min(colour[1]).min(colour[2]);
    let (change, below) = (to - from, least.min(0.0));
    let mut scale = 1.0;
    if from > 0.0 {
        let [weigh_change, weigh_noise, times, hold] = COLOUR_FADE;
        let most = |p: [f32; 3]| p[0].max(p[1]).max(p[2]);
        let strongest = most(colour);
        let part = (times * -below / strongest).min(1.0);
        let ratio = (to / from).clamp(0.0, 4.0);
        let off = |c: usize| (p[c] - colour[c] * ratio).abs();
        let noise = (-below * (part * part) * (part * part)).min(off(0).max(off(1)).max(off(2)));
        // (in parts of the largest of the three, whose square may be out of range)
        let unit = from.max(change.abs()).max(noise);
        let (f, d, n) = (from / unit, change / unit, noise / unit);
        let limit = hold * ((most(p) - strongest).abs().max(change.abs()) / strongest);
        scale += (d * f / (f * f + weigh_change * d * d + weigh_noise * n * n)).max(-limit).min(limit);
    }
    if from > least {
        scale = scale.min((to - 2.0 * below).max(0.0) / (from - least));
    }
    let grey = to - from * scale;
    colour.map(|v| v * scale + grey)
}

impl Pixel for f32 {
    fn zero() -> Self {
        0.0
    }
    #[inline]
    fn madd(self, o: Self, w: f32) -> Self {
        self + o * w
    }
    #[inline]
    fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        f(self, o)
    }
}

impl Pixel for [f32; 3] {
    fn zero() -> Self {
        [0.0; 3]
    }
    #[inline]
    fn madd(self, o: Self, w: f32) -> Self {
        [self[0] + o[0] * w, self[1] + o[1] * w, self[2] + o[2] * w]
    }
    #[inline]
    fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        [f(self[0], o[0]), f(self[1], o[1]), f(self[2], o[2])]
    }
    #[inline]
    fn with_colour_of(self, colour: Self) -> Self {
        colour_on(self, colour)
    }
}

impl Pixel for [f32; 4] {
    fn zero() -> Self {
        [0.0; 4]
    }
    #[inline]
    fn madd(self, o: Self, w: f32) -> Self {
        [self[0] + o[0] * w, self[1] + o[1] * w, self[2] + o[2] * w, self[3] + o[3] * w]
    }
    #[inline]
    fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        [f(self[0], o[0]), f(self[1], o[1]), f(self[2], o[2]), f(self[3], o[3])]
    }
    #[inline]
    fn with_colour_of(self, colour: Self) -> Self {
        let [r, g, b] = colour_on([self[0], self[1], self[2]], [colour[0], colour[1], colour[2]]);
        [r, g, b, self[3]]
    }
}

/// Resize to `w × h` (separable; horizontal pass then vertical pass, or the other way round when
/// that intermediate would be far larger: widening a tall, narrow strip kept every source row at
/// the new width, gigabytes from a small source).
pub fn resize<T: Pixel>(img: &Image<T>, w: usize, h: usize, filter: Filter) -> Image<T> {
    let (w, h) = (w.max(1), h.max(1));
    if img.width == w && img.height == h {
        return img.clone();
    }
    let mut out = passes(img, w, h, filter);
    if filter == Filter::Lanczos3Held {
        let colour = passes(img, w, h, Filter::Bilinear);
        par_rows(&mut out.data, w, |y, row| {
            for (o, c) in row.iter_mut().zip(colour.row(y)) {
                *o = o.with_colour_of(*c);
            }
        });
    }
    out
}

/// The two passes of [`resize`], every channel with `filter`.
fn passes<T: Pixel>(img: &Image<T>, w: usize, h: usize, filter: Filter) -> Image<T> {
    if w.saturating_mul(img.height) > img.width.saturating_mul(h).saturating_mul(4) {
        return horizontal(&vertical(img, h, filter), w, filter);
    }
    vertical(&horizontal(img, w, filter), h, filter)
}

/// Each row resampled to `w` wide.
fn horizontal<T: Pixel>(img: &Image<T>, w: usize, filter: Filter) -> Image<T> {
    let wx = weights(img.width, w, filter);
    let mut tmp = Image::<T>::new(w, img.height);
    if filter == Filter::Lanczos3Held {
        let nears = near_taps(img.width, w);
        par_rows(&mut tmp.data, w, |y, row| {
            let src = img.row(y);
            for ((o, (lo, ws)), near) in row.iter_mut().zip(&wx).zip(&nears) {
                *o = held(&src[*lo..*lo + ws.len()], ws, near);
            }
        });
        return tmp;
    }
    par_rows(&mut tmp.data, w, |y, row| {
        let src = img.row(y);
        for (x, o) in row.iter_mut().enumerate() {
            let (lo, ws) = &wx[x];
            let mut acc = T::zero();
            for (k, wt) in ws.iter().enumerate() {
                acc = acc.madd(src[lo + k], *wt);
            }
            *o = acc;
        }
    });
    tmp
}

/// One output pixel of [`Filter::Lanczos3Held`] from its taps.
fn held<T: Pixel>(taps: &[T], ws: &[f32], near: &Range<usize>) -> T {
    let (mut lo, mut hi) = (taps[near.start], taps[near.start]);
    let (mut acc, mut sum) = (T::zero(), 0.0);
    for (&s, wt) in taps[near.clone()].iter().zip(&ws[near.clone()]) {
        lo = lo.zip(s, f32::min);
        hi = hi.zip(s, f32::max);
        acc = acc.madd(s, *wt);
        sum += wt;
    }
    let mean = acc.zip(acc, |v, _| v / sum);
    for k in (0..near.start).chain(near.end..taps.len()) {
        acc = acc.madd(taps[k].zip(mean, lobe_tap), ws[k]);
    }
    acc.zip(lo, f32::max).zip(hi, f32::min)
}

/// Each column resampled to `h` tall with [`Filter::Lanczos3Held`]: [`held`], a row of columns at a time.
fn vertical_held<T: Pixel>(img: &Image<T>, h: usize) -> Image<T> {
    let w = img.width;
    let wy = weights(img.height, h, Filter::Lanczos3Held);
    let nears = near_taps(img.height, h);
    let mut out = Image::<T>::new(w, h);
    par_rows(&mut out.data, w, |y, row| {
        let ((first, ws), near) = (&wy[y], &nears[y]);
        let mut lo = img.row(first + near.start).to_vec();
        let mut hi = lo.clone();
        row.fill(T::zero());
        for k in near.clone() {
            for (((o, l), u), s) in row.iter_mut().zip(&mut lo).zip(&mut hi).zip(img.row(first + k)) {
                *l = l.zip(*s, f32::min);
                *u = u.zip(*s, f32::max);
                *o = o.madd(*s, ws[k]);
            }
        }
        let sum: f32 = ws[near.clone()].iter().sum();
        let mean: Vec<T> = row.iter().map(|o| o.zip(*o, |v, _| v / sum)).collect();
        for k in (0..near.start).chain(near.end..ws.len()) {
            for ((o, s), m) in row.iter_mut().zip(img.row(first + k)).zip(&mean) {
                *o = o.madd(s.zip(*m, lobe_tap), ws[k]);
            }
        }
        for ((o, l), u) in row.iter_mut().zip(&lo).zip(&hi) {
            *o = o.zip(*l, f32::max).zip(*u, f32::min);
        }
    });
    out
}

/// Each column resampled to `h` tall.
fn vertical<T: Pixel>(img: &Image<T>, h: usize, filter: Filter) -> Image<T> {
    if filter == Filter::Lanczos3Held {
        return vertical_held(img, h);
    }
    let w = img.width;
    let wy = weights(img.height, h, filter);
    let mut out = Image::<T>::new(w, h);
    par_rows(&mut out.data, w, |y, row| {
        let (lo, ws) = &wy[y];
        row.fill(T::zero());
        for (k, wt) in ws.iter().enumerate() {
            let src = img.row(lo + k);
            for (o, s) in row.iter_mut().zip(src) {
                *o = o.madd(*s, *wt);
            }
        }
    });
    out
}

/// Fit within `max_w × max_h` preserving aspect (never upscales).
pub fn fit<T: Pixel>(img: &Image<T>, max_w: usize, max_h: usize, filter: Filter) -> Image<T> {
    let s = (max_w as f64 / img.width as f64).min(max_h as f64 / img.height as f64).min(1.0);
    let w = ((img.width as f64 * s).round() as usize).max(1);
    let h = ((img.height as f64 * s).round() as usize).max(1);
    resize(img, w, h, filter)
}

/// 2× box downsample (pyramid level).
pub fn half<T: Pixel>(img: &Image<T>) -> Image<T> {
    let w = img.width.div_ceil(2).max(1);
    let h = img.height.div_ceil(2).max(1);
    let mut out = Image::<T>::new(w, h);
    par_rows(&mut out.data, w, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (sx, sy) = (2 * x as isize, 2 * y as isize);
            *o = T::zero()
                .madd(img.get_clamped(sx, sy), 0.25)
                .madd(img.get_clamped(sx + 1, sy), 0.25)
                .madd(img.get_clamped(sx, sy + 1), 0.25)
                .madd(img.get_clamped(sx + 1, sy + 1), 0.25);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widening_a_tall_strip_resamples_its_columns_first() {
        // 1 × 400 000 to 4000 × 8: horizontal-first kept 400 000 rows of 4000 (25 GB of RGBA f32)
        let mut strip = Image::<[f32; 4]>::new(1, 400_000);
        strip.data.iter_mut().for_each(|p| *p = [0.25, 0.5, 0.75, 1.0]);
        let out = resize(&strip, 4000, 8, Filter::Mitchell);
        assert_eq!((out.width, out.height), (4000, 8));
        assert!(out.data.iter().all(|p| (p[1] - 0.5).abs() < 1e-3), "a flat strip stays flat");
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct OffsetPixel(f32);

    impl Default for OffsetPixel {
        fn default() -> Self {
            Self(1.0)
        }
    }

    impl Pixel for OffsetPixel {
        fn zero() -> Self {
            Self(0.0)
        }
        fn madd(self, o: Self, w: f32) -> Self {
            Self(self.0 + o.0 * w)
        }
        fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self {
            Self(f(self.0, o.0))
        }
    }

    #[test]
    fn vertical_accumulator_uses_pixel_zero_not_default() {
        let img = Image { width: 1, height: 2, data: vec![OffsetPixel(3.0), OffsetPixel(7.0)] };
        let out = vertical(&img, 1, Filter::Box);
        assert_eq!(out.data, vec![OffsetPixel(5.0)]);
    }

    #[test]
    fn lanczos_is_zero_at_integer_distances_one_and_two() {
        assert_eq!(Filter::Lanczos3.eval(1.0), 0.0);
        assert_eq!(Filter::Lanczos3.eval(2.0), 0.0);
        let weights = weights(5, 5, Filter::Lanczos3);
        assert!(weights.iter().all(|(_, ws)| ws.iter().filter(|w| **w != 0.0).count() == 1));
    }

    #[test]
    fn constant_image_stays_constant() {
        let img = Image::<f32>::filled(37, 21, 0.42);
        for f in [Filter::Box, Filter::Bilinear, Filter::Mitchell, Filter::Lanczos3, Filter::Lanczos3Held] {
            for (w, h) in [(10, 7), (80, 40), (37, 21), (1, 1)] {
                let r = resize(&img, w, h, f);
                assert!(r.data.iter().all(|v| (v - 0.42).abs() < 1e-5), "{f:?} {w}x{h}");
            }
        }
    }

    #[test]
    fn downscale_preserves_mean() {
        let img = Image::<f32>::from_fn(64, 64, |x, y| ((x * 7 + y * 3) % 11) as f32 / 10.0);
        let mean = img.data.iter().sum::<f32>() / img.len() as f32;
        let r = resize(&img, 16, 16, Filter::Lanczos3);
        let m2 = r.data.iter().sum::<f32>() / r.len() as f32;
        assert!((mean - m2).abs() < 0.01);
        let hh = half(&img);
        assert_eq!((hh.width, hh.height), (32, 32));
        let m3 = hh.data.iter().sum::<f32>() / hh.len() as f32;
        assert!((mean - m3).abs() < 1e-5);
    }

    /// Leaves-like texture (within a stop or so) with lamps many times brighter, and the same without them.
    fn lamps(lamp: f32) -> (Image<[f32; 3]>, Image<[f32; 3]>) {
        let texture = |x: usize, y: usize| {
            let n = ((x * 7919 + y * 104_729) ^ (x * y * 31)) % 97;
            [0.03 * (1.0 + n as f32 / 97.0); 3]
        };
        let lit = |x: usize, y: usize| (30..42).contains(&(x % 60)) && (20..33).contains(&(y % 60));
        let dark = Image::from_fn(480, 360, texture);
        let with = Image::from_fn(480, 360, |x, y| if lit(x, y) { [lamp; 3] } else { texture(x, y) });
        (dark, with)
    }

    /// How much darker (as a share) the lamps make the output pixels that no lamp covers: the rim.
    fn worst_rim(lamp: f32, (w, h): (usize, usize), filter: Filter) -> f32 {
        let (dark, with) = lamps(lamp);
        let (a, b) = (resize(&dark, w, h, filter), resize(&with, w, h, filter));
        a.data.iter().zip(&b.data).map(|(a, b)| 1.0 - b[1] / a[1]).fold(0.0, f32::max)
    }

    #[test]
    fn held_lanczos_draws_no_dark_rim_round_lights() {
        for size in [(430, 322), (240, 180), (120, 90), (70, 52)] {
            for lamp in [1.0, 20.0] {
                let held = worst_rim(lamp, size, Filter::Lanczos3Held);
                assert!(held < 0.25, "{size:?}, lamp {lamp}: {held}");
                assert!(worst_rim(lamp, size, Filter::Lanczos3) > 1.0, "plain Lanczos-3 goes below black here");
            }
        }
    }

    /// Next to a hard edge the result stays between its two sides, at any reduction and phase.
    #[test]
    fn held_lanczos_stays_within_a_hard_edge() {
        let img = Image::<f32>::from_fn(300, 200, |x, y| if 3 * x + y < 500 { 0.1 } else { 4.0 });
        for (w, h) in [(290, 193), (200, 133), (150, 100), (61, 41), (330, 220)] {
            let r = resize(&img, w, h, Filter::Lanczos3Held);
            assert!(r.data.iter().all(|v| (0.1..=4.0).contains(v)), "{w}x{h}");
        }
    }

    /// A raw's black areas hold zeros and small negative samples: the result stays finite and among them.
    #[test]
    fn held_lanczos_takes_samples_at_and_below_zero() {
        let img = Image::<f32>::from_fn(200, 200, |x, y| if (x / 9 + y / 9) % 2 == 0 { -0.01 } else { 0.0 });
        for (w, h) in [(180, 180), (100, 100), (37, 37)] {
            let r = resize(&img, w, h, Filter::Lanczos3Held);
            assert!(r.data.iter().all(|v| (-0.01..=0.0).contains(v)), "{w}x{h}");
        }
    }

    /// Away from lights the hold costs little of the detail Lanczos-3 keeps over Mitchell.
    #[test]
    fn held_lanczos_keeps_the_detail_of_lanczos() {
        let (texture, _) = lamps(1.0);
        let contrast = |w: usize, h: usize, f: Filter| {
            let r = resize(&texture, w, h, f);
            let d = |a: [f32; 3], b: [f32; 3]| f64::from(a[1] - b[1]).powi(2);
            (4..h - 4)
                .flat_map(|y| (4..w - 4).map(move |x| (x, y)))
                .map(|(x, y)| d(r.get(x, y), r.get(x + 1, y)) + d(r.get(x, y), r.get(x, y + 1)))
                .sum::<f64>()
        };
        for (w, h) in [(430, 322), (240, 180), (120, 90)] {
            let [soft, sharp, held] = [Filter::Mitchell, Filter::Lanczos3, Filter::Lanczos3Held].map(|f| contrast(w, h, f));
            assert!(held > 0.85 * sharp, "{w}x{h}: held {held} vs Lanczos {sharp}");
            assert!(held > 1.2 * soft, "{w}x{h}: held {held} vs Mitchell {soft}");
        }
    }

    #[test]
    fn held_lanczos_works_the_same_on_rows_and_columns() {
        let (_, img) = lamps(20.0);
        let turned = Image::from_fn(img.height, img.width, |x, y| img.get(y, x));
        for n in [300, 240, 97] {
            let (a, b) = (horizontal(&img, n, Filter::Lanczos3Held), vertical(&turned, n, Filter::Lanczos3Held));
            assert!((0..img.height).all(|y| (0..n).all(|x| a.get(x, y) == b.get(y, x))), "{n}");
        }
    }

    /// A flat colour with sensor-like noise of its own in every channel, and the spread of colour (each channel less the
    /// luminance) and of luminance it is shrunk with.
    fn noise_after(w: usize, h: usize, filter: Filter) -> (f64, f64) {
        let noise = |x: usize, y: usize, c: usize| {
            let mut n = (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b) ^ (c as u32 + 1).wrapping_mul(0xc2b2_ae35);
            n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
            n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
            (n ^ (n >> 15)) as f32 / u32::MAX as f32 - 0.5
        };
        let base = [0.02f32, 0.03, 0.08];
        let img = Image::from_fn(480, 360, |x, y| std::array::from_fn(|c| base[c] + 0.03 * noise(x, y, c)));
        let r = resize(&img, w, h, filter);
        let spread = |v: Vec<f64>| {
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
        };
        let y = |p: &[f32; 3]| f64::from(0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2]);
        let colour = (0..3).map(|c| spread(r.data.iter().map(|p| f64::from(p[c]) - y(p)).collect())).sum();
        (colour, spread(r.data.iter().map(y).collect()))
    }

    /// The sharp filter's lobes keep more of the finest detail, and of the noise: colour noise is no detail, so none of it
    /// is kept that Mitchell would have averaged away.
    #[test]
    fn held_lanczos_sharpens_brightness_not_colour_noise() {
        for (w, h) in [(430, 322), (335, 251), (240, 180), (120, 90)] {
            let ((soft, soft_y), (held, held_y)) = (noise_after(w, h, Filter::Mitchell), noise_after(w, h, Filter::Lanczos3Held));
            assert!(held <= soft, "{w}x{h}: colour noise {held} against Mitchell's {soft}");
            assert!(held_y > 1.1 * soft_y, "{w}x{h}: brightness is still the sharp filter's: {held_y} against {soft_y}");
        }
    }

    /// The colour comes from a filter with no lobes, so a coloured light leaves no tint of its opposite beside it: bright ones,
    /// and ones no brighter than the lobes count in full, on a textured wall (a flat one hides a rim: it is out of its range).
    #[test]
    fn held_lanczos_draws_no_coloured_rim_round_a_coloured_light() {
        let (wall, _) = lamps(1.0);
        let lit = |x: usize, y: usize| (30..42).contains(&(x % 60)) && (20..33).contains(&(y % 60));
        for light in [[20.0, 0.5, 0.1], [0.12, 0.03, 0.03]] {
            let img = Image::from_fn(480, 360, |x, y| if lit(x, y) { light } else { wall.get(x, y) });
            for (w, h) in [(430, 322), (240, 180), (120, 90)] {
                let r = resize(&img, w, h, Filter::Lanczos3Held);
                let rim = r.data.iter().map(|p| p[1].max(p[2]) / p[0] - 1.0).fold(0.0, f32::max);
                assert!(rim < 0.001, "{light:?}, {w}x{h}: {rim} more green or blue than red");
            }
        }
    }

    /// What the colour is laid on keeps its own brightness, at any brightness, and no value runs away near black.
    #[test]
    fn colour_laid_on_a_pixel_keeps_its_brightness() {
        let y = |p: [f32; 3]| 0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2];
        for sharp in [[0.4f32, 0.2, 0.1], [0.001, 0.002, -0.001], [-0.002, 0.0, 0.001], [30.0, 2.0, 1.0]] {
            for colour in [[0.1f32, 0.3, 0.2], [0.01, -0.0038, -0.0008], [0.0, 0.0, 0.0], [-0.01, 0.001, 0.01]] {
                let p = sharp.with_colour_of(colour);
                assert!((y(p) - y(sharp)).abs() <= 1e-5 * (1.0 + y(sharp).abs()), "{sharp:?} {colour:?}: {p:?}");
                let most = colour.iter().chain(&sharp).fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(p.iter().all(|v| v.abs() <= 4.0 * most), "{sharp:?} {colour:?}: {p:?}");
            }
        }
    }

    /// Normal noise of spread 1, of its own in every channel.
    fn gaussian(x: usize, y: usize, c: usize) -> f32 {
        let even = |k: usize| {
            let mut n =
                (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b) ^ (2 * c as u32 + k as u32).wrapping_mul(0xc2b2_ae35);
            n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
            n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
            ((n ^ (n >> 15)) as f32 + 0.5) / u32::MAX as f32
        };
        (-2.0 * even(1).ln()).max(0.0).sqrt() * (std::f32::consts::TAU * even(2)).cos()
    }

    /// The spread of colour (each channel less the luminance), summed over the channels.
    fn colour_spread(img: &Image<[f32; 3]>) -> f64 {
        let y = |p: &[f32; 3]| f64::from(0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2]);
        let n = img.len() as f64;
        (0..3)
            .map(|c| {
                let of = |p: &[f32; 3]| f64::from(p[c]) - y(p);
                let mean = img.data.iter().map(of).sum::<f64>() / n;
                (img.data.iter().map(|p| (of(p) - mean).powi(2)).sum::<f64>() / n).sqrt()
            })
            .sum()
    }

    /// Round black the brightness is all noise, above and below zero, and says nothing of how strong the colour is: scaling the
    /// colour by it multiplied the colour noise by up to 1.4.
    #[test]
    fn held_lanczos_keeps_colour_noise_down_in_black() {
        for tint in [[1.0f32; 3], [0.7, 1.0, 2.6]] {
            for (signal, most) in [(0.0f32, 1.05), (0.5, 1.1), (1.0, 1.03), (2.0, 0.98), (8.0, 0.98)] {
                let img = Image::from_fn(480, 360, |x, y| std::array::from_fn(|c| 0.006 * (signal * tint[c] + gaussian(x, y, c))));
                for (w, h) in [(430, 322), (335, 251), (240, 180), (120, 90)] {
                    let [soft, held] = [Filter::Mitchell, Filter::Lanczos3Held].map(|f| colour_spread(&resize(&img, w, h, f)));
                    println!("tint {tint:?}, signal {signal} of the noise, {w}x{h}: colour noise {:.3} of Mitchell's", held / soft);
                    assert!(held <= most * soft, "tint {tint:?}, signal {signal}, {w}x{h}: {:.3} of Mitchell's", held / soft);
                }
            }
        }
    }

    /// Noise round black has no colour on average, and gets none.
    #[test]
    fn held_lanczos_gives_noise_round_black_no_tint() {
        let img = Image::from_fn(720, 480, |x, y| [0, 1, 2].map(|c| 0.006 * gaussian(x, y, c)));
        for (w, h) in [(645, 430), (360, 240), (180, 120)] {
            let r = resize(&img, w, h, Filter::Lanczos3Held);
            let mean = |c: usize| r.data.iter().map(|p| f64::from(p[c])).sum::<f64>() / r.len() as f64 / 0.006;
            println!("{w}x{h}: red {:.4}, blue {:.4} of the noise over green", mean(0) - mean(1), mean(2) - mean(1));
            assert!((mean(0) - mean(1)).abs() < 0.035 && (mean(2) - mean(1)).abs() < 0.035, "{w}x{h}");
        }
    }

    /// Dark stripes on a saturated light, finer than an output pixel: the colour goes down with the brightness, so the channels
    /// the light has next to nothing of don't end up below zero.
    #[test]
    fn held_lanczos_takes_no_channel_below_zero_in_fine_dark_stripes() {
        let pictures: [fn(usize, usize) -> [f32; 3]; 3] = [
            |x, _| if x % 5 < 2 { [0.02, 0.001, 0.0005] } else { [1.0, 0.03, 0.01] },
            |x, y| if (x + y) % 3 < 1 { [0.01, 0.0005, 0.0] } else { [2.0, 0.02, 0.0] },
            |x, y| if (x + 2 * y) % 7 < 3 { [0.0, 0.001, 0.02] } else { [0.0, 0.02, 1.5] },
        ];
        for (i, picture) in pictures.into_iter().enumerate() {
            let img = Image::from_fn(480, 360, picture);
            for (w, h) in [(430, 322), (335, 251), (240, 180), (180, 135), (120, 90)] {
                let r = resize(&img, w, h, Filter::Lanczos3Held);
                let below = r.data.iter().flatten().filter(|v| **v < -1e-6).count();
                assert_eq!(below, 0, "picture {i}, {w}x{h}");
            }
        }
    }

    /// Clean lights outside Rec.2020 (blue, cyan, red, green and magenta LEDs) have a channel below zero without any noise.
    const OUTSIDE: [[f32; 3]; 6] =
        [[-0.05, 0.02, 1.0], [-0.02, 0.06, 0.9], [-0.3, 0.6, 0.9], [1.0, -0.05, -0.02], [-0.25, 1.0, -0.08], [0.8, -0.1, 0.9]];

    /// Strong blues, whose brightness is 1 to 7 % of their blue: a 450 nm LED, two more outside Rec.2020, and one inside it.
    const BLUES: [[f32; 3]; 4] = [[0.068, -0.08, 1.0], [-0.05, -0.05, 1.0], [-0.05, 0.02, 1.0], [0.0, 0.02, 1.0]];

    /// Strong reds: a deep red LED outside Rec.2020, and one inside it.
    const REDS: [[f32; 3]; 2] = [[1.0, -0.2, 0.05], [1.0, 0.02, 0.1]];

    /// A light outside Rec.2020 keeps the detail a grey one has, in its strongest channel too, clean or with a little noise, and
    /// gets no more of it than a tenth.
    #[test]
    fn held_lanczos_keeps_the_detail_of_colours_outside_the_gamut() {
        for (depth, noise) in [(0.15, 0.0), (0.4, 0.0), (0.4, 0.03)] {
            let texture = |x: usize, y: usize| 1.0 + depth * gaussian(x, y, 0).clamp(-2.0, 2.0);
            for (w, h) in [(430, 322), (240, 180), (120, 90)] {
                let spread = |colour: [f32; 3], c: usize, f: Filter| {
                    let at = |x: usize, y: usize| [0, 1, 2].map(|c| colour[c] * texture(x, y) + noise * gaussian(x, y, c + 1));
                    let r = resize(&Image::from_fn(480, 360, at), w, h, f);
                    let mean = r.data.iter().map(|p| f64::from(p[c])).sum::<f64>() / r.len() as f64;
                    (r.data.iter().map(|p| (f64::from(p[c]) - mean).powi(2)).sum::<f64>() / r.len() as f64).sqrt()
                };
                let gain = |colour, c| spread(colour, c, Filter::Lanczos3Held) / spread(colour, c, Filter::Mitchell);
                let grey = gain([1.0; 3], 0);
                for colour in OUTSIDE.into_iter().chain(BLUES) {
                    let strongest = (0..3).max_by(|a, b| colour[*a].total_cmp(&colour[*b])).unwrap();
                    let of = gain(colour, strongest);
                    println!("{colour:?}, texture {depth}, noise {noise}, {w}x{h}: detail {of:.3} of Mitchell's, grey {grey:.3}");
                    // (the first two blues are hardly brighter than black, so their brightness says less of their detail, and noise
                    // of 0.03 is more than all of it)
                    let least = match BLUES[..2].contains(&colour) {
                        true if noise > 0.0 => 0.83,
                        true => 0.88,
                        false => 0.97,
                    };
                    let held = least * grey..1.1 * grey;
                    assert!(held.contains(&of), "{colour:?}, texture {depth}, noise {noise}, {w}x{h}: {of:.3}, grey {grey:.3}");
                }
            }
        }
    }

    /// A strong blue has next to no brightness, so a little noise in red and green is a large part of it: scaling the blue by that
    /// made the noise of a flat blue light up to 12 times Mitchell's. So it is with a deep red, though less.
    #[test]
    fn held_lanczos_keeps_noise_out_of_a_strong_blue_or_red() {
        for (colour, most) in BLUES.into_iter().chain(REDS).zip([1.35, 1.25, 1.5, 1.75, 1.6, 1.5]) {
            let strongest = (0..3).max_by(|a, b| colour[*a].total_cmp(&colour[*b])).unwrap();
            let spread = |img: &Image<[f32; 3]>| {
                let mean = img.data.iter().map(|p| f64::from(p[strongest])).sum::<f64>() / img.len() as f64;
                (img.data.iter().map(|p| (f64::from(p[strongest]) - mean).powi(2)).sum::<f64>() / img.len() as f64).sqrt()
            };
            for noise in [0.01, 0.03] {
                let img = Image::from_fn(480, 360, |x, y| [0, 1, 2].map(|c| colour[c] + noise * gaussian(x, y, c)));
                for (w, h) in [(430, 322), (335, 251), (240, 180), (120, 90)] {
                    let [soft, held] = [Filter::Mitchell, Filter::Lanczos3Held].map(|f| resize(&img, w, h, f));
                    let (of, colours) = (spread(&held) / spread(&soft), colour_spread(&held) / colour_spread(&soft));
                    println!("{colour:?}, noise {noise}, {w}x{h}: its noise {of:.3} of Mitchell's, colour noise {colours:.3}");
                    assert!(of < most && colours < 1.06, "{colour:?}, noise {noise}, {w}x{h}: {of:.3}, colour {colours:.3}");
                }
            }
        }
    }

    /// The scale itself where each number of the rule decides it, worked out apart from this code.
    #[test]
    fn a_colour_is_scaled_by_as_much_as_the_rule_says() {
        let cases = [
            // three times as bright
            ([1.2, 0.6, 0.3], [0.4, 0.2, 0.1], 2.00000),
            // a quarter as bright
            ([0.1, 0.05, 0.025], [0.4, 0.2, 0.1], 0.34247),
            // noise, in full
            ([1.5, 0.1, 0.3], [1.0, -0.2, 1.0], 1.07851),
            // nine tenths of it
            ([1.5, 0.1, 0.3], [1.0, -0.15, 1.0], 1.25932),
            // six tenths
            ([1.5, 0.1, 0.3], [1.0, -0.1, 1.0], 1.71624),
            // noise as far as the colours differ
            ([1.2, -0.2, 1.2], [1.0, -0.2, 1.0], 1.03206),
            // blue up by 0.01, brightness by more
            ([0.0, 0.04, 1.01], [0.0, 0.02, 1.0], 1.02123),
            // brightness alone
            ([0.0, 0.04, 1.0], [0.0, 0.02, 1.0], 1.02034),
            // blue down by 0.02
            ([0.02, 0.005, 0.98], [0.02, 0.02, 1.0], 0.97000),
            // red down by 0.02
            ([0.98, 0.0, 0.1], [1.0, 0.02, 0.1], 0.97000),
            // green up by 0.01, brightness by more
            ([-0.48, 1.01, 0.12], [-0.5, 1.0, 0.1], 1.01983),
        ];
        for (sharp, colour, scale) in cases {
            let (sharp, colour): ([f32; 3], [f32; 3]) = (sharp, colour);
            let p = sharp.with_colour_of(colour);
            let got = (p[2] - p[1]) / (colour[2] - colour[1]);
            assert!((got - scale).abs() < 5e-4, "{sharp:?} {colour:?}: {got}, not {scale}");
        }
    }

    /// How much [`colour_on`] scales `colour` for a sharp pixel of the same colour `ratio` times as bright.
    fn scale_at(colour: [f32; 3], ratio: f32) -> f32 {
        let p = colour.map(|v| ratio * v).with_colour_of(colour);
        (p[0] - p[2]) / (colour[0] - colour[2])
    }

    /// Dark and light detail in a clean colour outside Rec.2020 scale it as they do one inside, and no change makes a colour more
    /// than twice as strong.
    #[test]
    fn clean_colours_outside_the_gamut_scale_with_the_brightness() {
        let inside = [0.4, 0.2, 0.1];
        for ratio in [0.2, 0.5, 0.7, 0.9, 1.1, 1.4, 1.8] {
            for colour in OUTSIDE.into_iter().chain(BLUES[..3].iter().copied()) {
                let (scale, same) = (scale_at(colour, ratio), scale_at(inside, ratio));
                assert!((scale - same).abs() < 0.03, "{colour:?} at {ratio}: {scale}, inside {same}");
            }
        }
        for ratio in [2.0, 3.0, 5.0, 100.0] {
            let scale = scale_at(inside, ratio);
            assert!(scale < 2.001, "{ratio}: {scale}");
        }
    }

    /// The exposure changes nothing, from next to nothing to values whose squares are out of range.
    #[test]
    fn colour_is_laid_on_the_same_at_any_exposure() {
        for i in 0..10_000 {
            let at = |k: usize| [0, 1, 2].map(|c| (i % 4) as f32 + gaussian(i, k, c));
            let (sharp, colour) = (at(0), at(1));
            let one = sharp.with_colour_of(colour);
            for by in [1e-30f32, 1e-20, 1e20, 1e30, 1e37] {
                let p = sharp.map(|v| v * by).with_colour_of(colour.map(|v| v * by)).map(|v| v / by);
                assert!((0..3).all(|c| (p[c] - one[c]).abs() < 1e-3), "{sharp:?} {colour:?} times {by}: {p:?}, {one:?}");
            }
        }
        for (to, from) in [(2e19f32, 3e19f32), (1e30, 2e30), (5e37, 1e37), (1e-38, 2e-38)] {
            let p = [to; 3].with_colour_of([from; 3]);
            assert!(p[0].is_finite() && p[0] == p[1] && p[1] == p[2] && (p[0] / to - 1.0).abs() < 1e-3, "{to} {from}: {p:?}");
        }
    }

    /// The rule itself, over colours of every strength, round black too: brightness exact, greys grey, alpha untouched, no channel
    /// below zero in a colour that has none there, colour in step with the brightness where there is some, and no jump between
    /// neighbouring values.
    #[test]
    fn colour_is_laid_on_evenly_from_black_to_light() {
        let y = |p: [f32; 3]| 0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2];
        for i in 0..200_000usize {
            let size = 10f32.powi((i % 7) as i32 - 5);
            let at = |k: usize| [0, 1, 2].map(|c| size * ((i / 7 % 4) as f32 + gaussian(i, k, c)));
            let (sharp, colour) = (at(0), at(1));
            let p = sharp.with_colour_of(colour);
            let big = sharp.iter().chain(&colour).fold(0.0f32, |m, v| m.max(v.abs()));
            assert!((y(p) - y(sharp)).abs() <= 1e-5 * big, "{sharp:?} {colour:?}: {p:?}");
            let least = (2.0 * colour.iter().fold(0.0f32, |m, v| m.min(*v))).min(y(sharp));
            assert!(p.iter().all(|v| *v >= least - 1e-5 * big), "{sharp:?} {colour:?}: {p:?}");
            let step = size * 1e-3;
            let nudged = sharp.map(|v| v + step).with_colour_of(colour.map(|v| v - step));
            let jump = p.iter().zip(nudged).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(jump < 0.05 * big, "{sharp:?} {colour:?}: {p:?}, then {nudged:?}");
            let grey = sharp.with_colour_of([colour[0]; 3]);
            assert!(grey[0] == grey[1] && grey[1] == grey[2], "{grey:?}");
            let [r, g, b, a] = [sharp[0], sharp[1], sharp[2], 0.3].with_colour_of([colour[0], colour[1], colour[2], 0.9]);
            assert_eq!(([r, g, b], a), (p, 0.3));
        }
        let colour = [0.4f32, 0.2, 0.1];
        for ratio in [0.5f32, 0.7, 0.9, 1.1, 1.3, 1.6] {
            let p = [ratio * y(colour); 3].with_colour_of(colour);
            let scale = (p[0] - y(p)) / (colour[0] - y(colour));
            assert!((scale / ratio - 1.0).abs() < 1.0 / 16.0, "{ratio}: {scale}, {p:?}");
        }
        assert_eq!([0.0f32; 3].with_colour_of([0.0; 3]), [0.0; 3]);
        assert!([1e-30f32; 3].with_colour_of([2e-30, 1e-30, 1e-30]).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn fit_keeps_aspect() {
        let img = Image::<f32>::new(4000, 3000);
        let r = fit(&img, 400, 400, Filter::Box);
        assert_eq!((r.width, r.height), (400, 300));
        let small = fit(&Image::<f32>::new(10, 5), 400, 400, Filter::Box);
        assert_eq!((small.width, small.height), (10, 5));
    }
}
