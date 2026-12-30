use std::sync::Arc;

use lightcraft_develop::{Calibration, Treatment};
use lightcraft_raster::Rgb32f;

use super::*;
use crate::{RenderRequest, SourceInfo, render};

fn from_pro(c: [f32; 3]) -> [f32; 3] {
    crate::light_v3::prophoto_matrices().1.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2])
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    [5.0f32, 3.0, 1.0].map(|n| {
        let k = (n + h / 60.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

fn bands(v: [f64; 8]) -> BwMix {
    let [red, orange, yellow, green, aqua, blue, purple, magenta] = v;
    BwMix { red, orange, yellow, green, aqua, blue, purple, magenta, camera_raw: true }
}

/// Mix Test A and B, invented: every band moved at once.
const TEST_A: [f64; 8] = [-20.0, 10.0, 35.0, -15.0, 5.0, -40.0, 25.0, -5.0];
const TEST_B: [f64; 8] = [15.0, -30.0, -10.0, 40.0, -25.0, 20.0, -35.0, 30.0];

/// Eight hues through no mix and the two invented ones, against the formula of `docs/camera-raw-v1012.md` worked out apart from this
/// code. Not Camera Raw's own greys.
#[test]
fn a_mix_is_the_written_formula() {
    let want = [
        ([0.0; 8], [0.25464, 0.37164, 0.33888, 0.3224, 0.30536, 0.18836, 0.22112, 0.2376]),
        (TEST_A, [0.20257, 0.54972, 0.25884, 0.3283, 0.25347, 0.07709, 0.31294, 0.21782]),
        (TEST_B, [0.24927, 0.30284, 0.53287, 0.22862, 0.24419, 0.25304, 0.11855, 0.33621]),
    ];
    for (mix, greys) in want {
        let m = BwMixer::new(&bands(mix));
        for (i, want) in greys.into_iter().enumerate() {
            let got = m.apply(from_pro(hsv(10.0 + 45.0 * i as f32, 0.6, 0.4)))[1];
            assert!((got - want).abs() < 2e-5, "{mix:?}, hue {}: {got} not {want}", 10 + 45 * i);
        }
    }
}

/// Greys stay as they are whatever the mix, and nothing comes out below zero or as no number.
#[test]
fn greys_stay_and_nothing_breaks() {
    for mix in [TEST_A, TEST_B, [-100.0; 8], [100.0; 8]] {
        let m = BwMixer::new(&bands(mix));
        for v in [0.0, 1e-5, 0.18, 1.0, 9.0] {
            assert!((m.apply([v; 3])[1] - v).abs() <= 2e-6 * v, "{v}: {:?}", m.apply([v; 3]));
        }
        for c in [[-0.01, 0.002, -0.004], [-0.1; 3], [0.0, 0.0, 1e-7], [3.0, -0.4, 0.1], [0.0, 0.0, 8.0]] {
            let got = m.apply(c);
            assert!(got.iter().all(|v| v.is_finite() && *v >= 0.0) && got[0] == got[2], "{c:?}: {got:?}");
        }
    }
}

/// A channel so near 0 that its share of the grey rounds to 0 gives black, not 0 / 0.
#[test]
fn the_faintest_light_is_a_number() {
    for mix in [[0.0; 8], TEST_A, [-100.0; 8], [100.0; 8]] {
        // (the colour as it reaches the mix: the conversion's rounding would hide which channel is left)
        let m = BwMixer { to_pro: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], ..BwMixer::new(&bands(mix)) };
        for v in [f32::from_bits(1), f32::from_bits(5), 1e-40, 1e-31, 1e-29, 1e-20] {
            for c in [[v, 0.0, 0.0], [0.0, v, 0.0], [0.0, 0.0, v]] {
                let got = m.apply(c);
                assert!(got.iter().all(|g| *g >= 0.0 && *g <= 4.0 * v), "{mix:?}, {c:?}: {got:?}");
            }
        }
    }
}

/// No hard steps: along the hues, saturations and levels a grey moves by a few times what the colour does, and by 17 times where
/// two neighbouring bands are at opposite ends. That holds next to black too, so the mix does not blow up noise there.
#[test]
fn no_hard_steps_and_no_blown_up_noise() {
    for (mix, most) in [(TEST_A, 5.0), (TEST_B, 5.0), ([-100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0], 20.0)] {
        let m = BwMixer::new(&bands(mix));
        let walk = |name: &str, at: &dyn Fn(f32) -> [f32; 3]| {
            let points: Vec<_> = (0..=4000).map(|i| at(i as f32 / 4000.0)).map(|c| (c, m.apply(from_pro(c))[0])).collect();
            for (i, w) in points.windows(2).enumerate() {
                let from = (0..3).map(|k| (w[0].0[k] - w[1].0[k]).abs()).fold(0.0, f32::max);
                let to = (w[0].1 - w[1].1).abs();
                assert!(to < most * from + 1e-5, "{name}: a step of {from} becomes {to} at {i}");
            }
        };
        for v in [0.0005, 0.02, 0.4] {
            for s in [0.05, 0.4, 0.9] {
                walk("hue", &|t| hsv(t * 359.9, s, v));
            }
            for h in [10.0, 60.0, 130.0, 240.0, 330.0] {
                walk("saturation", &|t| hsv(h, 0.98 * t, v));
            }
        }
        for h in [10.0, 60.0, 130.0, 240.0, 330.0] {
            walk("level", &|t| hsv(h, 0.6, 1.1 * t * t));
        }
    }
}

fn colours() -> Arc<Rgb32f> {
    Arc::new(Rgb32f::from_fn(120, 60, |x, y| from_pro(hsv(x as f32 * 3.0, [0.1, 0.35, 0.6, 0.9][y / 15], 0.03 * 1.35f32.powi((y % 15) as i32)))))
}

fn shot(s: &DevelopSettings) -> Vec<[u8; 4]> {
    render(&colours(), &SourceInfo { raw: true, ..Default::default() }, s, &RenderRequest::fit(120, 60)).image.data
}

/// The gate: a black and white photo or preset that does not state the choice renders on V1012 as on V1011 to the bit, with its
/// Calibration and its other tools, by treatment or by profile, at any mix. Only the stated choice moves it, and only from V1012 on.
#[test]
fn a_mix_that_does_not_ask_for_it_renders_as_before() {
    let calibration = Calibration { red_sat: -15.0, green_hue: 25.0, blue_sat: 30.0, ..Default::default() };
    for mix in [TEST_A, TEST_B, [0.0; 8]] {
        for calibration in [Calibration::default(), calibration] {
            for mono in [false, true] {
                let on = |p: Process, camera_raw: bool| {
                    let mut s =
                        DevelopSettings { process: p.version(), calibration, bw_mix: BwMix { camera_raw, ..bands(mix) }, ..Default::default() };
                    if mono {
                        s.profile.id = "lc.mono".into();
                    } else {
                        s.treatment = Treatment::Bw;
                    }
                    (s.light.contrast, s.light.blacks, s.effects.clarity) = (30.0, -10.0, 15.0);
                    s
                };
                let before = shot(&on(Process::V1011, false));
                assert!(shot(&on(Process::V1012, false)) == before, "{mix:?}, monochrome profile {mono}");
                assert!(shot(&on(Process::V1012, true)) != before, "{mix:?}, monochrome profile {mono}: the choice shows");
                for p in Process::ALL.into_iter().filter(|p| *p < Process::V1012) {
                    assert!(!applies(&on(p, true)), "{p:?}");
                }
                assert!(shot(&on(Process::V1011, true)) == before, "an older process does not know the choice");
            }
        }
    }
    let colour = DevelopSettings { bw_mix: bands(TEST_A), ..Default::default() };
    assert!(shot(&colour) == shot(&DevelopSettings::default()), "a colour photo has no mix");
}

/// The targeted adjustment picks a colour's bands as the mix weighs them.
#[test]
fn the_bands_under_a_point_follow_the_choice() {
    use lightcraft_color::perceptual::{lab_to_lch, oklab_from_2020};
    let lch = lab_to_lch(oklab_from_2020(from_pro(hsv(230.0, 0.5, 0.3))));
    let on = |camera_raw| DevelopSettings { treatment: Treatment::Bw, bw_mix: BwMix { camera_raw, ..Default::default() }, ..Default::default() };
    assert_eq!(crate::colorops::bw_weights(&on(false), lch), crate::colorops::band_weights(lch[2]));
    assert!(crate::colorops::bw_weights(&on(true), lch)[5] > 0.99);
}
