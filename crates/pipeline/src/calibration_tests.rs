use lightcraft_develop::{BwMix, ChannelMixer, DevelopSettings, MixRow, Process, Treatment};

use super::*;
use crate::colorops::{calibration_matrix, calibration_matrix_for, scene_colour_matrix};

fn set(name: &str, v: f64) -> Calibration {
    let mut c = Calibration::default();
    *match name {
        "red_hue" => &mut c.red_hue,
        "red_sat" => &mut c.red_sat,
        "green_hue" => &mut c.green_hue,
        "green_sat" => &mut c.green_sat,
        "blue_hue" => &mut c.blue_hue,
        _ => &mut c.blue_sat,
    } = v;
    c
}

/// Calibration Test A, invented: every primary moved at once.
const TEST_A: Calibration =
    Calibration { shadows_tint: 0.0, red_hue: 20.0, red_sat: -10.0, green_hue: -30.0, green_sat: 25.0, blue_hue: 15.0, blue_sat: -40.0 };

/// Every slider, at amounts made up here, moves a share of its primary's lead over the other two channels as the formula of
/// `docs/camera-raw-v1012.md` says.
#[test]
fn every_slider_is_the_written_formula() {
    let names = [["red_hue", "red_sat"], ["green_hue", "green_sat"], ["blue_hue", "blue_sat"]];
    for (i, name) in names.into_iter().enumerate() {
        for amount in [-100.0, -35.0, 20.0, 70.0, 100.0] {
            for (slider, h, s) in [(0, 0.33 * amount / 100.0, 0.0), (1, 0.0, 0.4 * amount / 100.0)] {
                let m = Mat3(prophoto_matrix(&set(name[slider], amount)));
                for c in [[0.4, 0.2, 0.1], [0.12, 0.3, 0.1], [0.08, 0.1, 0.35]] {
                    let (next, last) = ((i + 1) % 3, (i + 2) % 3);
                    let mut want: [f64; 3] = c;
                    want[next] += (h - s) * (c[i] - c[next]);
                    want[last] -= (h + s) * (c[i] - c[last]);
                    let got = m.apply(c);
                    assert!((0..3).all(|k| (got[k] - want[k]).abs() < 1e-12), "{} {amount}: {c:?} is {got:?}, not {want:?}", name[slider]);
                }
            }
        }
    }
}

/// The Rec.2020 matrix the render applies is the ProPhoto one between the two conversions, and leaves every grey.
#[test]
fn the_render_applies_it_in_prophoto_and_greys_stay() {
    let m = matrix(&TEST_A).expect("on");
    let (to_pro, _) = crate::light_v3::prophoto_matrices();
    let apply = |m: &[[f32; 3]; 3], c: [f32; 3]| m.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2]);
    for c in [[0.3, 0.2, 0.1], [0.05, 0.2, 0.1], [0.1, 0.12, 0.4]] {
        let got = apply(&to_pro, apply(&m, c)).map(f64::from);
        let want = Mat3(prophoto_matrix(&TEST_A)).apply(apply(&to_pro, c).map(f64::from));
        assert!((0..3).all(|k| (got[k] - want[k]).abs() < 1e-6), "{got:?} not {want:?}");
    }
    for v in [0.001, 0.18, 1.0, 6.0] {
        assert!(apply(&m, [v; 3]).iter().all(|g| (g - v).abs() < 2e-6 * v.max(1.0)), "grey {v}: {:?}", apply(&m, [v; 3]));
    }
}

#[test]
fn neutral_and_broken_values_give_no_matrix() {
    assert!(matrix(&Calibration::default()).is_none());
    assert!(matrix(&Calibration { shadows_tint: 50.0, ..Default::default() }).is_none(), "the shadows tint is no part of it");
    assert!(matrix(&set("green_hue", f64::NAN)).is_none());
    assert_eq!(matrix(&set("blue_sat", 400.0)), matrix(&set("blue_sat", 100.0)));
}

/// V1011 and older keep their matrix to the bit, and so does a black and white photo on V1012: Calibration moves the greys a
/// mix was made for.
#[test]
fn older_processes_and_black_and_white_keep_their_matrix() {
    let on = |p: Process| DevelopSettings { process: p.version(), calibration: TEST_A, ..Default::default() };
    let old = calibration_matrix(&TEST_A);
    for p in Process::ALL.into_iter().filter(|p| *p < Process::V1012) {
        assert_eq!(scene_colour_matrix(&on(p)), old, "{p:?}");
    }
    assert_eq!(scene_colour_matrix(&on(Process::V1012)), matrix(&TEST_A));
    assert_ne!(matrix(&TEST_A), old);

    let mix = BwMix { red: -20.0, green: 15.0, blue: 30.0, ..Default::default() };
    let bw = DevelopSettings { treatment: Treatment::Bw, bw_mix: mix, ..on(Process::V1012) };
    assert_eq!(calibration_matrix_for(&bw), old, "the treatment");
    let mut mono = on(Process::V1012);
    mono.profile.id = "lc.mono".into();
    assert_eq!(calibration_matrix_for(&mono), old, "a monochrome profile");
    mono.bw_mix.camera_raw = true;
    assert_eq!(calibration_matrix_for(&mono), matrix(&TEST_A), "a mix that is Camera Raw's takes its Calibration too");

    // the section's eye and the channel mixer work as before
    let mut s = on(Process::V1012);
    s.channel_mixer = ChannelMixer { red: MixRow { red: 80.0, green: 20.0, blue: 0.0 }, ..Default::default() };
    assert_ne!(scene_colour_matrix(&s), matrix(&TEST_A));
    s.set_section_enabled("channelMixer", false);
    assert_eq!(scene_colour_matrix(&s), matrix(&TEST_A));
    s.set_section_enabled("calibration", false);
    assert!(scene_colour_matrix(&s).is_none());
}
