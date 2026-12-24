# Color on LEDs

What this engine does to a color, and how to choose colors that survive it. The
public version for effect authors is `docs/content/effects/color-science.md`. The
engine and driver view is `docs/color-science-led-guide.md`.

## The path of a color

```text
effect canvas (sRGB u8)
  -> layers blended in linear light, encoded back to sRGB
  -> sampled at each LED position, filtered in linear light, back to sRGB u8 (ZoneColors)
  -> per-output brightness, multiplied into the sRGB bytes
  -> decoded to linear, dim saturated colors lifted by at most 22 percent
  -> multiplied by zone, device, and master brightness, in linear light
  -> encoded for the device: linear bytes by default, sRGB bytes when the device
     has its own gamma curve
```

The last three steps are `prepare_led` and `prepare_output_for_led_ranges` in
`crates/hypercolor-core/src/device/manager/output_color.rs`. Nothing before them
restyles color. There is no saturation boost in the sampler, so a palette that is
muddy on the canvas stays muddy.

What follows for an author:

- **Never gamma-correct in an effect.** The engine applies the sRGB curve
  (IEC 61966-2-1) once. A second pass crushes midtones.
- **Canvas midtones become small numbers.** At full brightness, a device that takes
  linear bytes gets gray 192 as 135, 128 as 57, 64 as 14, 32 as 4, and 6 or less
  as 0. Dimming happens before rounding, so a low master brightness swallows more of
  the bottom. Devices declared `DeviceColorSpace::Srgb` (Nanoleaf, LIFX, newer Wooting,
  ROLI Blocks) get the value encoded back to sRGB, so dark grays reach them as small
  numbers, not 0.
- **A capture or preview is taken before this stage.** It shows shape and hue. It
  overstates how visible dark detail is.
- **Shader math is up to you.** A fragment shader's output is read as sRGB. If you
  light a scene in linear space, encode before writing `fragColor`.

If a color is wrong on hardware and right in the capture, the effect is not the
place to fix it. Check the device's `DeviceColorSpace`
(`crates/hypercolor-types/src/device.rs`) and channel order.

## Choosing colors

**Whiteness.** `min(r,g,b) / max(r,g,b)`, on canvas values. Zero is as vivid as
the hardware allows. Keep it under 0.3 where a color should read as a color. At
0.5 a pastel is easily mistaken for tinted white. `limitWhiteness(color, 0.3)` is
injected into any shader that calls it.

**Saturation.** 85 to 100 percent, or 0 for deliberate white.

**HSL lightness.** 40 to 55 percent for vivid colors. Above 60 you are adding
white. To darken, lower value instead of raising or lowering saturation.

**Hues.**

| Hue | Behavior |
|---|---|
| Red, green, blue, cyan, magenta | Reliable |
| Purple 270, azure 210, rose 330, spring green 150 | Reliable |
| Orange, amber 25 to 40 | Good with green held down: `rgb(255, 140, 0)` |
| Yellow 50 to 65 | Leans green and very bright. Use gold, `rgb(255, 190, 0)` |
| Yellow-green 70 to 100 | Usually reads as a sickly green |
| Brown, gray, black as a color | Do not exist. They are dim orange, dim white, and off |

Cyan through magenta (180 to 330) is the safe range.

**Luminance is uneven.** Weights are 0.2126, 0.7152, 0.0722, so green carries
about ten times the luminance of blue at the same level. A constant-value rainbow
pulses in brightness as it moves. Generate equal-weight colors in OKLCH by holding
lightness and chroma.

## Interpolating

| Job | Use |
|---|---|
| Palette or gradient | Oklab. The palette registry already does this |
| Rainbow | HSV with a stepped hue |
| Fade to black | Lower value, or alpha over black |
| Two saturated stops in a small area | Hard steps between exact stops. A blend passes through gray, and gray on an LED is dim white. See `sdk/src/effects/_shared/tones.ts` |

The SDK helpers do not share one unit. Mixing them up clips colors or turns them
black:

| Helper | Gives you |
|---|---|
| `hexToRgb`, `hsvToRgb`, `hslToRgb` | sRGB bytes, 0 to 255 |
| `rgbToLinear` | Linear light, 0 to 1. It takes bytes and does the division itself |
| `linearToOklab`, `oklabToLinear` | Oklab from linear 0 to 1, and back |
| `linearToRgba` | sRGB bytes again, alpha included. CSS `rgba()` wants alpha from 0 to 1 |
| `hslToRgbUnit`, `getHarmonicColor` | An sRGB `[r, g, b]`, 0 to 1. Multiply by 255 for CSS |
| `getMoodColor` | A plain mix of the two colors you pass, in whatever unit they had |

All but the audio ones are in `sdk/packages/core/src/color/index.ts`. Those are in
`audio/helpers.ts`.

## Composition

- One dominant color plus one accent reads as designed. Three related hues still
  hold together.
- Keep part of the frame dark. It is what makes the lit part look bright, and it
  leaves room for layers above and below.
- Effects are layers. A person may blend yours over another with Add, Screen, or
  Multiply, so leave black where you have nothing to say.
- White uses about three times the power of a single primary. Avoid it as a
  background.
