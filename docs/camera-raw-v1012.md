# Calibration, vignettes and the B&W mix (process V1012)

LightTable's fork (temporary). Measured on synthetic linear DNGs through Camera Raw 18 (process 11) whose own tone curve is
known, so every render can be taken back to scene light. Older processes keep their maths to the bit.

## Calibration (CAL1)

`crates/pipeline/src/calibration.rs`. The matrix goes to the CPU and the GPU through `FinishParams::calib`, as before.

- **What it is.** One matrix on linear ProPhoto RGB, before the tone curve. With `h = 0.33 Hue / 100` and
  `s = 0.4 Saturation / 100` of a primary:

  | Primary | |
  |---|---|
  | Red | `G += (h - s)(R - G)`, `B -= (h + s)(R - B)` |
  | Green | `B += (h - s)(G - B)`, `R -= (h + s)(G - R)` |
  | Blue | `R += (h - s)(B - R)`, `G -= (h + s)(B - G)` |

- **Fit.** For each slider alone, one matrix solved over the chart's colours in scene light; the two constants are
  what all of them have in common.
- **Left over.** 0.05 to 0.11 Lab of a change of 4 to 14, for each of the six sliders at -100, -50, +50 and +100, on 349
  colours.
- **Before.** Up to V1011 each Rec.2020 primary turned by up to 0.5 radians of OkLCh hue and scaled by up to 0.6 of its chroma.
- **Assumed.** Each slider was measured alone; that they add up is not measured. A channel that ends below zero is cut off in
  Rec.2020, as before, where Camera Raw may cut it in ProPhoto RGB.
- **Shadows Tint** is unchanged. It moves nothing on the chart, so it needs measurements of its own.

### Black and white

A black and white photo (the treatment or a monochrome profile) keeps V1011's Calibration, unless its mix is Camera Raw's too (below). A mix is made on the greys that
Calibration leaves, so another matrix would change finished black and white looks.

## Darkening vignettes (VIG1)

`crates/pipeline/src/scene_vignette.rs`; WGSL `scene_vignette`.

- **What it is.** A gain on scene light before the tone curve. Up to V1011 the finished picture is multiplied, which takes much
  less off a corner at moderate Amounts.
- **Shape.** The distance `d` is that of an ellipse touching all four sides (Roundness 0): 1 in the middle of each side, the root
  of 2 in the corner. The gain is `(1 - D L(d) / L(root of 2))^1.685` with `L(d) = 1 / (1 + e^((c - d) / w))`, and the product is held
  at 0.995. With `a`, `m` and `f` Amount (its size), Midpoint and Feather over 100 and `g = max(f - 0.5, 0) / 0.5`:

  - `D = a (1.311 - 0.36 a^1.743)(1 + 0.336 g)`
  - `c = 0.932 + 0.614 (m - 0.5) - 0.127 min(f - 0.5, 0) + 0.567 g`
  - `w = max(-0.006 + 0.254 f, 0.004)`

- **Fit.** Vignettes on a flat grey frame of 3:2: -10, -50 and -100 at Midpoint 50 and Feather 50, -50 at 20 / 50 and at
  50 / 10, and a single softer one that places everything past Feather 50 (its settings are not listed here). At eleven distances each, 0.05 stops are left at
  most up to Amount -50 and 2.5 % at -100. The constants are a least squares fit to all of them at once.
- **Not measured.** Amounts, Midpoints and Feathers in between, other shapes than 3:2, Roundness (V1011's idea of it, from the
  ellipse), Highlights (spares scene light from 0.2 to 2.5 stops over grey), Color Priority (as Highlight Priority without
  Highlights). Paint Overlay and lightening vignettes are unchanged.
- **With the rest.** It comes after Calibration and before the curves and the colour tools, so it is part of what the curve editor's
  histogram and Point Color see. A sky past the sensor's clip level, which V1008 keeps white, darkens as SDR white does.

## The B&W mix (BW1)

`crates/pipeline/src/bw_mix.rs`; WGSL `scene_bw`. **Off unless a photo or a preset states `"bw_mix": {"camera_raw": true}`.**

- **The choice.** A mix is judged by eye on the greys it was made on, and Camera Raw's reads the same numbers up to four times as
  strongly. So the process alone does not change one: without the choice V1012 renders black and white as V1011 to the bit, with
  its Calibration. A preset with a mix that does not state the choice switches it off on a photo that has it on. The choice is not
  written while it is off. Importing a photo's Camera Raw settings switches it neither on nor off; a
  Camera Raw preset file with a mix is a preset that does not state it.
- **What it is.** On scene light, before the tone curve, with `P` in linear ProPhoto RGB:
  `grey = 0.286 R + 0.650 G + 0.064 B`. The bands are the colour mixer's ([colour-mixer.md](colour-mixer.md)): the hue of `P`, a
  smoothstep from centre to centre. With `d` the highest channel less the lowest and `a` the amount, a raised band adds `k a d`
  and a lowered one multiplies the grey by `e^(-k a d / grey)`.

  | `k` | Red | Orange | Yellow | Green | Aqua | Blue | Purple | Magenta |
  |---|---|---|---|---|---|---|---|---|
  | up | 1.72 | 1.88 | 2.12 | 2.10 | 1.83 | 1.54 | 1.58 | 1.47 |
  | down | 1.96 | 2.55 | 3.17 | 2.59 | 2.64 | 1.85 | 1.71 | 1.95 |

- **Fit.** Least squares in L* over the chart with every band at 0 and each band alone at +50 and -50, all at once.
- **Left over.** On up to 402 chart colours: 0.8 L* rms with every band at 0, 0.3 to 1.3 for a band at +50 (of a change of 4 to 7),
  1.3 to 2.1 for one at -50 (of 5 to 12). Blue at -50 is the worst at 3.4 of 8: dark saturated blues come out too dark.
- **Not measured.** Other amounts than 50 (taken as proportional), two bands together, a mix with Calibration. Masks' Hue and
  Saturation do not reach this mix; they do reach the other one.
- **Auto B&W Mix** still suggests amounts for the other mix, so they are strong on this one.
- **Built-in B&W profiles** (`lc.bw.*`) keep their own band amounts, on top of the photo's. They were tuned for the other mix, so with
  the choice on they come out stronger.
- **Point Color.** The picker compares colours, as for any photo, while the render with the choice on compares greys, so a picked
  sample may not find what it was picked on.
- **Open: dragging on the photo.** With the choice on, the B&W Mix drag still reads its bands after Vibrance, Saturation and a mask's
  Hue, not from the scene light this mix weighs. So Hue and Saturation can change which bands move, and at Saturation -100 the drag
  moves none. The sliders and the render are not affected.

## Tests

`bw_mix_tests.rs`: invented mixes against the formula above, worked out apart from the code, greys, no hard steps, and the choice: without it every
render equals V1011's to the bit, by treatment and by profile, with and without Calibration. `presets.rs`:
`a_bw_mix_that_does_not_ask_for_camera_raws_switches_it_off`. GPU: `bw1_mix_matches_on_both`.

`scene_vignette_tests.rs`: made up vignettes against the formula above, worked out apart from the code, every control in one direction
only, the two ends of Roundness, a clipped sky, older processes. GPU: `vig1_scene_vignette_matches_on_both`; windows:
`the_vignette_belongs_to_the_frame_not_the_window`.

`calibration_tests.rs`: every slider against the formula above, written out, greys unmoved, older processes
and black and white to the bit. The GPU's `gpu_matches_cpu` has two cases with it.
