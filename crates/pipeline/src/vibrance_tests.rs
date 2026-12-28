use lightcraft_develop::{ColorAdj, DevelopSettings, PointColor, Process};

use super::*;
use crate::colorops::ColorOps;

fn ops(p: Process, vibrance: f64) -> ColorOps {
    ColorOps::new(&DevelopSettings { process: p.version(), color: ColorAdj { vibrance, saturation: 0.0 }, ..Default::default() })
}

fn to_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().0, c)
}

fn from_pro(c: [f32; 3]) -> [f32; 3] {
    mul3(&crate::light_v3::prophoto_matrices().1, c)
}

fn colour(h: f32, s: f32, v: f32) -> [f32; 3] {
    from_pro([5.0f32, 3.0, 1.0].map(|n| {
        let k = (n + h / 60.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    }))
}

/// Invented colours at three amounts keep this engine's own V1011 result (linear ProPhoto RGB).
#[test]
fn vibrance_keeps_its_result() {
    let mut got = Vec::new();
    for amount in [-60.0, 30.0, 90.0] {
        let m = ops(Process::V1011, amount);
        for (h, s, v) in [(0.0, 0.3, 0.4), (60.0, 0.6, 0.5), (120.0, 0.2, 0.3), (200.0, 0.5, 0.6), (280.0, 0.8, 0.3)] {
            got.push(to_pro(m.apply(colour(h, s, v), 0.0, 0.0)));
        }
    }
    println!("{got:?}");
    for (g, w) in got.iter().flatten().zip(VIBRANCE_OUT.iter().flatten()) {
        assert!((g - w).abs() < 5e-4, "{got:?}");
    }
}

/// What V1011 makes of [`vibrance_keeps_its_result`]'s colours. Its own output, not Camera Raw's.
#[rustfmt::skip]
const VIBRANCE_OUT: [[f32; 3]; 15] = [
    [0.3301, 0.2850, 0.2850],
    [0.4257, 0.4257, 0.2770],
    [0.2316, 0.2522, 0.2316],
    [0.3913, 0.4855, 0.5327],
    [0.1916, 0.1031, 0.2358],
    [0.4037, 0.2771, 0.2771],
    [0.5088, 0.5088, 0.1672],
    [0.2301, 0.3049, 0.2301],
    [0.2641, 0.4932, 0.6077],
    [0.2198, 0.0434, 0.3080],
    [0.4168, 0.2475, 0.2475],
    [0.5274, 0.5274, 0.0564],
    [0.1798, 0.3169, 0.1798],
    [0.1392, 0.4618, 0.6231],
    [0.2178, 0.0000, 0.3267],
];

/// Hue stays, a lowered Vibrance never brightens or saturates, and a raised one spares skin.
#[test]
fn hue_stays_and_skin_is_spared() {
    for amount in [-100.0, -20.0, 30.0, 100.0] {
        let m = ops(Process::V1011, amount);
        for h in (0..360).step_by(15) {
            for (s, v) in [(0.1, 0.05), (0.4, 0.3), (0.9, 0.02), (0.95, 0.9), (0.3, 1.0)] {
                let from = colour(h as f32, s, v);
                let got = to_pro(m.apply(from, 0.0, 0.0));
                let (hi, lo) = (got[0].max(got[1]).max(got[2]), got[0].min(got[1]).min(got[2]));
                let turn = (crate::hsl_mixer::hue(got, hi, hi - lo) - h as f32 + 180.0).rem_euclid(360.0) - 180.0;
                assert!(turn.abs() < 0.6, "at {amount}: hue {h} turns by {turn}");
                let sat = (hi - lo) / hi;
                if amount < 0.0 {
                    assert!(hi < v * 1.0001 && sat < s * 1.0001, "at {amount}: hue {h}, {s} {v} goes to {sat} {hi}");
                } else {
                    assert!(hi > v * 0.9999 && sat > s * 0.999 && sat < 1.0001, "at {amount}: hue {h}, {s} {v} goes to {sat} {hi}");
                }
            }
        }
    }
    let up = Vibrance::new(0.45).expect("on");
    let gain = |h: f32| {
        let p = to_pro(up.apply(colour(h, 0.4, 0.4)));
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        (hi - lo) / hi / 0.4 - 1.0
    };
    assert!(gain(18.0) < 0.45 * gain(120.0), "skin {}, green {}", gain(18.0), gain(120.0));
}

/// Neighbouring colours stay neighbours: along no hue, saturation or level is a step more than 5 times the step that went in
/// (the strongest gain at +100 is about 3.5).
#[test]
fn no_hard_steps() {
    for amount in [-100.0, -20.0, 45.0, 100.0] {
        let m = ops(Process::V1011, amount);
        let step = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max);
        let walk = |name: &str, at: &dyn Fn(f32) -> [f32; 3]| {
            let points: Vec<_> = (0..=2000).map(|i| at(i as f32 / 2000.0)).map(|c| (to_pro(c), to_pro(m.apply(c, 0.0, 0.0)))).collect();
            for (i, w) in points.windows(2).enumerate() {
                let (from, to) = (step(w[0].0, w[1].0), step(w[0].1, w[1].1));
                assert!(to < 5.0 * from + 1e-5, "{name} at {amount}: a step of {from} becomes {to} at {i}");
            }
        };
        for (s, v) in [(0.1, 0.3), (0.5, 0.05), (0.8, 0.5)] {
            walk("hue", &|t| colour(t * 359.9, s, v));
        }
        for h in [10.0, 60.0, 130.0, 240.0, 330.0] {
            walk("saturation", &|t| colour(h, 0.98 * t, 0.4));
            walk("level", &|t| colour(h, 0.5, (0.02 + 1.1 * t).powi(2)));
        }
    }
}

/// V1010 and older keep the OkLCh Vibrance to the bit, and it still comes after Point Color.
#[test]
fn older_processes_keep_their_vibrance() {
    let c = [0.1, 0.12, 0.05];
    for amount in [-20.0, 45.0] {
        let shared = |p: Process| {
            let s = DevelopSettings { process: p.version(), color: ColorAdj { vibrance: amount, saturation: 0.0 }, ..Default::default() };
            craft_develop::colorops::ColorOps::new(&crate::bridge::to_craft_settings(&s)).apply(c, 0.0, 0.0)
        };
        for p in Process::ALL.into_iter().filter(|p| *p < Process::V1011) {
            assert_eq!(ops(p, amount).apply(c, 0.0, 0.0), shared(p), "{p:?}");
        }
        assert_ne!(ops(Process::V1011, amount).apply(c, 0.0, 0.0), shared(Process::V1011));
    }
    assert!(ops(Process::V1011, 0.0).is_identity());

    // a sample that takes all colour away leaves Vibrance nothing to do
    let lch = lightcraft_color::perceptual::lab_to_lch(lightcraft_color::perceptual::oklab_from_2020(c));
    let grey = PointColor { lum: lch[0].into(), chroma: lch[1].into(), hue: f64::from(lch[2]).to_degrees(), sat_shift: -100.0, ..Default::default() };
    let s = DevelopSettings {
        process: Process::V1011.version(),
        color: ColorAdj { vibrance: 100.0, saturation: 0.0 },
        point_colors: vec![grey],
        ..Default::default()
    };
    let got = ColorOps::new(&s).apply(c, 0.0, 0.0);
    assert!((got[0] - got[2]).abs() < 2e-3, "{got:?}");
}
