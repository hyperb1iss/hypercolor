use hypercolor_core::blend_math::apply_layer_adjust_rgba_pixels_in_place;
use hypercolor_core::spatial::{FrameEdge, LayerPlacement};
use hypercolor_types::canvas::{BYTES_PER_PIXEL, Canvas, Rgba, SurfaceDescriptor};
use hypercolor_types::viewport::FitMode;

use super::{CompositionAdjust, CompositionTransform};

/// The smallest scale a layer's transform draws at, as a fraction of the
/// target. The compose shader holds the same number.
const MINIMUM_SCALE: f32 = 0.01;

#[cfg(test)]
thread_local! {
    static LAYER_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many layers this thread has drawn through a transform or an
/// adjustment.
#[cfg(test)]
pub(crate) fn layer_draws_for_test() -> usize {
    LAYER_DRAWS.with(std::cell::Cell::get)
}

pub(super) fn process_layer_canvas(
    source: Canvas,
    target_width: u32,
    target_height: u32,
    transform: Option<CompositionTransform>,
    adjust: Option<CompositionAdjust>,
) -> Canvas {
    #[cfg(test)]
    LAYER_DRAWS.with(|draws| draws.set(draws.get().saturating_add(1)));
    let transform_required =
        transform.is_some() || source.width() != target_width || source.height() != target_height;
    let mut canvas = if transform_required {
        sample_transformed_layer(
            &source,
            target_width,
            target_height,
            transform.unwrap_or_default(),
        )
    } else {
        source
    };

    if let Some(adjust) = adjust {
        apply_layer_adjust_rgba_pixels_in_place(
            canvas.as_rgba_bytes_mut(),
            &adjust.to_layer_adjust(),
        );
    }

    canvas
}

/// Sample and blend one clipped row at a time. Untouched pixels outside
/// the frame bounds need neither a transparent backing canvas nor a blend.
pub(super) fn compose_placed_rows(
    source: &Canvas,
    target: &mut Canvas,
    placement: &LayerPlacement,
    opaque_frame: bool,
    adjust: Option<CompositionAdjust>,
    mut blend: impl FnMut(&mut [u8], &[u8]),
) {
    let (target_width, target_height) = (target.width(), target.height());
    let (columns, rows) = match placement.edge {
        FrameEdge::Extend => (0..target_width, 0..target_height),
        FrameEdge::Clip => {
            let Some([left, top, right, bottom]) = placement.frame_bounds() else {
                return;
            };
            (
                pixel_span(left, right, target_width),
                pixel_span(top, bottom, target_height),
            )
        }
    };
    if columns.is_empty() || rows.is_empty() {
        return;
    }

    let adjust = adjust.map(CompositionAdjust::to_layer_adjust);
    let mut row = vec![[0_u8; BYTES_PER_PIXEL]; columns.len()];
    let target_stride = target_width as usize * BYTES_PER_PIXEL;
    let pixels = target.as_rgba_bytes_mut();
    for y in rows {
        for (pixel, x) in row.iter_mut().zip(columns.clone()) {
            let point = [x as f32 + 0.5, y as f32 + 0.5];
            *pixel = if let Some([sx, sy]) = placement.source_texel(point) {
                let color =
                    source.get_pixel(sx.min(source.width() - 1), sy.min(source.height() - 1));
                [
                    color.r,
                    color.g,
                    color.b,
                    if opaque_frame { 255 } else { color.a },
                ]
            } else if opaque_frame && placement.covers(point) {
                // Replace covers its frame with black where the source does not reach.
                [0, 0, 0, 255]
            } else {
                [0; BYTES_PER_PIXEL]
            };
        }
        if let Some(adjust) = &adjust {
            apply_layer_adjust_rgba_pixels_in_place(row.as_flattened_mut(), adjust);
        }
        let start = y as usize * target_stride + columns.start as usize * BYTES_PER_PIXEL;
        let source_row = row.as_flattened();
        blend(&mut pixels[start..start + source_row.len()], source_row);
    }
}

/// The pixels of an axis `extent` long whose centres can fall between `low`
/// and `high`, with one pixel of slack either side.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the bounds are clamped to the canvas before they become indices"
)]
fn pixel_span(low: f32, high: f32, extent: u32) -> std::ops::Range<u32> {
    let limit = extent as f32;
    let start = (low.floor() - 1.0).clamp(0.0, limit) as u32;
    let end = (high.ceil() + 1.0).clamp(0.0, limit) as u32;
    start..end.max(start)
}

fn sample_transformed_layer(
    source: &Canvas,
    target_width: u32,
    target_height: u32,
    transform: CompositionTransform,
) -> Canvas {
    if source.width() == 0 || source.height() == 0 || target_width == 0 || target_height == 0 {
        return Canvas::new(target_width, target_height);
    }

    let len = SurfaceDescriptor::rgba8888(target_width, target_height)
        .try_non_empty_byte_len()
        .expect("target canvas dimensions must fit available memory");
    let mut pixels = vec![0; len];
    let sampler = LayerSampler::new(source.width(), source.height(), target_width, target_height);
    let prepared = sampler.prepare(transform);
    if transform.rotation == 0.0 {
        prepared.sample_axis_aligned(source, &mut pixels, target_width, target_height);
    } else {
        prepared.sample_general(source, &mut pixels, target_width, target_height);
    }
    Canvas::from_vec(pixels, target_width, target_height)
}

#[derive(Debug, Clone, Copy)]
struct LayerSampler {
    source_width: f32,
    source_height: f32,
    target_width: f32,
    target_height: f32,
}

impl LayerSampler {
    fn new(source_width: u32, source_height: u32, target_width: u32, target_height: u32) -> Self {
        Self {
            source_width: source_width as f32,
            source_height: source_height as f32,
            target_width: target_width as f32,
            target_height: target_height as f32,
        }
    }

    fn prepare(self, transform: CompositionTransform) -> PreparedLayerSampler {
        let scale_x = transform.scale[0].max(MINIMUM_SCALE);
        let scale_y = transform.scale[1].max(MINIMUM_SCALE);
        let (sin, cos) = transform.rotation.sin_cos();
        let step_x = (cos / scale_x, -sin / scale_y);
        let step_y = (sin / scale_x, cos / scale_y);
        let dx = 0.5 - transform.anchor.x * self.target_width;
        let dy = 0.5 - transform.anchor.y * self.target_height;

        PreparedLayerSampler {
            sampler: self,
            transform,
            geometry: self.fit_geometry(transform.fit),
            origin: (
                cos.mul_add(dx, sin * dy) / scale_x,
                (-sin).mul_add(dx, cos * dy) / scale_y,
            ),
            step_x,
            step_y,
            repeat_anchor: (
                transform.anchor.x * self.target_width,
                transform.anchor.y * self.target_height,
            ),
        }
    }

    fn fit_geometry(self, fit: FitMode) -> FitGeometry {
        match fit {
            FitMode::Stretch | FitMode::Tile | FitMode::Mirror => FitGeometry {
                draw_width: self.target_width,
                draw_height: self.target_height,
                crop_x: 0.0,
                crop_y: 0.0,
                crop_width: self.source_width,
                crop_height: self.source_height,
            },
            FitMode::Contain => {
                let source_aspect = self.source_width / self.source_height;
                let target_aspect = self.target_width / self.target_height;
                let (draw_width, draw_height) = if target_aspect > source_aspect {
                    (self.target_height * source_aspect, self.target_height)
                } else {
                    (self.target_width, self.target_width / source_aspect)
                };
                FitGeometry {
                    draw_width,
                    draw_height,
                    crop_x: 0.0,
                    crop_y: 0.0,
                    crop_width: self.source_width,
                    crop_height: self.source_height,
                }
            }
            FitMode::Cover => {
                let source_aspect = self.source_width / self.source_height;
                let target_aspect = self.target_width / self.target_height;
                let (crop_x, crop_y, crop_width, crop_height) = if target_aspect > source_aspect {
                    let crop_height = self.source_width / target_aspect;
                    (
                        0.0,
                        (self.source_height - crop_height) * 0.5,
                        self.source_width,
                        crop_height,
                    )
                } else {
                    let crop_width = self.source_height * target_aspect;
                    (
                        (self.source_width - crop_width) * 0.5,
                        0.0,
                        crop_width,
                        self.source_height,
                    )
                };
                FitGeometry {
                    draw_width: self.target_width,
                    draw_height: self.target_height,
                    crop_x,
                    crop_y,
                    crop_width,
                    crop_height,
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PreparedLayerSampler {
    sampler: LayerSampler,
    transform: CompositionTransform,
    geometry: FitGeometry,
    origin: (f32, f32),
    step_x: (f32, f32),
    step_y: (f32, f32),
    repeat_anchor: (f32, f32),
}

impl PreparedLayerSampler {
    fn sample_axis_aligned(self, source: &Canvas, pixels: &mut [u8], width: u32, height: u32) {
        let fit = self.transform.fit;
        // The axes are independent. A zero on the unused axis samples the
        // center of the drawn image and always passes the bounds check.
        // Keep the same incremental x positions as the rotated scanline. Computing
        // x * step instead changes which texel wins at half-pixel boundaries.
        let mut local_x = self.row_origin(0).0;
        let columns: Vec<u32> = (0..width)
            .map(|_| {
                let column = match fit {
                    FitMode::Tile | FitMode::Mirror => {
                        repeated_axis(self.repeat_anchor.0 + local_x, source.width(), fit)
                    }
                    FitMode::Contain | FitMode::Cover | FitMode::Stretch => self
                        .source_normalized_for(local_x, 0.0)
                        .map(|(nx, _)| nearest_axis(nx, source.width())),
                };
                local_x += self.step_x.0;
                // An out-of-range column leaves the target transparent.
                column.unwrap_or(source.width())
            })
            .collect();
        let source_pixels = source.as_rgba_bytes().as_chunks::<BYTES_PER_PIXEL>().0;
        let source_width = source.width() as usize;
        let rows = pixels
            .as_chunks_mut::<BYTES_PER_PIXEL>()
            .0
            .chunks_exact_mut(width as usize);
        for (y, row) in (0..height).zip(rows) {
            let local_y = self.row_origin(y).1;
            let source_y = match fit {
                FitMode::Tile | FitMode::Mirror => {
                    repeated_axis(self.repeat_anchor.1 + local_y, source.height(), fit)
                }
                FitMode::Contain | FitMode::Cover | FitMode::Stretch => self
                    .source_normalized_for(0.0, local_y)
                    .map(|(_, ny)| nearest_axis(ny, source.height())),
            };
            let Some(source_y) = source_y else {
                continue;
            };
            let start = source_y as usize * source_width;
            let source_row = &source_pixels[start..start + source_width];
            for (pixel, &x) in row.iter_mut().zip(&columns) {
                if let Some(sample) = source_row.get(x as usize) {
                    *pixel = *sample;
                }
            }
        }
    }

    fn sample_general(self, source: &Canvas, pixels: &mut [u8], width: u32, height: u32) {
        let stride = width as usize * BYTES_PER_PIXEL;
        for (y, row) in (0..height).zip(pixels.chunks_exact_mut(stride)) {
            let (mut local_x, mut local_y) = self.row_origin(y);
            for pixel in row.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
                let color = match self.transform.fit {
                    FitMode::Tile | FitMode::Mirror => {
                        self.sample_repeated(source, local_x, local_y)
                    }
                    FitMode::Contain | FitMode::Cover | FitMode::Stretch => self
                        .source_normalized_for(local_x, local_y)
                        .map_or(Rgba::TRANSPARENT, |(nx, ny)| source.sample_nearest(nx, ny)),
                };
                *pixel = [color.r, color.g, color.b, color.a];
                local_x += self.step_x.0;
                local_y += self.step_x.1;
            }
        }
    }

    fn row_origin(self, y: u32) -> (f32, f32) {
        let y = y as f32;
        (
            self.step_y.0.mul_add(y, self.origin.0),
            self.step_y.1.mul_add(y, self.origin.1),
        )
    }

    fn source_normalized_for(self, local_x: f32, local_y: f32) -> Option<(f32, f32)> {
        if !local_x.is_finite() || !local_y.is_finite() {
            return None;
        }
        let u = local_x / self.geometry.draw_width + 0.5;
        let v = local_y / self.geometry.draw_height + 0.5;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }

        let source_x = self.geometry.crop_x + u.mul_add(self.geometry.crop_width, -0.5);
        let source_y = self.geometry.crop_y + v.mul_add(self.geometry.crop_height, -0.5);
        Some((
            normalize_source_axis(source_x, self.sampler.source_width),
            normalize_source_axis(source_y, self.sampler.source_height),
        ))
    }

    fn sample_repeated(self, source: &Canvas, local_x: f32, local_y: f32) -> Rgba {
        if !local_x.is_finite() || !local_y.is_finite() {
            return Rgba::TRANSPARENT;
        }
        let source_x = repeated_axis(
            self.repeat_anchor.0 + local_x,
            source.width(),
            self.transform.fit,
        );
        let source_y = repeated_axis(
            self.repeat_anchor.1 + local_y,
            source.height(),
            self.transform.fit,
        );
        source_x
            .zip(source_y)
            .map_or(Rgba::TRANSPARENT, |(sx, sy)| source.get_pixel(sx, sy))
    }
}

#[derive(Debug, Clone, Copy)]
struct FitGeometry {
    draw_width: f32,
    draw_height: f32,
    crop_x: f32,
    crop_y: f32,
    crop_width: f32,
    crop_height: f32,
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "match Canvas::sample_nearest for a nonempty source axis"
)]
fn nearest_axis(normalized: f32, extent: u32) -> u32 {
    let last = extent - 1;
    ((normalized * last as f32).round() as u32).min(last)
}

fn normalize_source_axis(value: f32, extent: f32) -> f32 {
    if extent <= 1.0 {
        0.0
    } else {
        (value / (extent - 1.0)).clamp(0.0, 1.0)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "bounded canvas coordinates are reduced into a valid repeated pixel index"
)]
fn repeated_axis(value: f32, extent: u32, fit: FitMode) -> Option<u32> {
    if extent == 0 || !value.is_finite() {
        return None;
    }
    let index = value.floor() as i64;
    let extent_i = i64::from(extent);
    if fit != FitMode::Mirror || extent == 1 {
        return u32::try_from(index.rem_euclid(extent_i)).ok();
    }

    let period = extent_i.saturating_mul(2);
    let phase = index.rem_euclid(period);
    let mirrored = if phase < extent_i {
        phase
    } else {
        period.saturating_sub(1).saturating_sub(phase)
    };
    u32::try_from(mirrored).ok()
}

#[cfg(test)]
mod tests {
    use hypercolor_types::spatial::NormalizedPosition;

    use super::{
        BYTES_PER_PIXEL, Canvas, CompositionTransform, FitMode, LayerSampler,
        sample_transformed_layer,
    };

    #[test]
    fn axis_aligned_sampling_matches_the_general_scanline_byte_for_byte() {
        for (sw, sh, width, height) in [
            (1, 1, 7, 5),
            (1, 13, 12, 7),
            (17, 1, 9, 16),
            (5, 7, 1, 1),
            (97, 53, 640, 41),
            (641, 61, 33, 29),
        ] {
            let mut source = Canvas::new(sw, sh);
            let pixels = source
                .as_rgba_bytes_mut()
                .as_chunks_mut::<BYTES_PER_PIXEL>()
                .0;
            for (i, pixel) in (0_u32..).zip(pixels) {
                *pixel = i.wrapping_mul(0x9e37_79b1).to_le_bytes();
            }
            for fit in [
                FitMode::Contain,
                FitMode::Cover,
                FitMode::Stretch,
                FitMode::Tile,
                FitMode::Mirror,
            ] {
                for (x, y, scale) in [
                    (0.5, 0.5, [1.0, 1.0]),
                    (0.35, 0.75, [1.3, 0.7]),
                    (0.0, 1.0, [0.0, -0.5]),
                    (-0.1, 1.2, [3.5, 2.75]),
                    (f32::INFINITY, 0.0, [f32::NAN, f32::INFINITY]),
                ] {
                    let transform = CompositionTransform {
                        anchor: NormalizedPosition::new(x, y),
                        scale,
                        rotation: -0.0,
                        fit,
                    };
                    let actual = sample_transformed_layer(&source, width, height, transform);
                    let mut expected = vec![0; actual.as_rgba_bytes().len()];
                    LayerSampler::new(sw, sh, width, height)
                        .prepare(transform)
                        .sample_general(&source, &mut expected, width, height);
                    let mismatch = actual
                        .as_rgba_bytes()
                        .iter()
                        .zip(&expected)
                        .position(|(a, b)| a != b);
                    assert_eq!(
                        mismatch, None,
                        "{sw}x{sh} to {width}x{height} {transform:?}"
                    );
                }
            }
        }
    }
}
