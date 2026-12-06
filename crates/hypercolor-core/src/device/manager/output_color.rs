use std::ops::Range;
use std::sync::OnceLock;

use hypercolor_color::{LinearRgba, lut};
use hypercolor_types::canvas::{linear_to_output_u8, srgb_to_linear};
use hypercolor_types::device::DeviceColorSpace;
use tracing::warn;

use super::SegmentRange;

const LED_PERCEPTUAL_COMPENSATION_STRENGTH: f32 = 0.22;
const LED_NEUTRAL_COMPENSATION_WEIGHT: f32 = 0.25;
const LED_HEADROOM_WEIGHT_FLOOR: f32 = 0.1;

/// Encode the written LEDs for the device, scaled by `brightness` in
/// linear light. `led_scale`, when it holds anything, carries a further
/// per-LED factor from the scene zone that wrote each LED; an LED past its
/// end takes 1.0.
pub(super) fn prepare_output_for_led_ranges(
    colors: &mut [[u8; 3]],
    written_ranges: &[Range<usize>],
    led_scale: &[f32],
    brightness: f32,
    color_space: DeviceColorSpace,
) {
    match color_space {
        // The Hue driver converts to xy itself and keeps the bytes it has
        // always been handed.
        DeviceColorSpace::Rgb | DeviceColorSpace::CieXy => {
            prepare_ranges(
                colors,
                written_ranges,
                led_scale,
                brightness,
                linear_to_output_u8,
            );
        }
        DeviceColorSpace::Srgb => {
            prepare_ranges(
                colors,
                written_ranges,
                led_scale,
                brightness,
                lut::linear_to_srgb_u8,
            );
        }
    }
}

fn prepare_ranges(
    colors: &mut [[u8; 3]],
    written_ranges: &[Range<usize>],
    led_scale: &[f32],
    brightness: f32,
    encode: impl Fn(f32) -> u8 + Copy,
) {
    let brightness = brightness.clamp(0.0, 1.0);
    let full_brightness = brightness >= 0.999;
    if brightness <= 0.0 {
        colors.fill([0, 0, 0]);
        return;
    }

    if written_ranges.is_empty() {
        return;
    }

    if !led_scale.is_empty() {
        prepare_scaled_ranges(colors, written_ranges, led_scale, brightness, encode);
        return;
    }

    if written_ranges.len() == 1 {
        let range = &written_ranges[0];
        if range.start == 0 && range.end == colors.len() {
            prepare_output_for_leds(colors, brightness, full_brightness, encode);
            return;
        }
    }

    for range in written_ranges {
        let start = range.start.min(colors.len());
        let end = range.end.min(colors.len());
        if start >= end {
            continue;
        }
        prepare_output_for_leds(&mut colors[start..end], brightness, full_brightness, encode);
    }
}

fn prepare_output_for_leds(
    colors: &mut [[u8; 3]],
    brightness: f32,
    full_brightness: bool,
    encode: impl Fn(f32) -> u8 + Copy,
) {
    if full_brightness {
        prepare_output_for_leds_full_brightness(colors, encode);
        return;
    }

    prepare_output_for_leds_scaled(colors, brightness, encode);
}

fn prepare_output_for_leds_full_brightness(
    colors: &mut [[u8; 3]],
    encode: impl Fn(f32) -> u8 + Copy,
) {
    for color in colors {
        prepare_led(color, 1.0, true, encode);
    }
}

/// The per-LED form of [`prepare_ranges`], for a frame where some scene
/// zone sits below full brightness: each LED takes `brightness` times its
/// own zone factor, on the same curve and with the same full-brightness
/// cutoff, so an LED whose factor is 1.0 encodes exactly as it would
/// without the lane.
fn prepare_scaled_ranges(
    colors: &mut [[u8; 3]],
    written_ranges: &[Range<usize>],
    led_scale: &[f32],
    brightness: f32,
    encode: impl Fn(f32) -> u8 + Copy,
) {
    for range in written_ranges {
        let start = range.start.min(colors.len());
        let end = range.end.min(colors.len());
        if start >= end {
            continue;
        }
        let scales = led_scale
            .get(start..)
            .unwrap_or_default()
            .iter()
            .copied()
            .chain(std::iter::repeat(1.0));
        for (color, scale) in colors[start..end].iter_mut().zip(scales) {
            let led_brightness = brightness * scale;
            if led_brightness <= 0.0 {
                *color = [0, 0, 0];
                continue;
            }
            prepare_led(color, led_brightness, led_brightness >= 0.999, encode);
        }
    }
}

/// Decode one sRGB LED, lift it for point-light perception, scale it in
/// linear light unless it sits at full brightness, and encode it for the
/// device. Black stays black.
#[inline]
fn prepare_led(
    color: &mut [u8; 3],
    brightness: f32,
    full_brightness: bool,
    encode: impl Fn(f32) -> u8 + Copy,
) {
    let [red_u8, green_u8, blue_u8] = *color;
    if red_u8 == 0 && green_u8 == 0 && blue_u8 == 0 {
        return;
    }

    let mut red = decode_srgb_channel(red_u8);
    let mut green = decode_srgb_channel(green_u8);
    let mut blue = decode_srgb_channel(blue_u8);
    apply_led_perceptual_compensation_channels(&mut red, &mut green, &mut blue);
    if !full_brightness {
        red *= brightness;
        green *= brightness;
        blue *= brightness;
    }
    *color = [encode(red), encode(green), encode(blue)];
}

/// Scale an output's portion of the staging buffer by the output's own
/// brightness multiplier. sRGB u8 space scaling: the device output brightness
/// is applied downstream in linear space by `prepare_output_for_leds_scaled`,
/// so the final output is `linear(sRGB * output) * device`. Not strictly
/// gamma-correct for the output factor, but the user tunes this by eye and the
/// error is bounded at moderate brightness values.
pub(super) fn apply_output_brightness(colors: &mut [[u8; 3]], output_brightness: f32) {
    if output_brightness >= 0.999 {
        return;
    }
    if output_brightness <= 0.0 {
        colors.fill([0, 0, 0]);
        return;
    }
    for color in colors {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            color[0] = (f32::from(color[0]) * output_brightness) as u8;
            color[1] = (f32::from(color[1]) * output_brightness) as u8;
            color[2] = (f32::from(color[2]) * output_brightness) as u8;
        }
    }
}

pub(super) fn remap_zone_colors<'a>(
    zone_id: &str,
    colors: &'a [[u8; 3]],
    led_mapping: Option<&[u32]>,
    scratch: &'a mut Vec<[u8; 3]>,
) -> &'a [[u8; 3]] {
    let Some(led_mapping) = led_mapping else {
        return colors;
    };

    if led_mapping.len() != colors.len() {
        warn!(
            zone_id = %zone_id,
            mapping_len = led_mapping.len(),
            color_len = colors.len(),
            "ignoring zone LED mapping because it does not match the sampled LED count"
        );
        return colors;
    }

    scratch.clear();
    scratch.resize(colors.len(), [0, 0, 0]);
    for (spatial_index, &physical_index) in led_mapping.iter().enumerate() {
        let Ok(physical_index) = usize::try_from(physical_index) else {
            warn!(
                zone_id = %zone_id,
                mapping_index = physical_index,
                "ignoring zone LED mapping because one physical index does not fit in usize"
            );
            return colors;
        };
        if physical_index >= scratch.len() {
            warn!(
                zone_id = %zone_id,
                mapping_index = physical_index,
                color_len = colors.len(),
                "ignoring zone LED mapping because one physical index is out of bounds"
            );
            return colors;
        }
        scratch[physical_index] = colors[spatial_index];
    }

    scratch.as_slice()
}

pub(super) fn write_segment_colors(
    output: &mut Vec<[u8; 3]>,
    segment: SegmentRange,
    colors: &[[u8; 3]],
) -> bool {
    if segment.length == 0 {
        return true;
    }
    if colors.is_empty() {
        return false;
    }

    let start = segment.start;
    let end = segment.end();
    if output.len() < end {
        output.resize(end, [0, 0, 0]);
    }
    let target = &mut output[start..end];

    match colors.len().cmp(&segment.length) {
        std::cmp::Ordering::Equal => target.copy_from_slice(colors),
        std::cmp::Ordering::Less | std::cmp::Ordering::Greater => {
            if colors.len() == 1 {
                target.fill(colors[0]);
            } else {
                let source_len = colors.len();
                let target_len = target.len();
                for (index, color) in target.iter_mut().enumerate() {
                    let source_index = index.saturating_mul(source_len) / target_len;
                    *color = colors[source_index.min(source_len - 1)];
                }
            }
        }
    }

    true
}

fn prepare_output_for_leds_scaled(
    colors: &mut [[u8; 3]],
    brightness: f32,
    encode: impl Fn(f32) -> u8 + Copy,
) {
    for color in colors {
        prepare_led(color, brightness, false, encode);
    }
}

fn apply_led_perceptual_compensation_channels(red: &mut f32, green: &mut f32, blue: &mut f32) {
    let max_channel = (*red).max(*green).max(*blue);
    if max_channel <= f32::EPSILON {
        return;
    }

    let min_channel = (*red).min(*green).min(*blue);
    let luma = LinearRgba::new(*red, *green, *blue, 1.0).luma();
    let headroom = 1.0 - max_channel;
    if headroom <= f32::EPSILON {
        return;
    }

    // Point-light LEDs under-represent low-luma chromatic colors, especially
    // blue/cyan/magenta. Lift those gently while keeping neutrals closer to the
    // source and never exceeding the available channel headroom.
    let whiteness = min_channel / max_channel;
    let colorfulness = LED_NEUTRAL_COMPENSATION_WEIGHT
        + (1.0 - LED_NEUTRAL_COMPENSATION_WEIGHT) * (1.0 - whiteness);
    let shadow_bias = 1.0 - luma;
    let headroom_weight = LED_HEADROOM_WEIGHT_FLOOR + (1.0 - LED_HEADROOM_WEIGHT_FLOOR) * headroom;
    let gain = 1.0
        + LED_PERCEPTUAL_COMPENSATION_STRENGTH
            * shadow_bias
            * shadow_bias
            * headroom_weight
            * colorfulness;
    let gain = gain.min(1.0 / max_channel);

    if gain <= 1.0 {
        return;
    }

    *red = (*red * gain).min(1.0);
    *green = (*green * gain).min(1.0);
    *blue = (*blue * gain).min(1.0);
}

fn decode_srgb_channel(channel: u8) -> f32 {
    static SRGB_TO_LED_LINEAR_LUT: OnceLock<[f32; 256]> = OnceLock::new();

    SRGB_TO_LED_LINEAR_LUT.get_or_init(|| {
        std::array::from_fn(|index| {
            let srgb = f32::from(u8::try_from(index).expect("LUT index must fit in u8")) / 255.0;
            srgb_to_linear(srgb)
        })
    })[usize::from(channel)]
}
