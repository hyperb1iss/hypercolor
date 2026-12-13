//! One asynchronous transfer of a completed native reduction for all pixel
//! consumers. Its latch is independent of scene previews and LED sampling.

use std::sync::Arc;

use anyhow::{Result, ensure};
use hypercolor_core::input::screen::consumer::ScreenBranchPublication;
use hypercolor_core::input::screen::planner::ResolvedScreenPublicationDescriptor;

use super::{GpuSparkleFlinger, GpuTextureFrame, NativeScreenCopyOutcome, SamplingReadbackLatch};

pub(super) struct ScreenInput {
    latch: SamplingReadbackLatch,
    pending: Option<Arc<ScreenBranchPublication>>,
    ready: Option<Arc<ScreenBranchPublication>>,
}

impl ScreenInput {
    fn matches(&self, current: &ScreenBranchPublication) -> bool {
        self.pending
            .as_ref()
            .or(self.ready.as_ref())
            .is_some_and(|source| {
                source.descriptor_identity() == current.descriptor_identity()
                    && source.plan_generation() == current.plan_generation()
                    && source.source_epoch() == current.source_epoch()
            })
    }

    fn poll(&mut self, device: &wgpu::Device, descriptor: &ResolvedScreenPublicationDescriptor) {
        self.latch.resolve(device);
        if !self.latch.is_pending()
            && let Some(source) = self.pending.take()
            && let Some(surface) = self.latch.take_surface()
        {
            self.ready = source
                .with_reduced_surface(descriptor, surface)
                .map(Arc::new);
        }
    }
}

impl GpuSparkleFlinger {
    pub(crate) fn screen_pixels(
        &mut self,
        publication: &Arc<ScreenBranchPublication>,
        descriptor: &ResolvedScreenPublicationDescriptor,
        passthrough: Option<&GpuTextureFrame>,
    ) -> Result<Option<Arc<ScreenBranchPublication>>> {
        let extent = descriptor.geometry().output_extent();
        if !self
            .screen_input
            .as_ref()
            .is_some_and(|input| input.matches(publication))
        {
            self.screen_input = Some(ScreenInput {
                latch: SamplingReadbackLatch::for_screen_input(
                    &self.device,
                    self.max_buffer_size,
                    extent.width(),
                    extent.height(),
                )?,
                pending: None,
                ready: None,
            });
        }
        let input = self
            .screen_input
            .as_mut()
            .expect("screen input has been prepared");
        input.poll(&self.device, descriptor);
        // A static desktop can stop delivering new frames. The hub owns
        // invalidation, so keep the last good frame with its original age.
        let ready = input.ready.clone();
        if input.pending.is_some()
            || ready
                .as_ref()
                .is_some_and(|frame| frame.branch_sequence() == publication.branch_sequence())
        {
            return Ok(ready);
        }

        // A passthrough scene already imported the same publication for GPU
        // composition. Active zones instead need the platform bridge here.
        let imported;
        let frame = if let Some(frame) = passthrough {
            frame
        } else {
            imported = self.copy_screen_publication(publication);
            match &imported {
                NativeScreenCopyOutcome::Copied(frame) => frame,
                NativeScreenCopyOutcome::Deferred(error)
                | NativeScreenCopyOutcome::Failed(error) => {
                    tracing::debug!(%error, "screen effect input not ready");
                    return Ok(ready);
                }
                NativeScreenCopyOutcome::Invalidated(error)
                | NativeScreenCopyOutcome::Unavailable(error) => {
                    anyhow::bail!("native screen input invalidated: {error}");
                }
                NativeScreenCopyOutcome::Ignored => return Ok(None),
            }
        };
        ensure!(
            (frame.width, frame.height) == (extent.width(), extent.height())
                && frame.texture.format() == wgpu::TextureFormat::Rgba8Unorm
                && frame
                    .texture
                    .usage()
                    .contains(wgpu::TextureUsages::COPY_SRC),
            "expected a copyable RGBA8 screen reduction at the exact output extent"
        );
        let Some(input) = self.screen_input.as_mut() else {
            // Native execution was rebuilt during import.
            return Ok(None);
        };
        let encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SparkleFlinger screen effect pixels"),
            });
        let submission = input.latch.stage_texture(
            &self.queue,
            encoder,
            &frame.texture,
            publication.branch_sequence().get(),
        );
        input.pending = Some(Arc::clone(publication));
        if let Some(lease) = frame.native_screen_lease.clone() {
            self.retire_native_screen_leases(submission, vec![lease]);
        }
        Ok(ready)
    }

    pub(crate) fn discard_screen_input(&mut self) {
        self.screen_input = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::gpu_test_compositor;
    use super::SamplingReadbackLatch;

    #[test]
    fn screen_input_maps_padded_rows_independently_of_the_scene() {
        let Some(gpu) = gpu_test_compositor() else {
            return;
        };
        let mut latch =
            SamplingReadbackLatch::for_screen_input(&gpu.device, gpu.max_buffer_size, 3, 2)
                .expect("small reduced surface");
        let extent = wgpu::Extent3d {
            width: 3,
            height: 2,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reduced screen input"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for generation in 1_u8..=4 {
            let expected = [[generation; 12], [255 - generation; 12]].concat();
            gpu.queue.write_texture(
                texture.as_image_copy(),
                &expected,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(12),
                    rows_per_image: Some(2),
                },
                extent,
            );
            let encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let submission =
                latch.stage_texture(&gpu.queue, encoder, &texture, u64::from(generation));
            assert!(latch.is_pending());
            assert!(!gpu.sampling_latch.is_pending());
            assert!(latch.take_surface().is_none());
            gpu.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: None,
                })
                .expect("test transfer completes");
            latch.resolve(&gpu.device);
            assert_eq!(
                latch.take_surface().expect("reduced pixels").rgba_bytes(),
                expected
            );
            assert!(!latch.is_pending());
        }
    }
}
