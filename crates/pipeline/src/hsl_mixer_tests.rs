use super::*;
use crate::colorops::ColorOps;
use lightcraft_color::perceptual::{lab_to_lch, oklab_from_2020};
use lightcraft_develop::{DevelopSettings, Hsl, Process};

/// Test Preset A, invented: Hue, Saturation and Luminance of every band at once, green turned towards amber.
const PRESET_A: [[f64; 8]; 3] = [
    [20.0, -15.0, -30.0, -80.0, 25.0, -20.0, 50.0, 10.0],
    [10.0, 5.0, -10.0, -30.0, 20.0, -15.0, -20.0, -25.0],
    [10.0, -5.0, 20.0, 15.0, 25.0, -10.0, -15.0, 5.0],
];

/// What V1010 makes of `hsv(15 i, 0.6, 0.4)` with [`PRESET_A`], linear ProPhoto RGB. Its own output, not Camera Raw's.
#[rustfmt::skip]
const PRESET_A_OUT: [[f32; 3]; 24] = [
    [0.4356, 0.1960, 0.1694],
    [0.4087, 0.2232, 0.1572],
    [0.3809, 0.2454, 0.1452],
    [0.4308, 0.3399, 0.1875],
    [0.4477, 0.4089, 0.2118],
    [0.4240, 0.4105, 0.2160],
    [0.3956, 0.4018, 0.2206],
    [0.3473, 0.4069, 0.2191],
    [0.2646, 0.4382, 0.2113],
    [0.2017, 0.4759, 0.2751],
    [0.1933, 0.4903, 0.4057],
    [0.1905, 0.4902, 0.4919],
    [0.1833, 0.4179, 0.4656],
    [0.1721, 0.3557, 0.4258],
    [0.1638, 0.2970, 0.3799],
    [0.1600, 0.2473, 0.3527],
    [0.1594, 0.1842, 0.3482],
    [0.2313, 0.1584, 0.3395],
    [0.3134, 0.1576, 0.3325],
    [0.3368, 0.1612, 0.3138],
    [0.3554, 0.1755, 0.3094],
    [0.3745, 0.1912, 0.3074],
    [0.3826, 0.1984, 0.2813],
    [0.4146, 0.1832, 0.2237],
];

fn mixer(rows: [[f64; 8]; 3]) -> Mixer {
    let b = |i: usize| Hsl { hue: rows[0][i], sat: rows[1][i], lum: rows[2][i] };
    Mixer { red: b(0), orange: b(1), yellow: b(2), green: b(3), aqua: b(4), blue: b(5), purple: b(6), magenta: b(7) }
}

/// One slider (0 Hue, 1 Saturation, 2 Luminance) of one band.
fn single(band: usize, slider: usize, amount: f64) -> Mixer {
    let mut rows = [[0.0; 8]; 3];
    rows[slider][band] = amount;
    mixer(rows)
}

/// The mixer as a render of process `p` applies it, linear Rec.2020.
fn ops(p: Process, m: Mixer) -> ColorOps {
    ColorOps::new(&DevelopSettings { process: p.version(), mixer: m, ..Default::default() })
}

fn from_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().1, c)
}

fn to_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().0, c)
}

/// Linear Rec.2020 of a ProPhoto HSV colour.
fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let channel = |n: f32| {
        let k = (n + h.rem_euclid(360.0) / 60.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    from_pro([channel(5.0), channel(3.0), channel(1.0)])
}

fn pro_hue(rgb: [f32; 3]) -> f32 {
    let p = to_pro(rgb);
    let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
    hue(p, hi, hi - lo)
}

fn turn(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// How far apart two linear Rec.2020 colours are as ProPhoto RGB is stored, 0..1 a channel.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (a, b) = (to_pro(a), to_pro(b));
    let stored = |v: f32| v.max(0.0).powf(1.0 / 1.8);
    (0..3).map(|k| (stored(a[k]) - stored(b[k])).powi(2)).sum::<f32>().sqrt()
}

/// The turn is a share of the slider and does not depend on how colourful the colour is.
#[test]
fn a_band_turns_by_the_same_angle_whatever_the_saturation() {
    for (band, down, up) in [(1, -30.0, 30.0), (2, -30.0, 36.0), (3, -36.0, 58.5), (5, -63.0, 40.5)] {
        for (amount, at_full) in [(-100.0, down), (-50.0, down), (50.0, up), (100.0, up)] {
            let m = ops(Process::V1010, single(band, 0, amount));
            for s in [0.05, 0.2, 0.5, 0.9] {
                let c = hsv(CENTRES[band], s, 0.3);
                let got = turn(pro_hue(c), pro_hue(m.apply(c, 0.0, 0.0)));
                let want = at_full * (amount as f32 / 100.0).abs();
                assert!((got - want).abs() < 0.5, "band {band} at {amount}, saturation {s}: {got}, not {want}");
            }
        }
    }
}

/// All twenty-four sliders at once, on every hue, keep the result stored here; V1008 made something else.
#[test]
fn all_sliders_together_keep_their_result() {
    let (new, old) = (ops(Process::V1010, mixer(PRESET_A)), ops(Process::V1008, mixer(PRESET_A)));
    let mut apart = 0.0;
    for (i, want) in PRESET_A_OUT.into_iter().enumerate() {
        let from = hsv(i as f32 * 15.0, 0.6, 0.4);
        let got = new.apply(from, 0.0, 0.0);
        assert!(distance(got, from_pro(want)) < 1e-3, "hue {}: {:?}, not {want:?}", i * 15, to_pro(got));
        apart += distance(old.apply(from, 0.0, 0.0), from_pro(want)) / 24.0;
    }
    assert!(apart > 0.03, "V1008 is {apart} away");
}

/// A dull green lawn goes amber; up to V1008 it stayed green.
#[test]
fn a_dull_lawn_turns_amber() {
    let lawn = [0.1, 0.1, 0.045];
    let h = |c| lab_to_lch(oklab_from_2020(c))[2].to_degrees();
    let after = |p| h(ops(p, mixer(PRESET_A)).apply(lawn, 0.0, 0.0));
    assert!((100.0..115.0).contains(&h(lawn)), "{}", h(lawn));
    let (old, new) = (after(Process::V1008), after(Process::V1010));
    assert!(h(lawn) - old < 12.0, "V1008 {old}");
    assert!((70.0..92.0).contains(&new), "V1010 {new}");
}

/// The weights add up to 1 round the circle, each band whole at its own centre.
#[test]
fn bands_share_every_hue() {
    for i in 0..3600 {
        let w = weights(i as f32 / 10.0);
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5 && w.iter().all(|v| (0.0..=1.0).contains(v)), "{i}: {w:?}");
    }
    for (i, c) in CENTRES.into_iter().enumerate() {
        assert_eq!(weights(c)[i], 1.0);
    }
}

/// No hard steps: with every slider at one end and its neighbours' at the other, a move round, out or lighter that is ten
/// times smaller changes the result by that much less. A step would keep its size.
#[test]
fn no_hard_steps_between_bands_or_tones() {
    for sign in [1.0, -1.0] {
        let row = |k: usize| std::array::from_fn(|i| if (i + k).is_multiple_of(2) { 100.0 * sign } else { -100.0 * sign });
        for m in [mixer([row(0), [0.0; 8], [0.0; 8]]), mixer([[0.0; 8], row(0), row(1)]), mixer([row(0), row(1), row(0)])] {
            let m = ops(Process::V1010, m);
            for (s, v) in [(0.02, 0.01), (0.1, 0.2), (0.4, 0.05), (0.4, 0.6), (0.95, 0.99995), (0.9, 1.6)] {
                let at = |h: f32, s: f32, v: f32| m.apply(hsv(h, s, v), 0.0, 0.0);
                for i in 0..720 {
                    let h = i as f32 / 2.0;
                    let here = at(h, s, v);
                    for (dh, ds, dv) in [(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)] {
                        let moved = |by: f32| distance(here, at(h + 10.0 * by * dh, s * (1.0 + by * ds), v * (1.0 + by * dv)));
                        let (far, near) = (moved(1e-3), moved(1e-4));
                        assert!(near < 0.5 * far + 1e-3, "hue {h}, saturation {s}, value {v} towards {:?}: {far}, then {near}", (dh, ds, dv));
                    }
                }
            }
        }
    }
}

/// Colours inside ProPhoto stay inside it, Hue keeps the highest and lowest channel, and Saturation down ends at grey.
#[test]
fn colours_stay_inside_the_space() {
    let ends = |rgb| {
        let p = to_pro(rgb);
        (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]))
    };
    for i in 0..72 {
        let h = i as f32 * 5.0;
        for (s, v) in [(0.1, 0.02), (0.5, 0.3), (1.0, 1.0), (0.8, 0.95)] {
            let c = hsv(h, s, v);
            for slider in 0..3 {
                for amount in [-100.0, 100.0] {
                    let mut rows = [[0.0; 8]; 3];
                    rows[slider] = [amount; 8];
                    let out = ops(Process::V1010, mixer(rows)).apply(c, 0.0, 0.0);
                    let ((lo, hi), (lo0, hi0)) = (ends(out), ends(c));
                    assert!(lo >= -1e-4 && hi <= 1.0001, "hue {h}, slider {slider} at {amount}: {lo}..{hi}");
                    match (slider, amount < 0.0) {
                        (0, _) => assert!((lo - lo0).abs() < 1e-4 && (hi - hi0).abs() < 1e-4, "{lo}..{hi}, not {lo0}..{hi0}"),
                        (1, true) => assert!(hi - lo < 1e-3 * v + 1e-5, "Saturation -100 leaves {lo}..{hi}"),
                        (1, false) => assert!(lo <= lo0 + 1e-5 && (hi - hi0).abs() < 1e-4),
                        (_, true) => assert!(hi < hi0),
                        (_, false) => assert!(hi > hi0 || hi0 > 0.999),
                    }
                }
            }
        }
    }
}

/// Greys, black and the bands no slider moves come out bit for bit; strange input stays finite.
#[test]
fn what_no_slider_moves_is_untouched() {
    let green = HslMixer::new(&single(3, 0, -70.0));
    for c in [[0.0; 3], hsv(230.0, 0.6, 0.4), hsv(20.0, 0.4, 0.3), hsv(165.0, 0.9, 1.5)] {
        assert_eq!(green.apply(c), c);
    }
    let all = HslMixer::new(&mixer(PRESET_A));
    for v in [0.001f32, 0.18, 1.0, 4.0] {
        let out = all.apply([v; 3]);
        assert!(out.iter().all(|x| (x - v).abs() < 1e-4 * v), "grey {v} became {out:?}");
    }
    for c in [[-0.1, 0.2, 0.05], [-0.2, -0.1, -0.3], [3.0, -0.5, 0.2], [1e-9, 0.0, 0.0], [40.0, 12.0, 0.3]] {
        for m in [&all, &HslMixer::new(&mixer([[100.0; 8]; 3])), &HslMixer::new(&mixer([[-100.0; 8]; 3]))] {
            assert!(m.apply(c).iter().all(|x| x.is_finite()), "{c:?}");
        }
    }
}

/// V1008 and older keep the OkLCh mixer to the bit; without a mixer edit V1010 changes nothing.
#[test]
fn older_processes_keep_their_mixer() {
    let c = [0.1, 0.12, 0.05];
    let shared = |p: Process| {
        let craft = craft_develop::colorops::ColorOps::new(&crate::bridge::to_craft_settings(&DevelopSettings {
            process: p.version(),
            mixer: mixer(PRESET_A),
            ..Default::default()
        }));
        craft.apply(c, 0.0, 0.0)
    };
    for p in Process::ALL.into_iter().filter(|p| *p < Process::V1010) {
        assert_eq!(ops(p, mixer(PRESET_A)).apply(c, 0.0, 0.0), shared(p), "{p:?}");
    }
    assert_ne!(ops(Process::V1010, mixer(PRESET_A)).apply(c, 0.0, 0.0), shared(Process::V1010));
    assert!(ops(Process::V1010, Mixer::default()).is_identity());
}

/// The bands a targeted adjustment moves are those the mixer reads on the photo's process, for a greenish yellow that the
/// two mixers put in different bands.
#[test]
fn the_picker_reads_the_bands_of_the_process() {
    let lch = lab_to_lch(oklab_from_2020(hsv(95.0, 0.4, 0.3)));
    let at = |p: Process| crate::colorops::mixer_weights(&DevelopSettings { process: p.version(), ..Default::default() }, lch);
    assert!(at(Process::V1010)[3] > 0.99, "{:?}", at(Process::V1010));
    assert_eq!(at(Process::V1008), crate::colorops::band_weights(lch[2]));
}
