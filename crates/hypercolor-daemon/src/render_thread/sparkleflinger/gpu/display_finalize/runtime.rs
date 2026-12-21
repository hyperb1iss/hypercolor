#[cfg(test)]
use std::time::Instant;

use anyhow::Result;
#[cfg(test)]
use hypercolor_core::bus::DisplayYuv420Frame;
#[cfg(test)]
use hypercolor_types::canvas::PublishedSurface;
use hypercolor_types::device::DisplayFrameFormat;
use hypercolor_types::scene::ZoneId;

use super::super::super::{
    DisplayFinalizeCacheKey, DisplayFinalizeFadeBase, DisplayFinalizeParams, DisplayFinalizeRequest,
};
use super::super::admission::AdmissionRetry;
use super::super::readback::copy_mapped_range_into_surface;
use super::super::source::{
    GpuSourceFrame, cached_source_upload, gpu_source_frame, prepare_display_source_texture,
};
#[cfg(test)]
use super::super::telemetry::record_gpu_display_finalize_blocking_wait;
use super::super::telemetry::{
    record_gpu_display_finalize_attempt, record_gpu_display_finalize_result,
    record_gpu_display_finalize_surface_realloc,
};
use super::super::{
    COMPOSE_WORKGROUP_HEIGHT, COMPOSE_WORKGROUP_WIDTH, GpuSparkleFlinger, texture_extent,
};
#[cfg(test)]
use super::readback::wait_for_display_finalize_readback;
use super::readback::{
    begin_display_finalize_readback, finish_yuv420_display_readback,
    poll_display_finalize_readback_ready,
};
use super::shader::{
    DisplayFinalizeFadeFrom, create_display_finalize_bind_group, encode_display_finalize_params,
};
use super::{
    DisplayFinalizeRoute, GpuDisplayFinalizeDispatch, GpuDisplayFinalizeFormat,
    GpuDisplayFinalizeFrame, GpuDisplayFinalizeSurfaceSet, PendingGpuDisplayFinalize,
};
use crate::render_thread::producer_queue::{NativeScreenTextureLease, ProducerFrame};

#[derive(Default)]
struct DisplayBatch {
    commands: Vec<wgpu::CommandBuffer>,
    leases: Vec<NativeScreenTextureLease>,
}

impl GpuSparkleFlinger {
    #[cfg(test)]
    pub(crate) fn finalize_display_face(
        &mut self,
        scene: &ProducerFrame,
        face: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<Option<PublishedSurface>> {
        let pending = match self.begin_finalize_display_face(scene, face, params)? {
            GpuDisplayFinalizeDispatch::Pending(pending) => pending,
            GpuDisplayFinalizeDispatch::Unsupported | GpuDisplayFinalizeDispatch::Saturated => {
                return Ok(None);
            }
        };
        match self.finish_pending_display_finalization_blocking(pending)? {
            Some(GpuDisplayFinalizeFrame::Rgba(surface)) => Ok(Some(surface)),
            Some(GpuDisplayFinalizeFrame::Yuv420(_)) | None => Ok(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn finalize_display_backdrop(
        &mut self,
        backdrop: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<Option<PublishedSurface>> {
        let pending = match self.begin_finalize_display_backdrop(backdrop, params)? {
            GpuDisplayFinalizeDispatch::Pending(pending) => pending,
            GpuDisplayFinalizeDispatch::Unsupported | GpuDisplayFinalizeDispatch::Saturated => {
                return Ok(None);
            }
        };
        match self.finish_pending_display_finalization_blocking(pending)? {
            Some(GpuDisplayFinalizeFrame::Rgba(surface)) => Ok(Some(surface)),
            Some(GpuDisplayFinalizeFrame::Yuv420(_)) | None => Ok(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn finalize_display_face_yuv420(
        &mut self,
        scene: &ProducerFrame,
        face: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<Option<DisplayYuv420Frame>> {
        let pending = match self.begin_finalize_display_face_yuv420(scene, face, params)? {
            GpuDisplayFinalizeDispatch::Pending(pending) => pending,
            GpuDisplayFinalizeDispatch::Unsupported | GpuDisplayFinalizeDispatch::Saturated => {
                return Ok(None);
            }
        };
        match self.finish_pending_display_finalization_blocking(pending)? {
            Some(GpuDisplayFinalizeFrame::Yuv420(frame)) => Ok(Some(frame)),
            Some(GpuDisplayFinalizeFrame::Rgba(_)) | None => Ok(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn begin_finalize_display_face(
        &mut self,
        scene: &ProducerFrame,
        face: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        self.begin_display_finalize(scene, Some(face), params, GpuDisplayFinalizeFormat::Rgba)
    }

    #[cfg(test)]
    pub(crate) fn begin_finalize_display_face_yuv420(
        &mut self,
        scene: &ProducerFrame,
        face: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        self.begin_display_finalize(scene, Some(face), params, GpuDisplayFinalizeFormat::Yuv420)
    }

    /// Finalize a screen's backdrop alone, for a screen that shows no face:
    /// the backdrop through its viewport, then mask, brightness, and format.
    pub(crate) fn begin_finalize_display_backdrop(
        &mut self,
        backdrop: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        self.begin_display_finalize(backdrop, None, params, GpuDisplayFinalizeFormat::Rgba)
    }

    pub(crate) fn begin_finalize_display_backdrop_yuv420(
        &mut self,
        backdrop: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        self.begin_display_finalize(backdrop, None, params, GpuDisplayFinalizeFormat::Yuv420)
    }

    fn begin_display_finalize(
        &mut self,
        scene: &ProducerFrame,
        face: Option<&ProducerFrame>,
        params: DisplayFinalizeParams,
        format: GpuDisplayFinalizeFormat,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        let mut batch = DisplayBatch::default();
        let mut result = self.encode_display_finalize(
            &mut batch,
            DisplayFinalizeRequest {
                scene,
                face,
                params,
            },
            format,
            std::iter::empty(),
        );
        self.submit_display_batch(batch, std::slice::from_mut(&mut result));
        result
    }

    /// Each lane owns its encoder so a source admission failure drops just
    /// that lane's copies. The queue sees the successful lanes in draw order.
    pub(crate) fn begin_display_finalizations<'a>(
        &mut self,
        mut requests: impl ExactSizeIterator<Item = DisplayFinalizeRequest<'a>> + Clone,
    ) -> Vec<Result<GpuDisplayFinalizeDispatch>> {
        let mut results = Vec::with_capacity(requests.len());
        let mut batch = DisplayBatch::default();
        while let Some(request) = requests.next() {
            let format = match request.params.cache_key.frame_format {
                DisplayFrameFormat::Rgb => GpuDisplayFinalizeFormat::Rgba,
                DisplayFrameFormat::Jpeg => GpuDisplayFinalizeFormat::Yuv420,
            };
            results.push(self.encode_display_finalize(
                &mut batch,
                request,
                format,
                requests.clone(),
            ));
        }
        self.submit_display_batch(batch, &mut results);
        results
    }

    fn submit_display_batch(
        &mut self,
        batch: DisplayBatch,
        results: &mut [Result<GpuDisplayFinalizeDispatch>],
    ) {
        if batch.commands.is_empty() {
            return;
        }
        let index = super::super::submit(&self.queue, batch.commands);
        for result in results {
            let Ok(GpuDisplayFinalizeDispatch::Pending(pending)) = result else {
                continue;
            };
            if let Some(surfaces) = self
                .display_finalize_surfaces
                .get_mut(&pending.cache_key)
                .and_then(DisplayFinalizeRoute::surfaces_mut)
            {
                surfaces.pending_upload_buffers.clear();
            }
            begin_display_finalize_readback(pending, index.clone());
        }
        self.retire_native_screen_leases(index, batch.leases);
        self.release_retired_uniform_slots();
    }

    /// A screen with no face binds the backdrop twice and gives the face no weight.
    fn encode_display_finalize<'a>(
        &mut self,
        batch: &mut DisplayBatch,
        request: DisplayFinalizeRequest<'a>,
        format: GpuDisplayFinalizeFormat,
        remaining: impl Iterator<Item = DisplayFinalizeRequest<'a>> + Clone,
    ) -> Result<GpuDisplayFinalizeDispatch> {
        let DisplayFinalizeRequest {
            scene,
            face,
            params,
        } = request;
        if params.width == 0
            || params.height == 0
            || scene.width() == 0
            || scene.height() == 0
            || face.is_some_and(|face| face.width() == 0 || face.height() == 0)
        {
            return Ok(GpuDisplayFinalizeDispatch::Unsupported);
        }

        record_gpu_display_finalize_attempt(format == GpuDisplayFinalizeFormat::Yuv420);
        // Flushing can retire uniform slots. Once the first lane is
        // encoded, those slots belong to the batch until submission.
        if batch.commands.is_empty() {
            self.flush_pending_output_submission()?;
        }
        self.retain_current_display_finalize_route(params.cache_key);
        if !self.ensure_display_finalize_surfaces(params.cache_key)? {
            // The route's surfaces are waiting out a failed admission.
            return Ok(GpuDisplayFinalizeDispatch::Saturated);
        }
        // What the backdrop fades in over, resolved before this route's
        // surfaces are borrowed: a base is another route's output.
        let fade = params.fade.and_then(|fade| match fade.base {
            DisplayFinalizeFadeBase::Black => {
                Some((DisplayFinalizeFadeFrom::Black, None, fade.weight))
            }
            DisplayFinalizeFadeBase::Route(base) => {
                let fits = base != params.cache_key
                    && (base.width, base.height) == (params.width, params.height);
                let surfaces = self
                    .display_finalize_surfaces
                    .get_mut(&base)
                    .and_then(DisplayFinalizeRoute::surfaces_mut)
                    .filter(|_| fits)?;
                Some((
                    DisplayFinalizeFadeFrom::Texture,
                    Some(surfaces.output.view.clone()),
                    fade.weight,
                ))
            }
        });
        // Resolved before this route's surfaces are borrowed, like a fade
        // base: the backdrop may already sit in another route's texture.
        let shared_scene = self.shared_display_backdrop(scene, params.cache_key, remaining);
        let admission_clock = self.admission_clock;
        let device = &self.device;
        let queue = &self.queue;
        let pipeline = &mut self.pipeline;
        let surfaces = self
            .display_finalize_surfaces
            .get_mut(&params.cache_key)
            .and_then(DisplayFinalizeRoute::surfaces_mut)
            .expect("display finalize surfaces should exist after allocation");
        let surface_generation = surfaces.generation;
        let Some((readback_slot, readback_buffer)) = surfaces.next_readback_buffer() else {
            record_gpu_display_finalize_result(false);
            return Ok(GpuDisplayFinalizeDispatch::Saturated);
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("SparkleFlinger GPU display finalize"),
        });

        // Drop the old views before admitting a replacement source.
        if surfaces
            .scene_source
            .as_ref()
            .is_some_and(|old| (old.width, old.height) != (scene.width(), scene.height()))
            || surfaces
                .face_source
                .as_ref()
                .zip(face)
                .is_some_and(|(old, new)| (old.width, old.height) != (new.width(), new.height()))
        {
            surfaces.bindings = None;
        }
        let scene_gpu = gpu_source_frame(scene);
        let mut native_screen_leases = Vec::new();
        let scene_prepared = if shared_scene.is_some() {
            Ok(true)
        } else {
            prepare_display_source_texture(
                device,
                queue,
                pipeline,
                &mut encoder,
                &mut surfaces.scene_source,
                &mut surfaces.scene_source_retry,
                admission_clock,
                &mut surfaces.pending_upload_buffers,
                scene,
                scene_gpu.as_ref(),
                "SparkleFlinger Display Scene Source",
                &mut native_screen_leases,
                #[cfg(test)]
                &mut surfaces.scene_upload_count,
            )
        };
        match scene_prepared {
            Ok(true) => {}
            Ok(false) => {
                // The source texture is waiting out a failed admission.
                surfaces.abandon_dispatch(readback_slot);
                return Ok(GpuDisplayFinalizeDispatch::Saturated);
            }
            Err(error) => {
                surfaces.abandon_dispatch(readback_slot);
                return Err(error);
            }
        }
        let face_gpu = face.and_then(gpu_source_frame);
        if let Some(face) = face {
            let face_prepared = prepare_display_source_texture(
                device,
                queue,
                pipeline,
                &mut encoder,
                &mut surfaces.face_source,
                &mut surfaces.face_source_retry,
                admission_clock,
                &mut surfaces.pending_upload_buffers,
                face,
                face_gpu.as_ref(),
                "SparkleFlinger Display Face Source",
                &mut native_screen_leases,
                #[cfg(test)]
                &mut surfaces.face_upload_count,
            );
            match face_prepared {
                Ok(true) => {}
                Ok(false) => {
                    // The source texture is waiting out a failed admission.
                    surfaces.abandon_dispatch(readback_slot);
                    return Ok(GpuDisplayFinalizeDispatch::Saturated);
                }
                Err(error) => {
                    surfaces.abandon_dispatch(readback_slot);
                    return Err(error);
                }
            }
        }

        for frame in [&scene_gpu, &face_gpu]
            .into_iter()
            .flatten()
            .filter(|frame| !frame.needs_display_source_copy())
        {
            if let Some(lease) = frame.native_screen_lease() {
                native_screen_leases.push(lease);
            }
        }

        let scene_view = shared_scene
            .as_ref()
            .or_else(|| {
                scene_gpu
                    .as_ref()
                    .filter(|frame| !frame.needs_display_source_copy())
                    .map(GpuSourceFrame::view)
            })
            .unwrap_or_else(|| {
                &surfaces
                    .scene_source
                    .as_ref()
                    .expect("uploaded scene source should exist")
                    .texture
                    .view
            });
        let face_view = if face.is_some() {
            face_gpu
                .as_ref()
                .filter(|frame| !frame.needs_display_source_copy())
                .map(GpuSourceFrame::view)
                .unwrap_or_else(|| {
                    &surfaces
                        .face_source
                        .as_ref()
                        .expect("uploaded face source should exist")
                        .texture
                        .view
                })
        } else {
            scene_view
        };
        let base_view = fade
            .as_ref()
            .and_then(|(_, base, _)| base.as_ref())
            .unwrap_or(scene_view);
        // Cache only the stable pair owned by this route. Borrowed views
        // must not keep leases or other routes alive after submission.
        let local_pair = base_view == scene_view
            && surfaces
                .scene_source
                .as_ref()
                .is_some_and(|s| s.texture.view == *scene_view)
            && surfaces
                .face_source
                .as_ref()
                .is_some_and(|s| s.texture.view == *face_view);
        let bind_group = if local_pair && let Some(group) = &surfaces.bindings {
            group.clone()
        } else {
            let group = create_display_finalize_bind_group(
                device,
                pipeline,
                scene_view,
                face_view,
                &surfaces.output.view,
                &surfaces.yuv_output,
                base_view,
            );
            if local_pair {
                surfaces.bindings = Some(group.clone());
            }
            group
        };
        let params_write = pipeline.display_finalize_params.write(
            device,
            queue,
            &mut encoder,
            &mut surfaces.pending_upload_buffers,
            &encode_display_finalize_params(
                &params,
                scene,
                face,
                fade.as_ref().map(|(from, _, weight)| (*from, *weight)),
            ),
        );
        let params_offset = match params_write {
            Ok(write) => write.offset,
            Err(error) => {
                surfaces.abandon_dispatch(readback_slot);
                return Err(error);
            }
        };

        let (used_bytes, mapped_bytes) = match format {
            GpuDisplayFinalizeFormat::Rgba => {
                {
                    pipeline.timings.compute(
                        &mut encoder,
                        crate::render_thread::sparkleflinger::gpu::timing::GpuStage::DisplayRgba,
                        "SparkleFlinger GPU display finalize pass",
                        |pass| {
                            pass.set_pipeline(&pipeline.display_finalize_pipeline);
                            pass.set_bind_group(0, &bind_group, &[params_offset]);
                            pass.dispatch_workgroups(
                                params.width.div_ceil(COMPOSE_WORKGROUP_WIDTH),
                                params.height.div_ceil(COMPOSE_WORKGROUP_HEIGHT),
                                1,
                            );
                        },
                    );
                }
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &surfaces.output.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback_buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(surfaces.padded_bytes_per_row),
                            rows_per_image: Some(params.height),
                        },
                    },
                    texture_extent(params.width, params.height),
                );
                let bytes = u64::from(surfaces.padded_bytes_per_row) * u64::from(params.height);
                #[cfg(test)]
                {
                    surfaces.last_readback_bytes = bytes;
                }
                (bytes, bytes)
            }
            GpuDisplayFinalizeFormat::Yuv420 => {
                // Eight luma samples pack into two complete words and
                // four chroma samples into one, even on the last row.
                if !surfaces.yuv_layout.y_stride.is_multiple_of(8) {
                    encoder.clear_buffer(&surfaces.yuv_output, 0, None);
                }
                {
                    pipeline.timings.compute(
                        &mut encoder,
                        crate::render_thread::sparkleflinger::gpu::timing::GpuStage::DisplayYuv,
                        "SparkleFlinger GPU display finalize YUV420 pass",
                        |pass| {
                            pass.set_pipeline(&pipeline.display_finalize_yuv_pipeline);
                            pass.set_bind_group(0, &bind_group, &[params_offset]);
                            pass.dispatch_workgroups(
                                params.width.div_ceil(COMPOSE_WORKGROUP_WIDTH),
                                params.height.div_ceil(COMPOSE_WORKGROUP_HEIGHT),
                                1,
                            );
                        },
                    );
                }
                encoder.copy_buffer_to_buffer(
                    &surfaces.yuv_output,
                    0,
                    &readback_buffer,
                    0,
                    u64::from(surfaces.yuv_layout.word_len),
                );
                #[cfg(test)]
                {
                    surfaces.last_yuv_readback_bytes = u64::from(surfaces.yuv_layout.total_len);
                }
                (
                    u64::from(surfaces.yuv_layout.total_len),
                    u64::from(surfaces.yuv_layout.word_len),
                )
            }
        };
        batch.commands.push(encoder.finish());
        batch.leases.extend(native_screen_leases);
        let pending = PendingGpuDisplayFinalize::new(
            params.cache_key,
            surface_generation,
            format,
            params.width,
            params.height,
            surfaces.padded_bytes_per_row,
            surfaces.yuv_layout,
            used_bytes,
            mapped_bytes,
            readback_buffer,
            readback_slot,
        );
        Ok(GpuDisplayFinalizeDispatch::Pending(pending))
    }

    pub(crate) fn try_finish_pending_display_finalization(
        &mut self,
        pending: &mut PendingGpuDisplayFinalize,
    ) -> Result<Option<GpuDisplayFinalizeFrame>> {
        if let Err(error) = poll_display_finalize_readback_ready(&self.device, pending) {
            self.discard_pending_display_finalization_slot(pending);
            return Err(error);
        }
        #[cfg(test)]
        if std::mem::take(&mut self.defer_display_finalize_resolve_once) {
            return Ok(None);
        }
        if !pending.map_ready() {
            return Ok(None);
        }
        let frame = match self.finish_display_finalize_readback(pending) {
            Ok(frame) => frame,
            Err(error) => {
                self.release_display_finalize_slot(
                    pending.cache_key,
                    pending.surface_generation,
                    pending.slot,
                );
                return Err(error);
            }
        };
        self.release_display_finalize_slot(
            pending.cache_key,
            pending.surface_generation,
            pending.slot,
        );
        record_gpu_display_finalize_result(true);
        Ok(Some(frame))
    }

    /// Leave the next display finalization unfinished for one resolve, the
    /// way a GPU still busy with the frame leaves it. A software adapter
    /// often finishes the readback within the call that dispatched it.
    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger) fn defer_next_display_finalize_resolve(&mut self) {
        self.defer_display_finalize_resolve_once = true;
    }

    pub(crate) fn discard_pending_display_finalization(
        &mut self,
        pending: PendingGpuDisplayFinalize,
    ) {
        pending.unmap();
        self.release_display_finalize_slot(
            pending.cache_key,
            pending.surface_generation,
            pending.slot,
        );
    }

    fn discard_pending_display_finalization_slot(
        &mut self,
        pending: &mut PendingGpuDisplayFinalize,
    ) {
        pending.unmap_after_failed_map();
        self.release_display_finalize_slot(
            pending.cache_key,
            pending.surface_generation,
            pending.slot,
        );
    }

    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger::gpu) fn finish_pending_display_finalization_blocking(
        &mut self,
        mut pending: PendingGpuDisplayFinalize,
    ) -> Result<Option<GpuDisplayFinalizeFrame>> {
        let wait_start = Instant::now();
        let ready = match wait_for_display_finalize_readback(&self.device, &mut pending) {
            Ok(ready) => ready,
            Err(error) => {
                self.discard_pending_display_finalization_slot(&mut pending);
                return Err(error);
            }
        };
        record_gpu_display_finalize_blocking_wait(wait_start.elapsed());
        if !ready {
            self.discard_pending_display_finalization(pending);
            record_gpu_display_finalize_result(false);
            return Ok(None);
        }
        let frame = match self.finish_display_finalize_readback(&pending) {
            Ok(frame) => frame,
            Err(error) => {
                self.release_display_finalize_slot(
                    pending.cache_key,
                    pending.surface_generation,
                    pending.slot,
                );
                return Err(error);
            }
        };
        self.release_display_finalize_slot(
            pending.cache_key,
            pending.surface_generation,
            pending.slot,
        );
        record_gpu_display_finalize_result(true);
        Ok(Some(frame))
    }

    /// Read a mapped display finalization back and unmap its buffer, on
    /// success and on every error.
    fn finish_display_finalize_readback(
        &mut self,
        pending: &PendingGpuDisplayFinalize,
    ) -> Result<GpuDisplayFinalizeFrame> {
        match pending.format {
            GpuDisplayFinalizeFormat::Rgba => {
                let Some(surfaces) = self
                    .display_finalize_surfaces
                    .get_mut(&pending.cache_key)
                    .and_then(DisplayFinalizeRoute::surfaces_mut)
                    .filter(|surfaces| surfaces.generation == pending.surface_generation)
                else {
                    pending.unmap();
                    anyhow::bail!("GPU display finalize surfaces changed before RGBA readback");
                };
                let copied = copy_mapped_range_into_surface(
                    &pending.buffer,
                    pending.used_bytes,
                    pending.width,
                    pending.height,
                    pending.padded_bytes_per_row,
                    &mut surfaces.readback_surfaces,
                    #[cfg(test)]
                    &mut surfaces.last_readback_bytes,
                );
                pending.unmap();
                copied.map(|surface| {
                    super::super::record_gpu_readback(
                        super::super::GpuReadbackKind::Display,
                        u64::from(pending.width) * u64::from(pending.height) * 4,
                    );
                    GpuDisplayFinalizeFrame::Rgba(surface)
                })
            }
            GpuDisplayFinalizeFormat::Yuv420 => {
                finish_yuv420_display_readback(pending).map(GpuDisplayFinalizeFrame::Yuv420)
            }
        }
    }

    /// The texture another route already uploaded `backdrop` into, for
    /// `route` to read instead of uploading the same pixels again.
    ///
    /// Screens placed by one zone share that zone's frame while each route
    /// keeps a source texture of its own, and they tend to come due on the
    /// same tick. One upload of the frame then serves all of them. `None`
    /// for a frame with no upload identity, for one no other route holds,
    /// and for one this route's own texture holds already.
    fn shared_display_backdrop<'a>(
        &self,
        backdrop: &ProducerFrame,
        route: DisplayFinalizeCacheKey,
        remaining: impl Iterator<Item = DisplayFinalizeRequest<'a>> + Clone,
    ) -> Option<wgpu::TextureView> {
        let upload = cached_source_upload(backdrop)?;
        let mut shared = None;
        for (key, entry) in &self.display_finalize_surfaces {
            let Some(source) = entry
                .surfaces()
                .and_then(|surfaces| surfaces.scene_source.as_ref())
                .filter(|source| source.cached_upload == Some(upload))
            else {
                continue;
            };
            if *key == route {
                return None;
            }
            // Queue writes precede every command in the submission. A later
            // lane replacing its upload would change what this lane reads.
            if remaining.clone().any(|next| {
                next.params.cache_key == *key && cached_source_upload(next.scene) != Some(upload)
            }) {
                continue;
            }
            shared.get_or_insert_with(|| source.texture.view.clone());
        }
        shared
    }

    /// Allocate the route's surfaces unless they already exist, and report
    /// whether they are ready. A set that fails to allocate is not cached;
    /// the route retries on a backoff schedule instead of every tick, and
    /// returns `false` while it waits. Existing surfaces skip all of this.
    fn ensure_display_finalize_surfaces(&mut self, key: DisplayFinalizeCacheKey) -> Result<bool> {
        let retry = match self.display_finalize_surfaces.get(&key) {
            Some(DisplayFinalizeRoute::Admitted(_)) => return Ok(true),
            Some(DisplayFinalizeRoute::Backoff(retry)) => Some(*retry),
            None => None,
        };
        let now = self.admission_clock.now();
        if !AdmissionRetry::allows(retry.as_ref(), (), now) {
            return Ok(false);
        }
        let generation = self.display_finalize_generation.saturating_add(1);
        let route = match GpuDisplayFinalizeSurfaceSet::try_new(
            &self.device,
            generation,
            key.width,
            key.height,
        ) {
            Ok(surfaces) => {
                record_gpu_display_finalize_surface_realloc();
                self.display_finalize_generation = generation;
                DisplayFinalizeRoute::Admitted(surfaces)
            }
            Err(error) => {
                let retry = AdmissionRetry::after_failure(retry.as_ref(), (), now);
                self.display_finalize_surfaces
                    .insert(key, DisplayFinalizeRoute::Backoff(retry));
                return Err(error);
            }
        };
        self.display_finalize_surfaces.insert(key, route);
        Ok(true)
    }

    fn retain_current_display_finalize_route(&mut self, key: DisplayFinalizeCacheKey) {
        self.display_finalize_surfaces
            .retain(|cached_key, _| cached_key.zone_id != key.zone_id || *cached_key == key);
    }

    pub(crate) fn retain_display_finalize_zones(&mut self, active_zone_ids: &[ZoneId]) {
        self.display_finalize_surfaces
            .retain(|key, _| active_zone_ids.contains(&key.zone_id));
    }

    fn release_display_finalize_slot(
        &mut self,
        key: DisplayFinalizeCacheKey,
        surface_generation: u64,
        slot: usize,
    ) {
        if let Some(surfaces) = self
            .display_finalize_surfaces
            .get_mut(&key)
            .and_then(DisplayFinalizeRoute::surfaces_mut)
            && surfaces.generation == surface_generation
        {
            surfaces.release_readback_slot(slot);
        }
    }
}
