//! Transport-sized zone previews scaled from GPU zone frames.
//!
//! Each previewed zone owns one lane: a params uniform, a scale output, one
//! readback buffer, and a CPU surface pool, all at the preview size. A lane
//! carries at most one readback in flight and is polled without blocking;
//! its newest finished surface stays latched until a fresher one lands.
//!
//! Lanes keep their own params uniform rather than writing the shared
//! preview-scale ring, because the scene preview reuses a cached offset into
//! that ring across frames and extra writers would eventually overwrite it.

use std::sync::mpsc::{self, TryRecvError};

use anyhow::{Context, Result};
use hypercolor_types::canvas::{
    BYTES_PER_PIXEL, PublishedSurface, RenderSurfacePool, SurfaceDescriptor,
};
use hypercolor_types::scene::ZoneId;

use super::preview::encode_preview_scale_params;
use super::readback::copy_mapped_readback_buffer_into_surface;
use super::source::{
    CachedGpuSourceCopy, GpuDisplaySourceTexture, gpu_source_frame, prepare_display_source_texture,
};
use super::{
    COMPOSE_WORKGROUP_HEIGHT, COMPOSE_WORKGROUP_WIDTH, GpuCompositorPipeline, GpuSparkleFlinger,
    PREVIEW_SCALE_PARAM_BYTES, PendingUploadBuffers, ensure_readback_buffer_capacity,
    ensure_storage_buffer_capacity, try_create_gpu_resources,
};
use crate::render_thread::producer_queue::{
    GpuTextureFrameOrigin, NativeScreenTextureLease, ProducerFrame,
};

const ZONE_PREVIEW_BIND_GROUP_CACHE_CAP: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZonePreviewContentKey {
    source: CachedGpuSourceCopy,
    width: u32,
    height: u32,
}

pub(super) struct GpuZonePreviewLane {
    width: u32,
    height: u32,
    bytes_per_row: u32,
    used_bytes: u64,
    params: wgpu::Buffer,
    written_params: Option<[u8; PREVIEW_SCALE_PARAM_BYTES]>,
    output: wgpu::Buffer,
    readback: wgpu::Buffer,
    surfaces: RenderSurfacePool,
    source: Option<GpuDisplaySourceTexture>,
    source_retry: Option<super::admission::AdmissionRetry<(u32, u32)>>,
    bind_groups: Vec<CachedZonePreviewBindGroup>,
    pending: Option<PendingZonePreviewMap>,
    latest: Option<PublishedSurface>,
    latest_content: Option<ZonePreviewContentKey>,
    #[cfg(test)]
    last_readback_bytes: u64,
}

struct CachedZonePreviewBindGroup {
    source_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct PendingZonePreviewMap {
    content: ZonePreviewContentKey,
    receiver: mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
}

#[derive(Default)]
struct ZonePreviewBatch {
    encoder: Option<wgpu::CommandEncoder>,
    native_screen_leases: Vec<NativeScreenTextureLease>,
    uploads: PendingUploadBuffers,
    staged: bool,
}

impl GpuSparkleFlinger {
    /// Submit every changed zone together. Flush any compositor source before
    /// encoding the first pass because a flush can release uniform ring slots.
    pub(crate) fn stage_zone_previews<'a>(
        &mut self,
        requests: impl Iterator<Item = (ZoneId, &'a ProducerFrame, u32, u32)> + Clone,
    ) {
        self.poll_zone_preview_maps();
        let from_output = |frame: &ProducerFrame| {
            matches!(frame, ProducerFrame::GpuTexture(texture)
                if texture.origin == GpuTextureFrameOrigin::CompositorOutput)
        };
        let mut output_ready = true;
        if self.frame_in_flight.is_some()
            && requests.clone().any(|(_, frame, _, _)| from_output(frame))
            && let Err(error) = self.flush_pending_output_submission()
        {
            tracing::debug!(%error, "GPU zone preview source submission failed");
            output_ready = false;
        }

        let mut batch = ZonePreviewBatch::default();
        for (zone_id, frame, width, height) in requests {
            if !output_ready && from_output(frame) {
                continue;
            }
            if let Err(error) = self.encode_zone_preview(&mut batch, zone_id, frame, width, height)
            {
                tracing::debug!(%error, %zone_id, "GPU zone preview staging failed");
            }
        }
        if batch.staged {
            let encoder = batch.encoder.expect("staged zone previews have an encoder");
            let index = super::submit(&self.queue, Some(encoder.finish()));
            self.retire_native_screen_leases(index, batch.native_screen_leases);
            self.release_retired_uniform_slots();
        }
    }

    fn encode_zone_preview(
        &mut self,
        batch: &mut ZonePreviewBatch,
        zone_id: ZoneId,
        frame: &ProducerFrame,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let Some(source) = gpu_source_frame(frame) else {
            return Ok(());
        };
        if width == 0 || height == 0 || source.width() == 0 || source.height() == 0 {
            return Ok(());
        }
        let content = ZonePreviewContentKey {
            source: source.cached_display_source_copy(),
            width,
            height,
        };
        self.finish_zone_preview_lane(zone_id)?;
        self.ensure_zone_preview_lane(zone_id, width, height)?;
        let admission_clock = self.admission_clock;
        let device = &self.device;
        let queue = &self.queue;
        let pipeline = &mut self.pipeline;
        let lane = self
            .zone_preview_lanes
            .get_mut(&zone_id)
            .context("GPU zone preview lane should exist after allocation")?;
        if lane.pending.is_some() || lane.latest_content == Some(content) {
            return Ok(());
        }
        let encoder = batch.encoder.get_or_insert_with(|| {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SparkleFlinger GPU zone previews"),
            })
        });
        #[cfg(test)]
        let mut source_upload_count = 0;
        let source_ready = prepare_display_source_texture(
            device,
            queue,
            pipeline,
            encoder,
            &mut lane.source,
            &mut lane.source_retry,
            admission_clock,
            &mut batch.uploads,
            frame,
            Some(&source),
            "SparkleFlinger Zone Preview Source",
            &mut batch.native_screen_leases,
            #[cfg(test)]
            &mut source_upload_count,
        )?;
        if !source_ready {
            // The source texture is waiting out a failed admission.
            return Ok(());
        }
        let source_view = if source.needs_display_source_copy() {
            lane.source
                .as_ref()
                .map(|copied| copied.texture.view.clone())
                .context("GPU zone preview source copy should exist after preparation")?
        } else {
            if let Some(lease) = source.native_screen_lease() {
                batch.native_screen_leases.push(lease);
            }
            source.view().clone()
        };
        // A native screen texture must not outlive its lease inside a cached
        // bind group, so those frames bind afresh every time.
        let cacheable = source.native_screen_lease().is_none();
        let bind_group = lane.bind_group_for(device, pipeline, &source_view, cacheable);
        let params = encode_preview_scale_params(source.width(), source.height(), width, height);
        if lane.written_params != Some(params) {
            queue.write_buffer(&lane.params, 0, &params);
            lane.written_params = Some(params);
        }
        {
            pipeline.timings.compute(
                encoder,
                crate::render_thread::sparkleflinger::gpu::timing::GpuStage::PreviewScale,
                "SparkleFlinger GPU zone preview scale pass",
                |pass| {
                    pass.set_pipeline(&pipeline.preview_scale_pipeline);
                    pass.set_bind_group(0, &bind_group, &[0]);
                    pass.dispatch_workgroups(
                        width.div_ceil(COMPOSE_WORKGROUP_WIDTH),
                        height.div_ceil(COMPOSE_WORKGROUP_HEIGHT),
                        1,
                    );
                },
            );
        }
        encoder.copy_buffer_to_buffer(&lane.output, 0, &lane.readback, 0, lane.used_bytes);
        let (sender, receiver) = mpsc::channel();
        encoder.map_buffer_on_submit(
            &lane.readback,
            wgpu::MapMode::Read,
            ..lane.used_bytes,
            move |result| {
                let _ = sender.send(result);
            },
        );
        lane.pending = Some(PendingZonePreviewMap { content, receiver });
        batch.staged = true;
        #[cfg(test)]
        {
            self.zone_preview_stage_count = self.zone_preview_stage_count.saturating_add(1);
        }
        Ok(())
    }

    pub(crate) fn collect_zone_previews(
        &mut self,
        zones: impl Iterator<Item = ZoneId>,
    ) -> Vec<(ZoneId, PublishedSurface)> {
        self.poll_zone_preview_maps();
        zones
            .filter_map(|zone_id| {
                if let Err(error) = self.finish_zone_preview_lane(zone_id) {
                    tracing::debug!(%error, %zone_id, "GPU zone preview readback failed");
                }
                let surface = self.zone_preview_lanes.get(&zone_id)?.latest.clone()?;
                Some((zone_id, surface))
            })
            .collect()
    }

    /// One nonblocking device poll drives every lane's map callback.
    fn poll_zone_preview_maps(&mut self) {
        if self
            .zone_preview_lanes
            .values()
            .any(|lane| lane.pending.is_some())
            && let Err(error) = self.device.poll(wgpu::PollType::Poll)
        {
            tracing::debug!(%error, "GPU zone preview callback poll failed");
            // A failed poll leaves the affected buffers' map state unknown.
            self.zone_preview_lanes
                .retain(|_, lane| lane.pending.is_none());
        }
    }

    /// Drop every lane whose zone `keep` rejects. Dropping a lane's
    /// readback buffer cancels any map still in flight.
    pub(crate) fn retain_zone_previews(&mut self, mut keep: impl FnMut(ZoneId) -> bool) {
        self.zone_preview_lanes.retain(|zone_id, _| keep(*zone_id));
    }

    #[cfg(test)]
    pub(crate) fn zone_preview_lane_count(&self) -> usize {
        self.zone_preview_lanes.len()
    }

    #[cfg(test)]
    pub(crate) const fn zone_preview_stage_count(&self) -> usize {
        self.zone_preview_stage_count
    }

    fn ensure_zone_preview_lane(&mut self, zone_id: ZoneId, width: u32, height: u32) -> Result<()> {
        if self
            .zone_preview_lanes
            .get(&zone_id)
            .is_some_and(|lane| lane.width == width && lane.height == height)
        {
            return Ok(());
        }
        let mut lane = GpuZonePreviewLane::try_new(
            &self.device,
            self.max_buffer_size,
            self.max_storage_buffer_binding_size,
            width,
            height,
        )?;
        if let Some(mut previous) = self.zone_preview_lanes.remove(&zone_id) {
            // Keep publishing the old size until the new one lands.
            lane.latest = previous.latest.take();
        }
        self.zone_preview_lanes.insert(zone_id, lane);
        Ok(())
    }

    fn finish_zone_preview_lane(&mut self, zone_id: ZoneId) -> Result<()> {
        let Some(lane) = self.zone_preview_lanes.get_mut(&zone_id) else {
            return Ok(());
        };
        let Some(pending) = lane.pending.as_ref() else {
            return Ok(());
        };
        match pending.receiver.try_recv() {
            Ok(Ok(())) => {}
            Err(TryRecvError::Empty) => return Ok(()),
            Ok(Err(error)) => {
                self.zone_preview_lanes.remove(&zone_id);
                return Err(error).context("GPU zone preview buffer mapping failed");
            }
            Err(TryRecvError::Disconnected) => {
                self.zone_preview_lanes.remove(&zone_id);
                anyhow::bail!("GPU zone preview map channel closed before completion");
            }
        }
        let content = pending.content;
        lane.pending = None;
        let surface = copy_mapped_readback_buffer_into_surface(
            &lane.readback,
            lane.used_bytes,
            lane.width,
            lane.height,
            lane.bytes_per_row,
            &mut lane.surfaces,
            #[cfg(test)]
            &mut lane.last_readback_bytes,
        )?;
        super::record_gpu_readback(
            super::GpuReadbackKind::Preview,
            u64::from(lane.width) * u64::from(lane.height) * 4,
        );
        lane.latest = Some(surface);
        lane.latest_content = Some(content);
        Ok(())
    }
}

impl GpuZonePreviewLane {
    fn try_new(
        device: &wgpu::Device,
        max_buffer_size: u64,
        max_storage_buffer_binding_size: u64,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let used_bytes = ensure_readback_buffer_capacity(max_buffer_size, width, height, false)?;
        ensure_storage_buffer_capacity(max_storage_buffer_binding_size, width, height)?;
        let bytes_per_row = width
            .checked_mul(u32::try_from(BYTES_PER_PIXEL).context("pixel size should fit u32")?)
            .context("GPU zone preview row byte size overflowed")?;
        let surfaces = RenderSurfacePool::try_new(SurfaceDescriptor::rgba8888(width, height))
            .context("GPU zone preview CPU surface allocation failed")?;
        let (params, output, readback) = try_create_gpu_resources(
            device,
            "GPU zone preview resource allocation failed",
            || {
                let params = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("SparkleFlinger GPU zone preview params"),
                    size: PREVIEW_SCALE_PARAM_BYTES as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let output = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("SparkleFlinger GPU zone preview output"),
                    size: used_bytes,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("SparkleFlinger GPU zone preview readback"),
                    size: used_bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (params, output, readback)
            },
        )?;
        Ok(Self {
            width,
            height,
            bytes_per_row,
            used_bytes,
            params,
            written_params: None,
            output,
            readback,
            surfaces,
            source: None,
            source_retry: None,
            bind_groups: Vec::new(),
            pending: None,
            latest: None,
            latest_content: None,
            #[cfg(test)]
            last_readback_bytes: 0,
        })
    }

    fn bind_group_for(
        &mut self,
        device: &wgpu::Device,
        pipeline: &GpuCompositorPipeline,
        source_view: &wgpu::TextureView,
        cacheable: bool,
    ) -> wgpu::BindGroup {
        if let Some(cached) = self
            .bind_groups
            .iter()
            .find(|cached| cached.source_view == *source_view)
        {
            return cached.bind_group.clone();
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SparkleFlinger GPU zone preview scale bind group"),
            layout: &pipeline.preview_scale_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });
        if cacheable {
            if self.bind_groups.len() >= ZONE_PREVIEW_BIND_GROUP_CACHE_CAP {
                self.bind_groups.remove(0);
            }
            self.bind_groups.push(CachedZonePreviewBindGroup {
                source_view: source_view.clone(),
                bind_group: bind_group.clone(),
            });
        }
        bind_group
    }
}
