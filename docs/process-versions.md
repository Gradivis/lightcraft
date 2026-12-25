# Process versions

> **Changes:** [revision history](#revision-history)

Every photo's develop settings record the **rendering process** they are interpreted by
(`DevelopSettings::process`, a `ProcessVersion` in `crates/develop/src/settings.rs`). Lightroom calls
this the process version. It lets the look of LightCraft improve (a new default tone curve, issue #146;
stronger Light sliders, issue #196) without changing a single photo someone has already edited.

| Process | What it changes |
|---|---|
| **V1** | LightCraft's rendering from before process versions existed. Frozen. |
| **V2** | Highlights and Shadows keep fine detail (issue #632): their base layer (`local::tone_base`) is the edge-aware filter of a separable median of log luminance (radius 0.15 % of the long edge, at most 24 px, `local::BASE_DETAIL`) instead of log luminance itself, so twigs, lines and texture take their surroundings' shift and keep their contrast; region edges stay sharp. CPU (`local::prepare`) and GPU prepare branch on `local::tone_base_detail` (0 = no median under V1); the base plane is cached per process (`local::BaseKey`). Renders without Highlights or Shadows (global or local) are the same as V1's. Tone map unchanged. |
| **V3** | Pixel-scale sharpening (issue #757): Radius uses the original photo’s pixels, Detail controls halo damping, and downsized sources retain a response-matched sharpening band. V1 and V2 keep texture-band sharpening exactly. The sharpen plane is keyed by radius and process and invalidated after noise-reduction changes. The Highlights/Shadows base and tone map are unchanged from V2. |
| **V4** | V3 plus calibrated global Contrast (per channel) and Blacks (per-channel/luminance mix) on raws with a camera tone curve. Whites behaves exactly as V2, both signs; its calibration is a planned follow-up. Other sources and local adjustments retain V2 operators. See [calibrated Light operators](light-v3.md). |
| **V5** | V4 plus: a raw's tone curve rolls off into white in stops instead of reaching it within about a stop of the sensor's white, so raising Exposure keeps the highlights the sensor recorded (issue #1632). **Camera curve** (the look fitted to the embedded JPEG, or a DNG's `ProfileToneCurve`; `CameraTone`): past its last knot `CameraTone::apply_rolloff` closes the gap to white by `gap / (1 + c·(2^t − 1))` at `t` stops past the knot, with `c` matching the curve's slope there and the gap halving every stop in the end (`tone::ROLLOFF_STOPS`); `ToneMap::camera_rolloff_hdr` builds the table from it. Under V1 to V4 the curve past its last knot (fitted only to camera JPEG tones below 0.85, so 1 to 3 stops below the sensor's white on most photos) closes on white exponentially in linear light: the sensor's white renders at 8-bit 246 to 254 at Exposure 0 and 254 to 255 from Exposure +1. On the 11 CC0 corpus files with a fitted look (8 Sony, 2 Nikon, 1 Fujifilm) it now renders at 239 to 250 at Exposure 0 and 247 to 253 at +1. A DNG curve that reaches white at the sensor's white renders as before. **Generic curve** (raws without a camera curve, `ToneMap::rolloff_hdr`): from half a stop below its white point (`tone::GENERIC_KNEE_STOPS`) the same shoulder takes over, with the extended Reinhard curve's value and slope at the join, where V1 to V4 clip at the white point (scene 1.18 at default settings, ¼ stop above the sensor's white). The sensor's white renders at about 235, 248 and 252 at Exposure 0, +1 and +2 (V1 to V4: 239, 255, 255; the CC0 Canon R8 file and 6 CC0 DNGs without a camera curve). Content past the old clip point, such as a clipped sky, now renders up to 15 codes below white at Exposure 0 and reaches 255 about 5 stops past the sensor's white. Below the last knot or the join, JPEGs and other display-referred sources, and the camera fit itself are unchanged; CPU and GPU share the tone LUT. |
| **V6** | V5 plus: colour noise reduction filters the linear colour differences R−Y and B−Y with the joint method (issue #815, `docs/nr-color-joint.md`): edge-aware weights from a denoised guide shared by both differences, anisotropic diffusion over scales, a brake for isolated colour specks; Y is kept exactly. V1 to V5 keep the blurred chromaticity (`local::denoise`). CPU (`local::denoise`) and GPU (`render::denoise`) branch on `local::joint_colour_nr`. Renders with Color 0 are the same as V2's. |
| **V7** | V6 plus: film grain from crystal layers ([grain.md](grain.md), `crates/pipeline/src/crystal.rs`), after Aurélien Pierre's model: resolution independent (a preview is the export's grain box-downscaled), fading out at black and white, calibrated to Lightroom Classic's strength and width at mid grey. V1 to V6 keep their two-octave value noise exactly (`finish::ValueGrain`; on the GPU `F_GRAIN_MODEL` 0); `finish::GrainModel::new` picks the model per process. Renders without grain don't depend on this. |
| **V8** | V7 plus: Highlights and Shadows take their edge-aware filter of log luminance without its fine detail (`local::detail_free`: each value clamped between its separable median at the V2 radius and the median of a 3× wider neighbourhood) instead of V2's plain median (`local::base_keeps_gaps`), so the gaps in dark lettering on a bright panel are not lifted into bright blocks (issue #3460). CPU (`local::tone_base`) and GPU (`render::tone_base`) branch on it; the base plane is keyed by process. Renders without Highlights or Shadows (global or local) are the same as V7's. |
| **V9** *(none)* | No process has this number: a saved 9 renders as V8, and Update to Current Process moves it to the latest. |
| **V10** | V8 plus: checked Bradford white-balance fallback (`craft_color_transform::cct::wb_matrix`, returning `Mat3::IDENTITY` when a source illuminant's Bradford blue cone response `s[2] <= 0.0`, `craft-libs#587`). V1 to V8 keep the legacy Bradford result for saved edits (`local::wb_matrix_for`). |
| **V11**, **V12** *(none)* | No process has 11 or 12. A photo saved with either renders as V10, and Update to Current Process moves it to the latest. |
| **V13** | V10 plus: global Shadows eases off at large amounts (`finish::tone_slider`): the strength the local tone operator takes is `a / (1 + 1.33·abs(a))` for `a` = slider / 100, so the easing grows with the amount (slope 1 at 0; +10 acts at 0.88 of V6's) and ±100 acts at 0.43 of V6's. Fitted to 56 Lightroom exports of real portrait edits of Canon raws (Shadows +40 to +100), against which V6 rendered the darkest tones about 6 L* too light. Global Highlights stays linear: on the same edits V6 renders the brightest tones about 5 L* too dark, but single-slider exports show Lightroom's response to Highlights alone close to linear and dependent on the frame's content (#3923), which a fixed easing would not follow. Masks keep their linear amounts; Shadows amounts between 0 and +40 had no exports to check. CPU and GPU take the strength from `FinishParams`. Renders with Shadows at 0 are the same as V10's unless Texture is negative or the Global wheel is set. Also from V13: a negative global Texture smooths at 0.67 of V6's strength (`finish::texture_slider`; at −27, V6 left the 1–8 px detail of four full-size Lightroom exports of Canon EOS R6 edits at 0.87–0.94 of theirs, and 0.67 brings it to 0.94–1.02); and the global colour-grading wheel tints at 0.45 of the other wheels at the same saturation (`colorops::global_wheel`; V6 left photos graded Global 10 and 16 about +2 b* warmer than the exports). Positive Texture, the shadows, midtones and highlights wheels and masks are unchanged. |
| **V14** | V13 plus: Heal spots, and Remove spots with their automatic source, are pinned to the photo on the spot's edge (`spots::pinned`, [heal-pinned.md](heal-pinned.md)). The patch is the source times `e^P`, `P` the membrane fill (`lightcraft_inpaint::membrane_fill`) of the log ratio of photo to source, known only on the ring of pixels touching the spot and blurred there over the outside only (1.5 px), so the patch meets its surroundings at the edge, takes nothing from features that don't touch it, and carries the source's texture at its contrast relative to the new light. The source's fine detail (log luminance minus a 1.5 px blur) is scaled to the detail around the spot, by the ratio of medians around the spot (1.05 to 2 radii) and inside the source (0.9 radii), within 0.5 to 2×. Every spot, Clone included, reads its source at whole pixels (read between pixels, bilinear sampling halved the grain). V1 to V13 keep the source plus a Gaussian-weighted average of the difference around the spot (σ 0.6 radii) in linear light. A Heal or Remove spot whose working box holds more than `MAX_SPOT_SPAN² / 2` pixels (about 33.5 million; 8.4 million on the web) is too big for the pinned heal's working memory and gets the V13 averaged correction instead, still reading its source at whole pixels. Fill is unchanged. CPU and GPU branch on `spots::HealMethod`; the GPU renderer reads the image back for the spot stage on V14 photos with spots and keeps the rest of the render on the device. Renders without Heal, Remove or Clone spots are the same as V13's. |
| **V15** | V14 plus: brush Flow is the coverage a stroke adds per brush radius it travels, as in Lightroom Classic (#4045): each dab adds `1 − (1 − flow)^(d / r)` for a dab `d` past the previous one (the first dab counts one radius, so a click paints its flow), `masks::travel_flow`. A point a stroke passes over for a length `L` is then covered by `1 − (1 − flow)^(L / r)` however densely the dabs lie: a straight stroke's centre by 44 % at Flow 25 and 75 % at Flow 50, where Lightroom Classic measures 41 % and 76 % on a grey card. V1 to V14 add the full flow per dab (r/4 apart on a fast drag, closer on a slow one): 90 % at Flow 25 on a fast stroke, more on a slow one. CPU (`masks::brush_dabs_within`), GPU (a flow per dab in the `shape` kernel's brush data) and the live stroke (`brush_live`, the masking and Lens Blur brushes) all branch on `masks::flow_per_radius`. Renders without brush strokes, or with Flow 100 only, are the same as V14's. |
| **V16** | V15 plus: a brush stroke's edge is feathered as one dab's is. Each stroke keeps its Flow build-up (every dab that reaches a pixel adds its flow, `masks::feather_dab`) apart from its edge (the highest falloff of those dabs), and covers their product up to Density (`masks::stroke_coverage`). V1 to V15 accumulate each dab's falloff times its flow, so the soft edges of dabs r/4 apart piled up: at Feather 100 and Flow 100 a straight stroke covered 0.90 halfway out from its centre line, where one dab covers 0.50; V16 covers 0.50. Below Flow 100 the centre now builds up by Flow per radius travelled whatever the Feather (a straight stroke's 44 % at Flow 25), where V15 also weakened a soft brush's centre (25 %). CPU (`masks::rasterize_brush`), GPU (a stroke-record word in the `shape` kernel's brush data) and the live stroke (`brush_live`, the masking and Lens Blur brushes) branch on `masks::stroke_feather`. Auto Mask strokes keep V15's accumulation (their edge follows the photo's edges, not the feather). Renders without brush strokes, or with Feather 0 or Auto Mask brushes only, are the same as V15's; a saved V1 to V15 photo keeps its strokes until Update to Current Process. |
| **V17** | V16 plus: Apple ProRAW (Make `Apple` and a DNG `ProfileToneCurve`) renders its Light sliders through Lightroom Classic's fitted tone chain (`crates/pipeline/src/proraw.rs`, #613): base operator (BaselineExposure + Exposure), Highlights / Shadows on a Gaussian neighbourhood at 6.4 % of the long edge, Whites, Blacks, the 128-knot profile tone curve per channel (hue-preserving in linear ProPhoto), then Contrast adapting to the image's key. HDR keeps the chain through the midtones and lifts highlights past white (`camera_hdr_lift`). V1 to V16 keep the 32-knot camera curve on luminance; non-ProRAW photos and older offline smart previews without the curve render identically to V16. CPU and GPU share the stage tables and Highlights / Shadows curves. |
| **V18** | V17 plus: Whites, the parametric curve and the point curves as Lightroom applies them ([curve-stage.md](curve-stage.md), `crates/pipeline/src/curve_stage.rs`), measured on Camera Raw renders of synthetic grey steps; the point curves keep LightCraft's spline shape, and what was measured is how Lightroom applies them. Whites leaves the tone map (Apple ProRAW keeps Whites in V17's chain, and the stage then applies only the curves) and, with the parametric curve at Lightroom's default splits, comes from LightCraft's model fitted to those measurements (Whites reaches into the midtones; the regions are broad and add; moved splits keep the analytic model of V1 to V17); the master curve acts hue-preserving on sRGB-encoded linear ProPhoto RGB (largest and smallest channel through the curve, the middle one in proportion in linear light), then the red, green and blue curves per channel, between the calibrated Contrast and Blacks and the colour stage. V1 to V17 keep Whites in the tone map (Apple ProRAW from V17: in its own chain) and their per-channel curves on the output. CPU (`finish::finish_with`) and GPU (`finish.wgsl::curve_stage`) share the curve tables built from the model. With Whites, the parametric curve and the point curves neutral the curve stage does not run. |
| **V19** | V18 plus signed RAW shadows through joint colour noise reduction (#840). White balance keeps negative samples so the filter can average both halves of the noise near black. Spot removal preserves the sign and pinned healing uses a generalized log scaled to the frame’s noise at the level where the signal equals its noise (without a measurement, the unsigned log of V1 to V18, clamped at black), and never goes below the darkest sample of the photo or source in the box. Luminance noise reduction takes its guide from the pixel clamped to black and leaves a pixel whose signed luminance is at or below zero unscaled (on nonnegative pixels it is V18's filter). CPU and GPU clamp after filtering, before lens blur. Without joint RAW colour noise reduction the clamp stays at white balance. |
| **V20** to **V1000** *(none)* | No process has these numbers: a saved one renders as V19, and Update to Current Process moves it to the latest. |
| **V1001** (LightTable fork, DET1, temporary) | V19 plus: a raw's (not Apple ProRAW's, which Apple has sharpened) global sharpening Amount acts `DET1_SHARPEN_GAIN` (2.2) times as strongly from the midtones up, fading in over base luminance `DET1_SHADOWS` (2.5 to 0.5 stops below grey) so shadow noise is sharpened as on V19 (`finish::det1_sharpen`; WGSL `F_DET1`). Fitted to Camera Raw's default render at full size: Canon CR2 daylight edge detail at Amount 40 from 0.76 to 0.96 of Camera Raw's (measured on V17 + DET1, before the v0.23.0 rebase); frames whose edges lie in the shadows (a night CR2: 0.70) are unchanged, as is dark flat noise. Placed after V19 in `Process`, so every upstream `>= V18` / `>= V19` gate is on for it; numbered far past upstream's processes so an upstream V20 is never read as this one. Other sources, masks' Sharpness and renders with Amount 0 are the same as V19's; the stored Amount (40 for raws) is unchanged. New imports (including Lightroom catalog imports), Reset (also on an unedited raw from an older process, so Reset brings the 2.2x sharpening with it) and Update to Current Process gave V1001 until TONE2 (now the latest fork process). Until the v0.23.0 rebase (2026-12-15) V1001 meant V17 + DET1; it now means V19 + DET1, so photos saved on V1001 before then take V18's curve stage and V19's signed shadows (accepted: LightTable keeps no old look for them, decision in its DECISIONS-up23 doc). A future upstream process (V20 on) goes in `Process` before V1001 so the fork processes keep following the latest upstream. |
| **V1002** *(reserved, unused)* | Reserved for a planned noise-reduction process (NR1) that was never built. No LightCraft writes it; a saved 1002 renders as V1001, is not a known process, and Update to Current Process applies. |
| **V1003** (LightTable fork, TONE2, temporary) | V1001 plus TONE2 (not V1002 plus TONE2; V1002 is unused): global and local Highlights are also weighted relative to the photo's own tones, `smooth(key + 0, key + 2.5, base)` in stops (`finish::tone2_relative_weight`, `TONE2_WINDOW`), max-ed with V1001's scene and TONE1 weights. The key is the 75th percentile (`TONE2_KEY_PERCENTILE`) of the whole frame's log luminance before exposure, blurred at 1 % of the long edge, read from a 256 px render of the whole frame whatever the request's size (`local::frame_key`, `Plan::tone2_key`), so every window, tile, thumbnail and loupe of a photo gets the same value. The key is floored at `TONE2_KEY_FLOOR` (-6 stops over grey): on a frame that is three quarters near-black (a subject on a black backdrop) the upper quartile is the backdrop, and the window would sit below the whole subject, turning Highlights into Exposure down into the shadows. The floor sits just under the Martha low-key frames (keys -5.6 and -5.5), whose fit it leaves unchanged; a floor of -3 would protect more of such a subject's midtones but undo that fit (their bright band back from +0.4 to +1.1 L* over Camera Raw to +4 to +5). The upper quartile rather than a white point: on neon frames the top percentile is the tubes, 4 to 6 stops over the lit skin Highlights should reach. Fitted to Camera Raw (lens on) on the Martha set at Highlights -59: the neon portraits' bright band from +3 to +8 L* over Camera Raw to -3 to +4, low-key frames' from +4 to +5 to +0.5 to +1.5; bright frames, midtone exposure and frames without Highlights unchanged. Not on Apple ProRAW (Lightroom's own chain). CPU and WGSL in step (`FinishParams::tone2`, `F_TONE2`, `F_TONE2_LO`, `F_TONE2_HI`). New imports, Reset and Update to Current Process now give V1003. |
| **V1004** (LightTable fork, CP2, temporary) | V1003 plus, for raws only: (1) the camera look is decoded from the model's second-generation camera profile (`<model>-gen2.json`, `generation: 2`) when there is one, else from the first as before: its matrix comes from the camera's measured spectral sensitivities (`lightcraft_raw::spectral`, daylight forward matrix, Bradford D50 to D65, white preserved), its hue/saturation table is learnt only from camera JPEG colours inside sRGB and relaxed to identity at and past the sRGB edge and at skin hues; `lightcraft-cli calibrate` writes such a profile for every model with a spectral row and leaves the first-generation file alone. (2) The per-photo chroma curve of such a look is refitted on JPEG colours inside sRGB and held at identity or above over the bright end, so it no longer imitates the JPEG's clipping of saturated colour. (3) New raws start on the Adobe-like base (`profile.standard_base`), luminance noise reduction 20 and sharpening 35 (`DevelopSettings::for_raw_at`). The pipeline renders the same settings as V1003; photos on V1003 and older keep their look, defaults and first-generation profile (the decode is chosen by the photo's process: `RawDecode::look_gen2`). Smart previews are built at their photo's process (`LOOK_VERSION` 34 on v0.23.0, 30 before). The tone an imported camera profile without a curve borrows from the JPEG fit (`starting_colour_at_file_gain`) stays first-generation. |
| **V1005** (LightTable fork, Neural Denoise colour, temporary) | V1004 plus: a DNG LightCraft makes of a raw on V1005 (Export as DNG, and LightTable's Neural Denoise colour DNG) carries the look the raw opens with, the second-generation camera look when its model has that profile (on V1004 such a DNG kept the first-generation tags), and the point the raw's Adobe-like base anchors on (`SourceInfo::base_anchor`, the camera profile's pooled curve's last knot) as `LightTable:BaseAnchor="x y"` in its XMP (`camera_preview::with_base_anchor`), which no DNG tag can hold. A DNG with no look of its own reads it back (`SourceInfo::dng_base_anchor`), and the base anchors on it on V1005 only (`finish::base_tone`): without it a DNG's base anchored on nothing and rendered about 0.2 EV darker than its raw. A source without the property renders on V1005 exactly as on V1004; photos on V1004 and older, and DNGs exported from them, are unchanged. |
| **V1006** (LightTable fork, RIM1, temporary) | V1005 plus: a raw's partly clipped highlights with no reliable colour nearby fall back to their own surface's colour just below the clip, as far as their unclipped channels ask for it (`craft_develop::sensor::highlight::reconstruct_own_colour`), instead of to neutral. In a blue sky whose green and blue clipped, the neutral guess lifted green to blue's clip level however low red was, and a camera matrix that takes green from red turned it cyan, worst when darkened. Where the unclipped channels allow neutral (clouds, paper, glints) nothing changes, and no channel is lifted above the neutral guess's. Decode only (`DevelopSettings::own_colour_highlights`, part of the decoded-source cache's match); the pipeline renders the same settings as on V1005. |
| **V1007** (the latest; LightTable fork, SEP1, temporary) | V1006 plus, for raws (not Apple ProRAW): a saturated highlight whose brightest channel is past the output peak keeps part of the luminance HL1's chroma-keeping fit gives up there, as white (`finish::hl1_highlight_sep`, and `gam1_highlight_sep` on the tone stage's headroom; WGSL `F_SEP1`). HL1 alone has 0.9 to 1 of the peak left for every such luminance, so a light trail's glow and its core land on nearly one colour and neighbouring trails merge. The brightest channel and the hue are HL1's; only the saturation gives way, by `SEP1` (0.6) times the share of its room the lost luminance takes. Two gates keep everything else as V1006 to the bit: saturation `(max - min) / max` under `SEP1_SATURATED` (0.82, full from 0.92; a sky whose blue passes the peak is under 0.8), and a share under `SEP1_SHARE` (0.1, full from 0.3; a sunlit petal just past the peak is under 0.1). A faint trail and a bright petal between those are the same colour and are treated the same. V1006 and older are unchanged. |

## The rule

**A change that alters how existing settings render ships as a new process. V1 is frozen.**

- A deliberate change of look (tone model, slider response, default curve, how a stage interprets a
  value) goes into a new process. Photos stay on the process they have until someone runs Update to
  Current Process (or Reset).
- Bug fixes that make output correct where it was broken (a crash, NaN or black output, a decoder
  error, CPU and GPU disagreeing) are not looks and can land in place, as before.
- Changes to how a file is decoded or which camera colour it gets change the source, not how settings
  are interpreted; the process doesn't reach that stage today.

**Neutral display tone map** (JPEG, PNG and other display-referred sources with Contrast, Whites and
Blacks at 0) is the identity up to white: the SDR shoulder no longer pulls 1.0 down to 0.9875 (8-bit
255 to 254, issue #1945). It landed in place as a bug fix, since the tone map promised identity at
neutral settings; edited curves keep the shoulder and their V1 look.

**AI mask edges** (Object and Describe selections stored as a model's grid) follow the photo's edges
when they are enlarged to the output (issue #3272): the plain enlargement spilled 1–2 px onto the
background, which a raised Exposure turned into a bright outline around the subject in previews and
exports. Existing AI masks become 1–2 px tighter at a subject's edges, on every process; their
inside, their outside and edges without contrast in the photo are unchanged. It landed in place as
a bug fix: the outline is output that isn't in the photo nor in the edit, not a look anyone chose.

**A mask whose first component is Intersect** starts from that component, on the CPU and the GPU
(issue #1889). It used to start from nothing, so alone it selected nothing, with a later Add it gave
only what was added, and with the mask's Invert it gave the whole photo. Such masks now include the
first component, on every process. It landed in place as a bug fix: intersecting with nothing is not
a look anyone chose.

**Lettering under Highlights and Shadows** (V8) no longer grows blocks of the wrong tone. V2's base
is the edge-aware filter of a separable median alone. Dark lettering on a bright panel (a bus
number, a sign) has strokes and gaps about as wide as the median's radius, so each row and column
window was close to half letter and half panel, and the median picked one tone or the other in
rectangles: it filled the gaps between the letters and their counters with the letters' tone.
Shadows then lifted those patches of panel by over 1 EV, into bright blocks beside the letters. From V8 each
value moves toward that median only as far as the median of a 3× wider neighbourhood agrees
(`local::detail_free`). A twig against a wall has both medians on the wall's side and takes its tone,
as before (#632); the gap between two strokes sits in a wider neighbourhood that is mostly panel, the
two medians disagree, and the gap keeps its own tone. The letters themselves count as fine dark detail
on the panel and keep their contrast, as twigs do. V8 differs from V7 under Highlights or Shadows only in detail
about as fine as the radius, mostly where it is packed closely (lettering, grilles). V2 to V7
are released and keep the blocks (`tests_legacy` locks V1 and V2); Update to Current Process moves a photo past them.

## Adding a process

1. Add a variant to `Process` (`V2`), append it to `Process::ALL` (oldest first), give it its number in
   `Process::version` and make it `Process::LATEST`.
2. The compiler then points at every `match` on `Process`. The base tone map is chosen in one place,
   `lightcraft_pipeline::finish::base_tone` (both the CPU and the GPU renderer take it from there): give
   V2 its own arm and leave V1's alone. A process that changes another stage branches there the same
   way, on `s.process.process()`; if that stage is cached (`Plan::lin_key`, the planes in `local.rs`),
   add the process to its key.
3. Keep `settings_saved_before_process_versions_load_as_v1` (`crates/develop/src/tests_process.rs`)
   passing: settings saved without the field must stay V1, not become the new latest. That is the
   field's `#[serde(default = "ProcessVersion::legacy")]`; the struct-level `Default` gives new
   settings the latest instead.
4. Render a few procedural scenes on both processes and compare, and update `docs/parity-checklist.md`.

## What gets which process

| | Process |
|---|---|
| A newly imported, merged or Lightroom-imported photo | the latest |
| Settings saved without the field (catalogs and their snapshots, versions and history, `lc:settings` in XMP sidecars, browser libraries: everything from before process versions), or with a damaged value | V1 |
| Reset (`develop.reset`) | the latest |
| Reset of a section or a slider | unchanged |
| Update to Current Process (`develop.updateProcess`) | the latest, for photos on an older one; one undo step. The menu item follows the selection; a call with `ids` / `id` acts on those photos whatever is selected |
| Virtual copy, duplicate | the source's |
| Copy / paste / sync / Auto Sync / presets | unchanged (see below) |
| `crs:` edits (XMP from other raw developers, Lightroom catalogs, imported presets) | unchanged; a new photo has the latest |
| Restoring a version or history step | the one it had |

**Copy, paste, sync and presets** never carry the process: it is in no settings group, so the photos
they change keep their own and interpret the pasted values with it. (Lightroom offers the process
version as a separate checkbox when syncing; LightCraft's groups are coarser and keep it out.) Partial
settings JSON that names `process` itself (`develop.merge`, a hand-written preset) sets it.

**Lightroom edits** are re-interpreted by LightCraft's mapper (`crates/engine/src/crs.rs`), which is
written against the current rendering. `crs:ProcessVersion` numbers Adobe's renderer, not ours, and is
ignored; a photo imported with Lightroom edits is on LightCraft's latest process, and an existing
LightCraft photo that receives them keeps its own.

**A number above this build's latest** (a library or sidecar written by a newer LightCraft) loads, is
kept when saved, and renders with the newest process this build has. Update to Current Process never
moves a photo to an older process; Reset does move it to this build's latest.

**A damaged value** (anything but a whole number from 0 to 2^32 - 1; `2.0` counts as 2) reads as V1,
like a missing field, and costs nothing else: the rest of the settings load from the catalog, a
snapshot, the op log or an `lc:settings` sidecar as usual. The damaged value isn't kept: the photo is
saved as V1.

## Storage

The process is saved as `"process": <number>` in the settings JSON, except V1, which is left out.
Settings made before process versions existed are therefore saved exactly as before, and their
preview-cache keys (`DevelopSettings::hash64`) don't change. `develop.get` (MCP `get_develop`) always
states the process.

From process V3 on, persistent thumbnail, view-render and variant keys also include the
resolved rendering process. A future number can keep the same settings hash across builds
while resolving to different operators, so those keys must differ. V1 and V2 omit this
extra field and retain their existing cached renders. No cache-version bump is needed.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-25 | minor | V1007 (LightTable fork): saturated highlights past the peak keep their separation; V1 to V1006 unchanged |
| 2026-12-25 | minor | V1006 (LightTable fork): clipped highlights fall back to their own colour; V1 to V1005 keep the neutral guess |
| 2026-12-11 | minor | V19 filters signed RAW shadow samples before clamping (#2598). V1 to V18 keep the earlier clamp. |
| 2026-12-03 | minor | V18: Whites and the tone curves measured against Lightroom ([curve-stage.md](curve-stage.md)); V1 to V17 keep theirs |
| 2026-12-03 | minor | V17: fitted Apple ProRAW tone chain (#613, #4196); V1 to V16 and non-ProRAW photos remain unchanged |
| 2026-12-02 | minor | V16: a brush stroke's edge is feathered as one dab's is; V1 to V15 keep the accumulated soft edges |
| 2026-11-24 | minor | V15: brush Flow per brush radius travelled, as in Lightroom Classic; V1 to V14 keep the flow per dab. 12 is no longer claimed |
| 2026-11-08 | minor | V8: the Highlights/Shadows base keeps the gaps in dark lettering (#3460) |
| 2026-11-07 | minor | V7: film grain from crystal layers ([grain.md](grain.md)); V1 to V6 keep their value noise |
| 2026-11-23 | minor | V13 (11 and 12 left to open claims): global Shadows eases off at large amounts, negative Texture and the global grading wheel act less, fitted to Lightroom exports; Highlights stays linear |
| 2026-11-24 | minor | V14: Heal and Remove spots pinned to the photo on the spot's edge in log space, source detail matched to the surroundings, sources read at whole pixels; 9, 11 and 12 name no process (12 claimed by #4047) |
| 2026-11-05 | minor | V5: a raw's tone curve rolls off into white in stops, so raising Exposure keeps recorded highlights (#1632) |
| 2026-10-12 | minor | Calibrated Contrast and Blacks, V2 Whites, resolved-process cache keys and number coordination |
