# Calibration (process V1012)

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

## Tests

`calibration_tests.rs`: every slider against the formula above, written out, greys unmoved, older processes
and black and white to the bit. The GPU's `gpu_matches_cpu` has two cases with it.
