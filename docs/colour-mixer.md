# The colour mixer (process V1010)

LightTable's fork (HSL1, temporary). `crates/pipeline/src/hsl_mixer.rs`; WGSL `hsl_mixed`.

## Why

Up to V1008 the mixer turns hue in OkLCh by 0.5 radians (28.6 degrees) at ±100, times `min(chroma / 0.12, 1)`. Real grass
has a chroma of about 0.04 to 0.07, so it got a third to half of a turn that was already smaller than Camera Raw's: settings
that take dull greens to amber in Camera Raw left them green.

## Measured

A chart of 180 hues by 24 lightness and chroma steps, 16-bit ProPhoto RGB, through Camera Raw 18 (process 11) one slider at
a time: Hue, Saturation and Luminance of all eight bands at ±100, orange, yellow and green at ±50, and orange, green and
blue at ±10 and ±25.

- **Space.** HSV hue of linear ProPhoto RGB. In it the hue turn does not depend on saturation or lightness.
- **Bands.** Centres at 0, 30, 55, 95, 160, 230, 275 and 330 degrees; a smoothstep from each centre to the next, so the
  weights of any hue add up to 1.
- **Hue.** ±100 turns a centre by 0.9 of the distance to the neighbour on that side, 30 degrees at least, in proportion to
  the slider. This rule fits every hue pass to 0.03 degrees rms.

  | Band | −100 | +100 |
  |---|---|---|
  | Red | −30 | +30 |
  | Orange | −30 | +30 |
  | Yellow | −30 | +36 |
  | Green | −36 | +58.5 |
  | Aqua | −58.5 | +63 |
  | Blue | −63 | +40.5 |
  | Purple | −40.5 | +49.5 |
  | Magenta | −49.5 | +30 |

- **Saturation down** scales the distance between the highest and the lowest channel about their middle; −100 is grey.
- **Saturation up** holds the highest channel and lowers the lowest: `lo / hi` to the power `1 / (1 − 0.69 a)`, less in the
  deepest shadows.
- **Luminance** acts in proportion to saturation and nearly to lightness, so greys and deep shadows hardly move. Fitted here
  as a gain of the odds `x / (1 − x)` on the highest and lowest channel; the constants are in the source.

The hue, band and saturation-down rules are the measured behaviour; the other two are fits, with one set of constants for
every band. Fitting each band alone improves Saturation up by 0.03 dE00 at most and Luminance by 0.17 at most, so the bands
do not have strengths of their own.

## Tests

The measured readings are not published. `hsl_mixer_tests.rs` checks the turn at several saturations, all sliders
together (against a stored result of its own), continuity, and that older processes keep their mixer to the bit. The GPU
twin is
`hsl1_colour_mixer_matches_on_both`.
