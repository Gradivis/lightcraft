//! Highlights / Shadows keep the local contrast of the tones they move (issue #632), from process
//! V2; V1 keeps the base it always had (`docs/process-versions.md`).

use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, Process, ProcessVersion, controls};
use lightcraft_raster::{Plane, Rgb32f, Rgba8};

use crate::{Quality, RenderRequest, SourceInfo, StageCache, local, render, render_cached};

const W: usize = 1200;
const H: usize = 600;

/// Left half: a bright sky crossed by 1 px twigs (≈ 2.5 EV darker) and a little texture; right
/// half: a dark ground with 1 px light stalks. The two halves meet at x = W/2 (a strong edge).
fn scene() -> Rgb32f {
    Rgb32f::from_fn(W, H, |x, y| {
        let t = 1.0 + 0.06 * (((x * 7 + y * 13) % 5) as f32 - 2.0) / 2.0;
        let line = on_line(x, y);
        let v = if x < W / 2 {
            if line { 0.14 } else { 0.85 }
        } else if line {
            0.06
        } else {
            0.011
        };
        [v * t; 3]
    })
}

/// Thin lines in a chequer of 48 px cells: twigs where a branch crosses the sky, open sky between.
fn on_line(x: usize, y: usize) -> bool {
    (x / 48 + y / 48).is_multiple_of(2) && (x % 4 == 1 || y % 5 == 2)
}

/// log2 of (mean luma off the lines / mean luma on them) over columns `x0..x1`: the twigs' (or
/// stalks') contrast against their surroundings.
fn line_contrast(img: &Rgba8, x0: usize, x1: usize) -> f32 {
    let (mut on, mut off) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64));
    for y in 40..H - 40 {
        for x in x0..x1 {
            let v = luma(img.data[y * W + x]) as f64;
            let acc = if on_line(x, y) { &mut on } else { &mut off };
            acc.0 += v;
            acc.1 += 1.0;
        }
    }
    ((off.0 / off.1) / (on.0 / on.1)).log2().abs() as f32
}

fn shot(s: &DevelopSettings) -> Rgba8 {
    render(&scene(), &SourceInfo::default(), s, &RenderRequest::fit(W, H)).image
}

/// Settings on `process`.
fn on(process: Process) -> DevelopSettings {
    DevelopSettings { process: process.version(), ..DevelopSettings::default() }
}

/// V2 settings with control `id` at `v`.
fn with(id: &str, v: f64) -> DevelopSettings {
    with_on(Process::V2, id, v)
}

fn with_on(process: Process, id: &str, v: f64) -> DevelopSettings {
    let mut s = on(process);
    controls::set(&mut s, id, v);
    s
}

fn luma(p: [u8; 4]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// (mean, rel. local contrast: std of luma minus its 9×9 mean, over the mean) of the block
/// `x0..x1 × 40..H-40`.
fn stats(img: &Rgba8, x0: usize, x1: usize) -> (f32, f32) {
    let l = |x: usize, y: usize| luma(img.data[y * W + x]);
    let (mut sum, mut hp, mut n) = (0.0f64, Vec::new(), 0.0f64);
    for y in 40..H - 40 {
        for x in x0..x1 {
            let mut m = 0.0;
            for dy in 0..9 {
                for dx in 0..9 {
                    m += l(x + dx - 4, y + dy - 4);
                }
            }
            sum += l(x, y) as f64;
            hp.push(l(x, y) - m / 81.0);
            n += 1.0;
        }
    }
    let mean = (sum / n) as f32;
    let var = hp.iter().map(|v| v * v).sum::<f32>() / hp.len() as f32;
    (mean, var.sqrt() / mean)
}

#[test]
fn highlights_keep_the_local_contrast_of_bright_areas() {
    let (plain, hl, exp) = (shot(&on(Process::V2)), shot(&with("light.highlights", -100.0)), shot(&with("light.exposure", -1.0)));
    let (bright, flat_dark) = ((40, 540), (700, 1160));
    let ((m0, c0), (mh, ch), (_, ce)) = (stats(&plain, bright.0, bright.1), stats(&hl, bright.0, bright.1), stats(&exp, bright.0, bright.1));
    let (k0, kh, ke) = (line_contrast(&plain, bright.0, bright.1), line_contrast(&hl, bright.0, bright.1), line_contrast(&exp, bright.0, bright.1));
    // the sky comes down as much as with −1 EV or more…
    assert!(mh < m0 - 25.0, "highlights −100 mean {mh} vs {m0}");
    // …and keeps its twigs as −1 EV does (the edge-aware base alone followed them: 0.73 of
    // Exposure's twig contrast and 0.79 of its local contrast were left)
    assert!(kh > 0.9 * ke && kh > 0.9 * k0, "highlights −100 twig contrast {kh} EV vs exposure −1 {ke}, plain {k0}");
    assert!(ch > 0.9 * ce, "highlights −100 local contrast {ch} vs exposure −1 {ce}, plain {c0}");
    // the dark half is not touched
    let (d0, dh) = (stats(&plain, flat_dark.0, flat_dark.1).0, stats(&hl, flat_dark.0, flat_dark.1).0);
    assert!((dh - d0).abs() < 1.5, "dark half {dh} vs {d0}");
}

#[test]
fn shadows_keep_the_local_contrast_of_dark_areas() {
    let (plain, sh, exp) = (shot(&on(Process::V2)), shot(&with("light.shadows", 100.0)), shot(&with("light.exposure", 1.0)));
    let dark = (640, 1160);
    let ((m0, _), (ms, cs), (_, ce)) = (stats(&plain, dark.0, dark.1), stats(&sh, dark.0, dark.1), stats(&exp, dark.0, dark.1));
    let (k0, ks, ke) = (line_contrast(&plain, dark.0, dark.1), line_contrast(&sh, dark.0, dark.1), line_contrast(&exp, dark.0, dark.1));
    assert!(ms > m0 + 10.0, "shadows +100 mean {ms} vs {m0}");
    // (the edge-aware base alone: 0.75 of Exposure's stalk contrast, 0.72 of its local contrast)
    assert!(ks > 0.9 * ke, "shadows +100 stalk contrast {ks} EV vs exposure +1 {ke}, plain {k0}");
    assert!(cs > 0.9 * ce, "shadows +100 local contrast {cs} vs exposure +1 {ce}");
    // the bright half is not lifted
    let (b0, bs) = (stats(&plain, 40, 540).0, stats(&sh, 40, 540).0);
    assert!((bs - b0).abs() < 1.5, "bright half {bs} vs {b0}");
}

#[test]
fn highlights_add_no_halo_at_a_strong_edge() {
    // a flat bright field against a flat dark one: the bright pixels next to the edge come down
    // (nearly) as much as those far from it, the dark ones stay where they are (the guided
    // filter's own softness leaves up to 4 levels within a few px of the edge, as before)
    let src = Rgb32f::from_fn(W, H, |x, _| if x < W / 2 { [0.85; 3] } else { [0.011; 3] });
    let shot = |s: &DevelopSettings| render(&src, &SourceInfo::default(), s, &RenderRequest::fit(W, H)).image;
    let (plain, hl) = (shot(&on(Process::V2)), shot(&with("light.highlights", -100.0)));
    let at = |img: &Rgba8, x: usize| luma(img.data[(H / 2) * W + x]);
    let far = at(&hl, 100) - at(&plain, 100);
    for x in (W / 2 - 40..W / 2).chain(W / 2..W / 2 + 40) {
        let d = at(&hl, x) - at(&plain, x);
        let want = if x < W / 2 { far } else { 0.0 };
        assert!((d - want).abs() <= 5.0, "x {x}: change {d}, far from the edge {want}");
    }
}

#[test]
fn zero_highlights_and_shadows_render_without_the_base() {
    let mut s = on(Process::V2);
    s.light.highlights = 0.0;
    s.light.shadows = 0.0;
    controls::set(&mut s, "effects.clarity", 40.0);
    // no base plane is computed or read (the per-pixel stage sees log luminance): the render is
    // the one it always was
    assert_eq!(local::plane_sigmas(&s, 1200.0, 1200.0, Quality::Full, false).base, None);
    assert!(local::plane_sigmas(&with("light.shadows", 1.0), 1200.0, 1200.0, Quality::Full, false).base.is_some());
}

#[test]
fn median_keeps_steps_and_drops_thin_lines() {
    let p = Plane::from_fn(40, 30, |x, y| if x < 20 { -2.0 } else { 2.0 } + if y == 15 || x == 8 { -3.0 } else { 0.0 });
    let m = local::median_hv(&p, 2);
    for y in 0..30 {
        for x in 0..40 {
            let want = if x < 20 { -2.0 } else { 2.0 };
            assert_eq!(m.get(x, y), want, "({x}, {y})");
        }
    }
    assert_eq!(local::median_hv(&p, 0).data, p.data);
    assert_eq!(local::base_detail_radius(5568.0), 8);
    assert_eq!(local::base_detail_radius(300.0), 0);
    assert_eq!(local::base_detail_radius(1e9), local::BASE_DETAIL_MAX);
}

#[test]
fn median_matches_a_plain_per_pixel_median() {
    let p =
        Plane::from_fn(37, 23, |x, y| (((x * 31 + y * 17) * 2_654_435_761usize) % 1000) as f32 / 250.0 - 2.0 + if x % 5 == 0 { 0.5 } else { 0.0 });
    for r in [1, 2, 4, 9] {
        let med = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            v[r]
        };
        let rows = Plane::from_fn(37, 23, |x, y| med(&mut (0..=2 * r).map(|k| p.get((x + k).saturating_sub(r).min(36), y)).collect()));
        let want = Plane::from_fn(37, 23, |x, y| med(&mut (0..=2 * r).map(|k| rows.get(x, (y + k).saturating_sub(r).min(22))).collect()));
        assert_eq!(local::median_hv(&p, r).data, want.data, "r {r}");
    }
}

#[test]
fn median_orders_special_values_and_ties_like_total_cmp() {
    // the running window keeps keys in `f32::total_cmp` order: NaNs of either sign, signed zeros,
    // infinities and long runs of equal values come out bit for bit as a sorted per-pixel window
    // does, also on planes narrower or shorter than the window
    let special = [f32::NAN, -f32::NAN, 0.0, -0.0, f32::INFINITY, f32::NEG_INFINITY, f32::MIN_POSITIVE, -1.0, 1.0, 1.0, 1.0];
    let bits = |p: &Plane| p.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    for (w, h) in [(1, 1), (2, 3), (5, 1), (19, 7), (61, 9)] {
        let p = Plane::from_fn(w, h, |x, y| special[(x * 7 + y * 3 + (x * y) % 5) % special.len()]);
        for r in [1, 2, 9, 24] {
            let med = |v: &mut Vec<f32>| {
                v.sort_by(f32::total_cmp);
                v[r]
            };
            let rows = Plane::from_fn(w, h, |x, y| med(&mut (0..=2 * r).map(|k| p.get((x + k).saturating_sub(r).min(w - 1), y)).collect()));
            let want = Plane::from_fn(w, h, |x, y| med(&mut (0..=2 * r).map(|k| rows.get(x, (y + k).saturating_sub(r).min(h - 1))).collect()));
            assert_eq!(bits(&local::median_hv(&p, r)), bits(&want), "{w}x{h} r {r}");
        }
    }
}

/// A row of "8"s (two rings each, strokes 1.3 detail radii `r` wide, neighbours 0.8 radii apart):
/// dark lettering on a bright panel at the size of a bus number, as log luminance.
fn lettering(r: usize) -> (Plane, impl Fn(usize, usize) -> bool) {
    let rf = r as f32;
    let ring = move |x: f32, y: f32, cx: f32, cy: f32, outer: f32| {
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        d <= outer && d >= outer - 1.3 * rf
    };
    let stroke = move |x: usize, y: usize| {
        let (x, y) = (x as f32, y as f32);
        (0..5).any(|i| {
            let cx = 150.0 + i as f32 * 7.4 * rf;
            ring(x, y, cx, 200.0 - 2.8 * rf, 2.9 * rf) || ring(x, y, cx, 200.0 + 3.2 * rf, 3.3 * rf)
        })
    };
    (Plane::from_fn(900, 400, |x, y| if stroke(x, y) { -4.6 } else { -1.3 }), stroke)
}

#[test]
fn gaps_between_letters_keep_their_own_tone_in_the_base() {
    // At the size of a bus number in a 7000 px photo, a median at the detail radius filled the
    // gaps between the digits and around their waists with the letters' tone: 360 panel pixels
    // sat over 1 EV (up to 2.3 EV) above their base, so Shadows lifted them by up to 1.3 EV into
    // bright blocks. The wider median sees the panel there, so the gaps keep their own tone.
    let ppl = 6960.0;
    let r = local::base_detail_radius(ppl);
    assert_eq!(r, 10);
    let (l, stroke) = lettering(r);
    let (w, h) = (l.width, l.height);
    let base = local::tone_base(&l, 0.015 * ppl as f32, r, true);
    // panel pixels at least 3 px from a stroke (the guided filter's own edge softness aside)
    let panel = |x: usize, y: usize| !(x.saturating_sub(2)..(x + 3).min(w)).any(|a| (y.saturating_sub(2)..(y + 3).min(h)).any(|b| stroke(a, b)));
    let (mut worst, mut under) = (0.0f32, 0usize);
    for y in 0..h {
        for x in (0..w).filter(|&x| panel(x, y)) {
            let d = l.get(x, y) - base.get(x, y);
            worst = worst.max(d);
            under += usize::from(d > 1.0);
        }
    }
    assert!(under == 0 && worst < 1.0, "{under} panel px over 1 EV above their base; worst {worst} EV");
}

#[test]
fn isolated_lines_up_to_the_detail_radius_stay_out_of_the_base() {
    // Light lines 1 to 9 px wide on a dark ground (twigs against a dark wall, r = 10): the base
    // keeps the ground's tone under each, as under the median (#632), so Shadows lifts them with
    // the ground and they keep their contrast. Clamping to the window's quartiles instead let lines
    // of 6 px and more a third to two thirds of the way into the base.
    let ppl = 6960.0;
    let r = local::base_detail_radius(ppl);
    let widths = [1usize, 2, 3, 4, 5, 6, 7, 8, 9];
    let l = Plane::from_fn(1300, 200, |x, _| {
        let (i, off) = (x / 130, x % 130);
        if i < widths.len() && (60..60 + widths[i]).contains(&off) { -2.0 } else { -6.0 }
    });
    let base = local::tone_base(&l, 0.015 * ppl as f32, r, true);
    for (i, wd) in widths.iter().enumerate() {
        let leak = (base.get(i * 130 + 60 + wd / 2, 100) + 6.0) / 4.0;
        assert!(leak.abs() < 0.05, "a {wd} px line is {leak} of the way into the base");
    }
}

#[test]
fn only_process_v8_on_takes_the_detail_free_base() {
    // V2 to V7 keep the plain median (V1 has none): they are released and frozen (`tests_legacy`)
    for p in Process::ALL {
        let s = DevelopSettings { process: p.version(), ..Default::default() };
        assert_eq!(local::base_keeps_gaps(&s), p >= Process::V8, "{p:?}");
    }
    let (l, _) = lettering(10);
    let plain = local::guided_fast(&local::median_hv(&l, 10), 100.0, local::BASE_EPS);
    assert_eq!(local::tone_base(&l, 100.0, 10, false).data, plain.data);
    assert_ne!(local::tone_base(&l, 100.0, 10, true).data, plain.data);
}

#[test]
fn detail_free_keeps_steps_and_regions() {
    // a step between two flat regions, and a flat field, come out as they went in
    let step = Plane::from_fn(90, 60, |x, _| if x < 45 { -4.0 } else { 0.5 });
    assert_eq!(local::detail_free(&step, 6).data, step.data);
    let flat = Plane::from_fn(31, 17, |_, _| -1.25);
    assert_eq!(local::detail_free(&flat, 3).data, flat.data);
    assert_eq!(local::detail_free(&step, 0).data, step.data);
    // tiny and empty planes, and NaNs, are not a panic
    for (w, h) in [(1, 1), (2, 3), (5, 1)] {
        let p = Plane::from_fn(w, h, |x, y| if (x + y) % 2 == 0 { f32::NAN } else { 1.0 });
        assert_eq!(local::detail_free(&p, 4).data.len(), w * h);
    }
    assert!(local::detail_free(&Plane::new(0, 0), 4).data.is_empty());
}

#[test]
fn v1_keeps_the_base_it_always_had() {
    // V1's base is the edge-aware filter of log luminance itself, as before process V2: no median
    // radius, and `tone_base` at 0 is that filter bit for bit
    let v1 = with_on(Process::V1, "light.highlights", -100.0);
    assert_eq!(ProcessVersion::legacy().process(), Process::V1);
    for ppl in [300.0, 1200.0, 5568.0, 1e6] {
        for q in [Quality::Full, Quality::Draft] {
            let sig = local::plane_sigmas(&v1, ppl, ppl, q, false);
            assert!(sig.base.is_some());
            assert_eq!(sig.base_detail, 0, "V1 at {ppl} px");
            assert_eq!(local::tone_base_detail(&v1, ppl), 0);
        }
    }
    let l =
        Plane::from_fn(301, 157, |x, y| (((x * 31 + y * 17) * 2_654_435_761usize) % 1000) as f32 / 250.0 - 2.0 + if x % 5 == 0 { 0.5 } else { 0.0 });
    for sg in [1.0f32, 4.5, 18.0] {
        assert_eq!(local::tone_base(&l, sg, 0, true).data, local::guided_fast(&l, sg, local::BASE_EPS).data, "sigma {sg}");
    }
    // V2 takes the median wherever the image is big enough for one
    let v2 = with("light.highlights", -100.0);
    assert_eq!(local::plane_sigmas(&v2, 5568.0, 5568.0, Quality::Full, false).base_detail, local::base_detail_radius(5568.0));
    assert_eq!(local::plane_sigmas(&v2, 300.0, 300.0, Quality::Full, false).base_detail, 0);
}

#[test]
fn only_v2_keeps_the_twigs_under_highlights() {
    let bright = (40, 540);
    let (p1, p2) = (shot(&on(Process::V1)), shot(&on(Process::V2)));
    // without Highlights / Shadows the processes render alike
    assert!(p1 == p2, "plain renders differ between V1 and V2");
    let (h1, h2, e) =
        (shot(&with_on(Process::V1, "light.highlights", -100.0)), shot(&with("light.highlights", -100.0)), shot(&with("light.exposure", -1.0)));
    let (k1, k2, ke) = (line_contrast(&h1, bright.0, bright.1), line_contrast(&h2, bright.0, bright.1), line_contrast(&e, bright.0, bright.1));
    // V1 is the base from before (≈ 0.73 of Exposure's twig contrast), V2 keeps them
    assert!(k1 < 0.85 * ke && k2 > 0.9 * ke, "twig contrast V1 {k1} EV, V2 {k2} EV, exposure −1 {ke} EV");
}

#[test]
fn the_base_plane_is_cached_per_process() {
    let s1 = with_on(Process::V1, "light.highlights", -100.0);
    let s2 = with("light.highlights", -100.0);
    // moving a photo between processes (Update to Current Process, then undo) with warm caches
    // renders what a fresh render does
    let src = Arc::new(scene());
    let (info, req) = (SourceInfo::default(), RenderRequest::fit(W, H));
    let cache = StageCache::default();
    for s in [&s1, &s2, &s1, &s2] {
        let warm = render_cached(&src, &info, s, &req, &cache).image;
        assert!(warm == render(&src, &info, s, &req).image, "process {:?}", s.process);
    }
    let sig = local::plane_sigmas(&s2, W as f64, W as f64, Quality::Full, false);
    let sg = sig.base.unwrap();
    assert_ne!(local::base_key(&s1, sg, 0), local::base_key(&s2, sg, 0), "the process is part of the key");
    assert_ne!(local::base_key(&s2, sg, 0), local::base_key(&s2, sg, sig.base_detail));
}

/// Issue #1632: past its last fitted knot (here 1.0 stop below the sensor's white, scene 1.0, at
/// 8-bit 233, as on the CC0 ILCE-7CR file) a raw's camera tone curve closed on white exponentially
/// in linear light, so Exposure +1 rendered the sensor's white at 255 and Exposure +2 left the top
/// stop it recorded (scene 0.5..1.0) under one 8-bit code. The latest process rolls off in stops
/// and keeps both apart; V1 to V4 keep their look.
#[test]
fn exposure_keeps_the_highlights_a_camera_curve_recorded() {
    use lightcraft_color::transfer::linear_to_srgb;
    let knots = std::array::from_fn(|i| {
        let x = 0.003 * 1.18f32.powi(i as i32);
        [x, 1.0 - (-3.3 * x).exp()]
    });
    let info = SourceInfo { raw: true, camera_tone: crate::tone::CameraTone::new(knots), ..SourceInfo::default() };
    let at = |process: Process, ev: f32, y: f32| {
        let o = crate::finish::base_tone(&on(process), &info, 1.0).apply(y * ev.exp2());
        (linear_to_srgb(o.clamp(0.0, 1.0)) * 255.0).round()
    };
    for ev in [0.0, 1.0, 2.0] {
        let (white, half) = (at(Process::LATEST, ev, 1.0), at(Process::LATEST, ev, 0.5));
        assert!(white <= 254.0, "Exposure {ev:+}: the sensor's white renders at {white}");
        assert!(white - half >= 1.5, "Exposure {ev:+}: the top stop spans {half}..{white}");
    }
    // the earlier processes are frozen: the sensor's white at 255 from Exposure +1
    for p in [Process::V1, Process::V2, Process::V3, Process::V4] {
        assert_eq!(at(p, 1.0, 1.0), 255.0, "{p:?}");
    }
    // up to the last knot every process renders the camera's curve
    for y in [0.003, 0.02, 0.18, 0.4, 0.5] {
        let (v2, v3) = (crate::finish::base_tone(&on(Process::V2), &info, 1.0), crate::finish::base_tone(&on(Process::LATEST), &info, 1.0));
        assert!((v2.apply(y) - v3.apply(y)).abs() < 1e-6, "{y}");
    }
}

/// Issue #1632: a raw without a camera curve takes the generic curve, which reached white about ¼
/// stop past the sensor's white (scene 1.0) and clipped there, so Exposure +1 rendered the top stop
/// the sensor recorded (scene 0.5..1.0) at 8-bit 255 from its upper half. The latest process rolls
/// off in stops from half a stop below the white point; V1 to V4 keep their look.
#[test]
fn exposure_keeps_the_highlights_the_generic_curve_recorded() {
    use lightcraft_color::transfer::linear_to_srgb;
    let info = SourceInfo { raw: true, ..SourceInfo::default() };
    let at = |process: Process, ev: f32, y: f32| {
        let o = crate::finish::base_tone(&on(process), &info, 1.0).apply(y * ev.exp2());
        (linear_to_srgb(o.clamp(0.0, 1.0)) * 255.0).round()
    };
    for ev in [0.0, 1.0, 2.0] {
        let (white, half) = (at(Process::LATEST, ev, 1.0), at(Process::LATEST, ev, 0.5));
        assert!(white <= 253.0, "Exposure {ev:+}: the sensor's white renders at {white}");
        assert!(white - half >= 3.0, "Exposure {ev:+}: the top stop spans {half}..{white}");
    }
    // the curve still reaches white, 5 stops past the sensor's
    assert_eq!(at(Process::LATEST, 5.0, 1.0), 255.0);
    // the earlier processes are frozen: the sensor's white at 255 from Exposure +1
    for p in [Process::V1, Process::V2, Process::V3, Process::V4] {
        assert_eq!(at(p, 1.0, 1.0), 255.0, "{p:?}");
    }
    assert_eq!(at(Process::V2, 0.0, 1.0), at(Process::V1, 0.0, 1.0));
    // below the knee every process renders the same curve
    let (v2, v3) = (crate::finish::base_tone(&on(Process::V2), &info, 1.0), crate::finish::base_tone(&on(Process::LATEST), &info, 1.0));
    for y in [0.003, 0.02, 0.18, 0.4, 0.6] {
        assert_eq!(v2.apply(y), v3.apply(y), "{y}");
    }
}

/// TONE1 (temporary, upstream #1371, drop when fixed upstream): a low-key raw's brightest tones sit
/// below −1 EV over grey, where Highlights' scene weight is 0, so ±100 did nothing there. They are
/// also weighted by how bright they render now; the dark ground stays where it was.
#[test]
fn tone1_highlights_move_a_low_key_raws_brightest_tones() {
    // a camera curve that lifts the low tones as the 5D Mark III's does: scene 0.07 (−1.4 EV) at 8-bit 157
    let knots = std::array::from_fn(|i| {
        let x = 0.003 * 1.18f32.powi(i as i32);
        [x, 1.0 - (-6.0 * x).exp()]
    });
    let info = SourceInfo { raw: true, camera_tone: crate::tone::CameraTone::new(knots), ..SourceInfo::default() };
    let src = Rgb32f::from_fn(W, H, |x, _| if x < W / 2 { [0.07; 3] } else { [0.004; 3] });
    let shot = |hl: f64| render(&src, &info, &with_on(Process::LATEST, "light.highlights", hl), &RenderRequest::fit(W, H)).image;
    let (plain, down, up) = (shot(0.0), shot(-100.0), shot(100.0));
    let (lit, dark) = ((40, 540), (700, 1160));
    let (b0, bd, bu) = (stats(&plain, lit.0, lit.1).0, stats(&down, lit.0, lit.1).0, stats(&up, lit.0, lit.1).0);
    assert!(bd < b0 - 12.0, "highlights −100: {bd} vs {b0}");
    assert!(bu > b0 + 8.0, "highlights +100: {bu} vs {b0}");
    let (d0, dd) = (stats(&plain, dark.0, dark.1).0, stats(&down, dark.0, dark.1).0);
    assert!((dd - d0).abs() < 1.5, "dark ground {dd} vs {d0}");
}

/// HL1 on V18 (temporary LightTable fork, drop with HL1): a saturated colour HL1 leaves above white in a channel goes
/// through the curve stage as the same colour scaled down to white, then back, so Whites shifts it as it shifts that
/// colour; upstream's stage would curve its clamped, paler copy and add the rest back. Within white, and without HL1,
/// the stage is upstream's.
#[test]
fn hl1_curve_stage_moves_a_colour_above_white_as_one_at_white() {
    use crate::curve_stage::CurveStage;
    use crate::finish::hl1_curve_stage;
    let mut s = DevelopSettings { process: Process::V18.version(), ..Default::default() };
    s.light.whites = -60.0;
    let stage = CurveStage::new(&s).unwrap();
    let to_pro = crate::light_v3::prophoto_matrices().0;
    let pro_max = |d: [f32; 3]| {
        let p: [f32; 3] = std::array::from_fn(|i| to_pro[i][0] * d[0] + to_pro[i][1] * d[1] + to_pro[i][2] * d[2]);
        p[0].max(p[1]).max(p[2])
    };
    let pale = [0.6, 0.5, 0.45];
    assert!(pro_max(pale) < 1.0);
    assert_eq!(hl1_curve_stage(&stage, pale, true, &to_pro), stage.apply(pale), "within white: upstream's");
    // an LED red past the peak as HL1's tone stage leaves it: luminance under 1, red well above
    let hot = [2.4f32, 0.3, 0.15];
    let k = pro_max(hot);
    assert!(k > 1.5);
    assert_eq!(hl1_curve_stage(&stage, hot, false, &to_pro), stage.apply(hot), "without HL1: upstream's");
    let out = hl1_curve_stage(&stage, hot, true, &to_pro);
    let at_white = stage.apply(hot.map(|v| v / k));
    for i in 0..3 {
        assert!((out[i] - at_white[i] * k).abs() < 1e-5, "{out:?} vs {at_white:?} x {k}");
    }
    // a curve that lowers white (0.8 encoded, about 0.61 linear) lowers the colour above white as it lowers white;
    // upstream's stage curved only the clamped part (red 2.4 to 1.94) and shifted its hue (G/R 0.125 to 0.08)
    s.light.whites = 0.0;
    s.curve.master = vec![lightcraft_geom::Point::new(0.0, 0.0), lightcraft_geom::Point::new(1.0, 0.8)];
    let stage = CurveStage::new(&s).unwrap();
    let (out, upstream) = (hl1_curve_stage(&stage, hot, true, &to_pro), stage.apply(hot));
    assert!((out[0] / hot[0] - 0.61).abs() < 0.03, "{out:?}");
    assert!(upstream[0] > out[0] + 0.3, "{upstream:?} vs ours {out:?}");
    let ratio = |c: [f32; 3]| c[1] / c[0];
    assert!((ratio(out) - ratio(stage.apply(hot.map(|v| v / k)))).abs() < 1e-5);
}

/// TONE2 (temporary LightTable fork process V1003): a frame whose brightest tones (a fifth of it) sit at −0.6 EV over
/// grey (a neon portrait's lit skin), over midtones at −2.6 EV (its upper quartile, the key) and a dark ground.
fn mid_key() -> Rgb32f {
    Rgb32f::from_fn(W, H, |x, _| match x {
        x if x < W / 5 => [0.12; 3],
        x if x < W / 2 => [0.03; 3],
        _ => [0.004; 3],
    })
}

fn tone2_key(src: &Rgb32f, s: &DevelopSettings, req: &RenderRequest) -> Option<f32> {
    crate::plan(src, &SourceInfo::default(), s, req).tone2_key
}

/// TONE2: Highlights' window follows the frame's own key (its upper quartile): a uniformly brighter or darker frame
/// moves it by as many stops; it is read only from V1003 on, and only when Highlights is used.
#[test]
fn tone2_key_is_relative_to_the_frame() {
    let req = RenderRequest::fit(W, H);
    let s = with_on(Process::V1003, "light.highlights", -60.0);
    let src = mid_key();
    let scaled = |k: f32| Rgb32f::from_fn(W, H, |x, y| src.get(x, y).map(|v| v * k));
    let base = tone2_key(&src, &s, &req).expect("V1003 with Highlights reads the key");
    assert!((base - (0.03f32 / crate::tone::GREY).log2()).abs() < 0.05, "key {base}");
    for (k, stops) in [(2.0f32, 1.0f32), (0.25, -2.0)] {
        let moved = tone2_key(&scaled(k), &s, &req).expect("key");
        assert!((moved - base - stops).abs() < 0.02, "×{k}: {moved} vs {base}");
    }
    assert_eq!(tone2_key(&mid_key(), &with_on(Process::V1001, "light.highlights", -60.0), &req), None);
    assert_eq!(tone2_key(&mid_key(), &on(Process::V1003), &req), None);
}

/// TONE2: below V1003 nothing reads the frame's key, so V1001's Highlights render as TONE1 left them; without
/// Highlights V1003 renders as V1001.
#[test]
fn tone2_leaves_v1001_and_untouched_highlights_alone() {
    let render_on = |s: &DevelopSettings| render(&mid_key(), &SourceInfo::default(), s, &RenderRequest::fit(W, H)).image;
    let info = SourceInfo::default();
    let s = with_on(Process::V1001, "light.highlights", -80.0);
    let frame = crate::geometry::Frame::new(W, H, &s, false);
    let fp = crate::finish::FinishParams::new(crate::finish::FinishParamsInput {
        settings: &s,
        frame: &frame,
        info: &info,
        image_size: (W, H),
        px_per_long: W as f64,
        air_pre: 0.0,
        tone2_key: Some(0.0),
        space: crate::OutputSpace::Srgb,
        draft: false,
    });
    assert_eq!(fp.tone2, None, "V1001 ignores a key");
    assert_eq!(render_on(&on(Process::V1001)).data, render_on(&on(Process::V1003)).data);
    let mut shadows = on(Process::V1001);
    controls::set(&mut shadows, "light.shadows", 60.0);
    let mut shadows3 = shadows.clone();
    shadows3.process = Process::V1003.version();
    assert_eq!(render_on(&shadows).data, render_on(&shadows3).data, "Shadows alone is unchanged");
}

/// TONE2: Highlights −100 darkens a mid-key frame's brightest tones much more than V1001 did, still moves a bright
/// frame's and a low-key raw's, and leaves the dark ground where it was.
#[test]
fn tone2_highlights_move_mid_key_bright_and_low_key_frames() {
    let mean = |src: &Rgb32f, info: &SourceInfo, s: &DevelopSettings, x0: usize, x1: usize| {
        stats(&render(src, info, s, &RenderRequest::fit(W, H)).image, x0, x1).0
    };
    let plain = SourceInfo::default();
    let (lit, dark) = ((40, 200), (700, 1160));
    let p0 = mean(&mid_key(), &plain, &on(Process::V1003), lit.0, lit.1);
    let old = mean(&mid_key(), &plain, &with_on(Process::V1001, "light.highlights", -100.0), lit.0, lit.1);
    let new = mean(&mid_key(), &plain, &with_on(Process::V1003, "light.highlights", -100.0), lit.0, lit.1);
    assert!(p0 - new > 1.5 * (p0 - old) && p0 - new > 15.0, "mid key: plain {p0}, V1001 {old}, V1003 {new}");
    let d0 = mean(&mid_key(), &plain, &on(Process::V1003), dark.0, dark.1);
    let dd = mean(&mid_key(), &plain, &with_on(Process::V1003, "light.highlights", -100.0), dark.0, dark.1);
    assert!((dd - d0).abs() < 1.5, "dark ground {dd} vs {d0}");
    // a bright frame (the sky of `scene`)
    let lit = (40, 540);
    let (b0, bd) = (
        mean(&scene(), &plain, &on(Process::V1003), lit.0, lit.1),
        mean(&scene(), &plain, &with_on(Process::V1003, "light.highlights", -100.0), lit.0, lit.1),
    );
    assert!(bd < b0 - 12.0, "bright frame {bd} vs {b0}");
    // TONE1's low-key raw
    let knots = std::array::from_fn(|i| {
        let x = 0.003 * 1.18f32.powi(i as i32);
        [x, 1.0 - (-6.0 * x).exp()]
    });
    let raw = SourceInfo { raw: true, camera_tone: crate::tone::CameraTone::new(knots), ..SourceInfo::default() };
    let low = Rgb32f::from_fn(W, H, |x, _| if x < W / 2 { [0.07; 3] } else { [0.004; 3] });
    let (l0, ld) =
        (mean(&low, &raw, &on(Process::V1003), lit.0, lit.1), mean(&low, &raw, &with_on(Process::V1003, "light.highlights", -100.0), lit.0, lit.1));
    assert!(ld < l0 - 12.0, "low key {ld} vs {l0}");
}

/// TONE2: on a frame that is four fifths black (a lit subject on a black backdrop) the upper quartile is the
/// backdrop; the key's floor keeps Highlights −60 off the subject's tones below it, which move no more than on V1001.
#[test]
fn tone2_key_floor_keeps_a_black_backdrops_subject_shadows() {
    let src = Rgb32f::from_fn(W, H, |x, _| match x {
        x if x < 96 => [0.25; 3],
        x if x < 264 => [0.002; 3],
        _ => [0.0001; 3],
    });
    let s3 = with_on(Process::V1003, "light.highlights", -60.0);
    assert_eq!(tone2_key(&src, &s3, &RenderRequest::fit(W, H)), Some(crate::finish::TONE2_KEY_FLOOR));
    let mid = |s: &DevelopSettings| stats(&render(&src, &SourceInfo::default(), s, &RenderRequest::fit(W, H)).image, 150, 210).0;
    let m0 = mid(&on(Process::V1003));
    let old = (mid(&with_on(Process::V1001, "light.highlights", -60.0)) - m0).abs();
    let new = (mid(&s3) - m0).abs();
    assert!(new <= old + 1.0, "subject midtones moved {new} on V1003, {old} on V1001 (plain {m0})");
}

/// TONE2: the key is read at one size whatever the request's, so a thumbnail and the loupe agree.
#[test]
fn tone2_key_is_the_same_for_a_thumbnail() {
    let s = with_on(Process::V1003, "light.highlights", -60.0);
    let (big, thumb) = (tone2_key(&mid_key(), &s, &RenderRequest::fit(W, H)), tone2_key(&mid_key(), &s, &RenderRequest::fit(120, 60)));
    assert_eq!(big, thumb);
}

/// TONE2: a window of the frame reads the whole frame's key, so it renders as the same pixels of the whole render.
#[test]
fn tone2_windowed_matches_the_whole_render() {
    let s = with_on(Process::V1003, "light.highlights", -80.0);
    let src = mid_key();
    let win = crate::PixelWindow { x: 100, y: 150, w: 300, h: 260 };
    let whole_req = RenderRequest::fit(W, H);
    let win_req = RenderRequest { window: Some(win), ..RenderRequest::fit(W, H) };
    assert_eq!(tone2_key(&src, &s, &whole_req), tone2_key(&src, &s, &win_req));
    let whole = render(&src, &SourceInfo::default(), &s, &whole_req).image;
    let part = render(&src, &SourceInfo::default(), &s, &win_req).image;
    assert_eq!((part.width, part.height), (win.w, win.h));
    let (mut max, mut sum) = (0u8, 0u64);
    for y in 0..win.h {
        for x in 0..win.w {
            let (a, b) = (whole.data[(win.y + y) * W + win.x + x], part.data[y * win.w + x]);
            for c in 0..3 {
                let d = a[c].abs_diff(b[c]);
                max = max.max(d);
                sum += d as u64;
            }
        }
    }
    let mean = sum as f64 / (win.w * win.h * 3) as f64;
    assert!(max <= 6 && mean <= 0.6, "max {max}, mean {mean:.3}");
}

/// SUN1 (LightTable fork process V1008): a low sun as the decode leaves it, from a warm glow on the left through partly
/// clipped pixels a little brighter than the clip level to the fully clipped core (scene 1.0) on the right.
fn low_sun() -> Rgb32f {
    let smooth = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let warm = [1.45f32, 0.88, 0.38];
    let k = lightcraft_color::luminance_2020(warm);
    Rgb32f::from_fn(256, 32, |x, _| {
        let x = x as f32 / 255.0;
        let y = 0.25 * 4f32.powf((x / 0.75).min(1.0)) * (1.0 + 0.05 * smooth(0.45, 0.65, x) * (1.0 - smooth(0.65, 0.85, x)));
        let colour = 1.0 - smooth(0.4, 0.85, x);
        warm.map(|v| y * (1.0 + (v / k - 1.0) * colour))
    })
}

/// [`low_sun`] rendered on `p`: each column's mean, so the dither doesn't count.
fn low_sun_columns(p: Process, clip_level: Option<f32>, edit: &dyn Fn(&mut DevelopSettings)) -> Vec<[f32; 3]> {
    let mut s = on(p);
    s.detail.sharpen_amount = 0.0;
    edit(&mut s);
    let info = SourceInfo { raw: true, clip_level, ..Default::default() };
    let out = render(&low_sun(), &info, &s, &RenderRequest::fit(256, 32)).image;
    (0..out.width)
        .map(|x| {
            let sum = (0..out.height).fold([0.0f32; 3], |a, y| std::array::from_fn(|c| a[c] + f32::from(out.get(x, y)[c])));
            sum.map(|v| v / out.height as f32)
        })
        .collect()
}

/// The core's darkest channel, and the most any channel falls on its way from the glow to the core.
fn core_and_fall(columns: &[[f32; 3]]) -> (f32, f32) {
    let core = columns[columns.len() - 1];
    let (mut top, mut fall) = ([0.0f32; 3], 0.0f32);
    for c in columns {
        for i in 0..3 {
            top[i] = top[i].max(c[i]);
            fall = fall.max(top[i] - c[i]);
        }
    }
    (core[0].min(core[1]).min(core[2]), fall)
}

/// SUN1: however far Exposure and Highlights darken the photo, a clipped sun stays white, and most of the dip before it
/// goes. V1007 renders the same sun grey inside a brighter rim.
#[test]
fn sun1_keeps_a_clipped_sun_white_without_an_outline() {
    for ev in [0.0, -0.86, -1.65, -3.0] {
        for (highlights, whites) in [(0.0, 0.0), (-45.0, -20.0)] {
            let edit = |s: &mut DevelopSettings| (s.light.exposure, s.light.highlights, s.light.whites) = (ev, highlights, whites);
            let name = format!("Exposure {ev}, Highlights {highlights}, Whites {whites}");
            let (core, fall) = core_and_fall(&low_sun_columns(Process::V1008, Some(1.0), &edit));
            let (old_core, old_fall) = core_and_fall(&low_sun_columns(Process::V1007, Some(1.0), &edit));
            assert!(old_core < 250.0 && old_fall > 3.0, "V1007, {name}: core {old_core}, a channel falls by {old_fall}");
            // this sun is harsher than a photo's: its colour fades while its brightness holds, so a slight dip stays
            assert!(core >= 254.0 && fall < 0.4 * old_fall, "V1008, {name}: core {core}, a channel falls by {fall}, not {old_fall}");
        }
    }
}

/// SUN1 changes nothing on V1007 and older whatever clip level the source carries, on Vivid lights, without a known clip
/// level, or in a picture that stays well below it.
#[test]
fn sun1_leaves_everything_else_as_v1007() {
    use lightcraft_develop::Highlights;
    let darker = |s: &mut DevelopSettings| (s.light.exposure, s.light.highlights, s.light.whites) = (-0.86, -45.0, -20.0);
    let vivid = |s: &mut DevelopSettings| {
        darker(s);
        s.profile.highlights = Some(Highlights::VividLights);
    };
    let v1007 = low_sun_columns(Process::V1007, None, &darker);
    for p in Process::ALL.into_iter().filter(|p| *p < Process::V1008) {
        assert_eq!(low_sun_columns(p, Some(1.0), &darker), low_sun_columns(p, None, &darker), "{p:?}");
    }
    assert_eq!(low_sun_columns(Process::V1008, None, &darker), v1007, "no clip level");
    assert_eq!(low_sun_columns(Process::V1008, Some(8.0), &darker), v1007, "far below the clip level");
    assert_eq!(low_sun_columns(Process::V1008, Some(1.0), &vivid), low_sun_columns(Process::V1007, None, &vivid), "Vivid lights");
}

/// SUN1 judges by the weakest channel, not by brightness: a warm glow as bright as the clip level, its blue well
/// under the level, renders as V1007 does.
#[test]
fn sun1_leaves_a_bright_glow_its_colour() {
    let warm = [1.45f32, 0.92, 0.2];
    let k = lightcraft_color::luminance_2020(warm);
    let glow = Rgb32f::filled(64, 64, warm.map(|v| v / k));
    let info = SourceInfo { raw: true, clip_level: Some(1.0), ..Default::default() };
    let on_process = |p: Process| {
        let mut s = on(p);
        s.light.exposure = -1.65;
        render(&glow, &info, &s, &RenderRequest::fit(64, 64)).image.get(32, 32)
    };
    assert_eq!(on_process(Process::V1008), on_process(Process::V1007));
}

/// SUN1 reads the clip level through the photo's white balance, as the pixels are: a warmer or cooler one keeps the
/// sun white.
#[test]
fn sun1_follows_the_white_balance() {
    for temp in [4000.0, 9000.0] {
        let edit = |s: &mut DevelopSettings| {
            s.wb.mode = lightcraft_develop::WbMode::Custom;
            (s.wb.temp, s.light.exposure) = (temp, -1.65);
        };
        let (core, _) = core_and_fall(&low_sun_columns(Process::V1008, Some(1.0), &edit));
        assert!(core >= 254.0, "{temp} K: core {core}");
    }
}
