//! The alpha planes of brush, gradient and found parts kept with a view's stages (`GpuStages`): a render that reuses them is the same
//! picture, byte for byte, as one that draws everything, and each plane is reused exactly when nothing it was drawn from
//! changed. Every step checks both: a plane kept too long shows in the picture, one never reused in the counts.
//! Skips when no GPU adapter exists, unless `LIGHTCRAFT_GPU_REQUIRED` is set: then these tests fail without one.

use std::sync::Arc;

use lightcraft_develop::{
    BrushStroke, DevelopSettings, EmbeddedLens, EmbeddedWarp, LocalAdjustments, Mask, MaskComponent, MaskOp, MaskShape, Process, SegMask, Spot,
    WbMode,
};
use lightcraft_geom::{Orientation, Point, Rect};
use lightcraft_gpu::Fault;
use lightcraft_pipeline::{PixelWindow, RenderRequest, SourceInfo, StageCache};
use lightcraft_raster::{Rgb32f, Rgba8};

pub(crate) fn gpu() -> bool {
    let ok = lightcraft_gpu::available();
    if !ok {
        let why = lightcraft_gpu::unavailable_reason().unwrap_or_default();
        assert!(std::env::var_os("LIGHTCRAFT_GPU_REQUIRED").is_none(), "LIGHTCRAFT_GPU_REQUIRED is set but there is no GPU: {why}");
        lightcraft_testkit::skip!(Gpu, "no GPU adapter ({why})");
    }
    ok
}

fn scene(i: usize) -> Arc<Rgb32f> {
    Arc::new(lightcraft_scenes::demo_library()[i].render(900, 600))
}

fn info() -> SourceInfo {
    SourceInfo { raw: true, ..Default::default() }
}

fn fit() -> RenderRequest {
    RenderRequest::fit(640, 640)
}

fn stroke(points: &[(f64, f64)], size: f64) -> BrushStroke {
    BrushStroke { points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(), size, ..Default::default() }
}

/// Back and forth over the picture with a fine brush: more dabs than the kernel takes, so the CPU draws it.
fn long_stroke() -> BrushStroke {
    let points: Vec<(f64, f64)> = (0..24).map(|i| (if (i / 2 + i) % 2 == 0 { 0.1 } else { 0.9 }, 0.15 + 0.06 * (i / 2) as f64)).collect();
    stroke(&points, 0.002)
}

fn part(op: MaskOp, shape: MaskShape) -> MaskComponent {
    MaskComponent { name: None, op, invert: false, shape }
}

fn mask(id: u32, exposure: f64, components: Vec<MaskComponent>) -> Mask {
    Mask { id, components, adjust: LocalAdjustments { exposure, ..Default::default() }, ..Default::default() }
}

fn brush(strokes: Vec<BrushStroke>) -> MaskComponent {
    part(MaskOp::Add, MaskShape::Brush { strokes })
}

/// One mask the CPU draws and one the kernel draws, each of two crossing strokes.
fn painted() -> DevelopSettings {
    let cross = stroke(&[(0.3, 0.2), (0.6, 0.8)], 0.03);
    let wide = stroke(&[(0.2, 0.5), (0.7, 0.4)], 0.06);
    DevelopSettings {
        masks: vec![mask(1, 1.5, vec![brush(vec![long_stroke(), cross.clone()])]), mask(2, -1.2, vec![brush(vec![wide, cross])])],
        ..Default::default()
    }
}

fn strokes(m: &mut Mask) -> &mut Vec<BrushStroke> {
    match &mut m.components[0].shape {
        MaskShape::Brush { strokes } => strokes,
        other => panic!("not a brush: {other:?}"),
    }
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

    /// The picture, which must be what a render without stages makes, and the brush parts drawn and reused for it.
    fn draw(&self, what: &str, s: &DevelopSettings, req: &RenderRequest) -> (Rgba8, (u64, u64)) {
        let draw = |stages| lightcraft_gpu::try_render(&self.src, &self.info, s, req, stages).unwrap_or_else(|e| panic!("{what}: {e:?}")).image;
        let before = lightcraft_gpu::brush_plane_counts(&self.stages);
        let warm = draw(Some(&self.stages));
        let after = lightcraft_gpu::brush_plane_counts(&self.stages);
        assert!(warm == draw(None), "{what}: the view's stages changed the picture");
        (warm, (after.0 - before.0, after.1 - before.1))
    }

    fn step(&self, what: &str, s: &DevelopSettings, req: &RenderRequest, drawn_reused: (u64, u64)) -> Rgba8 {
        let (image, counts) = self.draw(what, s, req);
        assert_eq!(counts, drawn_reused, "{what}: brush parts (drawn, reused)");
        image
    }
}

/// `s` with the photo's own Exposure moved: nothing a brush is drawn from.
fn brighter(s: &DevelopSettings) -> DevelopSettings {
    let mut s = s.clone();
    s.light.exposure += 0.4;
    s
}

#[test]
fn the_two_painted_masks_take_the_two_ways_of_drawing() {
    let mut s = painted();
    let plan = |s: &DevelopSettings| {
        let p = lightcraft_pipeline::plan(&scene(1), &info(), s, &fit());
        (p.frame.for_mask(true).into_owned(), p.w, p.h)
    };
    let (frame, w, h) = plan(&s);
    let mut dabs =
        |i: usize| strokes(&mut s.masks[i]).iter().map(|st| lightcraft_pipeline::masks::brush_dabs(st, &frame, w, h).dabs.len()).sum::<usize>();
    // (`MAX_DABS` in render.rs)
    assert!(dabs(0) > 4096, "{} dabs", dabs(0));
    assert!(dabs(1) <= 4096, "{} dabs", dabs(1));
}

#[test]
fn a_brush_is_drawn_again_only_when_it_changed() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = painted();
    let first = view.step("first render", &base, &fit(), (2, 0));
    assert!(first != view.step("Exposure", &brighter(&base), &fit(), (0, 2)));

    // What is not drawn into the plane reuses it…
    let kept: [(&str, fn(&mut DevelopSettings)); 6] = [
        ("contrast", |s| s.light.contrast = 30.0),
        ("noise reduction", |s| s.detail.nr_luminance = 40.0),
        ("a mask's own exposure", |s| s.masks[0].adjust.exposure = -0.5),
        ("a mask's amount", |s| s.masks[1].adjust.amount = 40.0),
        ("a whole mask inverted", |s| s.masks[1].invert = true),
        ("edges refined", |s| s.masks[1].refine = 50.0),
    ];
    for (what, edit) in kept {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (0, 2)) != first, "{what} shows");
    }
    let mut swapped = base.clone();
    swapped.masks.swap(0, 1);
    view.step("mask order", &swapped, &fit(), (0, 2));

    // …and each thing that is draws that part again, and only that part.
    let drawn: [(&str, fn(&mut Mask)); 9] = [
        ("stroke added", |m| strokes(m).push(stroke(&[(0.8, 0.2), (0.8, 0.8)], 0.04))),
        ("point moved", |m| strokes(m)[1].points[0].x += 0.1),
        ("erase", |m| strokes(m)[1].erase = true),
        ("feather", |m| strokes(m)[0].feather = 0.0),
        ("size", |m| strokes(m)[0].size *= 2.0),
        ("flow", |m| strokes(m)[0].flow = 40.0),
        ("density", |m| strokes(m)[0].density = 40.0),
        ("pen pressure", |m| strokes(m)[0].pressure = vec![0.3]),
        ("part inverted", |m| m.components[0].invert = true),
    ];
    for i in 0..2 {
        for (what, edit) in drawn {
            view.draw("settle", &base, &fit());
            let mut s = base.clone();
            edit(&mut s.masks[i]);
            let what = format!("{what}, mask {}", i + 1);
            assert!(view.step(&what, &s, &fit(), (1, 1)) != first, "{what} shows");
            assert!(view.step(&format!("{what}, undone"), &base, &fit(), (1, 1)) == first, "{what}: undo brings the picture back");
        }
    }

    for i in 0..2 {
        // The order of the strokes matters once one of them erases.
        let mut erased = base.clone();
        strokes(&mut erased.masks[i])[1].erase = true;
        let last = view.draw("settle", &erased, &fit()).0;
        strokes(&mut erased.masks[i]).swap(0, 1);
        assert!(view.step("the erase before the paint", &erased, &fit(), (1, 1)) != last, "the order shows");

        // Auto Mask on one stroke takes the part out of the kept ones (it is counted in neither), off puts it back.
        view.draw("settle", &base, &fit());
        let mut auto = base.clone();
        strokes(&mut auto.masks[i])[i].auto_mask = true;
        assert!(view.step("Auto Mask on", &auto, &fit(), (0, 1)) != first, "Auto Mask shows");
        view.step("Auto Mask on, Exposure", &brighter(&auto), &fit(), (0, 1));
        assert!(view.step("Auto Mask off", &base, &fit(), (1, 1)) == first);
        view.step("Auto Mask off, Exposure", &brighter(&base), &fit(), (0, 2));
    }

    // A second mask of the same paint shares its plane; a hidden one's is let go.
    view.draw("settle", &base, &fit());
    let held = lightcraft_gpu::stage_bytes(&view.stages);
    let mut copied = base.clone();
    copied.masks.push(Mask { id: 3, adjust: LocalAdjustments { saturation: 60.0, ..Default::default() }, ..base.masks[0].clone() });
    view.step("a mask duplicated", &copied, &fit(), (0, 3));
    assert_eq!(lightcraft_gpu::stage_bytes(&view.stages), held);
    let mut hidden = base.clone();
    hidden.masks[0].visible = false;
    view.step("a mask hidden", &hidden, &fit(), (0, 1));
    assert!(lightcraft_gpu::stage_bytes(&view.stages) < held);
    view.step("and shown", &base, &fit(), (1, 1));
}

#[test]
fn a_brush_is_drawn_again_in_every_other_frame() {
    if !gpu() {
        return;
    }
    let base = painted();
    let frames: [(&str, fn(&mut DevelopSettings)); 11] = [
        ("crop", |s| s.crop.geometry.rect = Rect::new(0.1, 0.15, 0.8, 0.9)),
        ("straighten", |s| {
            s.crop.geometry.rect = Rect::new(0.1, 0.1, 0.9, 0.9);
            s.crop.geometry.angle = 5.0;
        }),
        ("straighten without a crop", |s| s.crop.geometry.angle = 5.0),
        ("quarter turn", |s| s.orientation = Orientation::Rotate90),
        ("flip", |s| s.crop.flip_h = true),
        ("vertical flip", |s| s.crop.flip_v = true),
        ("lens distortion", |s| s.optics.distortion = 30.0),
        ("more lens distortion", |s| s.optics.distortion = 45.0),
        ("perspective", |s| s.geometry.vertical = 20.0),
        ("process V15", |s| s.process = Process::V15.version()),
        ("process V14", |s| s.process = Process::V14.version()),
    ];
    let view = View::new(&scene(1));
    let first = view.step("first render", &base, &fit(), (2, 0));
    for (what, edit) in frames {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (2, 0)) != first, "{what} shows");
        view.step(&format!("{what}, Exposure"), &brighter(&s), &fit(), (0, 2));
        // (a view keeps its last two frames)
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (0, 2)) == first);
    }

    // On the photo or on the corrected picture: the same strokes land elsewhere under a warp.
    let mut warped = base.clone();
    warped.optics.distortion = 45.0;
    for i in 0..2 {
        let on_photo = view.draw("settle", &warped, &fit()).0;
        let mut s = warped.clone();
        s.masks[i].on_photo = false;
        assert!(view.step("on the corrected picture", &s, &fit(), (1, 1)) != on_photo);
    }
}

/// The corrections a photo carries itself, and the crop that keeps every colour plane inside the picture.
#[test]
fn a_brush_is_drawn_again_under_an_embedded_lens_and_its_crop() {
    if !gpu() {
        return;
    }
    let lens = EmbeddedLens {
        warp: Some(EmbeddedWarp { planes: [[1.0, -0.03, 0.01, 0.0, 0.001, -0.002]; 3], center: Point::new(0.52, 0.48), radius: 0.6 }),
        vignette: None,
        stages: Default::default(),
        source: Default::default(),
    };
    let view = View { info: SourceInfo { lens: Some(lens), ..info() }, ..View::new(&scene(1)) };
    let base = painted();
    let mut profile = base.clone();
    profile.optics.lens_profile = true;
    let mut fringed = base.clone();
    (fringed.optics.ca_red, fringed.optics.ca_blue) = (100.0, -100.0);
    let crop = |s: &DevelopSettings| lightcraft_pipeline::plan(&view.src, &view.info, s, &fit()).frame.crop;
    assert!(crop(&fringed) != crop(&base), "moving the colour planes crops the picture");

    let first = view.step("no corrections", &base, &fit(), (2, 0));
    for (what, s) in [("lens profile", &profile), ("chromatic aberration", &fringed)] {
        assert!(view.step(what, s, &fit(), (2, 0)) != first, "{what} shows");
        view.step(&format!("{what}, Exposure"), &brighter(s), &fit(), (0, 2));
        assert!(view.step(&format!("{what}, off"), &base, &fit(), (0, 2)) == first);
    }
}

#[test]
fn a_brush_is_drawn_again_for_the_uncropped_view() {
    if !gpu() {
        return;
    }
    let mut s = painted();
    s.crop.geometry.rect = Rect::new(0.1, 0.15, 0.8, 0.9);
    let uncropped = RenderRequest { apply_crop: false, ..fit() };
    let view = View::new(&scene(1));
    let cropped = view.step("cropped", &s, &fit(), (2, 0));
    assert!(view.step("uncropped", &s, &uncropped, (2, 0)) != cropped);
    assert!(view.step("cropped again", &s, &fit(), (0, 2)) == cropped);
    view.step("uncropped, Exposure", &brighter(&s), &uncropped, (0, 2));
}

#[test]
fn a_brush_is_drawn_again_for_every_window_size_and_photo() {
    if !gpu() {
        return;
    }
    let base = painted();
    let at = |x: usize| RenderRequest { window: Some(PixelWindow { x, y: 200, w: 320, h: 240 }), ..RenderRequest::fit(1200, 1200) };
    let photo = scene(1);
    let view = View::new(&photo);
    view.step("window", &base, &at(300), (2, 0));
    view.step("window, Exposure", &brighter(&base), &at(300), (0, 2));
    view.step("window moved", &base, &at(340), (2, 0));
    view.step("window moved back", &base, &at(300), (0, 2));
    view.step("the whole frame", &base, &fit(), (2, 0));
    view.step("a smaller one", &base, &RenderRequest::fit(500, 500), (2, 0));
    view.step("the whole frame again", &brighter(&base), &fit(), (0, 2));

    // The next photo in the same view, of the same size, then back.
    let next = View { src: scene(2), ..view };
    next.step("next photo", &base, &fit(), (2, 0));
    let back = View { src: photo, ..next };
    back.step("photo before", &base, &fit(), (0, 2));
}

#[test]
fn two_views_at_once_keep_their_own_planes() {
    if !gpu() {
        return;
    }
    let photo = scene(1);
    let mut other = painted();
    strokes(&mut other.masks[0]).pop();
    strokes(&mut other.masks[1])[0].size = 0.1;
    let (one, two) = (View::new(&photo), View::new(&photo));
    let drag = |view: &View, s: &DevelopSettings| {
        for k in 0..6 {
            let mut s = s.clone();
            s.light.exposure = 0.1 * f64::from(k);
            view.draw("two views", &s, &fit());
        }
    };
    std::thread::scope(|t| {
        t.spawn(|| drag(&one, &painted()));
        t.spawn(|| drag(&two, &other));
    });
    for view in [&one, &two] {
        assert_eq!(lightcraft_gpu::brush_plane_counts(&view.stages), (2, 10));
    }
    // two renders of one view at once, painted differently (`draw`'s counts would mix them)
    let shared = StageCache::default();
    let pictures = |s: &DevelopSettings| {
        for _ in 0..6 {
            let draw = |stages| lightcraft_gpu::try_render(&photo, &info(), s, &fit(), stages).expect("gpu render").image;
            assert!(draw(Some(&shared)) == draw(None), "another render of the view changed the picture");
        }
    };
    std::thread::scope(|t| {
        t.spawn(|| pictures(&painted()));
        t.spawn(|| pictures(&other));
    });
}

/// Auto Mask and the ranges select by the photo's pixels: they are never kept, and follow every change to it.
#[test]
fn masks_that_read_the_photo_still_follow_it() {
    if !gpu() {
        return;
    }
    let auto = BrushStroke { auto_mask: true, ..stroke(&[(0.2, 0.5), (0.7, 0.4)], 0.1) };
    let plain = stroke(&[(0.3, 0.2), (0.6, 0.8)], 0.08);
    let luminance = MaskShape::LuminanceRange { lo: 0.5, hi: 0.8, lo_feather: 0.1, hi_feather: 0.1 };
    let colour = MaskShape::ColorRange { samples: vec![[0.6, 0.0, 0.0]], refine: 50.0 };
    // the brush parts each has that can be kept
    let cases = [
        ("Auto Mask", vec![brush(vec![auto.clone()])], 0),
        ("Auto Mask on one stroke of two", vec![brush(vec![plain.clone(), auto])], 0),
        ("luminance range", vec![part(MaskOp::Add, luminance.clone())], 0),
        ("colour range", vec![part(MaskOp::Add, colour)], 0),
        ("brush over a luminance range", vec![brush(vec![plain]), part(MaskOp::Intersect, luminance)], 1),
    ];
    for (what, components, kept) in cases {
        let view = View::new(&scene(1));
        let s = DevelopSettings { masks: vec![mask(1, -4.0, components)], ..Default::default() };
        view.step(what, &s, &fit(), (kept, 0));
        view.step(&format!("{what}, Exposure"), &brighter(&s), &fit(), (0, kept));
        let mut smooth = s.clone();
        smooth.detail.nr_luminance = 80.0;
        view.step(&format!("{what}, noise reduction"), &smooth, &fit(), (0, kept));
        let next = View { src: scene(2), ..view };
        next.step(&format!("{what}, next photo"), &s, &fit(), (kept, 0));
    }
}

#[test]
fn a_failed_render_leaves_no_planes() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = painted();
    let mut edited = base.clone();
    strokes(&mut edited.masks[0]).pop();
    let fail = |fault, s: &DevelopSettings| {
        let before = lightcraft_gpu::brush_plane_counts(&view.stages);
        lightcraft_gpu::inject_fault(fault);
        let failed = lightcraft_gpu::render(&view.src, &view.info, s, &fit(), Some(&view.stages)).is_none();
        lightcraft_gpu::reset_failures();
        assert!(failed, "{fault:?}");
        assert_eq!(lightcraft_gpu::brush_plane_counts(&view.stages), before, "{fault:?}: nothing of it is counted");
        assert_eq!(lightcraft_gpu::stage_bytes(&view.stages), 0, "{fault:?}: nothing is kept, of it or from before");
    };
    fail(Fault::DropWork, &base);
    // …and after planes were kept, with a part that hits them and one that doesn't
    for fault in [Fault::DropWork, Fault::Limit(1 << 16)] {
        view.step("a render that works", &base, &fit(), (2, 0));
        view.step("Exposure", &brighter(&base), &fit(), (0, 2));
        fail(fault, &edited);
        view.step("the edit again", &edited, &fit(), (2, 0));
        view.stages.clear();
    }
}

/// The planes count as the view's memory, and a mask of any number of parts keeps a bounded number of them.
#[test]
fn kept_planes_are_counted_and_bounded() {
    if !gpu() {
        return;
    }
    let req = RenderRequest::fit(1600, 1600);
    let held = |parts: usize| {
        let row = |i: usize| 0.02 + 0.95 * i as f64 / parts as f64;
        let components: Vec<_> = (0..parts).map(|i| brush(vec![stroke(&[(0.2, row(i)), (0.7, row(i))], 0.01)])).collect();
        let s = DevelopSettings { masks: vec![mask(1, 1.0, components)], ..Default::default() };
        let view = View::new(&scene(1));
        view.step("first render", &s, &req, (parts as u64, 0));
        let (image, (drawn, reused)) = view.draw("second render", &s, &req);
        assert_eq!(drawn + reused, parts as u64);
        (lightcraft_gpu::stage_bytes(&view.stages), reused as usize, image.data.len() * 4)
    };
    let (none, _, plane) = held(0);
    let (two, reused, _) = held(2);
    assert_eq!((two - none, reused), (2 * plane, 2));
    let (many, reused, _) = held(40);
    assert!(reused > 2 && reused < 40, "{reused} of 40 parts kept");
    assert_eq!(many - none, reused * plane);
    assert_eq!(held(60).0, many, "more parts hold no more");
}

/// A linear and a radial gradient on a photo with its lens corrected: the CPU draws both.
fn gradients() -> DevelopSettings {
    let linear = MaskShape::Linear { start: Point::new(0.1, 0.2), end: Point::new(0.7, 0.9) };
    let radial = MaskShape::Radial { center: Point::new(0.6, 0.4), rx: 0.25, ry: 0.15, angle: 20.0, feather: 60.0, invert: false };
    let mut s = DevelopSettings {
        masks: vec![mask(1, 1.5, vec![part(MaskOp::Add, linear)]), mask(2, -1.5, vec![part(MaskOp::Add, radial)])],
        ..Default::default()
    };
    s.optics.distortion = 30.0;
    s
}

#[test]
fn a_gradient_under_a_warp_is_drawn_again_only_when_it_or_the_frame_changed() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = gradients();
    let first = view.step("first render", &base, &fit(), (2, 0));
    let kept: [(&str, fn(&mut DevelopSettings)); 5] = [
        ("exposure", |s| s.light.exposure += 0.4),
        ("contrast", |s| s.light.contrast = 30.0),
        ("noise reduction", |s| s.detail.nr_luminance = 40.0),
        ("a mask's own exposure", |s| s.masks[0].adjust.exposure = -0.5),
        ("a mask's amount", |s| s.masks[1].adjust.amount = 40.0),
    ];
    for (what, edit) in kept {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (0, 2)) != first, "{what} shows");
    }

    // its own shape: that gradient only
    let shapes: [(&str, fn(&mut DevelopSettings)); 8] = [
        ("start", |s| {
            if let MaskShape::Linear { start, .. } = &mut s.masks[0].components[0].shape {
                start.x += 0.1
            }
        }),
        ("end", |s| {
            if let MaskShape::Linear { end, .. } = &mut s.masks[0].components[0].shape {
                end.y -= 0.2
            }
        }),
        ("centre", |s| {
            if let MaskShape::Radial { center, .. } = &mut s.masks[1].components[0].shape {
                center.x -= 0.1
            }
        }),
        ("radius", |s| {
            if let MaskShape::Radial { rx, .. } = &mut s.masks[1].components[0].shape {
                *rx *= 1.5
            }
        }),
        ("angle", |s| {
            if let MaskShape::Radial { angle, .. } = &mut s.masks[1].components[0].shape {
                *angle = 70.0
            }
        }),
        ("feather", |s| {
            if let MaskShape::Radial { feather, .. } = &mut s.masks[1].components[0].shape {
                *feather = 10.0
            }
        }),
        ("inside out", |s| {
            if let MaskShape::Radial { invert, .. } = &mut s.masks[1].components[0].shape {
                *invert = true
            }
        }),
        ("part inverted", |s| s.masks[0].components[0].invert = true),
    ];
    for (what, edit) in shapes {
        view.draw("settle", &base, &fit());
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (1, 1)) != first, "{what} shows");
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (1, 1)) == first);
    }

    // the frame: both
    let frames: [(&str, fn(&mut DevelopSettings)); 6] = [
        ("more lens distortion", |s| s.optics.distortion = 45.0),
        ("perspective", |s| s.geometry.vertical = 20.0),
        ("crop", |s| s.crop.geometry.rect = Rect::new(0.1, 0.15, 0.8, 0.9)),
        ("straighten", |s| s.crop.geometry.angle = 5.0),
        ("quarter turn", |s| s.orientation = Orientation::Rotate90),
        ("flip", |s| s.crop.flip_h = true),
    ];
    for (what, edit) in frames {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (2, 0)) != first, "{what} shows");
        view.step(&format!("{what}, Exposure"), &brighter(&s), &fit(), (0, 2));
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (0, 2)) == first);
    }
    view.step("a smaller size", &base, &RenderRequest::fit(500, 500), (2, 0));
    let window = RenderRequest { window: Some(PixelWindow { x: 300, y: 200, w: 320, h: 240 }), ..RenderRequest::fit(1200, 1200) };
    view.step("a window", &base, &window, (2, 0));
    view.step("the window, Exposure", &brighter(&base), &window, (0, 2));

    // without a warp the kernel draws them: nothing is kept
    let mut plain = base.clone();
    plain.optics.distortion = 0.0;
    view.step("no correction", &plain, &fit(), (0, 0));
}

/// `cargo test --release -p lightcraft-gpu --test it bench_gradients -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_gradients() {
    if !gpu() {
        return;
    }
    let src = Arc::new(lightcraft_scenes::demo_library()[1].render(6000, 4000));
    let stages = StageCache::default();
    let (mut s, req) = (gradients(), RenderRequest::fit(2560, 1600));
    let mut draw = |i: usize| {
        s.light.exposure = 0.05 * i as f64;
        let t = std::time::Instant::now();
        lightcraft_gpu::try_render(&src, &info(), &s, &req, Some(&stages)).expect("gpu render");
        t.elapsed().as_secs_f64() * 1e3
    };
    draw(0);
    let mut ms: Vec<f64> = (1..=16).map(&mut draw).collect();
    ms.sort_by(f64::total_cmp);
    eprintln!("Exposure drag, two gradients under a lens correction, 2560 px: min {:.1} ms, median {:.1} ms", ms[0], ms[8]);
}

/// A grid over `rect` of the photo: selected where `inside` is above 0.
fn seg(side: usize, rect: Option<[f64; 4]>, inside: impl Fn(f64, f64) -> f64) -> SegMask {
    let [x0, y0, x1, y1] = rect.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let at = |i: usize, a: f64, b: f64| a + (b - a) * (i as f64 + 0.5) / side as f64;
    let logits: Vec<f32> = (0..side * side).map(|i| (inside(at(i % side, x0, x1), at(i / side, y0, y1)) * 40.0).clamp(-9.0, 9.0) as f32).collect();
    match rect {
        Some(r) => SegMask::from_logits_in(side, &logits, r),
        None => SegMask::from_logits(side, &logits),
    }
}

fn disc(cx: f64, cy: f64, r: f64) -> impl Fn(f64, f64) -> f64 {
    move |x, y| r - (x - cx).hypot(y - cy)
}

/// What a model found: one mask of a description, one of a clicked object with a zoomed-in pass over part of it. Their
/// grids are coarser than the picture, so their edges follow the photo's.
fn found() -> DevelopSettings {
    let subject = MaskShape::Prompt { text: "subject".into(), seg: Some(seg(48, None, disc(0.4, 0.5, 0.25))), detail: vec![], edge: 0.0 };
    let rect = [0.5, 0.2, 0.9, 0.6];
    let object = MaskShape::Object {
        hint: vec![Point::new(0.7, 0.4)],
        exclude: vec![],
        seg: Some(seg(32, None, disc(0.7, 0.4, 0.15))),
        detail: vec![seg(48, Some(rect), disc(0.7, 0.4, 0.14))],
        edge: 0.0,
    };
    DevelopSettings {
        masks: vec![mask(1, 1.5, vec![part(MaskOp::Add, subject)]), mask(2, -1.5, vec![part(MaskOp::Add, object)])],
        ..Default::default()
    }
}

/// The parts of a found mask that can change: its grids and its Edge.
fn found_parts(m: &mut Mask) -> (&mut Option<SegMask>, &mut Vec<SegMask>, &mut f64) {
    match &mut m.components[0].shape {
        MaskShape::Object { seg, detail, edge, .. } | MaskShape::Prompt { seg, detail, edge, .. } => (seg, detail, edge),
        other => panic!("not found by a model: {other:?}"),
    }
}

#[test]
fn a_found_mask_is_drawn_again_only_when_it_changed() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = found();
    let first = view.step("first render", &base, &fit(), (2, 0));
    view.step("the same again", &base, &fit(), (0, 2));
    // (Exposure moves the photo's brightness after the planes are drawn from it)
    let kept: [(&str, fn(&mut DevelopSettings)); 9] = [
        ("exposure", |s| s.light.exposure += 0.4),
        ("contrast", |s| s.light.contrast = 30.0),
        ("highlights", |s| s.light.highlights = -60.0),
        ("saturation", |s| s.color.saturation = 40.0),
        ("clarity", |s| s.effects.clarity = 40.0),
        ("a mask's own exposure", |s| s.masks[0].adjust.exposure = -0.5),
        ("a mask's amount", |s| s.masks[1].adjust.amount = 40.0),
        ("a whole mask inverted", |s| s.masks[1].invert = true),
        ("edges refined", |s| s.masks[0].refine = 50.0),
    ];
    for (what, edit) in kept {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (0, 2)) != first, "{what} shows");
    }

    let drawn: [(&str, fn(&mut Mask)); 5] = [
        ("found again", |m| *found_parts(m).0 = Some(seg(48, None, disc(0.55, 0.5, 0.2)))),
        ("a zoomed-in pass", |m| *found_parts(m).1 = vec![seg(48, Some([0.3, 0.3, 0.8, 0.8]), disc(0.5, 0.5, 0.2))]),
        ("a harder edge", |m| *found_parts(m).2 = -60.0),
        ("a softer edge", |m| *found_parts(m).2 = 60.0),
        ("part inverted", |m| m.components[0].invert = true),
    ];
    for i in 0..2 {
        for (what, edit) in drawn {
            view.draw("settle", &base, &fit());
            let mut s = base.clone();
            edit(&mut s.masks[i]);
            let what = format!("{what}, mask {}", i + 1);
            assert!(view.step(&what, &s, &fit(), (1, 1)) != first, "{what} shows");
            assert!(view.step(&format!("{what}, undone"), &base, &fit(), (1, 1)) == first, "{what}: undo brings the picture back");
        }
    }

    // nothing found yet: nothing is drawn, so nothing is kept
    let mut waiting = base.clone();
    for m in &mut waiting.masks {
        let (seg, detail, _) = found_parts(m);
        (*seg, *detail) = (None, vec![]);
    }
    view.step("nothing found yet", &waiting, &fit(), (0, 0));
}

/// A found mask's edges follow the photo's brightness, so it is drawn again when that changed, and in every other frame.
#[test]
fn a_found_mask_is_drawn_again_when_the_photo_beneath_it_changed() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let base = found();
    let first = view.step("first render", &base, &fit(), (2, 0));
    let beneath: [(&str, fn(&mut DevelopSettings)); 4] = [
        ("white balance", |s| (s.wb.mode, s.wb.temp) = (WbMode::Custom, 9000.0)),
        ("noise reduction", |s| s.detail.nr_luminance = 80.0),
        ("a spot healed", |s| {
            s.spots = vec![Spot { points: vec![Point::new(0.4, 0.3)], size: 0.05, source_offset: Some(Point::new(0.2, 0.2)), ..Default::default() }]
        }),
        ("defringe", |s| (s.optics.defringe_purple_amount, s.optics.defringe_green_amount) = (20.0, 20.0)),
    ];
    for (what, edit) in beneath {
        let mut s = base.clone();
        edit(&mut s);
        view.step(what, &s, &fit(), (2, 0));
        view.step(&format!("{what}, Exposure"), &brighter(&s), &fit(), (0, 2));
        // (a size keeps the planes of its last picture only, as it does its linear image)
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (2, 0)) == first);
    }
    // (Lens Blur is laid on the linear image, and again for every Exposure: see `lens_blur::key`)
    let mut blurred = base.clone();
    (blurred.lens_blur.enabled, blurred.lens_blur.amount) = (true, 60.0);
    view.step("lens blur", &blurred, &fit(), (2, 0));
    view.step("lens blur, Exposure", &brighter(&blurred), &fit(), (2, 0));
    view.step("lens blur off", &base, &fit(), (2, 0));

    let frames: [(&str, fn(&mut DevelopSettings)); 6] = [
        ("crop", |s| s.crop.geometry.rect = Rect::new(0.1, 0.15, 0.8, 0.9)),
        ("straighten", |s| s.crop.geometry.angle = 5.0),
        ("quarter turn", |s| s.orientation = Orientation::Rotate90),
        ("flip", |s| s.crop.flip_h = true),
        ("lens distortion", |s| s.optics.distortion = 30.0),
        ("perspective", |s| s.geometry.vertical = 20.0),
    ];
    for (what, edit) in frames {
        let mut s = base.clone();
        edit(&mut s);
        assert!(view.step(what, &s, &fit(), (2, 0)) != first, "{what} shows");
        view.step(&format!("{what}, Exposure"), &brighter(&s), &fit(), (0, 2));
        assert!(view.step(&format!("{what}, undone"), &base, &fit(), (0, 2)) == first);
    }
    let at = |x: usize| RenderRequest { window: Some(PixelWindow { x, y: 200, w: 320, h: 240 }), ..RenderRequest::fit(1200, 1200) };
    view.step("a window", &base, &at(300), (2, 0));
    view.step("the window, Exposure", &brighter(&base), &at(300), (0, 2));
    view.step("the window moved", &base, &at(340), (2, 0));
    view.step("a smaller size", &base, &RenderRequest::fit(500, 500), (2, 0));

    // the next photo in the same view, of the same size: another picture under the same outline
    let next = View { src: scene(2), ..view };
    next.step("next photo", &base, &fit(), (2, 0));
    next.step("next photo, Exposure", &brighter(&base), &fit(), (0, 2));
}

/// Each part of a mask is kept on its own: painting on a found selection does not draw it again.
#[test]
fn a_found_part_is_kept_beside_parts_of_other_kinds() {
    if !gpu() {
        return;
    }
    let view = View::new(&scene(1));
    let mut s = found();
    let luminance = MaskShape::LuminanceRange { lo: 0.3, hi: 0.8, lo_feather: 0.1, hi_feather: 0.1 };
    s.masks[0].components.push(part(MaskOp::Intersect, luminance));
    s.masks[1].components.push(part(MaskOp::Subtract, MaskShape::Brush { strokes: vec![stroke(&[(0.6, 0.4), (0.8, 0.4)], 0.04)] }));
    view.step("first render", &s, &fit(), (3, 0));
    view.step("Exposure", &brighter(&s), &fit(), (0, 3));
    // the brush does not read the photo, the found parts do
    let mut warmer = s.clone();
    (warmer.wb.mode, warmer.wb.temp) = (WbMode::Custom, 9000.0);
    view.step("white balance", &warmer, &fit(), (2, 1));
}

/// `cargo test --release -p lightcraft-gpu --test it bench_found -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_found() {
    if !gpu() {
        return;
    }
    let src = Arc::new(lightcraft_scenes::demo_library()[1].render(6000, 4000));
    let req = RenderRequest::fit(2560, 1600);
    let stages = StageCache::default();
    let mut s = found();
    let mut drag = |what: &str, edit: fn(&mut DevelopSettings, f64)| {
        let mut draw = |i: usize| {
            edit(&mut s, i as f64);
            let t = std::time::Instant::now();
            lightcraft_gpu::try_render(&src, &info(), &s, &req, Some(&stages)).expect("gpu render");
            t.elapsed().as_secs_f64() * 1e3
        };
        draw(0);
        let mut ms: Vec<f64> = (1..=16).map(&mut draw).collect();
        ms.sort_by(f64::total_cmp);
        eprintln!("{what} drag, two found masks, 2560 px: min {:.1} ms, median {:.1} ms", ms[0], ms[8]);
    };
    drag("Exposure", |s, i| s.light.exposure = 0.05 * i);
    drag("Edge", |s, i| *found_parts(&mut s.masks[0]).2 = i);
    drag("White balance", |s, i| (s.wb.mode, s.wb.temp) = (WbMode::Custom, 6000.0 + 50.0 * i));
}
