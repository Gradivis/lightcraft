# Calibration and vignettes (process V1012)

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

A black and white photo (the treatment or a monochrome profile) keeps V1011's Calibration. A mix is made on the greys that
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
  50 / 10, and a single softer one that places everything past Feather 50. At eleven distances each, 0.05 stops are left at
  most up to Amount -50 and 2.5 % at -100. The constants are a least squares fit to all of them at once.
- **Not measured.** Amounts, Midpoints and Feathers in between, other shapes than 3:2, Roundness (V1011's idea of it, from the
  ellipse), Highlights (spares scene light from 0.2 to 2.5 stops over grey), Color Priority (as Highlight Priority without
  Highlights). Paint Overlay and lightening vignettes are unchanged.
- **With the rest.** It comes after Calibration and before the curves and the colour tools, so it is part of what the curve editor's
  histogram and Point Color see. A sky past the sensor's clip level, which V1008 keeps white, darkens as SDR white does.

## Tests

`scene_vignette_tests.rs`: made up vignettes against the formula above, worked out apart from the code, every control in one direction
only, the two ends of Roundness, a clipped sky, older processes. GPU: `vig1_scene_vignette_matches_on_both`; windows:
`the_vignette_belongs_to_the_frame_not_the_window`.

`calibration_tests.rs`: every slider against the formula above, written out, greys unmoved, older processes
and black and white to the bit. The GPU's `gpu_matches_cpu` has two cases with it.
