use std::sync::Arc;

use lightcraft_develop::Vignette;
use lightcraft_raster::Rgb32f;

use super::*;
use crate::{RenderRequest, SourceInfo, render};

fn on(p: Process, vignette: Vignette) -> DevelopSettings {
    DevelopSettings { process: p.version(), vignette, ..Default::default() }
}

fn latest(vignette: Vignette, aspect: f32) -> SceneVignette {
    SceneVignette::new(&on(Process::V1012, vignette), aspect).expect("on")
}

/// Stops lost at (x, y), −1..1 over the frame.
fn stops(v: &SceneVignette, x: f32, y: f32) -> f32 {
    -v.gain(v.axis(x, true) + v.axis(y, false), 0.18).log2()
}

/// For settings made up here, hard to soft: the stops of the formula of `docs/camera-raw-v1012.md`, worked out apart from this code. Not
/// Camera Raw's own, so a change of the maths does not go unseen.
#[test]
fn a_vignette_is_the_written_formula() {
    for (amount, midpoint, feather, want) in [
        (-35.0, 35.0, 30.0, [0.0058, 0.3222, 1.1725, 1.3884, 1.4034]),
        (-75.0, 60.0, 45.0, [0.0201, 0.2952, 1.3211, 3.1266, 4.1321]),
        (-30.0, 40.0, 80.0, [0.0402, 0.1728, 0.419, 0.8714, 1.4439]),
        (-30.0, 40.0, 100.0, [0.0585, 0.1914, 0.4118, 0.8514, 1.649]),
    ] {
        let v = latest(Vignette { amount, midpoint, feather, ..Default::default() }, 1.5);
        for (at, want) in [0.5f32, 0.8, 1.0, 1.2, 1.4].into_iter().zip(want) {
            let got = stops(&v, at / CORNER, at / CORNER);
            assert!((got - want).abs() < 1e-3, "{amount} {midpoint} {feather} at {at}: {got} not {want}");
        }
    }
}

/// At Roundness 0 the middles of all four sides lose the same, whatever the shape; at 100 it is a circle in pixels.
#[test]
fn roundness_goes_from_the_frames_ellipse_to_a_circle() {
    for aspect in [1.5, 1.0, 0.667] {
        let v = Vignette { amount: -60.0, ..Default::default() };
        let ellipse = latest(v, aspect);
        assert!((stops(&ellipse, 1.0, 0.0) - stops(&ellipse, 0.0, 1.0)).abs() < 1e-5, "{aspect}");
        let circle = latest(Vignette { roundness: 100.0, ..v }, aspect);
        // the same distance in pixels, along the long side and the short one
        let (x, y) = if aspect >= 1.0 { (0.6 / aspect, 0.6) } else { (0.6, 0.6 * aspect) };
        assert!((stops(&circle, x, 0.0) - stops(&circle, 0.0, y)).abs() < 1e-4, "{aspect}");
        assert_eq!(ellipse.scale, [1.0, 1.0]);
    }
}

/// More Amount never lightens, further out is never lighter, a higher Midpoint never darkens, and the gain stays over 0.
#[test]
fn every_control_goes_one_way() {
    let steps = || (0..=10).map(|i| f64::from(i) * 10.0);
    // (the deepest gains are a small rest of 1)
    let near = 1e-3;
    for feather in steps() {
        for midpoint in steps() {
            let at = |amount: f64, midpoint: f64, d: f32| {
                stops(&latest(Vignette { amount: -amount, midpoint, feather, ..Default::default() }, 1.5), d / CORNER, d / CORNER)
            };
            for d in [0.0f32, 0.3, 0.7, 1.0, 1.2, CORNER] {
                for amount in steps().skip(1) {
                    let here = at(amount, midpoint, d);
                    assert!(here.is_finite() && here < 14.0, "{amount} {midpoint} {feather} at {d}: {here}");
                    assert!(amount == 10.0 || here >= at(amount - 10.0, midpoint, d) - near, "Amount {amount}, {midpoint} {feather} at {d}");
                    assert!(midpoint == 0.0 || here <= at(amount, midpoint - 10.0, d) + near, "Midpoint {midpoint}, {amount} {feather} at {d}");
                    assert!(d == 0.0 || here >= at(amount, midpoint, d - 0.1) - near, "{amount} {midpoint} {feather}: lighter at {d}");
                }
            }
        }
    }
}

/// Highlights spares bright scene light under Highlight Priority only.
#[test]
fn highlights_spares_bright_tones() {
    let v = Vignette { amount: -50.0, highlights: 100.0, ..Default::default() };
    let (priority, colour) = (latest(v, 1.5), latest(Vignette { style: VignetteStyle::ColorPriority, ..v }, 1.5));
    let corner = |v: &SceneVignette, y: f32| v.gain(v.axis(1.0, true) + v.axis(1.0, false), y);
    assert!((corner(&priority, 2.0) - 1.0).abs() < 1e-6);
    assert!(corner(&priority, 0.5) > corner(&priority, 0.05));
    assert_eq!(corner(&priority, 0.05), corner(&colour, 0.05));
    assert_eq!(corner(&colour, 2.0), corner(&colour, 0.05));
}

/// Lightening, Paint Overlay and every older process keep the earlier vignette.
#[test]
fn older_processes_and_other_vignettes_do_not_take_it() {
    let v = Vignette { amount: -40.0, ..Default::default() };
    for p in Process::ALL.into_iter().filter(|p| *p < Process::V1012) {
        assert!(SceneVignette::new(&on(p, v), 1.5).is_none(), "{p:?}");
    }
    for other in [Vignette::default(), Vignette { amount: 40.0, ..v }, Vignette { style: VignetteStyle::PaintOverlay, ..v }] {
        assert!(SceneVignette::new(&on(Process::V1012, other), 1.5).is_none(), "{other:?}");
    }
    let src = Arc::new(Rgb32f::from_fn(96, 64, |x, y| [0.02 + x as f32 / 300.0, 0.1, 0.02 + y as f32 / 200.0]));
    let info = SourceInfo { raw: true, ..Default::default() };
    let shot = |p: Process, v: Vignette| render(&src, &info, &on(p, v), &RenderRequest::fit(96, 64)).image.data;
    assert!(shot(Process::V1011, v) == shot(Process::V1010, v));
    assert!(shot(Process::V1012, v) != shot(Process::V1011, v));
    for other in [Vignette::default(), Vignette { amount: 40.0, ..v }, Vignette { style: VignetteStyle::PaintOverlay, ..v }] {
        assert!(shot(Process::V1012, other) == shot(Process::V1011, other), "{other:?}");
    }
    let mut off = on(Process::V1012, v);
    off.set_section_enabled("effects", false);
    assert!(render(&src, &info, &off, &RenderRequest::fit(96, 64)).image.data == shot(Process::V1012, Vignette::default()), "the section's eye");
}

/// A sky past the sensor's clip level, which SUN1 keeps white, still darkens towards the corner, and without a step.
#[test]
fn a_clipped_sky_darkens_too() {
    let info = SourceInfo { raw: true, clip_level: Some(1.0), ..Default::default() };
    let src = Arc::new(Rgb32f::filled(240, 160, [1.6; 3]));
    let image = render(&src, &info, &on(Process::V1012, Vignette { amount: -50.0, ..Default::default() }), &RenderRequest::fit(240, 160)).image;
    let along: Vec<i32> = (0..80).map(|i| i32::from(image.get(120 + i * 3 / 2, 80 + i)[1])).collect();
    assert!(along[0] >= 253 && along[79] < 200, "{along:?}");
    assert!(along.windows(2).all(|w| w[1] <= w[0] + 1 && w[0] - w[1] < 12), "{along:?}");
}
