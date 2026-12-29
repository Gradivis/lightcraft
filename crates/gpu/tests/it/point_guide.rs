//! What Point Color compares each pixel by, kept with a view's stages (`GpuStages`): a render that reuses it is the same
//! picture, byte for byte, as one that makes it, and it is reused exactly when nothing it was made from changed. Every
//! step checks both, as `brush_planes` does: one kept too long shows in the picture, one never reused in the counts.

use std::sync::Arc;

use lightcraft_develop::{
    DevelopSettings, LocalAdjustments, Mask, MaskComponent, MaskOp, MaskShape, PointColor, Process, Spot, Treatment, WbMode, Wheel,
};
use lightcraft_geom::{Orientation, Point, Rect};
use lightcraft_gpu::Fault;
use lightcraft_pipeline::masks::{MatteKind, Mattes};
use lightcraft_pipeline::{OutputDepth, OutputSpace, Overlay, PixelWindow, Quality, RenderRequest, SourceInfo, StageCache};
use lightcraft_raster::{Image, Rgb32f, Rgba8};

use crate::brush_planes::gpu;

fn info() -> SourceInfo {
    SourceInfo { raw: true, ..Default::default() }
}

/// `n` picked colours, each changed.
fn picks(n: usize) -> Vec<PointColor> {
    (0..n)
        .map(|i| PointColor {
            lum: 0.6,
            chroma: 0.09,
            hue: 60.0 + 45.0 * i as f64,
            hue_shift: 40.0,
            sat_shift: -30.0,
            range: 90.0,
            ..Default::default()
        })
        .collect()
}

fn scene(i: usize) -> Arc<Rgb32f> {
    Arc::new(lightcraft_scenes::demo_library()[i].render(900, 600))
}

fn fit() -> RenderRequest {
    RenderRequest::fit(640, 640)
}

/// Two picked colours, and two masks: a gradient, and a range of the photo's own brightness.
fn picked() -> DevelopSettings {
    let radial = MaskShape::Radial { center: Point::new(0.5, 0.5), rx: 0.6, ry: 0.6, angle: 0.0, feather: 60.0, invert: false };
    let range = MaskShape::LuminanceRange { lo: 0.3, hi: 0.8, lo_feather: 0.1, hi_feather: 0.1 };
    let mask = |id, shape, exposure| Mask {
        id,
        components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape }],
        adjust: LocalAdjustments { exposure, ..Default::default() },
        ..Default::default()
    };
    DevelopSettings { point_colors: picks(2), masks: vec![mask(1, radial, 0.6), mask(2, range, -0.4)], ..Default::default() }
}

fn unmasked() -> DevelopSettings {
    DevelopSettings { point_colors: picks(2), ..Default::default() }
}

/// A photo in one view, rendered with the view's stages and without.
struct View {
    src: Arc<Rgb32f>,
    info: SourceInfo,
    stages: StageCache,
}

impl View {
    fn new(src: &Arc<Rgb32f>) -> View {
        View { src: src.clone(), info: info(), stages: StageCache::default() }
    }

    /// The picture, which must be what a render without stages makes, and that the guide was made and reused as said.
    fn step(&self, what: &str, s: &DevelopSettings, req: &RenderRequest, made_reused: (u64, u64)) -> Rgba8 {
        let draw = |stages| lightcraft_gpu::try_render(&self.src, &self.info, s, req, stages).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let before = lightcraft_gpu::point_guide_counts(&self.stages);
        let warm = draw(Some(&self.stages));
        let after = lightcraft_gpu::point_guide_counts(&self.stages);
        let cold = draw(None);
        assert!(warm.image == cold.image && warm.deep == cold.deep, "{what}: the view's stages changed the picture");
        assert_eq!((after.0 - before.0, after.1 - before.1), made_reused, "{what}: the guide (made, reused)");
        warm.image
    }
}

type Edit = (&'static str, fn(&mut DevelopSettings));

/// `Edit`s of a mask's own sliders.
const MADE_BY_A_MASK: [Edit; 20] = [
    ("temp", |s| s.masks[0].adjust.temp = 80.0),
    ("tint", |s| s.masks[0].adjust.tint = 80.0),
    ("exposure", |s| s.masks[0].adjust.exposure = -1.0),
    ("contrast", |s| s.masks[0].adjust.contrast = 80.0),
    ("highlights", |s| s.masks[0].adjust.highlights = -100.0),
    ("shadows", |s| s.masks[0].adjust.shadows = 100.0),
    ("whites", |s| s.masks[0].adjust.whites = 100.0),
    ("blacks", |s| s.masks[0].adjust.blacks = -100.0),
    ("texture", |s| s.masks[0].adjust.texture = 100.0),
    ("clarity", |s| s.masks[0].adjust.clarity = 100.0),
    ("dehaze", |s| s.masks[0].adjust.dehaze = 80.0),
    ("sharpness", |s| s.masks[0].adjust.sharpness = 100.0),
    ("noise", |s| s.masks[0].adjust.noise = 100.0),
    ("moire", |s| s.masks[0].adjust.moire = 100.0),
    ("amount", |s| s.masks[0].adjust.amount = 30.0),
    ("invert", |s| s.masks[0].invert = true),
    ("refine", |s| s.masks[0].refine = 80.0),
    ("a part inverted", |s| s.masks[1].components[0].invert = true),
    ("hidden", |s| s.masks[1].visible = false),
    ("its shape", |s| s.masks[1].components[0].shape = MaskShape::LuminanceRange { lo: 0.5, hi: 0.9, lo_feather: 0.1, hi_feather: 0.1 }),
];

/// The sliders before Point Color: what it compares is another picture.
const MADE: [Edit; 25] = [
    ("exposure", |s| s.light.exposure = 0.8),
    ("contrast", |s| s.light.contrast = 60.0),
    ("highlights", |s| s.light.highlights = -80.0),
    ("shadows", |s| s.light.shadows = 80.0),
    ("whites", |s| s.light.whites = 60.0),
    ("blacks", |s| s.light.blacks = -60.0),
    ("the parametric curve", |s| s.curve.darks = 60.0),
    ("the point curve", |s| s.curve.master = vec![Point::new(0.0, 0.0), Point::new(0.5, 0.7), Point::new(1.0, 1.0)]),
    ("a channel's curve", |s| s.curve.blue = vec![Point::new(0.0, 0.2), Point::new(1.0, 0.8)]),
    ("texture", |s| s.effects.texture = 100.0),
    ("clarity", |s| s.effects.clarity = 100.0),
    ("dehaze", |s| s.effects.dehaze = 60.0),
    ("white balance", |s| (s.wb.mode, s.wb.temp) = (WbMode::Custom, 9000.0)),
    ("noise reduction", |s| s.detail.nr_luminance = 80.0),
    ("sharpening", |s| s.detail.sharpen_amount = 150.0),
    ("the mixer's hue", |s| s.mixer.orange.hue = 80.0),
    ("the mixer's saturation", |s| s.mixer.orange.sat = -60.0),
    ("the mixer's luminance", |s| s.mixer.orange.lum = 60.0),
    ("calibration", |s| s.calibration.red_hue = 80.0),
    ("calibration's shadows", |s| s.calibration.shadows_tint = 80.0),
    ("a darkening vignette", |s| s.vignette.amount = -80.0),
    ("the channel mixer", |s| (s.channel_mixer.red.red, s.channel_mixer.red.green) = (60.0, 40.0)),
    ("a spot healed", |s| {
        s.spots = vec![Spot { points: vec![Point::new(0.4, 0.3)], size: 0.05, source_offset: Some(Point::new(0.2, 0.2)), ..Default::default() }]
    }),
    ("defringe", |s| (s.optics.defringe_purple_amount, s.optics.defringe_green_amount) = (20.0, 20.0)),
    ("lens blur", |s| (s.lens_blur.enabled, s.lens_blur.amount) = (true, 60.0)),
];

/// Point Color's own sliders, and what comes after it.
const KEPT: [Edit; 21] = [
    ("hue", |s| s.point_colors[0].hue_shift = -80.0),
    ("saturation", |s| s.point_colors[0].sat_shift = 90.0),
    ("luminance", |s| s.point_colors[0].lum_shift = 60.0),
    ("variance", |s| s.point_colors[0].variance = -80.0),
    ("range", |s| s.point_colors[0].range = 40.0),
    ("hue range", |s| s.point_colors[0].hue_range = 10.0),
    ("saturation range", |s| s.point_colors[0].sat_range = 5.0),
    ("luminance range", |s| s.point_colors[0].lum_range = 10.0),
    ("another colour picked", |s| (s.point_colors[0].lum, s.point_colors[0].chroma, s.point_colors[0].hue) = (0.4, 0.06, 130.0)),
    ("a third colour", |s| s.point_colors.push(PointColor { sat_shift: 90.0, ..picks(5)[4] })),
    ("a colour deleted", |s| s.point_colors.truncate(1)),
    ("their order", |s| {
        s.point_colors[1] = PointColor { hue: 75.0, lum_shift: 60.0, ..s.point_colors[1] };
        s.point_colors.reverse();
    }),
    ("vibrance", |s| s.color.vibrance = 80.0),
    ("the photo's saturation", |s| s.color.saturation = 50.0),
    ("grading", |s| s.grading.shadows = Wheel { hue: 220.0, sat: 60.0, lum: -10.0 }),
    ("grading's balance", |s| {
        s.grading.shadows = Wheel { hue: 220.0, sat: 60.0, lum: -10.0 };
        (s.grading.balance, s.grading.blending) = (60.0, 20.0);
    }),
    ("a lightening vignette", |s| s.vignette.amount = 80.0),
    ("vignette's shape", |s| (s.vignette.amount, s.vignette.midpoint, s.vignette.roundness) = (60.0, 20.0, 40.0)),
    ("grain", |s| s.grain.amount = 60.0),
    ("grain's size", |s| (s.grain.amount, s.grain.size, s.grain.roughness) = (60.0, 60.0, 90.0)),
    ("older grain", |s| (s.grain.amount, s.grain.seed) = (60.0, 7)),
];

/// The same after a mask's colours, which come after Point Color too.
const KEPT_OF_A_MASK: [Edit; 4] = [
    ("a mask's saturation", |s| s.masks[0].adjust.saturation = -80.0),
    ("a mask's hue", |s| s.masks[0].adjust.hue = 80.0),
    ("a mask's colour", |s| (s.masks[0].adjust.color_hue, s.masks[0].adjust.color_sat) = (200.0, 80.0)),
    ("a mask's saturation, the other's hue", |s| (s.masks[0].adjust.saturation, s.masks[1].adjust.hue) = (60.0, 60.0)),
];

#[test]
fn a_guide_is_kept_while_point_color_and_what_follows_it_change() {
    if !gpu() {
        return;
    }
    let mut edits = KEPT.to_vec();
    let check = |base: DevelopSettings, edits: &[Edit]| {
        let view = View::new(&scene(1));
        let first = view.step("first render", &base, &fit(), (1, 0));
        assert!(first != View::new(&scene(1)).step("no colours", &DevelopSettings { point_colors: vec![], ..base.clone() }, &fit(), (0, 0)));
        view.step("the same again", &base, &fit(), (0, 1));
        for (what, edit) in edits {
            let mut s = base.clone();
            edit(&mut s);
            assert!(view.step(what, &s, &fit(), (0, 1)) != first, "{what} shows");
        }
        // what a screen shows it in
        let p3 = RenderRequest { space: OutputSpace::DisplayP3, ..fit() };
        assert!(view.step("Display P3", &base, &p3, (0, 1)) != first);
        for i in 0..2 {
            let shown = RenderRequest { overlay: Overlay::PointColorRange(i), ..fit() };
            assert!(view.step("the range shown", &base, &shown, (0, 1)) != first);
        }
        assert!(view.step("and as it was", &base, &fit(), (0, 1)) == first);
    };
    check(unmasked(), &edits);
    edits.extend(KEPT_OF_A_MASK);
    check(picked(), &edits);
}

#[test]
fn a_guide_is_made_again_for_everything_before_point_color() {
    if !gpu() {
        return;
    }
    let check = |base: DevelopSettings, edits: &[Edit]| {
        let view = View::new(&scene(1));
        let first = view.step("first render", &base, &fit(), (1, 0));
        for (what, edit) in edits {
            let mut s = base.clone();
            edit(&mut s);
            assert!(view.step(what, &s, &fit(), (1, 0)) != first, "{what} shows");
            s.point_colors[0].hue_shift = -60.0;
            view.step(&format!("{what}, then Hue"), &s, &fit(), (0, 1));
            assert!(view.step(&format!("{what}, undone"), &base, &fit(), (1, 0)) == first, "{what}: undo brings the picture back");
        }
    };
    check(unmasked(), &MADE);
    check(picked(), &MADE);
    check(picked(), &MADE_BY_A_MASK);

    // a further step of a slider already moved: the planes it reads are of other pixels, or another radius
    let mut sharp = unmasked();
    (sharp.detail.sharpen_amount, sharp.detail.sharpen_radius) = (150.0, 1.5);
    sharp.masks = picked().masks;
    sharp.masks[0].adjust.defringe = 40.0;
    sharp.light.highlights = -70.0;
    let further: [Edit; 5] = [
        ("sharpening's radius", |s| s.detail.sharpen_radius = 3.0),
        ("sharpening's masking", |s| s.detail.sharpen_masking = 80.0),
        ("a mask's defringe", |s| s.masks[0].adjust.defringe = 100.0),
        ("the masks' order", |s| {
            s.masks.swap(0, 1);
            s.masks[0].adjust.exposure = 0.9;
        }),
        ("a third mask", |s| s.masks.push(Mask { id: 3, invert: true, ..s.masks[0].clone() })),
    ];
    check(sharp, &further);
}

/// The base of Highlights and Shadows is made at a smaller radius in a draft: other pixels, for the same settings.
#[test]
fn a_draft_and_the_finished_picture_do_not_share_a_guide() {
    if !gpu() {
        return;
    }
    let view = View::new(&Arc::new(lightcraft_scenes::demo_library()[1].render(2700, 1800)));
    let mut s = unmasked();
    (s.light.highlights, s.light.shadows) = (-90.0, 90.0);
    let done = RenderRequest::fit(2700, 2700);
    let draft = RenderRequest { quality: Quality::Draft, ..done };
    let picture = view.step("finished", &s, &done, (1, 0));
    assert!(view.step("a draft", &s, &draft, (1, 0)) != picture);
    s.point_colors[0].hue_shift = 0.0;
    view.step("the draft's next step", &s, &draft, (0, 1));
    view.step("finished again", &s, &done, (1, 0));
}

#[test]
fn a_guide_is_made_for_every_frame_window_and_photo() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = picked();
    let first = view.step("first render", &base, &fit(), (1, 0));
    let frames: [Edit; 8] = [
        ("an older process, with contrast", |s| (s.process, s.light.contrast) = (Process::V2.version(), 60.0)),
        ("crop", |s| s.crop.geometry.rect = Rect::new(0.1, 0.15, 0.8, 0.9)),
        ("a crop of the same size", |s| s.crop.geometry.rect = Rect::new(0.2, 0.05, 0.9, 0.8)),
        ("straighten", |s| s.crop.geometry.angle = 5.0),
        ("quarter turn", |s| s.orientation = Orientation::Rotate90),
        ("flip", |s| s.crop.flip_h = true),
        ("lens distortion", |s| s.optics.distortion = 30.0),
        ("perspective", |s| s.geometry.vertical = 20.0),
    ];
    for (what, edit) in frames {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (1, 0)) != first, "{what} shows");
        s.point_colors[1].range = 40.0;
        view.step(&format!("{what}, then Range"), &s, &fit(), (0, 1));
        // (a view keeps its last two frames)
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (0, 1)) == first);
    }
    let at = |x: usize| RenderRequest { window: Some(PixelWindow { x, y: 200, w: 320, h: 240 }), ..RenderRequest::fit(1200, 1200) };
    view.step("a window", &base, &at(300), (1, 0));
    view.step("the window moved", &base, &at(340), (1, 0));
    view.step("and back", &base, &at(300), (0, 1));
    view.step("a smaller size", &base, &RenderRequest::fit(500, 500), (1, 0));
    view.step("the size before", &base, &at(300), (0, 1));

    // the next photo in the same view, of the same size, then back
    view.step("the photo", &base, &fit(), (1, 0));
    let src = view.src.clone();
    let next = View { src: scene(2), ..view };
    next.step("next photo", &base, &fit(), (1, 0));
    let back = View { src, ..next };
    back.step("photo before", &base, &fit(), (0, 1));
    // the one before let go of: the next one may be put where it was
    let again = View { src: scene(3), ..back };
    again.step("a photo after it", &base, &fit(), (1, 0));
}

/// An AI part of a mask selects by the mattes that came with the photo.
#[test]
fn a_guide_is_made_again_with_other_mattes() {
    if !gpu() {
        return;
    }
    let mattes = |left: bool| {
        let mut m = Mattes::default();
        let data = (0..64 * 64).map(|i| if (i % 64 < 32) == left { 255 } else { 0 }).collect();
        m.push(MatteKind::Sky, Image { width: 64, height: 64, data });
        SourceInfo { mattes: Some(Arc::new(m)), ..info() }
    };
    let mut s = picked();
    s.masks[0].components[0].shape = MaskShape::Sky;
    s.masks[0].adjust.exposure = 1.5;
    let view = View { info: mattes(true), ..View::new(&scene(1)) };
    let first = view.step("first render", &s, &fit(), (1, 0));
    view.step("the same again", &s, &fit(), (0, 1));
    let view = View { info: mattes(false), ..view };
    assert!(view.step("other mattes", &s, &fit(), (1, 0)) != first);
}

/// A guide goes with the picture that used it, and an export has none.
#[test]
fn a_guide_is_counted_bounded_and_never_an_export_s() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let (base, plain) = (unmasked(), DevelopSettings::default());
    let held = |view: &View| lightcraft_gpu::stage_bytes(&view.stages);
    let pixels = view.step("no colours", &plain, &fit(), (0, 0)).data.len();
    let without = held(&view);
    view.step("two colours", &base, &fit(), (1, 0));
    assert_eq!(held(&view) - without, 12 * pixels, "three words a pixel");
    view.step("a next step", &DevelopSettings { point_colors: picks(1), ..base.clone() }, &fit(), (0, 1));
    assert_eq!(held(&view) - without, 12 * pixels, "one guide, not two");
    let unmoved = |p: PointColor| PointColor { hue_shift: 0.0, sat_shift: 0.0, ..p };
    let without_use = [
        ("the colours deleted", plain.clone()),
        ("picked and not moved", DevelopSettings { point_colors: picks(2).into_iter().map(unmoved).collect(), ..plain.clone() }),
        ("black and white, which has no Point Color", DevelopSettings { treatment: Treatment::Bw, ..base.clone() }),
    ];
    for (what, s) in without_use {
        view.step(what, &s, &fit(), (0, 0));
        assert_eq!(held(&view), without, "{what}");
        view.step("two colours again", &base, &fit(), (1, 0));
    }
    view.step("the colours deleted", &plain, &fit(), (0, 0));

    // a float render, as an HDR export asks for, neither keeps nor takes one, and lets the kept one go
    view.step("two colours", &base, &fit(), (1, 0));
    view.step("a float render", &base, &RenderRequest { depth: OutputDepth::F32Hdr, ..fit() }, (0, 0));
    assert_eq!(held(&view), without);

    // past 288 MiB (24 Mpx) none is kept
    let large = View::new(&Arc::new(lightcraft_scenes::demo_library()[1].render(6200, 4133)));
    let whole = RenderRequest::fit(6200, 6200);
    large.step("a large picture", &plain, &whole, (0, 0));
    let without = held(&large);
    large.step("a large picture, two colours", &base, &whole, (0, 0));
    assert_eq!(held(&large), without);
}

#[test]
fn a_failed_render_leaves_no_guide() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let fail = |fault, s: &DevelopSettings| {
        let before = lightcraft_gpu::point_guide_counts(&view.stages);
        lightcraft_gpu::inject_fault(fault);
        let failed = lightcraft_gpu::render(&view.src, &view.info, s, &fit(), Some(&view.stages)).is_none();
        lightcraft_gpu::reset_failures();
        assert!(failed, "{fault:?}");
        assert_eq!(lightcraft_gpu::point_guide_counts(&view.stages), before, "{fault:?}: nothing of it is counted");
        assert_eq!(lightcraft_gpu::stage_bytes(&view.stages), 0, "{fault:?}: nothing is kept");
    };
    let base = picked();
    fail(Fault::DropWork, &base);
    for fault in [Fault::DropWork, Fault::Limit(1 << 16)] {
        view.step("a render that works", &base, &fit(), (1, 0));
        fail(fault, &base);
    }
    view.step("after it", &base, &fit(), (1, 0));
}

#[test]
fn renders_of_one_view_at_once_keep_to_their_own_guide() {
    if !gpu() {
        return;
    }
    let (photo, shared) = (scene(1), StageCache::default());
    let pictures = |s: &DevelopSettings| {
        for _ in 0..8 {
            let draw = |stages| lightcraft_gpu::try_render(&photo, &info(), s, &fit(), stages).expect("gpu render").image;
            assert!(draw(Some(&shared)) == draw(None), "another render of the view changed the picture");
        }
    };
    let mut other = picked();
    (other.light.exposure, other.masks[0].invert) = (1.0, true);
    std::thread::scope(|t| {
        t.spawn(|| pictures(&picked()));
        t.spawn(|| pictures(&other));
    });
}

/// `cargo test --release -p lightcraft-gpu --test it bench_point_color -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_point_color() {
    if !gpu() {
        return;
    }
    let src = Arc::new(lightcraft_scenes::demo_library()[1].render(6000, 4000));
    for long in [2560, 6000] {
        for n in [0, 1, 2, 4] {
            for (what, edit) in [
                ("Point Color", (|s, i| s.point_colors.iter_mut().for_each(|p| p.hue_shift = i)) as fn(&mut DevelopSettings, f64)),
                ("Vibrance", |s, i| s.color.vibrance = i),
                ("Exposure", |s, i| s.light.exposure = 0.05 * i),
            ] {
                let stages = StageCache::default();
                let mut s = DevelopSettings { point_colors: picks(n), ..Default::default() };
                let mut draw = |i: usize| {
                    edit(&mut s, i as f64 + 1.0);
                    let t = std::time::Instant::now();
                    lightcraft_gpu::try_render(&src, &info(), &s, &RenderRequest::fit(long, long), Some(&stages)).expect("gpu render");
                    t.elapsed().as_secs_f64() * 1e3
                };
                for i in 0..3 {
                    draw(i);
                }
                let mut ms: Vec<f64> = (3..20).map(&mut draw).collect();
                ms.sort_by(f64::total_cmp);
                eprintln!("BENCH {long} px, {n} Point Colors, {what} drag: median {:.1} ms, best {:.1}", ms[8], ms[0]);
            }
        }
    }
}
