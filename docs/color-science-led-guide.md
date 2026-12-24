# Color from canvas to LED

How the engine turns a canvas color into the level an LED receives, and what a
driver has to declare for that to come out right. This is the reference for
people working on the render pipeline, the output stage, or a driver.

If you are designing an effect, read
[Color science for LEDs](content/effects/color-science.md) instead. It owns the
advice on hues, saturation, contrast, and pacing. An agent writing effects has
the same rules in the `rgb-effect-design` skill.

## Who owns gamma

The engine does, once, in the output stage. Effects write ordinary sRGB. Drivers
receive bytes that are already encoded for their device and pass them through.
Neither one applies a curve.

A driver that needs different bytes says so with `DeviceColorSpace`. It does not
convert them itself.

## The path of one color

| Step | Encoding | Where |
|---|---|---|
| An effect draws the canvas | sRGB `u8` RGBA | `crates/hypercolor-core/src/effect/` |
| Layers blend into the zone canvas | Decoded to linear light, blended, encoded back | `PixelBlendMode` in `crates/hypercolor-color`, SparkleFlinger in the daemon |
| Each LED samples the canvas | Filtered in linear light, then sRGB `u8` in `ZoneColors` | `crates/hypercolor-core/src/spatial/` |
| Per-output brightness | Multiplied into the sRGB bytes | `apply_output_brightness` in `crates/hypercolor-core/src/device/manager/output_color.rs` |
| Perceptual lift, then all other brightness | Linear light | `prepare_led` in the same file |
| Final encoding | Set by the device's `DeviceColorSpace` | `prepare_output_for_led_ranges` in the same file |

The transfer function is the IEC 61966-2-1 sRGB curve
(`crates/hypercolor-color/src/transfer.rs`): an exponent of 2.4 with a linear toe
below 0.04045. Hot paths use lookup tables that return every byte unchanged after
a round trip.

Two details surprise people:

- **Per-output brightness is applied before decoding**, so 50 percent on an
  output slider is darker than 50 percent on a zone, a device, or the master
  control. The code notes this as a deliberate approximation, because people set
  that slider by eye.
- **Quantization happens after dimming.** At full brightness a gray of 6 or less
  reaches an `Rgb` or `CieXy` device as 0, and dimming raises that cutoff. Dark
  detail disappears earlier than a canvas preview suggests. `Srgb` devices get the
  value encoded back, so the same grays reach them as small numbers.

## Declare the device's color space

`DeviceColorSpace` lives in `crates/hypercolor-types/src/device.rs`, and a driver
sets it in the device's capabilities.

| Variant | The driver receives | Use it when |
|---|---|---|
| `Rgb` (default) | Linear-light bytes | The byte sets the LED's PWM duty directly. Addressable strips and most USB controllers |
| `Srgb` | sRGB-encoded bytes | The device applies its own gamma curve. Nanoleaf panels, LIFX bulbs, ROLI Blocks, and Wooting boards from the v2 firmware on |
| `CieXy` | The same linear bytes as `Rgb` | The driver converts to CIE xy and brightness itself. Hue |

Getting this wrong is visible. Linear bytes sent to a device with its own curve
are darkened twice: colors look muddy, and dim saturated ones vanish. sRGB bytes
sent to a plain PWM device wash out the midtones. If a new device looks right at
full brightness and wrong everywhere else, check this field first.

A driver whose wire format is something other than RGB, such as a bulb that takes
hue and saturation, still has to know which encoding its input bytes use. Compute
from the space you declared.

## The perceptual lift

A dim, saturated LED looks darker than its light output suggests, blue most of
all. Before brightness is applied, the output stage multiplies all three channels
by a gain of at most 1.22. The gain grows as the color gets darker, more
saturated, and further from full scale. It is capped so that no channel clips,
which keeps the hue unchanged. Black stays black, and a color with any channel at
full scale is not touched. The constants are at the top of `output_color.rs`.

## Channel order and white channels

`DevicePixelLayout` (`crates/hypercolor-color/src/encode.rs`) reorders channels
and does nothing else. `RgbwZeroWhite` always writes 0 to the white channel, so an
RGBW strip runs on its RGB dies alone. Pastels and warm whites on that hardware
are mixed from red, green, and blue.

## What the engine does not correct

- **White point and die differences.** There is no per-device or per-channel
  calibration.
- **Uneven brightness between hues.** Green carries about ten times the luminance
  of blue at the same level. The kernel uses BT.709 weights, 0.2126, 0.7152, and
  0.0722. Even brightness across hues is an authoring choice, made in OKLCH.
- **Voltage drop and power limits.** Those belong to the wiring.

Do not reach for a per-channel gamma exponent to fix a channel that looks too
strong. An exponent above 1 darkens every level below full scale and leaves full
scale alone, so the balance shifts as the color fades. A channel imbalance needs a
multiplier.

## Power

As a rule of thumb, a 5 V addressable LED such as the WS2812B draws up to about
20 mA per lit channel, so full white costs about 60 mA, three times a single
primary. Sixty of them at full white need about 3.6 A. Motherboard addressable
headers are commonly rated for 3 A, which is about 50 LEDs at full white. Check
the rating of your own board and strip before you rely on either number.

## Further reading

- [A perceptual color space for image processing](https://bottosson.github.io/posts/oklab/), Björn Ottosson. The source for Oklab and OKLCH.
- [LED Tricks: Gamma Correction](https://learn.adafruit.com/led-tricks-gamma-correction/the-issue), Adafruit. Why linear PWM needs a curve somewhere.
- [NeoPixel Überguide](https://learn.adafruit.com/adafruit-neopixel-uberguide), Adafruit. Power, wiring, and channel order.
- [Relative luminance](https://en.wikipedia.org/wiki/Relative_luminance), Wikipedia.
