//! Pixel resampling primitives — nearest, bilinear, and area-average sampling.
//!
//! All interpolation is performed in linear light using the LUT from [`super::lut`].
//! The prepared sample structs pre-compute byte offsets and weights at layout time
//! so that the per-frame hot path is pure arithmetic on the canvas byte buffer.

use hypercolor_types::canvas::{BYTES_PER_PIXEL, Canvas, SamplingMethod};
use hypercolor_types::spatial::{EdgeBehavior, NormalizedPosition, SamplingMode};

use super::super::SpatialPlanError;
use super::super::plan::{
    PreparedAreaSample, PreparedBilinearSample, PreparedGaussianSample, PreparedGaussianSamples,
    PreparedNearestSample, PreparedZoneSamples,
};
use super::SummedAreaWorkspace;
use super::integral::sample_area_direct_linear_rgb;
use super::lut::{
    ATTENUATION_ONE, BILINEAR_ONE, BILINEAR_SHIFT, linear_to_srgb_lut, srgb_to_linear_lut,
};

// ── Sample preparation (layout-time) ───────────────────────────────────────

pub(super) fn prepare_nearest_sample(
    position: NormalizedPosition,
    edge_behavior: EdgeBehavior,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<PreparedNearestSample, SpatialPlanError> {
    let attenuation = attenuation_for_position(position, edge_behavior);
    let clamped = NormalizedPosition::new(position.x.clamp(0.0, 1.0), position.y.clamp(0.0, 1.0));

    Ok(PreparedNearestSample {
        offset: nearest_pixel_offset(clamped, canvas_width, canvas_height)?,
        attenuation,
    })
}

#[allow(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub(super) fn prepare_bilinear_sample_for_position(
    position: NormalizedPosition,
    edge_behavior: EdgeBehavior,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<PreparedBilinearSample, SpatialPlanError> {
    let attenuation = attenuation_for_position(position, edge_behavior);
    let clamped = NormalizedPosition::new(position.x.clamp(0.0, 1.0), position.y.clamp(0.0, 1.0));
    let fx = clamped.x * (canvas_width - 1) as f32;
    let fy = clamped.y * (canvas_height - 1) as f32;

    let x0 = (fx.floor() as u32).min(canvas_width - 1);
    let y0 = (fy.floor() as u32).min(canvas_height - 1);
    let x1 = x0.saturating_add(1).min(canvas_width - 1);
    let y1 = y0.saturating_add(1).min(canvas_height - 1);
    let frac_x = (fx.fract() * BILINEAR_ONE as f32).clamp(0.0, BILINEAR_ONE as f32) as u32;
    let frac_y = (fy.fract() * BILINEAR_ONE as f32).clamp(0.0, BILINEAR_ONE as f32) as u32;

    Ok(PreparedBilinearSample {
        offsets: [
            pixel_offset(canvas_width, canvas_height, x0, y0)?,
            pixel_offset(canvas_width, canvas_height, x1, y0)?,
            pixel_offset(canvas_width, canvas_height, x0, y1)?,
            pixel_offset(canvas_width, canvas_height, x1, y1)?,
        ],
        x_upper_weight: u8::try_from(frac_x).expect("bilinear x upper weight must fit in u8"),
        y_upper_weight: u8::try_from(frac_y).expect("bilinear y upper weight must fit in u8"),
        attenuation,
    })
}

#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
pub(super) fn prepare_area_sample_for_position(
    position: NormalizedPosition,
    edge_behavior: EdgeBehavior,
    radius_x: f32,
    radius_y: f32,
    canvas_width: u32,
    canvas_height: u32,
) -> PreparedAreaSample {
    let attenuation = attenuation_for_position(position, edge_behavior);
    let clamped = NormalizedPosition::new(position.x.clamp(0.0, 1.0), position.y.clamp(0.0, 1.0));
    let cx = clamped.x * (canvas_width - 1) as f32;
    let cy = clamped.y * (canvas_height - 1) as f32;
    let prepare_radius = |radius: f32| {
        if radius.is_finite() {
            radius.max(0.0).ceil() as u32
        } else {
            0
        }
    };

    PreparedAreaSample {
        center_x: (cx as u32).min(canvas_width - 1),
        center_y: (cy as u32).min(canvas_height - 1),
        radius_x: prepare_radius(radius_x),
        radius_y: prepare_radius(radius_y),
        canvas_width,
        canvas_height,
        attenuation,
    }
}

#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
pub(super) fn prepare_gaussian_sample_for_position(
    position: NormalizedPosition,
    edge_behavior: EdgeBehavior,
    radius: u32,
    canvas_width: u32,
    canvas_height: u32,
) -> PreparedGaussianSample {
    let attenuation = attenuation_for_position(position, edge_behavior);
    let clamped = NormalizedPosition::new(position.x.clamp(0.0, 1.0), position.y.clamp(0.0, 1.0));
    let cx = clamped.x * (canvas_width - 1) as f32;
    let cy = clamped.y * (canvas_height - 1) as f32;

    PreparedGaussianSample {
        center_x: (cx as u32).min(canvas_width - 1),
        center_y: (cy as u32).min(canvas_height - 1),
        radius,
        canvas_width,
        canvas_height,
        attenuation,
    }
}

#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub(super) fn prepare_gaussian_kernel(
    sigma: f32,
    radius: u32,
) -> Result<(Vec<u16>, u64, u32), SpatialPlanError> {
    if radius == 0 || !sigma.is_finite() || sigma <= f32::EPSILON {
        return Ok((vec![u16::MAX], u64::from(u16::MAX), 0));
    }

    let diameter = u64::from(radius)
        .checked_mul(2)
        .and_then(|value| value.checked_add(1))
        .ok_or(SpatialPlanError::GaussianKernelUnaddressable { radius })?;
    let sample_count = diameter
        .checked_mul(diameter)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(SpatialPlanError::GaussianKernelUnaddressable { radius })?;
    let mut weights = Vec::new();
    weights
        .try_reserve_exact(sample_count)
        .map_err(|_| SpatialPlanError::GaussianKernelAllocation { sample_count })?;
    let sigma = f64::from(sigma.max(f32::EPSILON));
    let denominator = 2.0 * sigma * sigma;
    let mut weight_sum = 0_u64;

    let kernel_radius = i64::from(radius);
    for dy in -kernel_radius..=kernel_radius {
        for dx in -kernel_radius..=kernel_radius {
            let dx = i128::from(dx);
            let dy = i128::from(dy);
            let distance_squared = (dx * dx + dy * dy) as f64;
            let weight = (-distance_squared / denominator).exp();
            let fixed = (weight * f64::from(u16::MAX))
                .round()
                .clamp(1.0, f64::from(u16::MAX));
            let fixed = fixed as u16;
            weights.push(fixed);
            weight_sum = weight_sum.saturating_add(u64::from(fixed));
        }
    }

    Ok((weights, weight_sum.max(1), radius))
}

// ── Per-frame sampling (hot path) ──────────────────────────────────────────

pub(super) fn sample_prepared_canvas_pixels_into(
    canvas: &Canvas,
    samples: &PreparedZoneSamples,
    area_workspace: Option<&SummedAreaWorkspace>,
    colors: &mut Vec<[u8; 3]>,
    has_attenuation: bool,
) {
    let bytes = canvas.as_rgba_bytes();
    let Some(row_stride) = checked_row_stride(canvas.width()) else {
        colors.resize(samples.len(), [0, 0, 0]);
        return;
    };
    match samples {
        PreparedZoneSamples::Nearest(samples) => {
            sample_prepared_nearest_pixels_into(bytes, samples, colors, has_attenuation);
        }
        PreparedZoneSamples::Bilinear(samples) => {
            sample_prepared_bilinear_pixels_into(bytes, samples, colors, has_attenuation);
        }
        PreparedZoneSamples::Area(samples) => {
            let linear_lut = linear_to_srgb_lut();
            colors.resize(samples.len(), [0; 3]);
            for (color, sample) in colors.iter_mut().zip(samples) {
                let linear = match area_workspace {
                    Some(workspace) => workspace.sample(sample),
                    None => sample_area_direct_linear_rgb(bytes, row_stride, sample),
                };
                let adjusted = if has_attenuation {
                    attenuate_rgb(linear, sample.attenuation)
                } else {
                    linear
                };
                *color = encode_linear_rgb(adjusted, linear_lut);
            }
        }
        PreparedZoneSamples::Gaussian(samples) => {
            sample_prepared_gaussian_pixels_into(
                bytes,
                row_stride,
                samples,
                colors,
                has_attenuation,
            );
        }
    }
}

pub(super) fn sample_positions_into_buffer(
    canvas: &Canvas,
    positions: &[NormalizedPosition],
    sampling_method: SamplingMethod,
    edge_behavior: EdgeBehavior,
    colors: &mut Vec<[u8; 3]>,
) {
    colors.clear();
    colors.reserve(positions.len());
    let bytes = canvas.as_rgba_bytes();
    let Some(row_stride) = checked_row_stride(canvas.width()) else {
        colors.resize(positions.len(), [0, 0, 0]);
        return;
    };

    for &pos in positions {
        colors.push(sample_srgb_rgb(
            canvas,
            bytes,
            row_stride,
            pos,
            sampling_method,
            edge_behavior,
        ));
    }
}

pub(super) fn sample_positions_for_mode_into_buffer(
    canvas: &Canvas,
    positions: &[NormalizedPosition],
    mode: &SamplingMode,
    edge_behavior: EdgeBehavior,
    area_workspace: Option<&SummedAreaWorkspace>,
    colors: &mut Vec<[u8; 3]>,
) {
    match mode {
        SamplingMode::AreaAverage { radius_x, radius_y } => {
            colors.clear();
            colors.reserve(positions.len());
            let workspace = area_workspace.expect("resized area sampling requires a workspace");
            let linear_lut = linear_to_srgb_lut();
            for &position in positions {
                let sample = prepare_area_sample_for_position(
                    position,
                    edge_behavior,
                    *radius_x,
                    *radius_y,
                    canvas.width(),
                    canvas.height(),
                );
                let linear = workspace.sample(&sample);
                colors.push(encode_linear_rgb(
                    attenuate_rgb(linear, sample.attenuation),
                    linear_lut,
                ));
            }
            return;
        }
        SamplingMode::Nearest | SamplingMode::Bilinear => {
            let method = match mode {
                SamplingMode::Nearest => SamplingMethod::Nearest,
                SamplingMode::Bilinear => SamplingMethod::Bilinear,
                SamplingMode::AreaAverage { .. } | SamplingMode::GaussianArea { .. } => {
                    unreachable!()
                }
            };
            sample_positions_into_buffer(canvas, positions, method, edge_behavior, colors);
            return;
        }
        SamplingMode::GaussianArea { .. } => {}
    }

    let SamplingMode::GaussianArea { sigma, radius } = mode else {
        unreachable!()
    };

    colors.clear();
    colors.reserve(positions.len());
    let bytes = canvas.as_rgba_bytes();
    let Some(row_stride) = checked_row_stride(canvas.width()) else {
        colors.resize(positions.len(), [0, 0, 0]);
        return;
    };
    let Ok((weights, weight_sum, effective_radius)) = prepare_gaussian_kernel(*sigma, *radius)
    else {
        colors.resize(positions.len(), [0, 0, 0]);
        return;
    };

    let srgb_lut = srgb_to_linear_lut();
    let linear_lut = linear_to_srgb_lut();
    for &position in positions {
        let sample = prepare_gaussian_sample_for_position(
            position,
            edge_behavior,
            effective_radius,
            canvas.width(),
            canvas.height(),
        );
        colors.push(encode_linear_rgb(
            attenuate_rgb(
                sample_gaussian_linear_rgb(
                    bytes, row_stride, &sample, &weights, weight_sum, srgb_lut,
                ),
                sample.attenuation,
            ),
            linear_lut,
        ));
    }
}

#[must_use]
pub(super) fn sample_srgb_rgb(
    canvas: &Canvas,
    bytes: &[u8],
    _row_stride: usize,
    position: NormalizedPosition,
    sampling_method: SamplingMethod,
    edge_behavior: EdgeBehavior,
) -> [u8; 3] {
    let linear = match sampling_method {
        SamplingMethod::Nearest => {
            let Ok(sample) =
                prepare_nearest_sample(position, edge_behavior, canvas.width(), canvas.height())
            else {
                return [0, 0, 0];
            };
            if sample.attenuation >= ATTENUATION_ONE {
                let off = sample.offset;
                return [bytes[off], bytes[off + 1], bytes[off + 2]];
            }
            attenuate_rgb(
                read_linear_rgb_at(bytes, sample.offset, srgb_to_linear_lut()),
                sample.attenuation,
            )
        }
        SamplingMethod::Bilinear => {
            let Ok(sample) = prepare_bilinear_sample_for_position(
                position,
                edge_behavior,
                canvas.width(),
                canvas.height(),
            ) else {
                return [0, 0, 0];
            };
            attenuate_rgb(
                sample_bilinear_linear_rgb(bytes, &sample, srgb_to_linear_lut()),
                sample.attenuation,
            )
        }
        SamplingMethod::Area { radius } => {
            let _ = radius;
            unreachable!("area sampling uses the summed-area workspace path")
        }
    };

    encode_linear_rgb(linear, linear_to_srgb_lut())
}

// ── Internal helpers ───────────────────────────────────────────────────────

#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the attenuation curve is clamped into the valid u16 range before narrowing"
)]
fn attenuation_for_position(position: NormalizedPosition, edge_behavior: EdgeBehavior) -> u16 {
    let EdgeBehavior::FadeToBlack { falloff } = edge_behavior else {
        return ATTENUATION_ONE;
    };

    let dx = if position.x < 0.0 {
        -position.x
    } else if position.x > 1.0 {
        position.x - 1.0
    } else {
        0.0
    };
    let dy = if position.y < 0.0 {
        -position.y
    } else if position.y > 1.0 {
        position.y - 1.0
    } else {
        0.0
    };

    let distance = (dx * dx + dy * dy).sqrt();
    if distance <= 0.0 {
        return ATTENUATION_ONE;
    }

    ((-distance * falloff).exp().clamp(0.0, 1.0) * f32::from(ATTENUATION_ONE)).round() as u16
}

#[allow(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn nearest_pixel_offset(
    position: NormalizedPosition,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<usize, SpatialPlanError> {
    let x = (position.x * (canvas_width - 1) as f32).round() as u32;
    let y = (position.y * (canvas_height - 1) as f32).round() as u32;
    pixel_offset(
        canvas_width,
        canvas_height,
        x.min(canvas_width - 1),
        y.min(canvas_height - 1),
    )
}

fn pixel_offset(
    canvas_width: u32,
    canvas_height: u32,
    x: u32,
    y: u32,
) -> Result<usize, SpatialPlanError> {
    let error = || SpatialPlanError::CanvasByteLengthOverflow {
        width: canvas_width,
        height: canvas_height,
    };
    let byte_len =
        hypercolor_types::canvas::SurfaceDescriptor::rgba8888(canvas_width, canvas_height)
            .checked_byte_len()
            .ok_or_else(error)?;
    let bytes_per_pixel = u64::try_from(BYTES_PER_PIXEL).map_err(|_| error())?;
    let offset = u64::from(y)
        .checked_mul(u64::from(canvas_width))
        .and_then(|row| row.checked_add(u64::from(x)))
        .and_then(|pixel| pixel.checked_mul(bytes_per_pixel))
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or_else(error)?;
    if x >= canvas_width
        || y >= canvas_height
        || offset
            .checked_add(BYTES_PER_PIXEL)
            .is_none_or(|end| end > byte_len)
    {
        return Err(error());
    }
    Ok(offset)
}

fn checked_row_stride(canvas_width: u32) -> Option<usize> {
    usize::try_from(canvas_width)
        .ok()?
        .checked_mul(BYTES_PER_PIXEL)
}

#[must_use]
#[inline]
fn read_linear_rgb_at(bytes: &[u8], offset: usize, srgb_lut: &[u16; 256]) -> [u16; 3] {
    [
        srgb_lut[usize::from(bytes[offset])],
        srgb_lut[usize::from(bytes[offset + 1])],
        srgb_lut[usize::from(bytes[offset + 2])],
    ]
}

#[must_use]
fn sample_bilinear_linear_rgb(
    bytes: &[u8],
    sample: &PreparedBilinearSample,
    srgb_lut: &[u16; 256],
) -> [u16; 3] {
    let [top_left, top_right, bottom_left, bottom_right] = sample.offsets;
    let x_upper_weight = u32::from(sample.x_upper_weight);
    let x_lower_weight = BILINEAR_ONE - x_upper_weight;
    let y_upper_weight = u64::from(sample.y_upper_weight);
    let y_lower_weight = u64::from(BILINEAR_ONE) - y_upper_weight;

    [
        bilinear_channel(
            srgb_lut[usize::from(bytes[top_left])],
            srgb_lut[usize::from(bytes[top_right])],
            srgb_lut[usize::from(bytes[bottom_left])],
            srgb_lut[usize::from(bytes[bottom_right])],
            x_lower_weight,
            x_upper_weight,
            y_lower_weight,
            y_upper_weight,
        ),
        bilinear_channel(
            srgb_lut[usize::from(bytes[top_left + 1])],
            srgb_lut[usize::from(bytes[top_right + 1])],
            srgb_lut[usize::from(bytes[bottom_left + 1])],
            srgb_lut[usize::from(bytes[bottom_right + 1])],
            x_lower_weight,
            x_upper_weight,
            y_lower_weight,
            y_upper_weight,
        ),
        bilinear_channel(
            srgb_lut[usize::from(bytes[top_left + 2])],
            srgb_lut[usize::from(bytes[top_right + 2])],
            srgb_lut[usize::from(bytes[bottom_left + 2])],
            srgb_lut[usize::from(bytes[bottom_right + 2])],
            x_lower_weight,
            x_upper_weight,
            y_lower_weight,
            y_upper_weight,
        ),
    ]
}

#[must_use]
#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "bilinear interpolation stays within the 16-bit fixed-point color domain"
)]
fn bilinear_channel(
    top_left: u16,
    top_right: u16,
    bottom_left: u16,
    bottom_right: u16,
    x_lower_weight: u32,
    x_upper_weight: u32,
    y_lower_weight: u64,
    y_upper_weight: u64,
) -> u16 {
    let top = u32::from(top_left) * x_lower_weight + u32::from(top_right) * x_upper_weight;
    let bottom = u32::from(bottom_left) * x_lower_weight + u32::from(bottom_right) * x_upper_weight;
    ((u64::from(top) * y_lower_weight + u64::from(bottom) * y_upper_weight) >> BILINEAR_SHIFT)
        as u16
}

#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "gaussian sampling clamps coordinates and normalizes fixed-point weights before narrowing"
)]
fn sample_gaussian_linear_rgb(
    bytes: &[u8],
    row_stride: usize,
    sample: &PreparedGaussianSample,
    weights: &[u16],
    weight_sum: u64,
    srgb_lut: &[u16; 256],
) -> [u16; 3] {
    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let mut weight_index = 0usize;

    let radius = i64::from(sample.radius);
    let row_taps = usize::try_from(radius * 2 + 1).unwrap_or(0);
    let max_x = i64::from(sample.canvas_width - 1);
    let max_y = i64::from(sample.canvas_height - 1);
    let center_x = i64::from(sample.center_x);
    let center_y = i64::from(sample.center_y);
    for dy in -radius..=radius {
        let Some(row_offset) = usize::try_from((center_y + dy).clamp(0, max_y))
            .ok()
            .and_then(|y| y.checked_mul(row_stride))
        else {
            weight_index = weight_index.saturating_add(row_taps);
            continue;
        };
        for dx in -radius..=radius {
            let weight = u64::from(weights[weight_index]);
            weight_index += 1;
            let Some(offset) = usize::try_from((center_x + dx).clamp(0, max_x))
                .ok()
                .and_then(|x| x.checked_mul(BYTES_PER_PIXEL))
                .and_then(|col| row_offset.checked_add(col))
            else {
                continue;
            };
            sum_r += u64::from(srgb_lut[usize::from(bytes[offset])]) * weight;
            sum_g += u64::from(srgb_lut[usize::from(bytes[offset + 1])]) * weight;
            sum_b += u64::from(srgb_lut[usize::from(bytes[offset + 2])]) * weight;
        }
    }

    [
        (sum_r / weight_sum) as u16,
        (sum_g / weight_sum) as u16,
        (sum_b / weight_sum) as u16,
    ]
}

#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "attenuation math keeps channel values within the 0-65535 fixed-point range"
)]
fn attenuate_rgb(color: [u16; 3], attenuation: u16) -> [u16; 3] {
    if attenuation >= ATTENUATION_ONE {
        return color;
    }

    let attenuation = u32::from(attenuation);
    [
        ((u32::from(color[0]) * attenuation + 128) / u32::from(ATTENUATION_ONE)) as u16,
        ((u32::from(color[1]) * attenuation + 128) / u32::from(ATTENUATION_ONE)) as u16,
        ((u32::from(color[2]) * attenuation + 128) / u32::from(ATTENUATION_ONE)) as u16,
    ]
}

#[must_use]
#[inline]
fn encode_linear_rgb(color: [u16; 3], linear_lut: &[u8; 65_536]) -> [u8; 3] {
    [
        linear_lut[usize::from(color[0])],
        linear_lut[usize::from(color[1])],
        linear_lut[usize::from(color[2])],
    ]
}

fn sample_prepared_nearest_pixels_into(
    bytes: &[u8],
    samples: &[PreparedNearestSample],
    colors: &mut Vec<[u8; 3]>,
    has_attenuation: bool,
) {
    colors.resize(samples.len(), [0, 0, 0]);
    if has_attenuation {
        let srgb_lut = srgb_to_linear_lut();
        let linear_lut = linear_to_srgb_lut();
        for (color, sample) in colors.iter_mut().zip(samples) {
            *color = encode_linear_rgb(
                attenuate_rgb(
                    read_linear_rgb_at(bytes, sample.offset, srgb_lut),
                    sample.attenuation,
                ),
                linear_lut,
            );
        }
    } else {
        for (color, sample) in colors.iter_mut().zip(samples) {
            let off = sample.offset;
            *color = [bytes[off], bytes[off + 1], bytes[off + 2]];
        }
    }
}

fn sample_prepared_bilinear_pixels_into(
    bytes: &[u8],
    samples: &[PreparedBilinearSample],
    colors: &mut Vec<[u8; 3]>,
    has_attenuation: bool,
) {
    colors.resize(samples.len(), [0, 0, 0]);
    let srgb_lut = srgb_to_linear_lut();
    let linear_lut = linear_to_srgb_lut();
    if has_attenuation {
        for (color, sample) in colors.iter_mut().zip(samples) {
            *color = encode_linear_rgb(
                attenuate_rgb(
                    sample_bilinear_linear_rgb(bytes, sample, srgb_lut),
                    sample.attenuation,
                ),
                linear_lut,
            );
        }
    } else {
        for (color, sample) in colors.iter_mut().zip(samples) {
            *color = encode_linear_rgb(
                sample_bilinear_linear_rgb(bytes, sample, srgb_lut),
                linear_lut,
            );
        }
    }
}

fn sample_prepared_gaussian_pixels_into(
    bytes: &[u8],
    row_stride: usize,
    samples: &PreparedGaussianSamples,
    colors: &mut Vec<[u8; 3]>,
    has_attenuation: bool,
) {
    colors.resize(samples.samples.len(), [0, 0, 0]);
    let srgb_lut = srgb_to_linear_lut();
    let linear_lut = linear_to_srgb_lut();
    if has_attenuation {
        for (color, sample) in colors.iter_mut().zip(&samples.samples) {
            *color = encode_linear_rgb(
                attenuate_rgb(
                    sample_gaussian_linear_rgb(
                        bytes,
                        row_stride,
                        sample,
                        &samples.weights,
                        samples.weight_sum,
                        srgb_lut,
                    ),
                    sample.attenuation,
                ),
                linear_lut,
            );
        }
    } else {
        for (color, sample) in colors.iter_mut().zip(&samples.samples) {
            *color = encode_linear_rgb(
                sample_gaussian_linear_rgb(
                    bytes,
                    row_stride,
                    sample,
                    &samples.weights,
                    samples.weight_sum,
                    srgb_lut,
                ),
                linear_lut,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::lut::{linear_to_srgb_lut, srgb_to_linear_lut};

    #[test]
    fn srgb_linear_lut_round_trip_is_identity_for_all_bytes() {
        let srgb_lut = srgb_to_linear_lut();
        let linear_lut = linear_to_srgb_lut();
        for byte in 0..=u8::MAX {
            assert_eq!(linear_lut[usize::from(srgb_lut[usize::from(byte)])], byte);
        }
    }
}
