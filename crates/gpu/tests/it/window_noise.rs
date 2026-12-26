//! The noise of a frame (`NoiseMemo`) under a pan at 1:1: measured for the first window, the same picture as without the
//! view's stages at every window.

use std::sync::Arc;

use lightcraft_develop::DevelopSettings;
use lightcraft_pipeline::{PixelWindow, RenderRequest, SourceInfo, StageCache};
use lightcraft_raster::Rgb32f;

/// A demo scene with colour noise that is stronger on the right.
fn noisy(w: usize, h: usize) -> Arc<Rgb32f> {
    let mut img = lightcraft_scenes::demo_library()[1].render(w, h);
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let width = img.width;
    for (i, p) in img.data.iter_mut().enumerate() {
        let amp = if i % width < width / 2 { 0.004 } else { 0.02 };
        *p = p.map(|v| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            v + ((seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * amp
        });
    }
    Arc::new(img)
}

fn settings() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.detail.nr_color = 25.0;
    s
}

fn at(src: &Rgb32f, x: usize, y: usize, w: usize, h: usize) -> RenderRequest {
    RenderRequest { window: Some(PixelWindow { x, y, w, h }), ..RenderRequest::fit(src.width, src.height) }
}

#[test]
fn a_pan_measures_the_noise_once() {
    if !crate::brush_planes::gpu() {
        return;
    }
    let src = noisy(1800, 1400);
    let info = SourceInfo { raw: true, ..Default::default() };
    let stages = StageCache::default();
    let step = |what: &str, s: &DevelopSettings, req: &RenderRequest| {
        let draw = |stages| lightcraft_gpu::try_render(&src, &info, s, req, stages).unwrap_or_else(|e| panic!("{what}: {e:?}")).image;
        let before = lightcraft_gpu::noise_measurements(&stages);
        assert!(draw(Some(&stages)) == draw(None), "{what}: the view's stages changed the picture");
        lightcraft_gpu::noise_measurements(&stages) - before
    };
    let s = settings();
    assert_eq!(step("first window", &s, &at(&src, 0, 0, 400, 300)), 1);
    for x in [80, 700, 1300] {
        assert_eq!(step("pan", &s, &at(&src, x, 500, 400, 300)), 0);
    }
    assert_eq!(step("the whole frame", &s, &RenderRequest::fit(src.width, src.height)), 0);
    let mut smooth = s.clone();
    smooth.detail.nr_luminance = 60.0;
    assert_eq!(step("luminance noise reduction", &smooth, &at(&src, 700, 500, 400, 300)), 1);
    assert_eq!(step("and back", &s, &at(&src, 700, 500, 400, 300)), 0);
}

/// `cargo test --release -p lightcraft-gpu --test it bench_pan -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_pan() {
    if !crate::brush_planes::gpu() {
        return;
    }
    let src = noisy(6000, 4000);
    let info = SourceInfo { raw: true, ..Default::default() };
    let (s, stages) = (settings(), StageCache::default());
    let draw = |i: usize| {
        let t = std::time::Instant::now();
        lightcraft_gpu::try_render(&src, &info, &s, &at(&src, 300 + 150 * i, 1000, 2560, 1600), Some(&stages)).expect("gpu render");
        t.elapsed().as_secs_f64() * 1e3
    };
    draw(0);
    let mut ms: Vec<f64> = (1..=16).map(draw).collect();
    ms.sort_by(f64::total_cmp);
    eprintln!("pan at 1:1, 24 MP photo, 2560x1600 window: min {:.1} ms, median {:.1} ms", ms[0], ms[8]);
}
