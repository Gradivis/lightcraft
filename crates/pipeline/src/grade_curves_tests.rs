use lightcraft_develop::{ColorGrading, DevelopSettings, Process, Wheel};

use super::*;
use crate::colorops::ColorOps;

fn wheel((hue, sat, lum): (f64, f64, f64)) -> Wheel {
    Wheel { hue, sat, lum }
}

fn grading(w: [(f64, f64, f64); 4], blending: f64, balance: f64) -> ColorGrading {
    let [shadows, midtones, highlights, global] = w.map(wheel);
    ColorGrading { shadows, midtones, highlights, global, blending, balance }
}

const OFF: (f64, f64, f64) = (0.0, 0.0, 0.0);
/// Split toning, warm shadows and cool highlights.
const SPLIT: [(f64, f64, f64); 4] = [(40.0, 30.0, 0.0), OFF, (210.0, 10.0, 0.0), OFF];

fn ops(p: Process, g: ColorGrading) -> ColorOps {
    ColorOps::new(&DevelopSettings { process: p.version(), grading: g, ..Default::default() })
}

fn to_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().0, c)
}

fn from_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().1, c)
}

fn encode(v: f32) -> f32 {
    lightcraft_color::transfer::linear_to_srgb(v.max(0.0))
}

/// Greys through two invented wheel settings keep this engine's own V1011 result (linear ProPhoto RGB).
#[test]
fn the_wheels_keep_their_result() {
    const STEPS: [f32; 5] = [0.02, 0.1, 0.25, 0.5, 0.8];
    let settings = [(SPLIT, 50.0, 0.0), ([(300.0, 20.0, 5.0), (90.0, 15.0, -5.0), OFF, (200.0, 10.0, 0.0)], 80.0, 25.0)];
    let mut got = Vec::new();
    for (w, blending, balance) in settings {
        let m = ops(Process::V1011, grading(w, blending, balance));
        got.extend(STEPS.map(|x| to_pro(m.apply(from_pro([x; 3]), 0.0, 0.0))));
    }
    println!("{got:?}");
    for (g, w) in got.iter().flatten().zip(WHEELS_OUT.iter().flatten()) {
        assert!((g - w).abs() < 5e-4, "{got:?}");
    }
}

/// What V1011 makes of [`the_wheels_keep_their_result`]'s greys. Its own output, not Camera Raw's.
#[rustfmt::skip]
const WHEELS_OUT: [[f32; 3]; 10] = [
    [0.0227, 0.0189, 0.0114],
    [0.1047, 0.0981, 0.0844],
    [0.2517, 0.2493, 0.2410],
    [0.4928, 0.5029, 0.5084],
    [0.7904, 0.8039, 0.8167],
    [0.0252, 0.0196, 0.0272],
    [0.1056, 0.1039, 0.1084],
    [0.2496, 0.2593, 0.2584],
    [0.4911, 0.5081, 0.5115],
    [0.7918, 0.8035, 0.8084],
];

/// A small tint of grey on the wheel hues lands on the Lab hue of its own colour wheel, the same from either wheel.
#[test]
fn a_wheel_hue_is_the_same_from_global_and_midtones() {
    let lab_hue = |c: [f32; 3]| {
        let xyz = lightcraft_color::REC2020.to_xyz().apply_f32(c);
        let f = |v: f32, white: f32| (v / white).cbrt();
        let (x, y, z) = (f(xyz[0], 0.95047), f(xyz[1], 1.0), f(xyz[2], 1.08883));
        (200.0 * (y - z)).atan2(500.0 * (x - y)).to_degrees().rem_euclid(360.0)
    };
    for hue in [0.0, 43.0, 90.0, 150.0, 211.0, 270.0, 320.0f32] {
        let from = |w| lab_hue(ops(Process::V1011, grading(w, 50.0, 0.0)).apply([0.2; 3], 0.0, 0.0));
        let turn =
            (from([OFF, OFF, OFF, (hue as f64, 10.0, 0.0)]) - from([OFF, (hue as f64, 10.0, 0.0), OFF, OFF]) + 180.0).rem_euclid(360.0) - 180.0;
        assert!(turn.abs() < 3.0, "wheel hue {hue}: the two wheels differ by {turn}");
    }
}

/// The shadows wheel warms lit skin at Blending 100, as Camera Raw does; before it stopped at the shadows.
#[test]
fn the_shadows_wheel_reaches_the_midtones() {
    let skin = [0.33, 0.22, 0.15];
    let chroma = |c| lightcraft_color::perceptual::lab_to_lch(lightcraft_color::perceptual::oklab_from_2020(c))[1];
    let gain = |p, b| chroma(ops(p, grading(SPLIT, b, 0.0)).apply(skin, 0.0, 0.0)) - chroma(skin);
    let (new, old) = (gain(Process::V1011, 100.0), gain(Process::V1010, 50.0));
    assert!(new > 0.012 && new > 5.0 * old.max(0.0), "V1011 adds {new} of chroma, V1010 {old}");
    assert!(new > 1.8 * gain(Process::V1011, 50.0), "Blending 100 reaches further than 50");
}

/// Black and white stay where they are when only colour is added, and grey stays grey when only light is.
#[test]
fn tints_leave_black_and_white_and_light_leaves_grey() {
    let tint = GradeCurves::new(&grading([(43.0, 60.0, 0.0), (120.0, 40.0, 0.0), (211.0, 60.0, 0.0), (300.0, 30.0, 0.0)], 70.0, 20.0)).expect("on");
    let light = GradeCurves::new(&grading([(43.0, 0.0, 40.0), (0.0, 0.0, -30.0), (0.0, 0.0, 50.0), (0.0, 0.0, 10.0)], 70.0, 20.0)).expect("on");
    for c in 0..3 {
        assert!(tint.channel(c, 0.0).abs() < 1e-6 && (tint.channel(c, 1.0) - 1.0).abs() < 1e-6, "channel {c}");
        for i in 0..=100 {
            let x = i as f32 / 100.0;
            assert_eq!(light.channel(c, x), light.channel(0, x));
        }
        // past white (HDR) and below black nothing jumps
        assert!((tint.channel(c, 1.5) - 1.5).abs() < 1e-6 && (tint.channel(c, -0.1) + 0.1).abs() < 1e-6);
    }
}

/// No two neighbouring levels come out in the wrong order or far apart, on any wheel, at any Blending and Balance: a hard
/// step would show as a contour or as speckle.
#[test]
fn no_hard_steps() {
    let wheels = |i: usize, s: f64, l: f64| std::array::from_fn(|k| if k == i { (43.0, s, l) } else { OFF });
    let mut settings = vec![(SPLIT, 100.0, 0.0), ([(211.0, 40.0, -20.0), (43.0, 30.0, 10.0), (43.0, 60.0, 20.0), (90.0, 15.0, 5.0)], 50.0, 30.0)];
    for i in 0..4 {
        for b in [0.0, 50.0, 100.0] {
            for a in [-70.0, 0.0, 50.0] {
                for (s, l) in [(25.0, 0.0), (70.0, 0.0), (100.0, 0.0), (0.0, 50.0), (0.0, -50.0), (25.0, 30.0), (25.0, -50.0)] {
                    settings.push((wheels(i, s, l), b, a));
                }
            }
        }
    }
    for (w, b, a) in settings {
        let g = GradeCurves::new(&grading(w, b, a)).expect("on");
        for c in 0..3 {
            let at = |i: i32| encode(g.channel(c, (i as f32 / 2000.0).powi(2)));
            let steps: Vec<f32> = (0..2000).map(|i| at(i + 1) - at(i)).collect();
            for (i, d) in steps.iter().enumerate() {
                assert!(*d > -2e-4, "{w:?} blending {b} balance {a}: channel {c} falls by {d} at {i}");
                assert!(*d < 0.012, "{w:?} blending {b} balance {a}: channel {c} jumps by {d} at {i}");
            }
            for (i, d) in steps.windows(2).enumerate().skip(40) {
                assert!((d[1] - d[0]).abs() < 4e-4, "{w:?} blending {b} balance {a}: channel {c} has a corner at {i}: {d:?}");
            }
        }
    }
}

/// V1010 and older keep the OkLab wheels to the bit; untouched wheels change nothing, whatever Blending says.
#[test]
fn older_processes_keep_their_wheels() {
    let c = [0.1, 0.12, 0.05];
    let g = grading([(40.0, 20.0, -10.0), (90.0, 10.0, 5.0), (210.0, 15.0, 0.0), OFF], 60.0, 20.0);
    let shared = |p: Process| {
        craft_develop::colorops::ColorOps::new(&crate::bridge::to_craft_settings(&DevelopSettings {
            process: p.version(),
            grading: g,
            ..Default::default()
        }))
        .apply(c, 0.0, 0.0)
    };
    for p in Process::ALL.into_iter().filter(|p| *p < Process::V1011) {
        assert_eq!(ops(p, g).apply(c, 0.0, 0.0), shared(p), "{p:?}");
    }
    assert_ne!(ops(Process::V1011, g).apply(c, 0.0, 0.0), shared(Process::V1011));
    assert!(ops(Process::V1011, grading([OFF; 4], 100.0, 50.0)).is_identity());
}
