//! Feed device-reduced bytes into the same branch scheduler and materializers
//! as CPU capture. The source grid remains the CPU planner's exact grid.

use std::time::Instant;

use hypercolor_linux_gpu_interop::reduction::{
    ReductionBatch, ReductionError as GpuError, SamplingGrid, SamplingSpan, SdrCalibration,
};

use crate::input::screen::sampling::{CpuAxisInterpolation, CpuStorageAxis, CpuStorageSpan};
use crate::input::screen::{
    CaptureColorimetry, CapturePixelFormat, CpuPublicationFanoutError, LedToneMapCalibration,
    PreparedCpuPublicationFanout, PreparedCpuReductionBatch, ResolvedScreenColorTransform,
    ScreenPublicationHealth, ScreenPublicationHub, ScreenReductionFilter,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum ReductionError {
    #[error(transparent)]
    Gpu(#[from] GpuError),
    #[error(transparent)]
    Publication(#[from] CpuPublicationFanoutError),
}

pub(super) struct PreparedWaylandReduction(ReductionBatch);

impl PreparedWaylandReduction {
    pub(super) fn quote(batch: &PreparedCpuReductionBatch) -> anyhow::Result<u64> {
        anyhow::ensure!(
            batch.source().colorimetry() == CaptureColorimetry::SRGB,
            "Wayland GPU reduction requires sRGB input"
        );
        let extents = (0..batch.len()).map(|index| {
            let descriptor = batch
                .descriptor(index)
                .expect("physical descriptor in batch");
            let extent = descriptor.reduction_extent();
            [extent.width(), extent.height()]
        });
        let source = batch.source().config().geometry().storage_extent();
        Ok(ReductionBatch::quote(
            [source.width(), source.height()],
            extents,
        )?)
    }

    pub(super) fn new(
        device: &wgpu::Device,
        batch: &PreparedCpuReductionBatch,
    ) -> anyhow::Result<Self> {
        let source = batch.source().config().geometry().storage_extent();
        for index in 0..batch.len() {
            let descriptor = batch
                .descriptor(index)
                .expect("physical descriptor in batch");
            let color = descriptor.color_pipeline();
            anyhow::ensure!(
                color.output() == CaptureColorimetry::SRGB
                    && matches!(
                        color.transform(),
                        ResolvedScreenColorTransform::LinearLightSdr
                            | ResolvedScreenColorTransform::PreserveEncodedSamples
                    ),
                "Wayland GPU reduction requires the SDR sRGB pipeline"
            );
        }
        let grids = (0..batch.len()).map(|index| {
            let descriptor = batch
                .descriptor(index)
                .expect("physical descriptor in batch");
            let sampling = batch.sampling(index);
            let extent = descriptor.reduction_extent();
            let filter = descriptor.reduction_filter();
            let calibration = descriptor
                .color_pipeline()
                .calibration()
                .filter(|value| *value != LedToneMapCalibration::DEFAULT)
                .and_then(|_| batch.prepared_tone_map(index))
                .map(|tone_map| {
                    let constants = tone_map.constants();
                    SdrCalibration {
                        source_to_target: constants.source_to_target,
                        source_luminance_and_exposure: constants.source_luminance_and_exposure,
                    }
                });
            SamplingGrid {
                columns: (0..extent.width()).map(move |x| match filter {
                    ScreenReductionFilter::Nearest => single(sampling.logical_x_nearest(x)),
                    ScreenReductionFilter::Bilinear => bilinear(sampling.logical_x_bilinear(x)),
                    ScreenReductionFilter::Area => area(sampling.logical_x_area(x)),
                }),
                rows: (0..extent.height()).map(move |y| match filter {
                    ScreenReductionFilter::Nearest => single(sampling.logical_y_nearest(y)),
                    ScreenReductionFilter::Bilinear => bilinear(sampling.logical_y_bilinear(y)),
                    ScreenReductionFilter::Area => area(sampling.logical_y_area(y)),
                }),
                transposed: sampling.logical_x_storage_axis() == CpuStorageAxis::Y,
                bgra: descriptor.target_pixel_format() == CapturePixelFormat::Bgra8,
                calibration,
            }
        });
        Ok(Self(ReductionBatch::new(
            device,
            [source.width(), source.height()],
            grids,
        )?))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn publish(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &wgpu::Texture,
        force_opaque: bool,
        fanout: &mut PreparedCpuPublicationFanout,
        hub: &ScreenPublicationHub,
        source_sequence: u64,
        captured_at: Instant,
    ) -> Result<u64, ReductionError> {
        let health = ScreenPublicationHealth::Healthy;
        if !fanout
            .publish_due(hub, None, Instant::now(), health)?
            .needs_source()
        {
            return Ok(0);
        }
        let planes = self
            .0
            .execute(device, queue, frame, force_opaque, |index| {
                fanout.physical_pending(index)
            })?;
        let mut readback_bytes = 0;
        for (index, pixels) in planes.iter() {
            readback_bytes += pixels.len() as u64;
            fanout.publish_prereduced_physical(
                hub,
                index,
                pixels,
                source_sequence,
                captured_at,
                Instant::now(),
                health,
            )?;
        }
        Ok(readback_bytes)
    }
}

fn single(pixel: u32) -> SamplingSpan {
    SamplingSpan {
        start: pixel,
        end: pixel + 1,
        first: 1.0,
        inner: 0.0,
        last: 0.0,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn bilinear(sample: CpuAxisInterpolation) -> SamplingSpan {
    if sample.lower() == sample.upper() {
        return single(sample.lower());
    }
    SamplingSpan {
        start: sample.lower(),
        end: sample.upper() + 1,
        first: (1.0 - sample.upper_weight()) as f32,
        inner: 0.0,
        last: sample.upper_weight() as f32,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn area(span: CpuStorageSpan) -> SamplingSpan {
    let start = span.start();
    let end = span.end();
    SamplingSpan {
        start,
        end,
        first: span.normalized_weight(start) as f32,
        inner: if end - start > 2 {
            span.normalized_weight(start + 1) as f32
        } else {
            0.0
        },
        last: span.normalized_weight(end - 1) as f32,
    }
}

#[cfg(test)]
mod tests;
