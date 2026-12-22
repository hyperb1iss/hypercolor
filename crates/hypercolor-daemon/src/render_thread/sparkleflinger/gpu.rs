#[cfg(test)]
use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
use super::MediaTextureSourceKey;
use super::{ComposedFrameSet, DisplayFinalizeCacheKey, SparkleFlingerSurfacePoolCounts};
use crate::render_thread::gpu_device::{GpuRenderDevice, texture_format_name};
use crate::render_thread::producer_queue::{
    GpuTextureFrame, GpuTextureFrameLease, GpuTextureFrameOrigin,
};
use crate::render_thread::producer_queue::{NativeScreenTextureLease, SubmissionRetirementQueue};
use crate::render_thread::render_zones::ZoneClassKey;
use crate::render_thread::sparkleflinger::gpu_sampling::GpuSpatialSampler;
use anyhow::{Context, Result};
#[cfg(test)]
use hypercolor_core::bus::DisplayYuv420Frame;
use hypercolor_core::input::screen::ScreenNativeExecutionTarget;
use hypercolor_types::canvas::{BYTES_PER_PIXEL, PublishedSurface, SurfaceStateCounts};
use hypercolor_types::scene::ZoneId;

mod admission;
mod canvas;
mod compositor;
mod display_finalize;
mod frame_set;
mod media_upload;
mod native_screen;
mod pipeline;
mod preview;
mod probe;
mod projected;
mod readback;
mod runtime;
mod sampler;
mod screen_input;
mod screen_upload;
mod snapshot;
mod source;
mod submission;
mod telemetry;
pub(crate) mod timing;
mod zone_preview;

#[cfg(test)]
use canvas::GpuCanvasFallbackReason;
pub(crate) use canvas::GpuCanvasPreparation;
use canvas::{GpuCanvasAdmission, gpu_canvas_admission};
#[cfg(feature = "allocation-contract-tests")]
pub(crate) use compositor::ProjectedLookupAllocationFixture as GpuProjectedLookupAllocationFixture;
use compositor::{
    ComposeSourceBindGroupCache, SamplingReadbackBuffers, SamplingReadbackLatch,
    create_compose_bind_group,
};
#[cfg(test)]
use display_finalize::DISPLAY_FINALIZE_READBACK_SLOT_COUNT;
use display_finalize::DisplayFinalizeRoute;
#[cfg(test)]
use display_finalize::GpuDisplayFinalizeSurfaceSet;
pub(crate) use display_finalize::{
    GpuDisplayFinalizeDispatch, GpuDisplayFinalizeFrame, PendingGpuDisplayFinalize,
};
#[cfg(test)]
use media_upload::{MEDIA_UPLOAD_TEXTURE_POOL_IDLE_FRAMES, MEDIA_UPLOAD_TEXTURE_RING_LEN};
use media_upload::{MediaUploadTextureKey, MediaUploadTexturePool};
use native_screen::NativeScreenBridge;
pub(crate) use native_screen::NativeScreenCopyOutcome;
use pipeline::{GpuCompositorPipeline, UniformRingSlot};
#[cfg(test)]
use preview::PendingPreviewReadback;
use preview::{CachedPreviewSurface, GpuPreviewSurfaceSet, PendingPreviewMap};
pub(crate) use probe::{GpuCompositorProbe, probe_render_device};
#[allow(unused_imports)]
pub(crate) use projected::{GpuProjectedScenePreparation, GpuProjectedSceneResourceError};
use readback::{CachedReadbackKey, CachedReadbackSurface};
use sampler::CachedSampleResult;
pub(crate) use sampler::{GpuZoneSamplingDispatch, PendingGpuZoneSampling, ZoneTextureSample};
use screen_upload::{
    ScreenPublicationUploadPool, ScreenUploadContentKey, ScreenUploadResidencyPolicy,
};
use source::{CachedSourceUpload, SourceCopyBindGroupCache};
use submission::FrameInFlight;
pub(crate) use telemetry::submit;
#[cfg(test)]
pub(crate) use telemetry::thread_submissions;
pub(crate) use telemetry::{GpuReadbackKind, gpu_transfer_telemetry_snapshot, record_gpu_readback};
pub(crate) use telemetry::{GpuSparkleFlingerTelemetrySnapshot, record_gpu_display_finalize_latch};
use zone_preview::GpuZonePreviewLane;

pub(crate) fn gpu_sparkleflinger_telemetry_snapshot() -> GpuSparkleFlingerTelemetrySnapshot {
    telemetry::gpu_sparkleflinger_telemetry_snapshot()
}

const COMPOSITOR_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const COMPOSE_WORKGROUP_WIDTH: u32 = 8;
const COMPOSE_WORKGROUP_HEIGHT: u32 = 8;
const COMPOSE_PARAM_BYTES: usize = 176;
const SOURCE_COPY_PARAM_BYTES: usize = 16;
const DISPLAY_FINALIZE_PARAM_BYTES: usize = 112;
const PREVIEW_SCALE_PARAM_BYTES: usize = 32;
const MAX_CACHED_PREVIEW_SURFACES: usize = 3;
// A render owns the previous retained generation until the replacement frame
// is snapshotted, then retention atomically drops it, and a scene transition
// holds its frozen base generation (the outgoing scene, or an interrupted
// blend) for the whole fade. Scene GPU frames are not published outside that
// serial frame executor, so three generations cover every in-engine lease
// overlap without render-path allocation.
const IMMUTABLE_SCENE_GENERATIONS_IN_FLIGHT: usize = 3;
static NEXT_GPU_TEXTURE_STORAGE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_GPU_SURFACE_SET_GENERATION: AtomicU64 = AtomicU64::new(1);
#[allow(
    dead_code,
    reason = "allocated by the platform screen bridges that publish execution targets"
)]
static NEXT_SCREEN_TARGET_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) enum GpuComposeOutcome {
    Produced(ComposedFrameSet),
    Retained(ComposedFrameSet),
    Failed(anyhow::Error),
}

pub(crate) struct GpuCanvasGeneration {
    surfaces: GpuCompositorSurfaceSet,
    preview_surfaces: Option<GpuPreviewSurfaceSet>,
    sampling_readback_buffers: Option<SamplingReadbackBuffers>,
}

fn ensure_readback_buffer_capacity(
    max_buffer_size: u64,
    width: u32,
    height: u32,
    align_rows: bool,
) -> Result<u64> {
    let row_bytes = width
        .checked_mul(BYTES_PER_PIXEL as u32)
        .context("GPU readback row byte size overflowed")?;
    let bytes_per_row = if align_rows {
        row_bytes
            .checked_add(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT - 1)
            .map(|value| {
                value / wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
            })
            .context("GPU readback aligned row byte size overflowed")?
    } else {
        row_bytes
    };
    let required_bytes = u64::from(bytes_per_row)
        .checked_mul(u64::from(height))
        .context("GPU readback buffer byte size overflowed")?;
    anyhow::ensure!(
        required_bytes <= max_buffer_size,
        "GPU readback for {width}x{height} requires {required_bytes} bytes but the device supports {max_buffer_size} bytes per buffer"
    );
    Ok(required_bytes)
}

fn ensure_storage_buffer_capacity(
    max_storage_buffer_binding_size: u64,
    width: u32,
    height: u32,
) -> Result<u64> {
    let required_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(BYTES_PER_PIXEL as u64))
        .context("GPU storage buffer byte size overflowed")?;
    anyhow::ensure!(
        required_bytes <= max_storage_buffer_binding_size,
        "GPU storage buffer for {width}x{height} requires {required_bytes} bytes but the device supports {max_storage_buffer_binding_size} bytes per storage binding"
    );
    Ok(required_bytes)
}

fn try_create_gpu_resources<T>(
    device: &wgpu::Device,
    context: &'static str,
    create: impl FnOnce() -> T,
) -> Result<T> {
    let out_of_memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    #[cfg(test)]
    inject_scoped_allocation_failure(device);
    let resources = create();
    let validation_error = pollster::block_on(validation_scope.pop());
    let internal_error = pollster::block_on(internal_scope.pop());
    let out_of_memory_error = pollster::block_on(out_of_memory_scope.pop());
    if let Some(error) = validation_error.or(internal_error).or(out_of_memory_error) {
        anyhow::bail!("{context}: {error}");
    }
    Ok(resources)
}

#[cfg(test)]
thread_local! {
    /// Scoped allocations on this thread still set to fail.
    static FAILING_SCOPED_ALLOCATIONS: std::cell::Cell<u32> =
        const { std::cell::Cell::new(0) };
    /// Scoped allocations attempted on this thread.
    static SCOPED_ALLOCATION_ATTEMPTS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// Make the next scoped GPU allocation on this thread report an error, the
/// way an allocation that ran out of memory does.
#[cfg(test)]
pub(super) fn fail_next_scoped_gpu_allocation_for_test() {
    fail_scoped_gpu_allocations_for_test(1);
}

/// Make the next `count` scoped GPU allocations on this thread fail; zero
/// lets them succeed again.
#[cfg(test)]
pub(super) fn fail_scoped_gpu_allocations_for_test(count: u32) {
    FAILING_SCOPED_ALLOCATIONS.set(count);
}

/// Scoped GPU allocations attempted on this thread so far.
#[cfg(test)]
pub(super) fn scoped_gpu_allocation_attempts_for_test() -> u64 {
    SCOPED_ALLOCATION_ATTEMPTS.get()
}

#[cfg(test)]
fn inject_scoped_allocation_failure(device: &wgpu::Device) {
    SCOPED_ALLOCATION_ATTEMPTS.set(SCOPED_ALLOCATION_ATTEMPTS.get().saturating_add(1));
    let failing = FAILING_SCOPED_ALLOCATIONS.get();
    if failing > 0 {
        FAILING_SCOPED_ALLOCATIONS.set(failing - 1);
        // A buffer with no usage raises a validation error inside the open
        // scopes and leaves the device alive.
        let _ = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SparkleFlinger injected allocation failure"),
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        });
    }
}

fn reject_injected_gpu_preparation(fail_after_prepare: bool, resource: &'static str) -> Result<()> {
    anyhow::ensure!(
        !fail_after_prepare,
        "injected {resource} preparation failure"
    );
    Ok(())
}

pub(crate) struct GpuSparkleFlinger {
    render_device: GpuRenderDevice,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The queue position each recent render frame ended at, oldest first,
    /// so a frame waits for the GPU instead of piling up work behind it.
    gpu_frame_ends: std::collections::VecDeque<wgpu::SubmissionIndex>,
    probe: GpuCompositorProbe,
    max_buffer_size: u64,
    max_storage_buffer_binding_size: u64,
    canvas_gpu_admitted: bool,
    pipeline: GpuCompositorPipeline,
    spatial_sampler: GpuSpatialSampler,
    opaque_black_texture: Option<GpuCompositorTexture>,
    surfaces: Option<GpuCompositorSurfaceSet>,
    compositor_surface_cache: HashMap<(u32, u32), Option<GpuCompositorSurfaceSet>>,
    display_finalize_surfaces: HashMap<DisplayFinalizeCacheKey, DisplayFinalizeRoute>,
    display_finalize_generation: u64,
    admission_clock: admission::AdmissionClock,
    preview_surfaces: Option<GpuPreviewSurfaceSet>,
    media_texture_pools: HashMap<MediaUploadTextureKey, MediaUploadTexturePool>,
    media_texture_epoch: u64,
    /// The retained texture each scope class of a scene zone composes into.
    projected_zone_snapshots: HashMap<ZoneClassKey, Option<GpuProjectionSnapshot>>,
    zone_preview_lanes: HashMap<ZoneId, GpuZonePreviewLane>,
    immutable_scene_snapshots: Vec<GpuImmutableSceneSnapshot>,
    current_output: Option<GpuCompositorOutputSurface>,
    cached_composition_key: Option<CachedReadbackKey>,
    cached_readback_surface: Option<CachedReadbackSurface>,
    cached_preview_surfaces: Vec<CachedPreviewSurface>,
    frame_in_flight: Option<FrameInFlight>,
    pending_preview_map: Option<PendingPreviewMap>,
    ready_preview_surface: Option<PublishedSurface>,
    sampling_latch: SamplingReadbackLatch,
    screen_input: Option<screen_input::ScreenInput>,
    output_generation: u64,
    producer_content_generation: u64,
    cached_sample_result: Option<CachedSampleResult>,
    /// The platform's native screen execution path, if this device has one.
    screen_bridge: Option<Box<dyn NativeScreenBridge>>,
    /// The execution target the screen bridge currently publishes.
    screen_target: Option<ScreenNativeExecutionTarget>,
    native_screen_lease_retirements:
        SubmissionRetirementQueue<wgpu::SubmissionIndex, NativeScreenTextureLease>,
    #[cfg(test)]
    superseded_frame_count: usize,
    #[cfg(test)]
    zone_preview_stage_count: usize,
    #[cfg(test)]
    preview_surface_allocation_count: usize,
    #[cfg(test)]
    defer_preview_resolve_once: bool,
    /// The lanes of a scene preview superseded before its map began. The
    /// next one staged this frame is newer and serves them instead.
    superseded_preview_lanes: super::ScenePreviewLanes,
    /// The lanes of the scene previews finished since the frame last asked.
    landed_scene_previews: super::ScenePreviewLanes,
    #[cfg(test)]
    defer_preview_map_resolve_once: bool,
    /// Resolves each new preview map stays unfinished for, and the current
    /// map's remaining ones. A map with none remaining is waited for.
    #[cfg(test)]
    withheld_preview_map_polls: (u32, u32),
    #[cfg(test)]
    defer_display_finalize_resolve_once: bool,
    #[cfg(test)]
    fail_next_sampling_readback_preparation: bool,
    #[cfg(test)]
    fail_next_preview_scale_output_preparation: bool,
    #[cfg(test)]
    fail_next_screen_upload_pool_saturation: bool,
    #[cfg(test)]
    snapshot_texture_allocation_count: Cell<usize>,
    #[cfg(test)]
    compositor_surface_allocation_count: Cell<usize>,
    #[cfg(test)]
    projected_bind_group_creation_count: Cell<usize>,
    #[cfg(test)]
    fail_next_projected_scene_preparation: Cell<bool>,
}

pub(crate) struct GpuCompositorSurfaceSet {
    generation: u64,
    width: u32,
    height: u32,
    front: GpuCompositorTexture,
    back: GpuCompositorTexture,
    source: GpuCompositorTexture,
    bind_groups: GpuCompositorBindGroups,
    compose_source_bind_groups: ComposeSourceBindGroupCache,
    source_copy_bind_groups: SourceCopyBindGroupCache,
    cached_compose_params: Option<[u8; COMPOSE_PARAM_BYTES]>,
    cached_compose_params_slot: Option<UniformRingSlot>,
    pending_upload_buffers: PendingUploadBuffers,
    screen_upload_pool: ScreenPublicationUploadPool,
    uploaded_screen_frame_scratch: Vec<Option<GpuTextureFrame>>,
    front_contents: Option<CachedSourceUpload>,
    back_contents: Option<CachedSourceUpload>,
    cached_source_upload: Option<CachedSourceUpload>,
    #[cfg(test)]
    front_upload_count: usize,
    #[cfg(test)]
    source_upload_count: usize,
    #[cfg(test)]
    compose_dispatch_count: usize,
    #[cfg(test)]
    compose_param_write_count: usize,
    #[cfg(test)]
    screen_layer_host_allocation_count: usize,
}

/// Uniform spills live until submission. Source uploads return to this
/// surface set only after their copy has completed and the buffer remaps.
#[derive(Default)]
struct PendingUploadBuffers {
    buffers: Vec<wgpu::Buffer>,
    source_pool: Option<SourceUploadPool>,
    #[cfg(test)]
    creation_count: usize,
}

struct SourceUploadPool {
    recycle: std::sync::mpsc::SyncSender<wgpu::Buffer>,
    ready: std::sync::mpsc::Receiver<wgpu::Buffer>,
}

impl Default for SourceUploadPool {
    fn default() -> Self {
        // Retain two overlays for each of two frames in flight. Bursts can
        // use more uploads without waiting or growing the idle pool.
        let (recycle, ready) = std::sync::mpsc::sync_channel(4);
        Self { recycle, ready }
    }
}

impl PendingUploadBuffers {
    fn push(&mut self, buffer: wgpu::Buffer) {
        #[cfg(test)]
        {
            self.creation_count = self.creation_count.saturating_add(1);
        }
        self.buffers.push(buffer);
    }

    fn clear(&mut self) {
        self.buffers.clear();
    }
}

pub(crate) struct GpuCompositorTexture {
    storage_id: u64,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

pub(crate) struct GpuProjectionSnapshot {
    width: u32,
    height: u32,
    texture: GpuCompositorTexture,
    content_generation: u64,
    lease: Arc<GpuTextureFrameLease>,
}

pub(crate) struct GpuImmutableSceneSnapshot {
    width: u32,
    height: u32,
    texture: GpuCompositorTexture,
    content_generation: u64,
    lease: Arc<GpuTextureFrameLease>,
}

struct GpuCompositorBindGroups {
    front_to_back: wgpu::BindGroup,
    back_to_front: wgpu::BindGroup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GpuCompositorSurfaceSnapshot {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) texture_format: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuCompositorOutputSurface {
    Front,
    Back,
}

impl GpuSparkleFlinger {
    #[cfg(test)]
    pub(crate) fn display_finalize_readback_slots_in_use(&self) -> usize {
        self.display_finalize_surfaces
            .values()
            .filter_map(DisplayFinalizeRoute::surfaces)
            .map(GpuDisplayFinalizeSurfaceSet::readback_slots_in_use)
            .sum()
    }

    pub(crate) fn surface_pool_counts(&mut self) -> SparkleFlingerSurfacePoolCounts {
        let preview = self.preview_surfaces.as_mut().map_or_else(
            SurfaceStateCounts::default,
            GpuPreviewSurfaceSet::surface_pool_counts,
        );
        let mut compositor = self.sampling_latch.surface_pool_counts();
        for surfaces in self
            .display_finalize_surfaces
            .values_mut()
            .filter_map(DisplayFinalizeRoute::surfaces_mut)
        {
            compositor = merge_surface_state_counts(compositor, surfaces.surface_pool_counts());
        }
        SparkleFlingerSurfacePoolCounts {
            preview,
            compositor,
        }
    }
}

fn merge_surface_state_counts(
    mut total: SurfaceStateCounts,
    counts: SurfaceStateCounts,
) -> SurfaceStateCounts {
    total.free = total.free.saturating_add(counts.free);
    total.dequeued = total.dequeued.saturating_add(counts.dequeued);
    total.published = total.published.saturating_add(counts.published);
    total
}

#[allow(
    clippy::missing_fields_in_debug,
    reason = "compositor owns non-Debug GPU handles; surfacing probe + snapshot is sufficient for tracing"
)]
impl fmt::Debug for GpuSparkleFlinger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuSparkleFlinger")
            .field("probe", &self.probe)
            .field("surface_snapshot", &self.surface_snapshot())
            .finish()
    }
}

impl Drop for GpuSparkleFlinger {
    fn drop(&mut self) {
        self.wait_for_native_screen_lease_retirements();
    }
}

impl GpuCompositorSurfaceSet {
    fn finish_pending_uploads(&mut self, submission_index: wgpu::SubmissionIndex) {
        self.pending_upload_buffers.clear();
        self.screen_upload_pool.mark_submitted(submission_index);
    }

    fn discard_pending_uploads(&mut self) {
        self.pending_upload_buffers.clear();
        self.screen_upload_pool.discard_encoding();
    }

    /// Drop the uploads staged for a composition encoder that will never be
    /// submitted, and forget what its textures were recorded to hold, so the
    /// next composition uploads and composes again instead of trusting work
    /// that never ran.
    fn abandon_encoded_composition(&mut self) {
        self.discard_pending_uploads();
        self.cached_source_upload = None;
        self.front_contents = None;
        self.back_contents = None;
    }

    fn try_new(
        device: &wgpu::Device,
        pipeline: &GpuCompositorPipeline,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let generation = NEXT_GPU_SURFACE_SET_GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| anyhow::anyhow!("GPU compositor surface identity space is exhausted"))?;
        let out_of_memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let view_formats: &[wgpu::TextureFormat] = if pipeline.hardware_srgb {
            &[wgpu::TextureFormat::Rgba8UnormSrgb]
        } else {
            &[]
        };
        let front = GpuCompositorTexture::new_with_views(
            device,
            width,
            height,
            "SparkleFlinger Front",
            view_formats,
        );
        let back = GpuCompositorTexture::new_with_views(
            device,
            width,
            height,
            "SparkleFlinger Back",
            view_formats,
        );
        let source = GpuCompositorTexture::new(device, width, height, "SparkleFlinger Source");

        let surfaces = Self {
            generation,
            width,
            height,
            bind_groups: GpuCompositorBindGroups::new(device, pipeline, &front, &back, &source),
            compose_source_bind_groups: ComposeSourceBindGroupCache::default(),
            source_copy_bind_groups: SourceCopyBindGroupCache::default(),
            front,
            back,
            source,
            cached_compose_params: None,
            cached_compose_params_slot: None,
            pending_upload_buffers: PendingUploadBuffers::default(),
            screen_upload_pool: ScreenPublicationUploadPool::new(
                ScreenUploadResidencyPolicy::compositor_pipeline(),
            ),
            uploaded_screen_frame_scratch: Vec::new(),
            front_contents: None,
            back_contents: None,
            cached_source_upload: None,
            #[cfg(test)]
            front_upload_count: 0,
            #[cfg(test)]
            source_upload_count: 0,
            #[cfg(test)]
            compose_dispatch_count: 0,
            #[cfg(test)]
            compose_param_write_count: 0,
            #[cfg(test)]
            screen_layer_host_allocation_count: 0,
        };
        let validation_error = pollster::block_on(validation_scope.pop());
        let internal_error = pollster::block_on(internal_scope.pop());
        let out_of_memory_error = pollster::block_on(out_of_memory_scope.pop());
        if let Some(error) = validation_error.or(internal_error).or(out_of_memory_error) {
            anyhow::bail!("GPU compositor surface allocation failed: {error}");
        }
        Ok(surfaces)
    }

    fn snapshot(&self) -> GpuCompositorSurfaceSnapshot {
        GpuCompositorSurfaceSnapshot {
            width: self.width,
            height: self.height,
            texture_format: texture_format_name(COMPOSITOR_TEXTURE_FORMAT),
        }
    }
}

impl GpuCompositorTexture {
    fn try_new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        label: &'static str,
    ) -> Result<Self> {
        let out_of_memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let texture = Self::new(device, width, height, label);
        let validation_error = pollster::block_on(validation_scope.pop());
        let internal_error = pollster::block_on(internal_scope.pop());
        let out_of_memory_error = pollster::block_on(out_of_memory_scope.pop());
        if let Some(error) = validation_error.or(internal_error).or(out_of_memory_error) {
            anyhow::bail!("GPU texture allocation failed for {label}: {error}");
        }
        Ok(texture)
    }

    fn new(device: &wgpu::Device, width: u32, height: u32, label: &'static str) -> Self {
        Self::new_with_views(device, width, height, label, &[])
    }

    fn new_with_views(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        label: &'static str,
        view_formats: &[wgpu::TextureFormat],
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: texture_extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COMPOSITOR_TEXTURE_FORMAT,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            storage_id: NEXT_GPU_TEXTURE_STORAGE_ID.fetch_add(1, Ordering::Relaxed),
            texture,
            view,
        }
    }
}

impl GpuCompositorBindGroups {
    fn new(
        device: &wgpu::Device,
        pipeline: &GpuCompositorPipeline,
        front: &GpuCompositorTexture,
        back: &GpuCompositorTexture,
        source: &GpuCompositorTexture,
    ) -> Self {
        Self {
            front_to_back: create_compose_bind_group(
                device,
                pipeline,
                &front.view,
                &source.view,
                &back.view,
                "SparkleFlinger GPU bind group front->back",
            ),
            back_to_front: create_compose_bind_group(
                device,
                pipeline,
                &back.view,
                &source.view,
                &front.view,
                "SparkleFlinger GPU bind group back->front",
            ),
        }
    }
}

fn texture_extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn padded_bytes_per_row(width: u32) -> u32 {
    let unpadded = width * BYTES_PER_PIXEL as u32;
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    unpadded.div_ceil(alignment) * alignment
}

#[cfg(test)]
#[allow(clippy::manual_let_else)]
mod tests;
