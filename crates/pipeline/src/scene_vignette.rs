//! VIG1 (LightTable fork process V1012, temporary): a darkening post-crop vignette as Camera Raw applies it, a gain on scene
//! light before the tone map. Up to V1011 it multiplies the finished picture, which takes much less off a
//! corner at moderate amounts. Lightening vignettes and Paint Overlay keep the earlier maths (`finish::Vig`).
//!
//! The constants are fitted to vignettes on a flat grey frame of 3:2 through Camera Raw; `docs/camera-raw-v1012.md` has the
//! numbers, and what lies between them and was not measured.

use lightcraft_develop::{DevelopSettings, Process, VignetteStyle};

/// The gain is `1 − depth` to this power.
pub const POWER: f32 = 1.685;
/// How deep Amount `a` (0..1) goes in the corner at Feather 50 and less: `a (DEPTH.0 − DEPTH.1 a^DEPTH.2)`.
const DEPTH: (f32, f32, f32) = (1.311, 0.36, 1.743);
/// The distance at which half of it is reached, at Midpoint 50 and Feather 50; and what Midpoint adds per 1.
const CENTRE: (f32, f32) = (0.932, 0.614);
/// How fast it falls: the logistic's width at Feather 0, and what Feather adds per 1.
const WIDTH: (f32, f32) = (-0.006, 0.254);
const WIDTH_MIN: f32 = 0.004;
/// What Feather adds to the centre per 1 below 50; and to the centre and the depth from 50 to 100.
const FEATHER_BELOW: f32 = -0.127;
const FEATHER_ABOVE: (f32, f32) = (0.567, 0.336);
/// The distance of the corner on an ellipse that touches all four sides.
const CORNER: f32 = std::f32::consts::SQRT_2;
/// The deepest, so the gain stays over 0 (about 13 stops).
pub const DEEPEST: f32 = 0.995;
/// Highlights protects scene luminances from the first to the second (stops over grey), about 0.4 to 1 on the display.
pub const PROTECTED_EV: (f32, f32) = (0.2, 2.5);
/// The largest exponent (WGSL leaves an overflow open).
pub const EXPONENT_MAX: f32 = 60.0;

/// The vignette resolved for a frame's shape (read by the GPU kernel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneVignette {
    /// What the two coordinates, −1..1 over the frame, are scaled by: 1 and 1 is an ellipse that touches every side.
    pub scale: [f32; 2],
    /// Of the distance `(|x|^p + |y|^p)^(1/p)`: 2, or more for a negative Roundness.
    pub roundness: f32,
    pub centre: f32,
    pub width: f32,
    pub depth: f32,
    /// 0..1, Highlight Priority only.
    pub highlights: f32,
}

#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Whether the vignette of `s` is this one: it then comes before the curves and the colour tools.
pub fn applies(s: &DevelopSettings) -> bool {
    s.process.process() >= Process::V1012 && s.vignette.amount < 0.0 && s.vignette.style != VignetteStyle::PaintOverlay
}

impl SceneVignette {
    /// For a whole frame of `aspect` (width over height); `None` where the earlier maths applies or nothing does.
    pub fn new(s: &DevelopSettings, aspect: f32) -> Option<SceneVignette> {
        if !applies(s) {
            return None;
        }
        let v = &s.vignette;
        let part = |v: f64| (v / 100.0) as f32;
        let (amount, midpoint, feather, round) = (part(-v.amount).min(1.0), part(v.midpoint), part(v.feather), part(v.roundness));
        // Roundness 0 is the ellipse, 100 a circle that touches the long sides' ends
        let circle = round.clamp(0.0, 1.0);
        let (sx, sy) = (1.0 + (aspect - 1.0) * circle, 1.0 + (1.0 / aspect - 1.0) * circle);
        let above = (feather - 0.5).max(0.0) / 0.5;
        let width = (WIDTH.0 + WIDTH.1 * feather).max(WIDTH_MIN);
        let centre = CENTRE.0 + CENTRE.1 * (midpoint - 0.5) + FEATHER_BELOW * (feather - 0.5).min(0.0) + FEATHER_ABOVE.0 * above;
        let mut vignette = SceneVignette {
            scale: [sx.max(1.0) / sx.max(sy), sy.max(1.0) / sx.max(sy)],
            roundness: 2.0 + (-round).max(0.0) * 6.0,
            centre,
            width,
            depth: 1.0,
            highlights: if v.style == VignetteStyle::HighlightPriority { part(v.highlights) } else { 0.0 },
        };
        vignette.depth = amount * (DEPTH.0 - DEPTH.1 * amount.powf(DEPTH.2)) * (1.0 + FEATHER_ABOVE.1 * above) / vignette.reached(CORNER);
        Some(vignette)
    }

    /// The share of the depth reached at `distance`.
    #[inline]
    fn reached(&self, distance: f32) -> f32 {
        1.0 / (1.0 + ((self.centre - distance) / self.width).min(EXPONENT_MAX).exp())
    }

    /// One axis's share of the distance, for a coordinate −1..1 over the whole frame.
    pub fn axis(&self, at: f32, horizontal: bool) -> f32 {
        let a = (at * self.scale[usize::from(!horizontal)]).abs();
        if self.roundness == 2.0 { a * a } else { a.powf(self.roundness) }
    }

    /// The gain on scene light where the two axes add up to `axes`, for a scene luminance `y` (after exposure).
    #[inline]
    pub fn gain(&self, axes: f32, y: f32) -> f32 {
        let distance = if self.roundness == 2.0 { axes.sqrt() } else { axes.powf(1.0 / self.roundness) };
        let gain = (1.0 - (self.depth * self.reached(distance)).min(DEEPEST)).powf(POWER);
        if self.highlights == 0.0 {
            return gain;
        }
        let ev = (y.max(1e-9) / crate::tone::GREY).log2();
        gain + (1.0 - gain) * self.highlights * smooth(PROTECTED_EV.0, PROTECTED_EV.1, ev)
    }
}

#[cfg(test)]
#[path = "scene_vignette_tests.rs"]
mod tests;
