//! Parameter blocks: the per-pixel stage's [`FinishParams`] packed into the 32-bit words the
//! `finish` kernel reads (`F_*` constants, generated from [`FIELDS`]), plus its auxiliary tables.

use lightcraft_develop::VignetteStyle;
use lightcraft_pipeline::colorops::POINT_WORDS;
use lightcraft_pipeline::finish::{FinishParams, GrainModel, MASK_SUMS, MASK_TERMS, srgb_lut};

use crate::ctx::{FailKind, fail};

/// Entries per tone-curve table (`lightcraft_pipeline::finish` builds them at this size).
pub const CURVE_N: u32 = 1024;

/// Set on every word of a float render's output: the values are at least 0, so the sign bit is
/// free, and it tells a written 0 from a word the kernel never reached.
pub const DEEP_WRITTEN: u32 = 1 << 31;

/// Field name and number of 32-bit words.
const FIELDS: &[(&str, usize)] = &[
    ("W", 1),
    ("H", 1),
    ("NMASK", 1),
    ("MASK_OFF", 1),
    ("SRGB_OFF", 1),
    ("CURVE_OFF", 1),
    ("CURVES", 1),
    ("STAGE", 1),
    ("STAGE_OFF", 1),
    ("STAGE_REFINE", 1),
    ("STAGE_WHITES", 1),
    ("GAIN", 1),
    ("EV", 1),
    ("AIR", 1),
    ("AIR_PRE", 1),
    ("HL", 1),
    ("SH", 1),
    ("CLAR", 1),
    ("TEX", 1),
    ("DEHAZE", 1),
    ("SHARPEN", 1),
    ("SHARPEN_MASK", 1),
    ("SHARPEN_LIMIT", 1),
    ("SHARPEN_GAIN", 1),
    ("SHARPEN_V3", 1),
    ("SHP_OFF", 1),
    ("HAS_SHP", 1),
    ("HAS_CLAR", 1),
    ("HAS_TEX", 1),
    ("HAS_DARK", 1),
    ("HAS_CHROMA", 1),
    ("OPS_IDENTITY", 1),
    ("VIBRANCE", 1),
    ("SATURATION", 1),
    ("MIXER", 1),
    ("MIX_HUE", 8),
    ("MIX_SAT", 8),
    ("MIX_LUM", 8),
    // HSL1 (LightTable fork process V1010, temporary): `ColorOps`'s second field: on, its hue turns (degrees), Saturation
    // and Luminance per band, then the band centres and `hsl_mixer`'s SAT_UP, SAT_DARK, LUM_UP, LUM_POWER, LUM_DOWN,
    // LUM_DOWN_POWER and LUM_DOWN_WHITE
    ("HSL", 1),
    ("HSL_HUE", 8),
    ("HSL_SAT", 8),
    ("HSL_LUM", 8),
    ("HSL_AT", 8),
    ("HSL_K", 8),
    // VIB1 and GRADE1 (LightTable fork process V1011, temporary): `ColorOps`'s fourth field, 1 below 0 and 2 above, its
    // two polynomials, how much it spares and which hues; and its third: on, and what it adds per channel
    ("VIB", 1),
    ("VIB_SAT", 6),
    ("VIB_PEAK", 6),
    ("VIB_SPARE", 1),
    ("VIB_HUES", 4),
    ("CURVED", 1),
    ("CURVED_ADD", 3 * (lightcraft_pipeline::grade_curves::N + 1)),
    ("NPC", 1),
    ("PC", 8 * POINT_WORDS),
    // Point Color's guide (`lightcraft_pipeline::point_guide`): its offset in the `masks` buffer (three words per pixel);
    // and on for the pass that writes what the guide is made of, OkLab after the mixer, instead of the picture
    ("GUIDE_OFF", 1),
    ("GUIDE_PASS", 1),
    ("BW", 1),
    ("BW_MIX", 8),
    ("GRADING", 1),
    ("WHEELS", 12),
    ("BLENDING", 1),
    ("BALANCE", 1),
    ("SKIN", 1),
    ("BANDH", 8),
    ("VIG", 1),
    ("VIG_AMOUNT", 1),
    ("VIG_START", 1),
    ("VIG_WIDTH", 1),
    ("VIG_ASPECT_MIX", 1),
    ("VIG_POWER", 1),
    ("VIG_HL", 1),
    ("VIG_STYLE", 1),
    // the window's offset in the whole output and the whole output's size (pixels)
    ("VIG_VIEW", 4),
    // VIG1 (LightTable fork process V1012, temporary): `FinishParams::scene_vig`, on, its fields in order, then `scene_vignette`'s
    // POWER, DEEPEST, PROTECTED_EV and EXPONENT_MAX. Before Point Color's guide.
    ("SVIG", 1),
    ("SVIG_K", 12),
    ("GRAIN", 1),
    // 0 = value noise (processes V1 to V6: GRAIN_AMT, GRAIN_SC, GRAIN_ROUGH), 1 = crystal layers (V7)
    ("GRAIN_MODEL", 1),
    // crystal grain: amplitude, footprint (tile px per output px), the tori's tables in `aux`
    ("GRAIN_K", 1),
    ("GRAIN_FOOT", 1),
    ("GRAIN_SAT", 2),
    ("GRAIN_AMT", 1),
    ("GRAIN_SC", 1),
    ("GRAIN_ROUGH", 1),
    ("GRAIN_SEED", 1),
    ("GRAIN_AFF", 6),
    ("REFINE_SAT", 1),
    ("CALIB", 1),
    ("CALIB_M", 9),
    ("SHADOW_TINT", 1),
    // BW1 (LightTable fork process V1012, temporary): `FinishParams::bw`, on, its mix, the band centres and `bw_mix::CHANNELS`
    ("BWCR", 1),
    ("BWCR_MIX", 8),
    ("BWCR_AT", 8),
    ("BWCR_Y", 3),
    ("OUT_M", 9),
    ("OUT_Y", 3),
    ("OUT_TRC", 1),
    ("OUT_GAMMA", 1),
    // a LUT profile: its table in `aux` at LUT_OFF (size³ rgb, red fastest), amount and domain
    ("LUT", 1),
    ("LUT_OFF", 1),
    ("LUT_N", 1),
    ("LUT_AMT", 1),
    ("LUT_MIN", 3),
    ("LUT_MAX", 3),
    // soft proofing (matrix proofs; `ProofParams`): working → proof RGB, its luma, proof → output, warnings
    ("PROOF", 1),
    ("PROOF_M", 9),
    ("PROOF_Y", 3),
    ("PROOF_OUT", 9),
    ("PROOF_DEST_WARN", 1),
    ("PROOF_DISP_WARN", 1),
    // first row of a band dispatch (the kernel runs over rows Y0.., see `render`)
    ("Y0", 1),
    // process V4's calibrated Contrast, Blacks (`FinishParams::light`): the number of active
    // operators (0 = none), each one's mode (`light_v3::Mode::code`) and mix weight, and the offset
    // of their tables in `aux` (LIGHT_N entries each, in order)
    ("LIGHT_OPS", 1),
    ("LIGHT_MODE", 2),
    ("LIGHT_W", 2),
    ("LIGHT_OFF", 1),
    // the render's peak over SDR white (`FinishParams::peak`; above 1: an HDR render)
    ("PEAK", 1),
    // Apple ProRAW's tone in Lightroom's chain (`FinishParams::proraw`, `proraw::ProRawMap`): on
    // (its table on greys is the tone LUT), then its stages (`proraw::ToneStages`, Whites / Blacks
    // set): on, the stage tables' offsets in `aux` and the Blacks / Whites luminance-gain share
    ("TONE_RGB", 1),
    ("TONE_STAGED", 1),
    ("TONE_PRE_OFF", 1),
    ("TONE_BK", 1),
    ("TONE_BK_OFF", 1),
    ("TONE_KB", 1),
    ("TONE_WH", 1),
    ("TONE_WH_OFF", 1),
    ("TONE_KW", 1),
    ("TONE_POST_OFF", 1),
    // Contrast as its own stage after Highlights / Shadows (`ProRawMap::apply_contrast_rgb`): on,
    // and its table's offset in `aux`
    ("TONE_CON", 1),
    ("TONE_CON_OFF", 1),
    // Highlights / Shadows inside the staged map (`ProRawMap::apply_rgb_hs`): on, the profile curve,
    // its inverse and the neighbourhood (base operator + curve) tables' offsets in `aux`
    ("TONE_HS_IN", 1),
    ("TONE_PROF_OFF", 1),
    ("TONE_PROFINV_OFF", 1),
    ("TONE_CTX_OFF", 1),
    // an HDR render's highlight lift over scene luminance (`ProRawMap::apply_hdr`): on, its offset
    ("TONE_HDR", 1),
    ("TONE_HDR_OFF", 1),
    // Highlights / Shadows after the tone map (`proraw::LrHs`): on, then per slider its amount
    // (relative to the reference), pixel / neighbourhood blend and table
    ("LR_HS", 1),
    ("LR_HL", 1),
    ("LR_HL_ALPHA", 1),
    ("LR_HL_TAB", lightcraft_pipeline::proraw::LR_KNOTS),
    ("LR_SH", 1),
    ("LR_SH_ALPHA", 1),
    ("LR_SH_TAB", lightcraft_pipeline::proraw::LR_KNOTS),
    // a float render (`finish_deep`): the exact sRGB curve, and three words per pixel in `out`, each
    // a linear value with `DEEP_WRITTEN` set
    ("DEEP", 1),
    // TONE1 (temporary, upstream #1371, drop when fixed upstream): `FinishParams::tone1_hl`
    ("TONE1_HL", 1),
    // GAM1 (temporary, see upstream #3992 area; drop when fixed upstream): `FinishParams::gam1`
    ("GAM1", 1),
    // HL1 (temporary, see upstream #3992 area; drop when fixed upstream): `FinishParams::hl1`
    ("HL1", 1),
    // SEP1 (LightTable fork process V1007, temporary): `FinishParams::sep1`
    ("SEP1", 1),
    // SUN1 (LightTable fork process V1008, temporary): `FinishParams::sun`, on, its colour, then the ramp's two edges
    ("SUN", 1),
    ("SUN_CLIP", 3),
    ("SUN_LO", 1),
    ("SUN_HI", 1),
    // DET1 (temporary, LightTable fork process V1001): `FinishParams::det1`
    ("DET1", 1),
    // TONE2 (temporary, LightTable fork process V1003): `FinishParams::tone2`, on, then its window's two edges
    ("TONE2", 1),
    ("TONE2_LO", 1),
    ("TONE2_HI", 1),
];

/// The fields only what comes after Point Color's guide reads (`finish.wgsl`, past `F_GUIDE_PASS`). A field missing here makes a guide again for nothing; one too many would keep a stale one, which
/// `the_guide_pass_reads_no_field_said_to_come_after_it` refuses.
const AFTER_GUIDE: &[&str] = &[
    "OPS_IDENTITY",
    "VIBRANCE",
    "SATURATION",
    "NPC",
    "PC",
    "BW",
    "BW_MIX",
    "GRADING",
    "WHEELS",
    "BLENDING",
    "BALANCE",
    "SKIN",
    "VIB",
    "VIB_SAT",
    "VIB_PEAK",
    "VIB_SPARE",
    "VIB_HUES",
    "CURVED",
    "CURVED_ADD",
    "VIG",
    "VIG_AMOUNT",
    "VIG_START",
    "VIG_WIDTH",
    "VIG_ASPECT_MIX",
    "VIG_POWER",
    "VIG_HL",
    "VIG_STYLE",
    "GRAIN",
    "GRAIN_MODEL",
    "GRAIN_K",
    "GRAIN_FOOT",
    "GRAIN_SAT",
    "GRAIN_AMT",
    "GRAIN_SC",
    "GRAIN_ROUGH",
    "GRAIN_SEED",
    "GRAIN_AFF",
    "OUT_M",
    "OUT_Y",
    "OUT_TRC",
    "OUT_GAMMA",
];

/// The terms of a mask ([`mask_terms`](lightcraft_pipeline::finish::mask_terms)) that act after it: saturation, hue and the
/// colour overlay.
const TERMS_AFTER_GUIDE: [usize; 6] = [11, 12, MASK_SUMS, MASK_SUMS + 1, MASK_SUMS + 2, MASK_SUMS + 3];

/// What Point Color's guide is made from, of a render's [`finish_block`]: all of it but [`AFTER_GUIDE`], as bits.
pub fn before_points(p: &[u32], aux: &[f32]) -> (Vec<u32>, Vec<u32>) {
    let (mut p, mut aux) = (p.to_vec(), bytemuck::cast_slice::<f32, u32>(aux).to_vec());
    let at = |p: &[u32], name| index(name).and_then(|i| p.get(i)).map_or(0, |v| *v as usize);
    let (first, masks) = (at(&p, "MASK_OFF"), at(&p, "NMASK"));
    for m in 0..masks {
        for k in TERMS_AFTER_GUIDE {
            if let Some(term) = aux.get_mut(first + m * MASK_TERMS + k) {
                *term = 0;
            }
        }
    }
    let mut i = 0;
    for (name, len) in FIELDS {
        if AFTER_GUIDE.contains(name) {
            p.iter_mut().skip(i).take(*len).for_each(|v| *v = 0);
        }
        i += len;
    }
    (p, aux)
}

/// `(name, index)` of every field (for the WGSL constants).
pub fn finish_fields() -> Vec<(&'static str, usize)> {
    let mut i = 0;
    FIELDS
        .iter()
        .map(|(n, len)| {
            let r = (*n, i);
            i += len;
            r
        })
        .collect()
}

/// Offset of field `name`; `None` (and a debug assertion) for a name not in [`FIELDS`].
pub fn index(name: &str) -> Option<usize> {
    let mut i = 0;
    for (n, len) in FIELDS {
        if *n == name {
            return Some(i);
        }
        i += len;
    }
    debug_assert!(false, "unknown finish field {name}");
    None
}

/// A parameter block being filled by name.
pub struct Block(pub Vec<u32>);

impl Block {
    fn new() -> Block {
        Block(vec![0; FIELDS.iter().map(|f| f.1).sum()])
    }
    fn f(&mut self, name: &str, v: f32) {
        self.u(name, v.to_bits());
    }
    fn u(&mut self, name: &str, v: u32) {
        if let Some(slot) = index(name).and_then(|i| self.0.get_mut(i)) {
            *slot = v;
        }
    }
    fn b(&mut self, name: &str, v: bool) {
        self.u(name, v as u32);
    }
    fn fs(&mut self, name: &str, v: &[f32]) {
        let Some(i) = index(name) else { return };
        for (slot, x) in self.0.iter_mut().skip(i).zip(v) {
            *slot = x.to_bits();
        }
    }
}

/// Which optional planes are bound.
pub struct Present {
    pub clarity: bool,
    pub texture: bool,
    /// The sharpening blur plane (after the texture plane in `tex` when both are present).
    pub sharpen: bool,
    pub dark: bool,
    /// The blurred chromaticity follows the mask planes in the `masks` buffer.
    pub chroma: bool,
}

/// Apple ProRAW's Lightroom chain (process V17): its tables appended to `aux`, and the fields
/// that switch the finish kernel to it and point at them.
fn proraw_fields(p: &mut Block, aux: &mut Vec<f32>, fp: &FinishParams) {
    let mut push = |t: &[f32]| {
        let off = aux.len() as u32;
        aux.extend_from_slice(t);
        off
    };
    let proraw = fp.proraw.as_ref().map(|map| {
        let stages = map
            .stages()
            .map(|s| (push(&s.pre), s.blacks.as_ref().map(|(t, k)| (push(t), *k)), s.whites.as_ref().map(|(t, k)| (push(t), *k)), push(&s.post)));
        let contrast = map.contrast_table().map(&mut push);
        let hs_in = map.stages().filter(|_| map.hs_inside()).map(|s| (push(&s.profile), push(&s.profile_inv), push(&s.context)));
        let hdr = map.hdr().map(|(_, t)| push(t));
        (stages, contrast, hs_in, hdr)
    });
    if let Some((stages, contrast, hs_in, hdr)) = proraw {
        p.b("TONE_RGB", true);
        if let Some((pre, blacks, whites, post)) = stages {
            p.b("TONE_STAGED", true);
            p.u("TONE_PRE_OFF", pre);
            p.u("TONE_POST_OFF", post);
            if let Some((off, k)) = blacks {
                p.b("TONE_BK", true);
                p.u("TONE_BK_OFF", off);
                p.f("TONE_KB", k);
            }
            if let Some((off, k)) = whites {
                p.b("TONE_WH", true);
                p.u("TONE_WH_OFF", off);
                p.f("TONE_KW", k);
            }
        }
        if let Some(off) = contrast {
            p.b("TONE_CON", true);
            p.u("TONE_CON_OFF", off);
        }
        if let Some((prof, inv, ctx)) = hs_in {
            p.b("TONE_HS_IN", true);
            p.u("TONE_PROF_OFF", prof);
            p.u("TONE_PROFINV_OFF", inv);
            p.u("TONE_CTX_OFF", ctx);
        }
        if let Some(off) = hdr {
            p.b("TONE_HDR", true);
            p.u("TONE_HDR_OFF", off);
        }
    }
    if let Some(lr) = &fp.lr_hs {
        p.b("LR_HS", true);
        p.f("LR_HL", lr.hl.1);
        p.f("LR_HL_ALPHA", lr.hl.0.alpha);
        p.fs("LR_HL_TAB", &lr.hl.0.tab);
        p.f("LR_SH", lr.sh.1);
        p.f("LR_SH_ALPHA", lr.sh.0.alpha);
        p.fs("LR_SH_TAB", &lr.sh.0.tab);
    }
}

/// The `finish` kernel's parameter block and auxiliary table (tone LUT | chroma curve | sRGB LUT | curve LUTs |
/// mask terms | light operator tables | ProRAW tone tables | LUT profile) for `fp` with `masks` (their local adjustments' terms). The crystal
/// grain's tables go after `aux` in the kernel's buffer ([`crate::render`] copies them there).
///
/// `deep`: the kernel writes float samples, as the pipeline's `finish_deep` does.
///
/// A curve whose length is not [`CURVE_N`] fails the render ([`FailKind::Fatal`]) and returns an
/// empty parameter block with a truncated aux table, which the caller discards (CPU fallback).
pub fn finish_block(fp: &FinishParams, masks: &[[f32; MASK_TERMS]], present: &Present, deep: bool) -> (Vec<u32>, Vec<f32>) {
    let (tone, chroma): (&[f32], &[f32]) = match &fp.proraw {
        Some(map) => (map.lut(), &[1.0; lightcraft_pipeline::tone::CHROMA_N]),
        None => (fp.tone.lut(), fp.tone.chroma_lut()),
    };
    let mut aux = tone.to_vec();
    aux.extend_from_slice(chroma);
    let srgb_off = aux.len();
    aux.extend_from_slice(&srgb_lut()[..]);
    let curve_off = aux.len();
    let stage_off = curve_off + fp.curves.as_ref().map_or(0, |c| c.len() * CURVE_N as usize);
    // process V18's stage (red, green, blue, then the base table) or the earlier processes' curves
    // (and Whites alone after the base table, when Refine Saturation needs it)
    let tables = fp.curves.iter().flatten().chain(fp.curve_stage.iter().flat_map(|c| c.chan.iter().chain([&c.base]).chain(c.whites.iter())));
    for l in tables {
        if l.v.len() != CURVE_N as usize {
            // a wrong-length curve would shift every later aux offset (CURVE_OFF, MASK_OFF and
            // the mask terms that follow) and make the kernel read the wrong data. `fail()`
            // records the failure on this thread so the render falls back to the CPU; the
            // partial `(p, aux)` returned here is never bound to a pipeline.
            fail(FailKind::Fatal, format!("curve table has {} entries, expected {}", l.v.len(), CURVE_N));
            // `p` is only assembled below the curve loop, so an empty block is as good as any:
            // the caller (render.rs) gates on `failed()` right after this returns and bails to
            // the CPU fallback before indexing `p` or uploading `aux`.
            return (Vec::new(), aux);
        }
        aux.extend_from_slice(&l.v);
    }
    let mask_off = aux.len();
    for m in masks {
        aux.extend_from_slice(m);
    }
    let light_off = aux.len();
    let light = fp.light.as_ref().map_or(&[][..], |l| &l.ops[..]);
    let light = &light[..light.len().min(2)];
    for op in light {
        aux.extend_from_slice(&op.lut[..]);
    }
    let mut p = Block::new();
    proraw_fields(&mut p, &mut aux, fp);
    let lut_off = aux.len();
    if let Some((l, _)) = &fp.lut {
        aux.extend(l.data.iter().flatten());
    }
    // the crystal grain's tables follow `aux` on the GPU without being part of it: they stay
    // resident between renders ([`crate::Gpu::grain_tables`]) and the render copies them in
    let mut sat_off = [0u32; 2];
    if let Some(GrainModel::Crystal(g)) = &fp.grain {
        let mut off = aux.len();
        for (slot, sat) in sat_off.iter_mut().zip(&g.tile.sats) {
            *slot = off as u32;
            off += sat.len();
        }
    }

    p.u("LIGHT_OPS", light.len() as u32);
    p.u("LIGHT_OFF", light_off as u32);
    if let Some(i) = index("LIGHT_MODE") {
        for (k, op) in light.iter().enumerate() {
            if let Some(slot) = p.0.get_mut(i + k) {
                *slot = op.mode.code();
            }
        }
    }
    p.fs("LIGHT_W", &light.iter().map(|op| op.weight).collect::<Vec<f32>>());
    p.f("PEAK", fp.peak);
    p.b("DEEP", deep);
    p.u("W", fp.w as u32);
    p.u("H", fp.h as u32);
    p.u("NMASK", masks.len() as u32);
    p.u("MASK_OFF", mask_off as u32);
    p.u("SRGB_OFF", srgb_off as u32);
    p.u("CURVE_OFF", curve_off as u32);
    p.b("CURVES", fp.curves.is_some());
    p.b("STAGE", fp.curve_stage.is_some());
    p.u("STAGE_OFF", stage_off as u32);
    p.f("STAGE_REFINE", fp.curve_stage.as_ref().map_or(1.0, |c| c.refine));
    p.b("STAGE_WHITES", fp.curve_stage.as_ref().is_some_and(|c| c.whites.is_some()));
    p.f("REFINE_SAT", fp.refine_sat);
    p.f("GAIN", fp.gain);
    p.f("EV", fp.ev);
    p.f("AIR", fp.air);
    p.f("AIR_PRE", fp.air_pre);
    p.f("HL", fp.hl);
    p.b("TONE1_HL", fp.tone1_hl);
    p.b("TONE2", fp.tone2.is_some());
    let (tone2_lo, tone2_hi) = fp.tone2.unwrap_or((0.0, 0.0));
    p.f("TONE2_LO", tone2_lo);
    p.f("TONE2_HI", tone2_hi);
    p.f("SH", fp.sh);
    p.f("CLAR", fp.clar);
    p.f("TEX", fp.tex);
    p.f("DEHAZE", fp.dehaze);
    p.f("SHARPEN", fp.sharpen);
    p.f("SHARPEN_MASK", fp.sharpen_mask);
    p.f("SHARPEN_LIMIT", fp.sharpen_limit);
    p.f("SHARPEN_GAIN", fp.sharpen_gain);
    p.b("SHARPEN_V3", fp.pixel_sharpen);
    p.u("SHP_OFF", if present.texture { (fp.w * fp.h) as u32 } else { 0 });
    p.b("HAS_SHP", present.sharpen);
    p.b("HAS_CLAR", present.clarity);
    p.b("HAS_TEX", present.texture);
    p.b("HAS_DARK", present.dark);
    p.b("HAS_CHROMA", present.chroma);

    let ops = &fp.ops;
    p.b("OPS_IDENTITY", ops.is_identity());
    p.f("VIBRANCE", ops.vibrance);
    p.f("SATURATION", ops.saturation);
    p.b("MIXER", ops.mixer);
    p.fs("MIX_HUE", &ops.hue);
    p.fs("MIX_SAT", &ops.sat);
    p.fs("MIX_LUM", &ops.lum);
    if let Some(m) = &ops.1 {
        use lightcraft_pipeline::hsl_mixer::{CENTRES, LUM_DOWN, LUM_DOWN_POWER, LUM_DOWN_WHITE, LUM_POWER, LUM_UP, SAT_DARK, SAT_UP};
        p.b("HSL", true);
        p.fs("HSL_HUE", &m.hue);
        p.fs("HSL_SAT", &m.sat);
        p.fs("HSL_LUM", &m.lum);
        p.fs("HSL_AT", &CENTRES);
        p.fs("HSL_K", &[SAT_UP, SAT_DARK, LUM_UP, LUM_POWER, LUM_DOWN.0, LUM_DOWN.1, LUM_DOWN_POWER, LUM_DOWN_WHITE]);
    }
    if let Some(v) = &ops.3 {
        p.u("VIB", if v.up { 2 } else { 1 });
        p.fs("VIB_SAT", &v.sat);
        p.fs("VIB_PEAK", &v.peak);
        p.f("VIB_SPARE", v.spare);
        p.fs("VIB_HUES", &lightcraft_pipeline::vibrance::SPARED);
    }
    if let Some(g) = &ops.2 {
        p.b("CURVED", true);
        p.fs("CURVED_ADD", &g.add.concat());
    }
    p.u("NPC", ops.points.len().min(8) as u32);
    let pc: Vec<f32> = ops.points.iter().take(8).flat_map(|k| k.words()).collect();
    p.fs("PC", &pc);
    p.b("BW", ops.bw.is_some());
    p.fs("BW_MIX", &ops.bw.unwrap_or([0.0; 8]));
    if let Some((wheels, blending, balance)) = &ops.grading {
        p.b("GRADING", true);
        let w: Vec<f32> = wheels.iter().flat_map(|k| [k.a, k.b, k.lum]).collect();
        p.fs("WHEELS", &w);
        p.f("BLENDING", *blending);
        p.f("BALANCE", *balance);
    }
    p.f("SKIN", ops.skin);
    p.fs("BANDH", lightcraft_pipeline::colorops::band_hues());
    p.fs("VIG_VIEW", &fp.view);

    if let Some(v) = &fp.vig {
        p.b("VIG", true);
        p.f("VIG_AMOUNT", v.amount);
        p.f("VIG_START", v.start);
        p.f("VIG_WIDTH", v.width);
        p.f("VIG_ASPECT_MIX", v.aspect_mix);
        p.f("VIG_POWER", v.power);
        p.f("VIG_HL", v.highlights);
        p.u(
            "VIG_STYLE",
            match v.style {
                VignetteStyle::HighlightPriority => 1,
                VignetteStyle::PaintOverlay => 2,
                VignetteStyle::ColorPriority => 0,
            },
        );
    }
    if let Some(v) = &fp.scene_vig {
        use lightcraft_pipeline::scene_vignette::{DEEPEST, EXPONENT_MAX, POWER, PROTECTED_EV};
        p.b("SVIG", true);
        let shape = [v.scale[0], v.scale[1], v.roundness, v.centre, v.width, v.depth, v.highlights];
        p.fs("SVIG_K", &[&shape[..], &[POWER, DEEPEST, PROTECTED_EV.0, PROTECTED_EV.1, EXPONENT_MAX]].concat());
    }
    if let Some(m) = &fp.calib {
        p.b("CALIB", true);
        p.fs("CALIB_M", m.as_flattened());
    }
    p.f("SHADOW_TINT", fp.shadow_tint);
    if let Some(m) = &fp.bw {
        p.b("BWCR", true);
        p.fs("BWCR_MIX", &m.mix);
        p.fs("BWCR_AT", &lightcraft_pipeline::hsl_mixer::CENTRES);
        p.fs("BWCR_Y", &lightcraft_pipeline::bw_mix::CHANNELS);
    }
    p.fs("OUT_M", fp.to_out.as_flattened());
    p.fs("OUT_Y", &fp.out_luma);
    p.b("GAM1", fp.gam1);
    p.b("HL1", fp.hl1);
    p.f("SEP1", fp.sep1);
    if let Some(clip) = fp.sun {
        let (lo, hi) = lightcraft_pipeline::finish::SUN_RAMP_EV;
        p.b("SUN", true);
        p.fs("SUN_CLIP", &clip);
        p.f("SUN_LO", lo.exp2());
        p.f("SUN_HI", hi.exp2());
    }
    p.f("DET1", fp.det1);
    let (trc, gamma) = fp.out_trc.code();
    p.u("OUT_TRC", trc);
    p.f("OUT_GAMMA", gamma);
    if let Some((l, amount)) = &fp.lut {
        p.b("LUT", true);
        p.u("LUT_OFF", lut_off as u32);
        p.u("LUT_N", l.size as u32);
        p.f("LUT_AMT", *amount);
        p.fs("LUT_MIN", &l.domain_min);
        p.fs("LUT_MAX", &l.domain_max);
    }
    if let Some(pp) = fp.proof.as_ref().filter(|pp| pp.table.is_none()) {
        p.b("PROOF", true);
        p.fs("PROOF_M", pp.to_proof.as_flattened());
        p.fs("PROOF_Y", &pp.luma);
        p.fs("PROOF_OUT", pp.proof_to_out.as_flattened());
        p.b("PROOF_DEST_WARN", pp.dest_warning);
        p.b("PROOF_DISP_WARN", pp.display_warning);
    }
    if let Some(model) = &fp.grain {
        p.b("GRAIN", true);
        match model {
            GrainModel::Value(g) => {
                p.u("GRAIN_MODEL", 0);
                p.f("GRAIN_AMT", g.amt);
                p.f("GRAIN_SC", fp.px_per_long as f32 / g.cell);
                p.f("GRAIN_ROUGH", g.rough);
                p.u("GRAIN_SEED", g.seed);
            }
            GrainModel::Crystal(g) => {
                p.u("GRAIN_MODEL", 1);
                p.f("GRAIN_K", g.k);
                p.f("GRAIN_FOOT", g.foot);
                if let Some(i) = index("GRAIN_SAT") {
                    for (slot, off) in p.0.iter_mut().skip(i).zip(sat_off) {
                        *slot = off;
                    }
                }
            }
        }
        let long = fp.ow.max(fp.oh);
        let [a, b, c, d, e, f] = fp.out_to_norm.0;
        let (kx, ky) = (fp.ow / long, fp.oh / long);
        p.fs("GRAIN_AFF", &[(a * kx) as f32, (b * ky) as f32, (c * kx) as f32, (d * ky) as f32, (e * kx) as f32, (f * ky) as f32]);
    }
    (p.0, aux)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names after `prefix` in `text`: `F_` gives the fields it reads.
    fn names<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter_map(|word| word.strip_prefix(prefix)).collect()
    }

    /// A kept guide is found by the fields not in [`AFTER_GUIDE`]: the kernel must read none of those before it writes what
    /// the guide is made of, itself or in a function it calls by then.
    #[test]
    fn the_guide_pass_reads_no_field_said_to_come_after_it() {
        let src: String = include_str!("wgsl/finish.wgsl").lines().map(|l| l.split("//").next().unwrap_or_default().to_string() + "\n").collect();
        let functions: Vec<(&str, &str)> = src.split("\nfn ").skip(1).filter_map(|f| f.split_once('(')).collect();
        let body = |name: &str| functions.iter().find(|f| f.0 == name).map(|f| f.1);
        let (before, after) = body("finish").and_then(|f| f.split_once("pu(F_GUIDE_PASS)")).expect("the guide's pass");
        let written = after.split_once("return;").expect("its end").0;
        let mut reached = vec![before, written];
        let mut called: Vec<&str> = Vec::new();
        while let Some(text) = reached.pop() {
            for name in names(text, "F_") {
                assert!(index(name).is_some(), "{name}");
                assert!(!AFTER_GUIDE.contains(&name), "{name} is read before the guide");
            }
            for name in names(text, "") {
                if let Some(f) = body(name).filter(|_| !called.contains(&name)) {
                    called.push(name);
                    reached.push(f);
                }
            }
        }
        assert!(called.contains(&"mixed") && called.contains(&"curve_stage") && !called.contains(&"color_ops"), "{called:?}");
    }

    /// Every other word tells two guides apart, and every table's.
    #[test]
    fn a_guide_is_told_by_every_other_field_and_table() {
        let p = vec![0; FIELDS.iter().map(|f| f.1).sum()];
        let aux = vec![0.0; 64];
        let plain = before_points(&p, &aux);
        let mut i = 0;
        for (name, len) in FIELDS {
            for k in i..i + len {
                let mut other = p.clone();
                other[k] = 1;
                assert_eq!(before_points(&other, &aux) == plain, AFTER_GUIDE.contains(name), "{name}, word {}", k - i);
            }
            i += len;
        }
        // two masks' terms from word 10 on
        let mut masked = p;
        masked[index("NMASK").expect("a field")] = 2;
        masked[index("MASK_OFF").expect("a field")] = 10;
        let plain = before_points(&masked, &aux);
        for k in 0..aux.len() {
            let mut other = aux.clone();
            other[k] = 1.0;
            let after = (10..10 + 2 * MASK_TERMS).contains(&k) && TERMS_AFTER_GUIDE.contains(&((k - 10) % MASK_TERMS));
            assert_eq!(before_points(&masked, &other) == plain, after, "table word {k}");
        }
        for name in AFTER_GUIDE {
            assert!(FIELDS.iter().any(|f| f.0 == *name), "{name}");
        }
    }
}
