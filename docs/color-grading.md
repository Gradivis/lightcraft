# Color Grading and Vibrance (process V1011)

LightTable's fork (GRADE1 and VIB1, temporary). `crates/pipeline/src/grade_curves.rs` and `vibrance.rs`; WGSL `wheel_curves`
and `vibrant`.

## Why

Up to V1010 the wheels add an OkLab offset. Their hue is an sRGB hue, so 211 points 37 degrees away from where Camera Raw
points it; the shadows wheel ends before the midtones, so split toning left skin alone; and Blending 100 weakens the tint
that Camera Raw makes stronger. A negative Vibrance reaches only pale colours: -20 did 40 % of Camera Raw's change.

## Measured

Synthetic linear DNGs through Camera Raw 18 (process 11): 176 settings of the wheels on a ramp of 500 greys, 12 amounts of
Vibrance and 12 pairs of controls on 440 colours.

### Color Grading

- **What it is.** Three tone curves, one per channel of linear ProPhoto RGB. The curves read off greys predict the 440
  colours to 0.0001 to 0.0008 of the encoded range. Nothing spatial.
- **Order.** Last: after the tone curves, Vibrance, Saturation, the black and white mix and Exposure. The wheels run one after
  the other, shadows, midtones, highlights, then global.
- **Hue.** The pure RGB colour of the wheel's hue (HSV), in ProPhoto RGB.
- **Global and midtones.** The curve `x k / (1 + (k - 1) x)` that takes linear 0.5 to `0.5 + 0.14 S (2 tint - 1)`, then to
  `0.5 + 0.12 L`. Global is exact to three digits.
- **Shadows and highlights.** A gain on the channel (on what it lacks to white, for highlights) of `1 + 2.18 S (tint - luma)`
  at the wheel's own end. Around saturation 50 to 55 a strong tint reaches the end of what a channel can give; what is cut
  off moves all three channels.
- **Balance.** Moves the pivot of all masks to encoded `0.5 - 0.4 B`. With `v` the channel's odds against the pivot's, 0 at
  black and 1 at white, every mask is a function of `v` alone.
- **Blending.** A mix of a narrow and a wide mask by `b / (b + 2.32 (1 - b))`. The wide masks are `1 - v`, `4 v (1 - v)` and
  `v`; the narrow midtones mask is the square of the wide one, the narrow outer ones end at the pivot.
- **No Blending stated.** Renders as 100, to the bit.

Left over: 0.0006 of the encoded range at the median setting, 0.0011 on average, 0.002 to 0.005 where one wheel has both a
Saturation and a Luminance of 50. V1010 was 0.023 off on the greys of the test.

### Vibrance

- Keeps the HSV hue of linear ProPhoto RGB. The change of the saturation and of the highest channel depend on those two.
- Above 0 it spares reds and skin: by 0.83 between hues 5 and 15 at small amounts, not at all from 60 on and below 275; by less
  the higher the amount.
- The fit leaves 5 to 9 % of a negative Vibrance's change and 12 to 14 % of a positive one's (dE76).
- Camera Raw applies Vibrance and Saturation before the tone curves, this pipeline after them, so steep curves leave a
  difference when they are combined.

## Blending in presets

`presets::state_blending`: from V1011 on, a preset or a Camera Raw file that colours a wheel and states no Blending gets 100.
Changes of single settings (a slider, a paste, a sync) do not. On older processes the photo keeps its own Blending: their
wheels get worse at 100. A photo that already carries such a preset has Blending 50 stored; moving it to V1011 keeps the 50,
and applying the preset again gives 100.
