use crate::render_thread::sparkleflinger::gpu::submit;
use std::sync::Arc;

use crate::render_thread::producer_queue::{
    GpuTextureFrame, GpuTextureFrameLease, GpuTextureFrameOrigin,
};
use anyhow::{Context, Result};

use super::{
    GpuCompositorOutputSurface, GpuCompositorTexture, GpuImmutableSceneSnapshot,
    GpuProjectionSnapshot, GpuSparkleFlinger, texture_extent,
};
use crate::render_thread::render_zones::ZoneClassKey;

impl GpuSparkleFlinger {
    pub(crate) fn current_output_frame(&mut self) -> Result<Option<GpuTextureFrame>> {
        self.flush_pending_output_submission()?;
        Ok(self.output_for_snapshot())
    }

    /// Only a stabilization copy may consume this handle before submission.
    pub(crate) fn output_for_snapshot(&self) -> Option<GpuTextureFrame> {
        let surfaces = self.surfaces.as_ref()?;
        let texture = match self.current_output? {
            GpuCompositorOutputSurface::Front => &surfaces.front,
            GpuCompositorOutputSurface::Back => &surfaces.back,
        };
        Some(GpuTextureFrame {
            width: surfaces.width,
            height: surfaces.height,
            storage_id: texture.storage_id,
            content_generation: self.output_generation,
            origin: GpuTextureFrameOrigin::CompositorOutput,
            texture: texture.texture.clone(),
            view: texture.view.clone(),
            immutable_lease: None,
            native_screen_lease: None,
        })
    }

    /// The snapshot must be submitted before another composition can replace
    /// the output. Append it to the producing encoder when that frame is open.
    fn copy_snapshot(
        &mut self,
        source: &GpuTextureFrame,
        destination: &wgpu::Texture,
    ) -> Result<()> {
        let copy = |encoder: &mut wgpu::CommandEncoder| {
            encoder.copy_texture_to_texture(
                source.texture.as_image_copy(),
                destination.as_image_copy(),
                texture_extent(source.width, source.height),
            );
        };
        if let Some(encoder) = self
            .frame_in_flight
            .as_mut()
            .and_then(super::FrameInFlight::encoder_mut)
        {
            copy(encoder);
            return self.flush_pending_output_submission();
        }
        self.flush_pending_output_submission()?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SparkleFlinger snapshot"),
            });
        copy(&mut encoder);
        submit(&self.queue, Some(encoder.finish()));
        Ok(())
    }

    pub(crate) fn snapshot_projected_zone_frame(
        &mut self,
        key: ZoneClassKey,
        frame: GpuTextureFrame,
    ) -> Result<GpuTextureFrame> {
        debug_assert_eq!(frame.origin, GpuTextureFrameOrigin::CompositorOutput);
        let Some(snapshot) = self
            .projected_zone_snapshots
            .get_mut(&key)
            .and_then(Option::as_mut)
        else {
            self.flush_pending_output_submission()?;
            anyhow::bail!("projected zone GPU snapshot was not admitted before rendering");
        };
        if snapshot.width != frame.width || snapshot.height != frame.height {
            self.flush_pending_output_submission()?;
            anyhow::bail!("projected zone GPU snapshot dimensions do not match the rendered frame");
        }
        snapshot.content_generation = snapshot.content_generation.saturating_add(1);
        let retained = GpuTextureFrame {
            width: snapshot.width,
            height: snapshot.height,
            storage_id: snapshot.texture.storage_id,
            content_generation: snapshot.content_generation,
            origin: GpuTextureFrameOrigin::ProjectionSnapshot,
            texture: snapshot.texture.texture.clone(),
            view: snapshot.texture.view.clone(),
            immutable_lease: Some(Arc::clone(&snapshot.lease)),
            native_screen_lease: None,
        };
        self.copy_snapshot(&frame, &retained.texture)?;
        Ok(retained)
    }

    pub(crate) fn snapshot_current_output_frame(&mut self) -> Result<Option<GpuTextureFrame>> {
        let Some(frame) = self.output_for_snapshot() else {
            return Ok(None);
        };
        self.snapshot_scene_frame(frame).map(Some)
    }

    pub(crate) fn opaque_black_frame(&self) -> Option<GpuTextureFrame> {
        let texture = self.opaque_black_texture.as_ref()?;
        Some(GpuTextureFrame {
            width: 1,
            height: 1,
            storage_id: texture.storage_id,
            content_generation: 1,
            origin: GpuTextureFrameOrigin::ProducerTexture,
            texture: texture.texture.clone(),
            view: texture.view.clone(),
            immutable_lease: None,
            native_screen_lease: None,
        })
    }

    pub(crate) fn snapshot_scene_frame(
        &mut self,
        frame: GpuTextureFrame,
    ) -> Result<GpuTextureFrame> {
        if frame.origin == GpuTextureFrameOrigin::ImmutableSnapshot {
            return Ok(frame);
        }
        let Some(snapshot) = self.immutable_scene_snapshots.iter_mut().find(|snapshot| {
            snapshot.width == frame.width
                && snapshot.height == frame.height
                && Arc::strong_count(&snapshot.lease) == 1
        }) else {
            // Keep the composition and its cached uploads valid for a retry.
            self.flush_pending_output_submission()?;
            anyhow::bail!("all pre-admitted immutable GPU scene snapshots are still leased");
        };
        if snapshot.texture.storage_id == frame.storage_id {
            self.flush_pending_output_submission()?;
            anyhow::bail!("immutable GPU scene snapshot cannot alias its source texture");
        }
        snapshot.content_generation = snapshot.content_generation.saturating_add(1);
        let retained = GpuTextureFrame {
            width: snapshot.width,
            height: snapshot.height,
            storage_id: snapshot.texture.storage_id,
            content_generation: snapshot.content_generation,
            origin: GpuTextureFrameOrigin::ImmutableSnapshot,
            texture: snapshot.texture.texture.clone(),
            view: snapshot.texture.view.clone(),
            immutable_lease: Some(Arc::clone(&snapshot.lease)),
            native_screen_lease: None,
        };
        self.copy_snapshot(&frame, &retained.texture)?;
        Ok(retained)
    }

    pub(crate) fn restore_scene_frame(&mut self, frame: &GpuTextureFrame) -> Result<()> {
        self.flush_pending_output_submission()?;
        let surfaces = self
            .surfaces
            .as_mut()
            .filter(|surfaces| surfaces.width == frame.width && surfaces.height == frame.height)
            .context("retained GPU scene dimensions do not match admitted compositor surfaces")?;
        anyhow::ensure!(
            surfaces.front.storage_id != frame.storage_id,
            "retained GPU scene cannot alias its restore destination"
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SparkleFlinger retained scene restore"),
            });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &frame.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &surfaces.front.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            texture_extent(frame.width, frame.height),
        );
        let _ = submit(&self.queue, Some(encoder.finish()));
        surfaces.front_contents = None;
        surfaces.back_contents = None;
        self.current_output = Some(GpuCompositorOutputSurface::Front);
        self.output_generation = self.output_generation.saturating_add(1);
        self.cached_composition_key = None;
        self.cached_readback_surface = None;
        self.invalidate_output_sample();
        Ok(())
    }
}

impl GpuProjectionSnapshot {
    pub(in crate::render_thread::sparkleflinger::gpu) fn try_new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let texture = GpuCompositorTexture::try_new(
            device,
            width,
            height,
            "SparkleFlinger Projected Group Snapshot",
        )?;
        Ok(Self {
            width,
            height,
            texture,
            content_generation: 0,
            lease: Arc::new(GpuTextureFrameLease),
        })
    }
}

impl GpuImmutableSceneSnapshot {
    pub(in crate::render_thread::sparkleflinger::gpu) fn try_new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let texture = GpuCompositorTexture::try_new(
            device,
            width,
            height,
            "SparkleFlinger Immutable Scene Snapshot",
        )?;
        Ok(Self {
            width,
            height,
            texture,
            content_generation: 0,
            lease: Arc::new(GpuTextureFrameLease),
        })
    }
}
