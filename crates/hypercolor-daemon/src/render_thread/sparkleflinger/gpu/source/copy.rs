use anyhow::Result;

use super::super::admission::{AdmissionClock, AdmissionRetry};

use crate::render_thread::sparkleflinger::gpu_buffer_init::initialize_mapped_buffer;
use hypercolor_core::spatial::LayerPlacement;
use hypercolor_types::canvas::BYTES_PER_PIXEL;

use super::super::super::{CompositionAdjust, CompositionPlan, CompositionTransform};
use super::super::{
    COMPOSE_WORKGROUP_HEIGHT, COMPOSE_WORKGROUP_WIDTH, GpuCompositorPipeline,
    GpuCompositorSurfaceSet, GpuCompositorTexture, PendingUploadBuffers, SOURCE_COPY_PARAM_BYTES,
    padded_bytes_per_row, texture_extent,
};
use super::{
    CachedCpuSourceStorage, CachedReadbackAdjust, CachedReadbackKey, CachedReadbackLayer,
    CachedReadbackTransform, CachedSourceCopyBindGroup, CachedSourceUpload,
    GpuDisplaySourceTexture, GpuSourceFrame, SOURCE_COPY_BIND_GROUP_CACHE_CAP,
    SourceCopyBindGroupCache, gpu_source_frame,
};
use crate::render_thread::producer_queue::NativeScreenCacheLease;
use crate::render_thread::producer_queue::NativeScreenTextureLease;
use crate::render_thread::producer_queue::ProducerFrame;
use crate::render_thread::sparkleflinger::gpu::telemetry::record_gpu_source_upload_skipped;

impl SourceCopyBindGroupCache {
    fn get_or_create(
        &mut self,
        device: &wgpu::Device,
        pipeline: &GpuCompositorPipeline,
        source_view: &wgpu::TextureView,
        output_view: &wgpu::TextureView,
        native_screen_lease: Option<NativeScreenCacheLease>,
    ) -> wgpu::BindGroup {
        if let Some(cached) = self
            .entries
            .iter()
            .find(|cached| cached.source_view == *source_view && cached.output_view == *output_view)
        {
            return cached.bind_group.clone();
        }
        let bind_group = create_source_copy_bind_group(device, pipeline, source_view, output_view);
        #[cfg(test)]
        {
            self.creation_count = self.creation_count.saturating_add(1);
        }
        if self.entries.len() >= SOURCE_COPY_BIND_GROUP_CACHE_CAP {
            self.entries.remove(0);
        }
        self.entries.push(CachedSourceCopyBindGroup {
            source_view: source_view.clone(),
            output_view: output_view.clone(),
            bind_group: bind_group.clone(),
            native_screen_lease,
        });
        bind_group
    }

    pub(in crate::render_thread::sparkleflinger::gpu) fn release_native_screen_entries(&mut self) {
        self.entries
            .retain(|entry| entry.native_screen_lease.is_none());
    }
}

pub(in crate::render_thread::sparkleflinger::gpu) fn prepare_display_source_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut GpuCompositorPipeline,
    encoder: &mut wgpu::CommandEncoder,
    source: &mut Option<GpuDisplaySourceTexture>,
    source_retry: &mut Option<AdmissionRetry<(u32, u32)>>,
    admission_clock: AdmissionClock,
    pending_upload_buffers: &mut PendingUploadBuffers,
    frame: &ProducerFrame,
    gpu_frame: Option<&GpuSourceFrame<'_>>,
    label: &'static str,
    native_screen_leases: &mut Vec<NativeScreenTextureLease>,
    #[cfg(test)] upload_count: &mut usize,
) -> Result<bool> {
    let shape = (frame.width(), frame.height());
    let Some(gpu_frame) = gpu_frame else {
        if !ensure_display_source_texture(
            device,
            source,
            source_retry,
            admission_clock,
            shape,
            label,
        )? {
            return Ok(false);
        }
        let source = source
            .as_mut()
            .expect("display source texture should exist before upload");
        source.cached_gpu_copy = None;
        upload_frame_into_cached_texture(
            queue,
            &source.texture.texture,
            &mut source.cached_upload,
            frame,
            #[cfg(test)]
            upload_count,
        );
        return Ok(true);
    };

    if !gpu_frame.needs_display_source_copy() {
        return Ok(true);
    }

    if !ensure_display_source_texture(device, source, source_retry, admission_clock, shape, label)?
    {
        return Ok(false);
    }
    let source = source
        .as_mut()
        .expect("display source texture should exist before GPU copy");
    let next_copy = gpu_frame.cached_display_source_copy();
    if source.cached_gpu_copy == Some(next_copy) {
        return Ok(true);
    }
    record_gpu_source_upload_skipped();
    copy_gpu_source_frame_into_texture(
        device,
        queue,
        pipeline,
        encoder,
        pending_upload_buffers,
        &mut source.bind_group_cache,
        gpu_frame,
        &source.texture,
        native_screen_leases,
    )?;
    source.cached_upload = None;
    source.cached_gpu_copy = Some(next_copy);
    Ok(true)
}

/// Make `source` a texture of the frame's size and report whether it is
/// ready. The texture is allocated inside scoped GPU error handling, so one
/// the device could not create is never kept for later frames to upload
/// into; a failed allocation retries on a backoff schedule, and this
/// returns `false` while it waits. A texture of the right size skips all of
/// this.
fn ensure_display_source_texture(
    device: &wgpu::Device,
    source: &mut Option<GpuDisplaySourceTexture>,
    source_retry: &mut Option<AdmissionRetry<(u32, u32)>>,
    admission_clock: AdmissionClock,
    (width, height): (u32, u32),
    label: &'static str,
) -> Result<bool> {
    if source
        .as_ref()
        .is_some_and(|texture| texture.width == width && texture.height == height)
    {
        return Ok(true);
    }
    *source = None;
    let now = admission_clock.now();
    if !AdmissionRetry::allows(source_retry.as_ref(), (width, height), now) {
        return Ok(false);
    }
    match super::super::try_create_gpu_resources(
        device,
        "GPU display source texture could not be allocated",
        || GpuDisplaySourceTexture::new(device, width, height, label),
    ) {
        Ok(texture) => {
            *source_retry = None;
            *source = Some(texture);
            Ok(true)
        }
        Err(error) => {
            *source_retry = Some(AdmissionRetry::after_failure(
                source_retry.as_ref(),
                (width, height),
                now,
            ));
            Err(error)
        }
    }
}

pub(in crate::render_thread::sparkleflinger::gpu) fn upload_frame_into_source_texture(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    surfaces: &mut GpuCompositorSurfaceSet,
    frame: &ProducerFrame,
) -> Result<()> {
    upload_frame_into_cached_texture_with_encoder(
        device,
        encoder,
        &surfaces.source.texture,
        &mut surfaces.pending_upload_buffers,
        &mut surfaces.cached_source_upload,
        frame,
        #[cfg(test)]
        &mut surfaces.source_upload_count,
    )
}

pub(in crate::render_thread::sparkleflinger::gpu) fn copy_frame_into_output_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut GpuCompositorPipeline,
    output: &GpuCompositorTexture,
    cached_upload: &mut Option<CachedSourceUpload>,
    pending_upload_buffers: &mut PendingUploadBuffers,
    bind_group_cache: &mut SourceCopyBindGroupCache,
    encoder: &mut wgpu::CommandEncoder,
    frame: &ProducerFrame,
    native_screen_leases: &mut Vec<NativeScreenTextureLease>,
    #[cfg(test)] upload_count: &mut usize,
) -> Result<()> {
    if let Some(frame) = gpu_source_frame(frame) {
        record_gpu_source_upload_skipped();
        copy_gpu_source_frame_into_texture(
            device,
            queue,
            pipeline,
            encoder,
            pending_upload_buffers,
            bind_group_cache,
            &frame,
            output,
            native_screen_leases,
        )?;
        *cached_upload = None;
        return Ok(());
    }

    upload_frame_into_cached_texture(
        queue,
        &output.texture,
        cached_upload,
        frame,
        #[cfg(test)]
        upload_count,
    );
    Ok(())
}

pub(in crate::render_thread::sparkleflinger::gpu) fn copy_gpu_source_frame_into_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut GpuCompositorPipeline,
    encoder: &mut wgpu::CommandEncoder,
    pending_upload_buffers: &mut PendingUploadBuffers,
    bind_group_cache: &mut SourceCopyBindGroupCache,
    frame: &GpuSourceFrame<'_>,
    output: &GpuCompositorTexture,
    native_screen_leases: &mut Vec<NativeScreenTextureLease>,
) -> Result<()> {
    if let Some(lease) = frame.native_screen_lease() {
        native_screen_leases.push(lease);
    }
    if frame.requires_shader_copy_to(&output.texture) {
        let params_offset = encode_source_copy_params_upload(
            device,
            queue,
            pipeline,
            encoder,
            pending_upload_buffers,
            &encode_source_copy_params(
                frame.width(),
                frame.height(),
                frame.flip_y_on_shader_copy(),
            ),
        )?;
        let bind_group = bind_group_cache.get_or_create(
            device,
            pipeline,
            frame.view(),
            &output.view,
            frame.native_screen_cache_lease(),
        );
        dispatch_source_copy_pass(
            encoder,
            pipeline,
            &bind_group,
            params_offset,
            frame.width(),
            frame.height(),
        );
        return Ok(());
    }

    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: frame.texture(),
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: &output.texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        texture_extent(frame.width(), frame.height()),
    );
    Ok(())
}

fn upload_frame_into_texture(queue: &wgpu::Queue, texture: &wgpu::Texture, frame: &ProducerFrame) {
    let Some(rgba_bytes) = frame.cpu_rgba_bytes() else {
        return;
    };
    write_rgba_texture(queue, texture, frame.width(), frame.height(), rgba_bytes);
}

pub(in crate::render_thread::sparkleflinger::gpu) fn write_rgba_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba_bytes: &[u8],
) {
    let bytes_per_row = width * BYTES_PER_PIXEL as u32;
    super::super::telemetry::record_rgba_upload(width, height);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba_bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(height),
        },
        texture_extent(width, height),
    );
}

pub(in crate::render_thread::sparkleflinger::gpu) fn upload_frame_into_cached_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    cached_upload: &mut Option<CachedSourceUpload>,
    frame: &ProducerFrame,
    #[cfg(test)] upload_count: &mut usize,
) {
    let next_upload = cached_source_upload(frame);
    if next_upload.is_some() && *cached_upload == next_upload {
        return;
    }

    upload_frame_into_texture(queue, texture, frame);
    *cached_upload = next_upload;
    #[cfg(test)]
    {
        *upload_count = upload_count.saturating_add(1);
    }
}

fn upload_frame_into_cached_texture_with_encoder(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    pending_upload_buffers: &mut PendingUploadBuffers,
    cached_upload: &mut Option<CachedSourceUpload>,
    frame: &ProducerFrame,
    #[cfg(test)] upload_count: &mut usize,
) -> Result<()> {
    let next_upload = cached_source_upload(frame);
    if next_upload.is_some() && *cached_upload == next_upload {
        return Ok(());
    }

    // The cache only advances once the upload is encoded, so a failed
    // upload is retried by the next frame instead of being skipped.
    upload_frame_into_texture_with_encoder(
        device,
        encoder,
        texture,
        pending_upload_buffers,
        frame,
    )?;
    *cached_upload = next_upload;
    #[cfg(test)]
    {
        *upload_count = upload_count.saturating_add(1);
    }
    Ok(())
}

fn upload_frame_into_texture_with_encoder(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    pending_upload_buffers: &mut PendingUploadBuffers,
    frame: &ProducerFrame,
) -> Result<()> {
    let Some(rgba_bytes) = frame.cpu_rgba_bytes() else {
        return Ok(());
    };
    let width = frame.width();
    let height = frame.height();
    let bytes_per_row = width * BYTES_PER_PIXEL as u32;
    let padded_bytes_per_row = padded_bytes_per_row(width);
    let size = u64::from(padded_bytes_per_row) * u64::from(height);
    let pool = pending_upload_buffers.source_pool.get_or_insert_default();
    let recycled = pool
        .ready
        .try_recv()
        .ok()
        .filter(|buffer| buffer.size() == size);
    #[cfg(test)]
    if recycled.is_none() {
        pending_upload_buffers.creation_count += 1;
    }
    let upload = initialize_mapped_buffer(
        device,
        "SparkleFlinger GPU source texture upload",
        size,
        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::MAP_WRITE,
        recycled,
        |mapped| {
            if padded_bytes_per_row == bytes_per_row {
                mapped.copy_from_slice(rgba_bytes);
            } else {
                let stride = padded_bytes_per_row as usize;
                for (row, pixels) in rgba_bytes.chunks_exact(bytes_per_row as usize).enumerate() {
                    let start = row * stride;
                    let end = start + pixels.len();
                    mapped.slice(start..end).copy_from_slice(pixels);
                    mapped.slice(end..start + stride).fill(0);
                }
            }
        },
    )?;
    // Every layer overwrites the same source. Its copy must stay between
    // the previous layer's dispatch and the one that consumes this upload.
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &upload,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        texture_extent(width, height),
    );
    super::super::telemetry::record_rgba_upload(width, height);
    // Dropping an unsubmitted encoder drops the callback and its buffer.
    let recycle = pool.recycle.clone();
    encoder.map_buffer_on_submit(&upload.clone(), wgpu::MapMode::Write, .., move |result| {
        if result.is_ok() {
            let _ = recycle.try_send(upload);
        }
    });
    Ok(())
}

pub(in crate::render_thread::sparkleflinger::gpu) fn cached_source_upload(
    frame: &ProducerFrame,
) -> Option<CachedSourceUpload> {
    match frame {
        ProducerFrame::Surface(surface) => Some(CachedSourceUpload {
            storage: CachedCpuSourceStorage::PublishedSurface(surface.storage_identity()),
            generation: surface.generation(),
            width: surface.width(),
            height: surface.height(),
        }),
        ProducerFrame::Canvas(canvas) if canvas.is_shared() => Some(CachedSourceUpload {
            storage: CachedCpuSourceStorage::PublishedSurface(canvas.storage_identity()),
            generation: 0,
            width: canvas.width(),
            height: canvas.height(),
        }),
        ProducerFrame::ScreenPublication(publication) => Some(CachedSourceUpload {
            storage: CachedCpuSourceStorage::ScreenPublication {
                plan_generation: publication.plan_generation(),
                descriptor_identity: publication.descriptor_identity(),
                branch_sequence: publication.branch_sequence(),
            },
            generation: 0,
            width: publication.surface().extent().width(),
            height: publication.surface().extent().height(),
        }),
        ProducerFrame::Canvas(_) => None,
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => None,
        ProducerFrame::GpuTexture(_) => None,
    }
}

pub(in crate::render_thread::sparkleflinger::gpu) fn cached_readback_key(
    plan: &CompositionPlan,
) -> Option<CachedReadbackKey> {
    let mut layers = Vec::with_capacity(plan.layers.len());
    for layer in &plan.layers {
        layers.push(CachedReadbackLayer {
            source: cached_source_upload(&layer.frame)?,
            mode: layer.mode,
            opacity_bits: layer.opacity.to_bits(),
            transform: layer.transform.map(cached_transform),
            adjust: layer.adjust.map(cached_adjust),
            placement: layer.placement.as_ref().map(LayerPlacement::key),
        });
    }
    Some(CachedReadbackKey {
        width: plan.width,
        height: plan.height,
        layers,
    })
}

fn cached_transform(transform: CompositionTransform) -> CachedReadbackTransform {
    CachedReadbackTransform {
        anchor_x_bits: transform.anchor.x.to_bits(),
        anchor_y_bits: transform.anchor.y.to_bits(),
        scale_x_bits: transform.scale[0].to_bits(),
        scale_y_bits: transform.scale[1].to_bits(),
        rotation_bits: transform.rotation.to_bits(),
        fit: transform.fit,
    }
}

fn cached_adjust(adjust: CompositionAdjust) -> CachedReadbackAdjust {
    CachedReadbackAdjust {
        brightness: adjust.brightness.to_bits(),
        saturation: adjust.saturation.to_bits(),
        hue_shift: adjust.hue_shift.to_bits(),
        tint: adjust.tint.map(f32::to_bits),
        tint_strength: adjust.tint_strength.to_bits(),
        contrast: adjust.contrast.to_bits(),
    }
}

fn dispatch_source_copy_pass(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &GpuCompositorPipeline,
    bind_group: &wgpu::BindGroup,
    params_offset: u32,
    width: u32,
    height: u32,
) {
    pipeline.timings.compute(
        encoder,
        crate::render_thread::sparkleflinger::gpu::timing::GpuStage::SourceCopy,
        "SparkleFlinger GPU source copy pass",
        |pass| {
            pass.set_pipeline(&pipeline.source_copy_pipeline);
            pass.set_bind_group(0, bind_group, &[params_offset]);
            pass.dispatch_workgroups(
                width.div_ceil(COMPOSE_WORKGROUP_WIDTH),
                height.div_ceil(COMPOSE_WORKGROUP_HEIGHT),
                1,
            );
        },
    );
}

fn create_source_copy_bind_group(
    device: &wgpu::Device,
    pipeline: &GpuCompositorPipeline,
    source: &wgpu::TextureView,
    output: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("SparkleFlinger GPU source copy bind group"),
        layout: &pipeline.source_copy_bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(output),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: pipeline.source_copy_params.binding(),
            },
        ],
    })
}

/// Uploads source-copy params into the uniform ring and returns the dynamic
/// offset the dispatch must bind.
fn encode_source_copy_params_upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut GpuCompositorPipeline,
    encoder: &mut wgpu::CommandEncoder,
    pending_upload_buffers: &mut PendingUploadBuffers,
    params: &[u8; SOURCE_COPY_PARAM_BYTES],
) -> Result<u32> {
    Ok(pipeline
        .source_copy_params
        .write(device, queue, encoder, pending_upload_buffers, params)?
        .offset)
}

fn encode_source_copy_params(
    width: u32,
    height: u32,
    flip_y: bool,
) -> [u8; SOURCE_COPY_PARAM_BYTES] {
    let mut bytes = [0u8; SOURCE_COPY_PARAM_BYTES];
    bytes[0..4].copy_from_slice(&width.to_le_bytes());
    bytes[4..8].copy_from_slice(&height.to_le_bytes());
    bytes[8..12].copy_from_slice(&u32::from(flip_y).to_le_bytes());
    bytes
}
