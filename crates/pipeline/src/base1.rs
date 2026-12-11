//! BASE1 (temporary, see upstream #3992/#1371 area; drop when fixed upstream): an Adobe-Standard-like base tone for
//! raws whose look is fitted to their camera JPEG (`profile.standard_base`).
//!
//! The fitted look learns its tone curve from the photo's own JPEG, so under coloured light the curve also learns how
//! the camera rendered that light's colours, and a night or neon frame's mid tones come out up to 1.4 EV brighter than
//! Camera Raw's default rendering, while a daylight frame matches it. This base is one fixed curve, the same for every
//! photo of a camera: Camera Raw's default rendering (Adobe Standard, Process 2012 sliders at 0) measured as display
//! luminance against scene luminance on low-key and daylight frames, with no chroma curve. Only its exposure comes
//! from the camera: the fitted curve's last knot, which for a raw with a camera profile is the profile's pooled curve
//! (`extend_tone`), so it does not depend on the scene.

use crate::tone::CameraTone;

/// Camera Raw's default rendering as (scene, display) luminance, about 0.44 EV apart from 11 EV under grey to
/// 2.75 EV over it (scene in the units of a camera whose fitted curve ends at [`ANCHOR`]).
const KNOTS: [[f32; 2]; 32] = [
    [8.789062e-05, 2.193147e-04],
    [1.195264e-04, 2.371313e-04],
    [1.625494e-04, 2.563952e-04],
    [2.210582e-04, 2.772241e-04],
    [3.006270e-04, 2.997451e-04],
    [4.088363e-04, 3.270225e-04],
    [5.559948e-04, 3.601242e-04],
    [7.561225e-04, 4.434456e-04],
    [1.028285e-03, 5.437403e-04],
    [1.398411e-03, 6.796578e-04],
    [1.901762e-03, 9.145919e-04],
    [2.586292e-03, 1.325055e-03],
    [3.517216e-03, 1.974471e-03],
    [4.783220e-03, 2.930606e-03],
    [6.504916e-03, 4.039802e-03],
    [8.846329e-03, 5.901927e-03],
    [1.203052e-02, 8.969061e-03],
    [1.636085e-02, 1.356287e-02],
    [2.224986e-02, 2.056613e-02],
    [3.025858e-02, 3.129812e-02],
    [4.115001e-02, 4.816325e-02],
    [5.596175e-02, 7.869384e-02],
    [7.610491e-02, 1.341157e-01],
    [1.034985e-01, 1.948021e-01],
    [1.407523e-01, 2.720773e-01],
    [1.914154e-01, 3.747006e-01],
    [2.603144e-01, 4.883084e-01],
    [3.540132e-01, 6.013004e-01],
    [4.814386e-01, 7.103730e-01],
    [6.547300e-01, 8.095970e-01],
    [8.903969e-01, 8.894831e-01],
    [1.210891e+00, 9.406007e-01],
];

/// Where the base sits against the anchor (the pooled curve's last knot): BASE1 fitted -0.25 against Camera Raw
/// references exported without lens corrections, while the render corrects vignetting; BASE2 refits it against
/// lens-corrected references (11 CR2s rendered a median 0.36 EV too dark at -0.25; see `docs/DECISIONS-base2.md` in
/// LightTable).
const ANCHOR_EV: f32 = 0.0;

/// Exposure range (EV) the anchor may move the base by; a fitted curve whose top lies outside it keeps the base as is.
const MAX_SHIFT_EV: f32 = 3.0;

/// The base tone for a photo whose fitted curve is `fitted`: [`KNOTS`], moved in exposure so that it passes [`ANCHOR_EV`]
/// from `anchor` (the camera profile's pooled curve's last knot, `SourceInfo::base_anchor`), else from the fitted
/// curve's last knot, with no chroma curve. The pooled knot matters when the photo's own curve reaches within 1 EV of
/// it: the fitted curve then keeps (part of) its own top, which a dark photo's JPEG leaves too low.
/// A point too dark or too close to white to anchor on leaves the base where it is.
pub fn standard_base_tone(fitted: &CameraTone, anchor: Option<[f32; 2]>) -> CameraTone {
    let [x, y] = anchor.unwrap_or(fitted.knots()[31]);
    let shift = anchor_shift(x, y).map_or(0.0, |s| s + ANCHOR_EV);
    let gain = shift.exp2();
    // (the knots stay monotone below white, so the fitted curve is only a fallback that never applies)
    CameraTone::new(KNOTS.map(|[sx, sy]| [sx / gain, sy])).unwrap_or(*fitted)
}

/// log2 of the gain `g` with `base(g · x) = y`, when the base reaches `y` within [`MAX_SHIFT_EV`].
fn anchor_shift(x: f32, y: f32) -> Option<f32> {
    if !(x.is_finite() && x > 0.0 && (0.3..0.97).contains(&y)) {
        return None;
    }
    let base = |s: f32| apply(x * s.exp2());
    let (mut lo, mut hi) = (-MAX_SHIFT_EV, MAX_SHIFT_EV);
    if base(lo) > y || base(hi) < y {
        return None;
    }
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if base(mid) < y { lo = mid } else { hi = mid }
    }
    Some(0.5 * (lo + hi))
}

fn apply(v: f32) -> f32 {
    let mut previous = [0.0f32, 0.0];
    for p in KNOTS {
        if v <= p[0] {
            return previous[1] + (v - previous[0]) / (p[0] - previous[0]) * (p[1] - previous[1]);
        }
        previous = p;
    }
    KNOTS[31][1]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(knots: impl Fn(f32) -> [f32; 2]) -> CameraTone {
        CameraTone::new(std::array::from_fn(|i| knots(i as f32 / 31.0))).unwrap()
    }

    #[test]
    fn the_base_ignores_the_fitted_toe_and_takes_only_its_top_as_exposure() {
        // two photos of one camera: same top (the pooled curve), one with a toe lifted by its JPEG
        let plain = tone(|t| [0.002 * 185f32.powf(t), 0.002 + 0.70 * t.powf(1.6)]);
        let lifted = tone(|t| [0.002 * 185f32.powf(t), 0.002 + 0.70 * t.powf(0.9)]);
        let (a, b) = (standard_base_tone(&plain, None), standard_base_tone(&lifted, None));
        assert_eq!(a.knots(), b.knots());
        assert_eq!(a.chroma(), &[1.0; crate::tone::CHROMA_N]);
        let top = plain.knots()[31];
        let at = top[0] * (-ANCHOR_EV).exp2();
        assert!((a.apply(at) - top[1]).abs() < 1e-3, "passes the fitted top: {} vs {}", a.apply(at), top[1]);
        // a mid-grey shadow under it: the base, not the lifted fit
        assert!(b.apply(0.01) < lifted.apply(0.01) * 0.8);
    }

    #[test]
    fn a_top_that_cannot_anchor_leaves_the_base_unmoved() {
        let flat = tone(|t| [0.001 * 300f32.powf(t), 0.001 + 0.2 * t]);
        assert_eq!(standard_base_tone(&flat, None).knots(), &KNOTS);
    }

    #[test]
    fn an_anchor_replaces_the_fitted_top() {
        // a dark photo whose curve kept its own low top; the pooled top it should have anchored on
        let dark = tone(|t| [0.002 * 185f32.powf(t), 0.002 + 0.45 * t.powf(1.6)]);
        let pooled = [0.6, 0.85];
        let anchored = standard_base_tone(&dark, Some(pooled));
        assert_ne!(dark.knots()[31], pooled);
        assert_ne!(anchored.knots(), standard_base_tone(&dark, None).knots(), "the pooled anchor moves the base");
        // ANCHOR_EV's meaning: the base reaches the anchor's display value ANCHOR_EV from its scene value
        let at = pooled[0] * (-ANCHOR_EV).exp2();
        assert!((anchored.apply(at) - pooled[1]).abs() < 1e-3, "passes the anchor: {} vs {}", anchored.apply(at), pooled[1]);
        // and so, at the anchor's own scene value, darker for a negative ANCHOR_EV, brighter for a positive one
        let own = anchored.apply(pooled[0]);
        let expected = if ANCHOR_EV < 0.0 {
            own < pooled[1]
        } else if ANCHOR_EV > 0.0 {
            own > pooled[1]
        } else {
            (own - pooled[1]).abs() < 1e-3
        };
        assert!(expected, "ANCHOR_EV {ANCHOR_EV}: base {own} at the anchor's {}", pooled[1]);
    }
}
