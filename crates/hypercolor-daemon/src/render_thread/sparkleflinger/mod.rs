mod cpu;
mod face_overlay;
#[cfg(feature = "wgpu")]
pub(crate) mod gpu;
#[cfg(feature = "wgpu")]
mod gpu_area_sat;
#[cfg(feature = "wgpu")]
mod gpu_buffer_init;
#[cfg(feature = "wgpu")]
mod gpu_sampling;
mod transform;
mod zone_preview;

#[cfg(all(feature = "wgpu", feature = "allocation-contract-tests"))]
#[doc(hidden)]
pub struct ProjectedLookupAllocationFixture(gpu::GpuProjectedLookupAllocationFixture);

#[cfg(all(feature = "wgpu", feature = "allocation-contract-tests"))]
impl ProjectedLookupAllocationFixture {
    #[must_use]
    pub fn new(source_count: usize) -> Self {
        Self(gpu::GpuProjectedLookupAllocationFixture::new(source_count))
    }

    #[must_use]
    pub fn run_round(&self) -> bool {
        self.0.run_round()
    }
}

use anyhow::{Result, bail};
#[cfg(feature = "wgpu")]
use hypercolor_core::bus::DisplayYuv420Frame;
#[cfg(feature = "wgpu")]
use hypercolor_core::input::screen::ScreenBranchPublication;
use hypercolor_core::input::screen::ScreenNativeExecutionTarget;
use hypercolor_core::spatial::{LayerPlacement, PreparedZonePlan};
#[cfg(feature = "wgpu")]
use hypercolor_types::canvas::Rgba;
use hypercolor_types::canvas::{
    Canvas, PublishedSurface, RenderSurfacePool, SurfaceDescriptor, SurfaceLease,
    SurfaceStateCounts,
};
use hypercolor_types::config::RenderAccelerationMode;
use hypercolor_types::device::{DeviceId, DisplayFrameFormat};
use hypercolor_types::event::ZoneColors;
use hypercolor_types::layer::BlendMode;
#[cfg(feature = "wgpu")]
use hypercolor_types::layer::SceneLayerId;
use hypercolor_types::layer::{LayerAdjust, LayerTransform};
use hypercolor_types::scene::ZoneId;
use hypercolor_types::spatial::{EdgeBehavior, NormalizedPosition};
use hypercolor_types::viewport::FitMode;

#[cfg(feature = "wgpu")]
use super::failure_log::FailureLog;
#[cfg(feature = "wgpu")]
use super::producer_queue::GpuTextureFrame;
use crate::performance::CompositorBackendKind;
#[cfg(feature = "wgpu")]
use crate::render_thread::gpu_device::GpuRenderDevice;
#[cfg(feature = "wgpu")]
use crate::render_thread::sparkleflinger::gpu::{
    GpuDisplayFinalizeDispatch, GpuDisplayFinalizeFrame, GpuZoneSamplingDispatch,
    PendingGpuDisplayFinalize, PendingGpuZoneSampling,
};
use crate::startup::StartupProgress;
#[cfg(feature = "wgpu")]
pub(crate) use gpu::ZoneTextureSample;
#[cfg(test)]
pub(crate) use transform::layer_draws_for_test;

use super::producer_queue::ProducerFrame;
use super::render_zones::ZoneClassKey;

/// One retained texture a scene zone composes into: a texture per scope
/// class, which is one per zone for a zone with no scoped layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectedZoneTextureRequirement {
    pub(crate) direct_face: bool,
    pub(crate) key: ZoneClassKey,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompositionMode {
    Replace,
    Alpha,
    Add,
    Screen,
    Multiply,
    Overlay,
    SoftLight,
    ColorDodge,
    Difference,
    Tint,
    LumaReveal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CompositionTransform {
    pub(crate) anchor: NormalizedPosition,
    pub(crate) scale: [f32; 2],
    pub(crate) rotation: f32,
    pub(crate) fit: FitMode,
}

impl CompositionTransform {
    fn is_identity(self) -> bool {
        self == Self::default()
    }
}

impl Default for CompositionTransform {
    fn default() -> Self {
        Self {
            anchor: NormalizedPosition::new(0.5, 0.5),
            scale: [1.0, 1.0],
            rotation: 0.0,
            fit: FitMode::Cover,
        }
    }
}

impl From<LayerTransform> for CompositionTransform {
    fn from(value: LayerTransform) -> Self {
        let value = value.normalized();
        Self {
            anchor: value.anchor,
            scale: value.scale,
            rotation: value.rotation,
            fit: value.fit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CompositionAdjust {
    pub(crate) brightness: f32,
    pub(crate) saturation: f32,
    pub(crate) hue_shift: f32,
    pub(crate) tint: [f32; 4],
    pub(crate) tint_strength: f32,
    pub(crate) contrast: f32,
}

impl CompositionAdjust {
    fn is_identity(self) -> bool {
        self == Self::default()
    }

    pub(crate) const fn to_layer_adjust(self) -> LayerAdjust {
        LayerAdjust {
            brightness: self.brightness,
            saturation: self.saturation,
            hue_shift: self.hue_shift,
            tint: self.tint,
            tint_strength: self.tint_strength,
            contrast: self.contrast,
        }
    }
}

impl Default for CompositionAdjust {
    fn default() -> Self {
        Self {
            brightness: 1.0,
            saturation: 1.0,
            hue_shift: 0.0,
            tint: [1.0, 1.0, 1.0, 1.0],
            tint_strength: 0.0,
            contrast: 0.0,
        }
    }
}

impl From<LayerAdjust> for CompositionAdjust {
    fn from(value: LayerAdjust) -> Self {
        let value = value.normalized();
        Self {
            brightness: value.brightness,
            saturation: value.saturation,
            hue_shift: value.hue_shift,
            tint: value.tint,
            tint_strength: value.tint_strength,
            contrast: value.contrast,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompositionLayer {
    frame: ProducerFrame,
    mode: CompositionMode,
    opacity: f32,
    opaque_hint: bool,
    transform: Option<CompositionTransform>,
    adjust: Option<CompositionAdjust>,
    /// Where the source lands on the target when the layer is framed to
    /// some of its zone's outputs. It stands in for `transform`: the
    /// layer's own anchor, scale, rotation, and fit are part of it. Where
    /// the placement draws nothing the layer leaves the target as it is,
    /// whatever its mode.
    placement: Option<LayerPlacement>,
}

impl CompositionLayer {
    pub fn replace_canvas(canvas: Canvas) -> Self {
        Self::replace_opaque(ProducerFrame::Canvas(canvas))
    }

    pub fn replace_surface(surface: PublishedSurface) -> Self {
        Self::replace_opaque(ProducerFrame::Surface(surface))
    }

    pub fn alpha_canvas(canvas: Canvas, opacity: f32) -> Self {
        Self::alpha_opaque(ProducerFrame::Canvas(canvas), opacity)
    }

    pub fn add_canvas(canvas: Canvas, opacity: f32) -> Self {
        Self::add_opaque(ProducerFrame::Canvas(canvas), opacity)
    }

    pub fn screen_canvas(canvas: Canvas, opacity: f32) -> Self {
        Self::screen_opaque(ProducerFrame::Canvas(canvas), opacity)
    }

    #[allow(
        dead_code,
        reason = "used by tests and the optional wgpu compositor lane"
    )]
    pub(crate) fn replace(frame: ProducerFrame) -> Self {
        Self::from_parts(frame, CompositionMode::Replace, 1.0, false)
    }

    pub(crate) fn replace_opaque(frame: ProducerFrame) -> Self {
        Self::from_parts(frame, CompositionMode::Replace, 1.0, true)
    }

    pub(crate) fn from_parts(
        frame: ProducerFrame,
        mode: CompositionMode,
        opacity: f32,
        opaque_hint: bool,
    ) -> Self {
        Self {
            frame,
            mode,
            opacity,
            opaque_hint,
            transform: None,
            adjust: None,
            placement: None,
        }
    }

    pub(crate) fn with_transform(mut self, transform: CompositionTransform) -> Self {
        if !transform.is_identity() {
            self.transform = Some(transform);
        }
        self
    }

    /// Draw the layer's source through `placement` and nowhere else. The
    /// placement carries the layer's own transform, so any set with
    /// [`Self::with_transform`] is dropped.
    pub(crate) fn with_placement(mut self, placement: LayerPlacement) -> Self {
        self.transform = None;
        self.placement = Some(placement);
        self
    }

    /// Whether the layer draws through a placement, and so never takes the
    /// place of the whole target the way a plain replace does.
    pub(crate) const fn is_framed(&self) -> bool {
        self.placement.is_some()
    }

    pub(crate) fn with_adjust(mut self, adjust: CompositionAdjust) -> Self {
        if !adjust.is_identity() {
            self.adjust = Some(adjust);
        }
        self
    }

    fn into_base_layer(mut self) -> Self {
        self.mode = CompositionMode::Replace;
        self
    }

    #[allow(
        dead_code,
        reason = "used by tests and the optional wgpu compositor lane"
    )]
    pub(crate) fn alpha(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Alpha, opacity, false)
    }

    pub(crate) fn alpha_opaque(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Alpha, opacity, true)
    }

    #[allow(
        dead_code,
        reason = "used by tests and the optional wgpu compositor lane"
    )]
    pub(crate) fn add(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Add, opacity, false)
    }

    pub(crate) fn add_opaque(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Add, opacity, true)
    }

    #[allow(
        dead_code,
        reason = "used by tests and the optional wgpu compositor lane"
    )]
    pub(crate) fn screen(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Screen, opacity, false)
    }

    pub(crate) fn screen_opaque(frame: ProducerFrame, opacity: f32) -> Self {
        Self::from_parts(frame, CompositionMode::Screen, opacity, true)
    }

    fn is_bypass_candidate(&self) -> bool {
        #[cfg(feature = "servo-gpu-import")]
        if matches!(self.frame, ProducerFrame::Gpu(_)) {
            return false;
        }
        #[cfg(feature = "wgpu")]
        if matches!(self.frame, ProducerFrame::GpuTexture(_)) {
            return false;
        }

        self.mode == CompositionMode::Replace
            && self.opacity >= 1.0
            && self.transform.is_none()
            && self.adjust.is_none()
            && self.placement.is_none()
    }

    fn frame_matches_size(&self, width: u32, height: u32) -> bool {
        self.frame.width() == width && self.frame.height() == height
    }

    fn can_bypass_for_size(&self, width: u32, height: u32) -> bool {
        self.is_bypass_candidate() && self.frame_matches_size(width, height)
    }

    fn needs_processing_for_size(&self, width: u32, height: u32) -> bool {
        self.transform.is_some()
            || self.adjust.is_some()
            || self.placement.is_some()
            || !self.frame_matches_size(width, height)
    }

    /// Mirrors the direct-copy fast path in `compose_layer_into_gpu`: a fully
    /// opaque replace layer with no processing copies straight into the output
    /// texture without reading the current surface.
    #[cfg(feature = "wgpu")]
    fn replaces_output_directly(&self, width: u32, height: u32) -> bool {
        self.mode == CompositionMode::Replace
            && self.opacity >= 1.0
            && !self.needs_processing_for_size(width, height)
    }

    /// What this layer contributes to a composition, without its pixels:
    /// layers with equal identities compose identically.
    pub(crate) fn identity(&self) -> Option<CompositionLayerIdentity> {
        Some(CompositionLayerIdentity {
            frame: self.frame.stable_identity()?,
            mode: self.mode,
            opacity_bits: self.opacity.to_bits(),
            opaque_hint: self.opaque_hint,
            transform: self.transform,
            adjust: self.adjust,
            placement: self.placement,
        })
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn gpu_frame_identity_for_test(
        &self,
    ) -> Option<(u64, u64, super::producer_queue::GpuTextureFrameOrigin)> {
        let ProducerFrame::GpuTexture(frame) = &self.frame else {
            return None;
        };
        Some((frame.storage_id, frame.content_generation, frame.origin))
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn gpu_frame_lease_count_for_test(&self) -> Option<usize> {
        let ProducerFrame::GpuTexture(frame) = &self.frame else {
            return None;
        };
        frame
            .immutable_lease
            .as_ref()
            .map(std::sync::Arc::strong_count)
    }
}

/// See [`CompositionLayer::identity`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CompositionLayerIdentity {
    frame: super::producer_queue::ProducerFrameIdentity,
    mode: CompositionMode,
    opacity_bits: u32,
    opaque_hint: bool,
    transform: Option<CompositionTransform>,
    adjust: Option<CompositionAdjust>,
    placement: Option<LayerPlacement>,
}

#[derive(Debug, Clone)]
pub struct CompositionPlan {
    width: u32,
    height: u32,
    layers: Vec<CompositionLayer>,
    cpu_replay_cacheable: bool,
    /// See [`Self::preserving_scene_preview`].
    preserves_scene_preview: bool,
    /// See [`Self::composed_on_cpu`].
    cpu_only: bool,
}

impl CompositionPlan {
    pub fn single(width: u32, height: u32, layer: CompositionLayer) -> Self {
        Self {
            width,
            height,
            layers: vec![layer.into_base_layer()],
            cpu_replay_cacheable: true,
            preserves_scene_preview: false,
            cpu_only: false,
        }
    }

    pub fn with_layers(width: u32, height: u32, layers: Vec<CompositionLayer>) -> Self {
        let mut layers = layers;
        if let Some(layer) = layers.first_mut() {
            layer.mode = CompositionMode::Replace;
        }
        Self {
            width,
            height,
            layers,
            cpu_replay_cacheable: true,
            preserves_scene_preview: false,
            cpu_only: false,
        }
    }

    #[must_use]
    pub fn with_cpu_replay_cacheable(mut self, cacheable: bool) -> Self {
        self.cpu_replay_cacheable = cacheable;
        self
    }

    /// Mark a composition made for another consumer of the shared
    /// compositor, such as a zone or display-face frame or the projected
    /// scene, rather than the scene's own output. It leaves the scene
    /// preview alone: it neither stages a GPU preview readback nor cancels
    /// one in flight, and it leaves the active preview request unchanged.
    #[must_use]
    pub(crate) fn preserving_scene_preview(mut self) -> Self {
        self.preserves_scene_preview = true;
        self
    }

    /// Keep a scene preview readback in flight when `keep` is set: this
    /// frame of the scene composes no preview, and an earlier one's has not
    /// landed.
    #[must_use]
    pub(crate) fn keeping_scene_preview(self, keep: bool) -> Self {
        if keep {
            self.preserving_scene_preview()
        } else {
            self
        }
    }

    /// Compose on the CPU whatever the backend. A GPU compositor hands a
    /// CPU canvas back through one readback latch keyed by size alone, a
    /// frame late, so of several plans of one size composed in a frame one
    /// can be handed another's pixels. A plan that must not be is composed
    /// where its canvas is made. Its layers must be CPU frames.
    #[must_use]
    pub(crate) fn composed_on_cpu(mut self) -> Self {
        self.cpu_only = true;
        self
    }

    #[cfg(feature = "wgpu")]
    fn into_layers(self) -> Vec<CompositionLayer> {
        self.layers
    }

    #[cfg_attr(
        not(feature = "wgpu"),
        allow(dead_code, reason = "only used by the optional wgpu compositor lane")
    )]
    #[cfg(feature = "wgpu")]
    fn contains_gpu_frames(&self) -> bool {
        self.layers.iter().any(|layer| match &layer.frame {
            #[cfg(feature = "servo-gpu-import")]
            ProducerFrame::Gpu(_) => true,
            #[cfg(feature = "wgpu")]
            ProducerFrame::GpuTexture(_) => true,
            _ => false,
        })
    }

    #[cfg_attr(
        not(feature = "wgpu"),
        allow(dead_code, reason = "only used by the optional wgpu compositor lane")
    )]
    #[cfg(not(feature = "wgpu"))]
    const fn contains_gpu_frames(&self) -> bool {
        false
    }
}

#[cfg(feature = "wgpu")]
struct ReusableCompositionPlan<'a> {
    target: &'a mut Vec<CompositionLayer>,
    plan: Option<CompositionPlan>,
}

#[cfg(feature = "wgpu")]
impl<'a> ReusableCompositionPlan<'a> {
    fn new(target: &'a mut Vec<CompositionLayer>, width: u32, height: u32) -> Self {
        Self {
            plan: Some(
                CompositionPlan::with_layers(width, height, std::mem::take(target))
                    .with_cpu_replay_cacheable(false)
                    .preserving_scene_preview(),
            ),
            target,
        }
    }

    fn plan(&self) -> &CompositionPlan {
        self.plan
            .as_ref()
            .expect("reusable composition plan remains installed until drop")
    }
}

#[cfg(feature = "wgpu")]
impl Drop for ReusableCompositionPlan<'_> {
    fn drop(&mut self) {
        if let Some(plan) = self.plan.take() {
            *self.target = plan.into_layers();
        }
    }
}

#[cfg(feature = "wgpu")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MediaTextureSourceKey(u128);

#[cfg(feature = "wgpu")]
impl MediaTextureSourceKey {
    pub(crate) fn from_media_layer(layer_id: SceneLayerId) -> Self {
        Self(layer_id.as_uuid().as_u128())
    }

    #[cfg(test)]
    pub(crate) const fn for_test(value: u128) -> Self {
        Self(value)
    }
}

#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DisplayFinalizeCacheKey {
    pub(crate) zone_id: ZoneId,
    pub(crate) device_id: DeviceId,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) circular: bool,
    pub(crate) frame_format: DisplayFrameFormat,
}

#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct DisplayFinalizeParams {
    pub(crate) cache_key: DisplayFinalizeCacheKey,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) circular: bool,
    pub(crate) brightness: f32,
    pub(crate) viewport_position: NormalizedPosition,
    pub(crate) viewport_size: NormalizedPosition,
    pub(crate) viewport_rotation: f32,
    pub(crate) viewport_scale: f32,
    pub(crate) viewport_edge_behavior: EdgeBehavior,
    pub(crate) blend_mode: BlendMode,
    pub(crate) opacity: f32,
    /// The backdrop fades in over the one the screen showed before, while a
    /// scene transition runs. The face, if any, is laid over the mix.
    pub(crate) fade: Option<DisplayFinalizeFade>,
}

/// A backdrop part way in over the backdrop its screen showed before.
#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DisplayFinalizeFade {
    pub(crate) base: DisplayFinalizeFadeBase,
    /// How far the backdrop has faded in, from 0 to 1.
    pub(crate) weight: f32,
}

/// The backdrop a fade starts from.
#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayFinalizeFadeBase {
    Black,
    /// The picture another route's last pass left on the GPU, at the size
    /// of the panel this pass draws. A base that is gone, or another size,
    /// is no base: the backdrop shows as it is.
    Route(DisplayFinalizeCacheKey),
}

#[derive(Debug, Clone)]
pub struct ComposedFrameSet {
    pub sampling_canvas: Option<Canvas>,
    pub sampling_surface: Option<PublishedSurface>,
    pub preview_surface: Option<PublishedSurface>,
    pub bypassed: bool,
    pub(crate) backend: CompositorBackendKind,
    pub(crate) gpu_readback_failed: bool,
    pub(crate) compositor_acceleration_downgraded: bool,
}

pub(crate) type RenderFrame = (Canvas, Option<PublishedSurface>);

/// The preview lanes that share the scene canvas readback and publish at
/// their own cadence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScenePreviewLanes {
    pub(crate) canvas: bool,
    pub(crate) screen_canvas: bool,
}

impl ScenePreviewLanes {
    pub(crate) const fn any(self) -> bool {
        self.canvas || self.screen_canvas
    }

    #[cfg(feature = "wgpu")]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self {
            canvas: self.canvas || other.canvas,
            screen_canvas: self.screen_canvas || other.screen_canvas,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSurfaceRequest {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
enum SparkleFlingerBackend {
    Cpu(cpu::CpuSparkleFlinger),
    #[cfg(feature = "wgpu")]
    Gpu {
        gpu: gpu::GpuSparkleFlinger,
        cpu_fallback: cpu::CpuSparkleFlinger,
    },
}

#[derive(Debug)]
pub struct SparkleFlinger {
    backend: SparkleFlingerBackend,
    screen_plan_generation: Option<u64>,
    active_preview_request: Option<PreviewSurfaceRequest>,
    preview_surface_pool: RenderSurfacePool,
    composition_surface_pool: RenderSurfacePool,
    face_overlay_surface_pool: RenderSurfacePool,
    /// Texture passes the GPU sampler encoded for LED sampling since the
    /// last `take_led_sample_passes`.
    led_sample_passes: u32,
    /// Counts the scene switches LED samples are told apart by.
    led_sample_epoch: u64,
    /// Have the GPU finish an LED sample before it is first asked for, so
    /// that when one lands does not depend on how fast the GPU is.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) settles_led_samples_for_test: bool,
    /// The projected scene composition failure last logged, so one that
    /// persists warns once rather than every frame.
    #[cfg(feature = "wgpu")]
    projected_scene_failures: FailureLog<ProjectedSceneFailure>,
}

/// Why a projected scene composition failed, as its failure log tells
/// failures apart.
#[cfg(feature = "wgpu")]
#[derive(Debug, PartialEq, Eq)]
enum ProjectedSceneFailure {
    UnsupportedPlan,
    Composition(String),
}

pub(crate) enum SparkleFlingerCanvasPreparation {
    Cpu(cpu::CpuCanvasPreparation),
    #[cfg(feature = "wgpu")]
    Gpu(Box<gpu::GpuCanvasPreparation>),
    #[cfg(feature = "wgpu")]
    GpuCpuFallback(cpu::CpuCanvasPreparation),
}

pub(crate) enum SparkleFlingerSamplingPreparation {
    Cpu,
    #[cfg(feature = "wgpu")]
    Gpu(gpu_sampling::GpuSamplingPreparation),
}

impl SparkleFlingerSamplingPreparation {
    pub(crate) const fn requires_cpu_sampling(&self) -> bool {
        match self {
            Self::Cpu => true,
            #[cfg(feature = "wgpu")]
            Self::Gpu(preparation) => !preparation.is_admitted(),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) const fn is_admitted(&self) -> bool {
        match self {
            Self::Cpu => false,
            Self::Gpu(preparation) => preparation.is_admitted(),
        }
    }
}

pub(crate) enum SparkleFlingerProjectedScenePreparation {
    Cpu,
    #[cfg(feature = "wgpu")]
    Gpu(gpu::GpuProjectedScenePreparation),
}

impl SparkleFlingerProjectedScenePreparation {
    pub(crate) const fn gpu_projection_admitted(&self) -> bool {
        match self {
            Self::Cpu => false,
            #[cfg(feature = "wgpu")]
            Self::Gpu(preparation) => preparation.is_admitted(),
        }
    }
}

impl SparkleFlingerCanvasPreparation {
    pub(crate) const fn requires_cpu_sampling(&self) -> bool {
        match self {
            Self::Cpu(_) => true,
            #[cfg(feature = "wgpu")]
            Self::Gpu(preparation) => !preparation.is_admitted(),
            #[cfg(feature = "wgpu")]
            Self::GpuCpuFallback(_) => true,
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) const fn is_admitted(&self) -> bool {
        match self {
            Self::Cpu(_) => true,
            #[cfg(feature = "wgpu")]
            Self::Gpu(preparation) => preparation.is_admitted(),
            #[cfg(feature = "wgpu")]
            Self::GpuCpuFallback(_) => false,
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) const fn gpu_output_admitted(&self) -> bool {
        matches!(self, Self::Gpu(preparation) if preparation.is_admitted())
    }

    #[cfg(feature = "wgpu")]
    fn gpu_preparation(&self) -> Option<&gpu::GpuCanvasPreparation> {
        match self {
            Self::Gpu(preparation) => Some(preparation.as_ref()),
            Self::Cpu(_) | Self::GpuCpuFallback(_) => None,
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn force_cpu_fallback(&mut self, width: u32, height: u32) -> Result<()> {
        if matches!(self, Self::Gpu(_)) {
            *self = Self::GpuCpuFallback(cpu::CpuCanvasPreparation::try_new(width, height)?);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SparkleFlingerSurfacePoolCounts {
    pub(crate) preview: SurfaceStateCounts,
    pub(crate) compositor: SurfaceStateCounts,
}

impl SparkleFlingerSurfacePoolCounts {
    #[cfg(feature = "wgpu")]
    pub(crate) fn merged(self, other: Self) -> Self {
        Self {
            preview: merge_surface_state_counts(self.preview, other.preview),
            compositor: merge_surface_state_counts(self.compositor, other.compositor),
        }
    }
}

#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
pub(crate) enum ZoneSamplingDispatch {
    Unsupported,
    Ready,
    Saturated,
    Pending(PendingZoneSampling),
}

pub(crate) enum PendingZoneSampling {
    #[cfg(feature = "wgpu")]
    Gpu {
        pending: PendingGpuZoneSampling,
        /// The sampling epoch it was dispatched in.
        epoch: u64,
    },
}

/// What a zone sampling dispatch reads.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "wgpu"), allow(dead_code))]
pub(crate) enum ZoneSamplingRequest<'a> {
    /// The compositor's current output, sampled with one prepared plan, and
    /// any zone textures sampled beside it in the same dispatch.
    Output {
        prepared_zones: &'a [PreparedZonePlan],
        #[cfg(feature = "wgpu")]
        textures: &'a [ZoneTextureSample],
    },
    /// Retained zone textures, each sampled with its own prepared plan.
    #[cfg(feature = "wgpu")]
    ZoneTextures(&'a [ZoneTextureSample]),
}

#[cfg(feature = "wgpu")]
#[derive(Clone, Copy)]
pub(crate) struct DisplayFinalizeRequest<'a> {
    pub scene: &'a ProducerFrame,
    pub face: Option<&'a ProducerFrame>,
    pub params: DisplayFinalizeParams,
}

#[cfg(feature = "wgpu")]
pub(crate) enum DisplayFinalizeDispatch {
    Unsupported,
    Saturated,
    Pending(PendingDisplayFinalization),
}

#[cfg(feature = "wgpu")]
pub(crate) enum DisplayFinalizeFrame {
    Rgba(PublishedSurface),
    Yuv420(DisplayYuv420Frame),
}

#[cfg(feature = "wgpu")]
pub(crate) struct PendingDisplayFinalization(PendingGpuDisplayFinalize);

impl SparkleFlinger {
    /// Capability features the native screen bridge reports for the
    /// screen source, such as Metal 4 availability on macOS.
    #[cfg(all(target_os = "macos", feature = "wgpu", feature = "screen-capture"))]
    pub(crate) fn screen_source_capability_features(&self) -> Vec<(&'static str, bool)> {
        match &self.backend {
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.screen_source_capability_features(),
            _ => Vec::new(),
        }
    }

    #[cfg_attr(not(feature = "wgpu"), allow(unused_variables))]
    pub(crate) fn prepare_zone_sampling_plan(
        &mut self,
        width: u32,
        height: u32,
        prepared_zones: &[PreparedZonePlan],
    ) -> SparkleFlingerSamplingPreparation {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => SparkleFlingerSamplingPreparation::Cpu,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => SparkleFlingerSamplingPreparation::Gpu(
                gpu.prepare_zone_sampling_plan(width, height, prepared_zones),
            ),
        }
    }

    pub(crate) fn apply_zone_sampling_plan(
        &mut self,
        preparation: SparkleFlingerSamplingPreparation,
    ) {
        match (&mut self.backend, preparation) {
            (SparkleFlingerBackend::Cpu(_), SparkleFlingerSamplingPreparation::Cpu) => {}
            #[cfg(feature = "wgpu")]
            (
                SparkleFlingerBackend::Gpu { gpu, .. },
                SparkleFlingerSamplingPreparation::Gpu(preparation),
            ) => gpu.apply_zone_sampling_plan(preparation),
            #[allow(
                unreachable_patterns,
                reason = "the mismatch arm is reachable only in wgpu builds"
            )]
            _ => unreachable!("sampling preparation must belong to its SparkleFlinger backend"),
        }
    }

    pub(crate) fn prepare_canvas_resize(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<SparkleFlingerCanvasPreparation> {
        #[cfg(feature = "wgpu")]
        let active_preview_request = self.active_preview_request;
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(SparkleFlingerCanvasPreparation::Cpu(
                cpu::CpuCanvasPreparation::try_new(width, height)?,
            )),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                let preparation = gpu.prepare_canvas_resize(width, height, active_preview_request);
                if preparation.is_admitted() {
                    Ok(SparkleFlingerCanvasPreparation::Gpu(Box::new(preparation)))
                } else {
                    Ok(SparkleFlingerCanvasPreparation::GpuCpuFallback(
                        cpu::CpuCanvasPreparation::try_new(width, height)?,
                    ))
                }
            }
        }
    }

    pub(crate) fn apply_canvas_resize(&mut self, preparation: SparkleFlingerCanvasPreparation) {
        match (&mut self.backend, preparation) {
            (
                SparkleFlingerBackend::Cpu(cpu),
                SparkleFlingerCanvasPreparation::Cpu(preparation),
            ) => preparation.apply(
                cpu,
                &mut self.preview_surface_pool,
                &mut self.composition_surface_pool,
            ),
            #[cfg(feature = "wgpu")]
            (
                SparkleFlingerBackend::Gpu { gpu, .. },
                SparkleFlingerCanvasPreparation::Gpu(preparation),
            ) => gpu.apply_canvas_resize(*preparation),
            #[cfg(feature = "wgpu")]
            (
                SparkleFlingerBackend::Gpu { gpu, cpu_fallback },
                SparkleFlingerCanvasPreparation::GpuCpuFallback(preparation),
            ) => {
                gpu.apply_canvas_resize(gpu::GpuCanvasPreparation::cpu_fallback());
                preparation.apply(
                    cpu_fallback,
                    &mut self.preview_surface_pool,
                    &mut self.composition_surface_pool,
                );
            }
            #[allow(
                unreachable_patterns,
                reason = "the mismatch arm is reachable only in wgpu builds"
            )]
            _ => unreachable!("canvas preparation must belong to its SparkleFlinger backend"),
        }
    }

    pub(crate) fn synchronize_screen_plan_generation(&mut self, generation: u64) -> bool {
        let previous = self.screen_plan_generation.replace(generation);
        let changed = previous.is_some_and(|previous| previous != generation);
        if changed {
            self.release_native_screen_caches();
        }
        changed
    }

    pub(crate) fn screen_native_execution_target(
        &mut self,
    ) -> Option<&ScreenNativeExecutionTarget> {
        #[cfg(feature = "wgpu")]
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            return gpu.screen_native_execution_target();
        }
        None
    }

    pub(crate) fn release_native_screen_caches(&mut self) {
        #[cfg(feature = "wgpu")]
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.release_native_screen_caches();
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn prepare_screen_pixels(
        &mut self,
        inputs: &mut super::pipeline_runtime::FrameInputs,
        demanded: bool,
        passthrough: Option<&gpu::NativeScreenCopyOutcome>,
    ) {
        use hypercolor_core::input::screen::consumer::ScreenBranchPayload;
        let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend else {
            return;
        };
        let Some((publication, descriptor)) = inputs
            .screen_publication
            .as_ref()
            .zip(inputs.screen_descriptor.as_ref())
            .filter(|(source, _)| {
                demanded
                    && matches!(
                        source.payload(),
                        ScreenBranchPayload::NativeWork(_) | ScreenBranchPayload::GpuSurface(_)
                    )
            })
        else {
            gpu.discard_screen_input();
            return;
        };
        inputs.screen_publication = match gpu.screen_pixels(publication, descriptor, passthrough) {
            Ok(ready) => ready,
            Err(error) => {
                gpu.discard_screen_input();
                tracing::warn!(%error, "screen effect input transfer failed");
                None
            }
        };
        inputs.screen_starting = inputs.screen_publication.is_none();
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn copy_screen_publication(
        &mut self,
        publication: &std::sync::Arc<ScreenBranchPublication>,
    ) -> Result<Option<GpuTextureFrame>> {
        self.copy_screen_publication_outcome(publication)
            .into_result()
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn copy_screen_publication_outcome(
        &mut self,
        publication: &std::sync::Arc<ScreenBranchPublication>,
    ) -> gpu::NativeScreenCopyOutcome {
        match &mut self.backend {
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.copy_screen_publication(publication),
            SparkleFlingerBackend::Cpu(_) => gpu::NativeScreenCopyOutcome::Ignored,
        }
    }

    pub(crate) fn surface_pool_counts(&mut self) -> SparkleFlingerSurfacePoolCounts {
        let preview = self.preview_surface_pool.slot_counts();
        let composition = self.composition_surface_pool.slot_counts();
        let face_overlay = self.face_overlay_surface_pool.slot_counts();
        let counts = SparkleFlingerSurfacePoolCounts {
            preview,
            compositor: merge_surface_state_counts(composition, face_overlay),
        };
        #[cfg(feature = "wgpu")]
        let counts = match &mut self.backend {
            SparkleFlingerBackend::Gpu { gpu, .. } => counts.merged(gpu.surface_pool_counts()),
            SparkleFlingerBackend::Cpu(_) => counts,
        };
        counts
    }

    pub fn cpu() -> Self {
        Self {
            backend: SparkleFlingerBackend::Cpu(cpu::CpuSparkleFlinger::new()),
            screen_plan_generation: None,
            active_preview_request: None,
            preview_surface_pool: new_preview_surface_pool(),
            composition_surface_pool: new_composition_surface_pool(),
            face_overlay_surface_pool: new_composition_surface_pool(),
            led_sample_passes: 0,
            led_sample_epoch: 0,
            #[cfg(all(test, feature = "wgpu"))]
            settles_led_samples_for_test: false,
            #[cfg(feature = "wgpu")]
            projected_scene_failures: FailureLog::default(),
        }
    }

    pub fn new(mode: RenderAccelerationMode) -> Result<Self> {
        Self::new_with_gpu_device(
            mode,
            #[cfg(feature = "wgpu")]
            None,
            None,
        )
    }

    /// A GPU compositor on the backend mandatory GPU tests must exercise.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn new_required_gpu_for_test() -> Result<Self> {
        let render_device =
            GpuRenderDevice::new_required_for_test("SparkleFlinger required GPU test compositor")?;
        Self::new_with_gpu_device(RenderAccelerationMode::Gpu, Some(render_device), None)
    }

    /// Build a compositor for `mode`, reporting each GPU device and
    /// pipeline build step to `progress` when startup is being reported.
    pub(crate) fn new_with_gpu_device(
        mode: RenderAccelerationMode,
        #[cfg(feature = "wgpu")] render_device: Option<GpuRenderDevice>,
        progress: Option<&StartupProgress>,
    ) -> Result<Self> {
        #[cfg(not(feature = "wgpu"))]
        let _ = progress;
        let backend = match mode {
            RenderAccelerationMode::Cpu => {
                SparkleFlingerBackend::Cpu(cpu::CpuSparkleFlinger::new())
            }
            RenderAccelerationMode::Auto => bail!(
                "auto compositor acceleration must be resolved before constructing SparkleFlinger"
            ),
            RenderAccelerationMode::Gpu => new_gpu_backend(
                #[cfg(feature = "wgpu")]
                render_device,
                #[cfg(feature = "wgpu")]
                progress,
            )?,
        };
        Ok(Self {
            backend,
            screen_plan_generation: None,
            active_preview_request: None,
            preview_surface_pool: new_preview_surface_pool(),
            composition_surface_pool: new_composition_surface_pool(),
            face_overlay_surface_pool: new_composition_surface_pool(),
            led_sample_passes: 0,
            led_sample_epoch: 0,
            #[cfg(all(test, feature = "wgpu"))]
            settles_led_samples_for_test: false,
            #[cfg(feature = "wgpu")]
            projected_scene_failures: FailureLog::default(),
        })
    }

    pub fn compose(&mut self, plan: CompositionPlan) -> ComposedFrameSet {
        let preview_surface_request = Some(PreviewSurfaceRequest {
            width: plan.width,
            height: plan.height,
        });
        self.compose_for_outputs(plan, true, preview_surface_request)
    }

    pub fn compose_for_outputs(
        &mut self,
        plan: CompositionPlan,
        requires_cpu_sampling_canvas: bool,
        preview_surface_request: Option<PreviewSurfaceRequest>,
    ) -> ComposedFrameSet {
        let owns_preview_request = !plan.preserves_scene_preview;
        let (composed, commit_preview_request) = match &mut self.backend {
            SparkleFlingerBackend::Cpu(backend) => (
                backend.compose_with_surface_pools(
                    plan,
                    requires_cpu_sampling_canvas,
                    preview_surface_request,
                    &mut self.preview_surface_pool,
                    &mut self.composition_surface_pool,
                ),
                true,
            ),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, cpu_fallback } => {
                let failure_width = plan.width;
                let failure_height = plan.height;
                let contains_gpu_frames = plan.contains_gpu_frames();
                let gpu_compose_outcome = if !plan.cpu_only && gpu.supports_plan(&plan) {
                    Some(gpu.compose_attempt(
                        &plan,
                        requires_cpu_sampling_canvas,
                        preview_surface_request,
                    ))
                } else {
                    None
                };
                match gpu_compose_outcome {
                    Some(gpu::GpuComposeOutcome::Produced(composed)) => (composed, true),
                    Some(gpu::GpuComposeOutcome::Retained(composed)) => (composed, false),
                    Some(gpu::GpuComposeOutcome::Failed(error)) if contains_gpu_frames => {
                        tracing::warn!(
                            %error,
                            "GPU producer composition failed; refusing CPU readback fallback"
                        );
                        (
                            gpu_frame_without_cpu_fallback(
                                failure_width,
                                failure_height,
                                preview_surface_request,
                                &mut self.preview_surface_pool,
                            ),
                            false,
                        )
                    }
                    None if contains_gpu_frames => {
                        tracing::warn!(
                            "Unsupported GPU producer plan; refusing CPU readback fallback"
                        );
                        (
                            gpu_frame_without_cpu_fallback(
                                failure_width,
                                failure_height,
                                preview_surface_request,
                                &mut self.preview_surface_pool,
                            ),
                            false,
                        )
                    }
                    Some(gpu::GpuComposeOutcome::Failed(_)) | None => {
                        let mut composed = cpu_fallback.compose_with_surface_pools(
                            plan,
                            requires_cpu_sampling_canvas,
                            preview_surface_request,
                            &mut self.preview_surface_pool,
                            &mut self.composition_surface_pool,
                        );
                        composed.backend = CompositorBackendKind::GpuFallback;
                        (composed, true)
                    }
                }
            }
        };
        if commit_preview_request && owns_preview_request {
            self.active_preview_request = preview_surface_request;
        }
        composed
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn compose_projected_scene_layers(
        &mut self,
        width: u32,
        height: u32,
        layers: &mut Vec<CompositionLayer>,
    ) -> ComposedFrameSet {
        let reusable = ReusableCompositionPlan::new(layers, width, height);
        let plan = reusable.plan();
        let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend else {
            return gpu_frame_without_cpu_fallback(
                width,
                height,
                None,
                &mut self.preview_surface_pool,
            );
        };
        if !gpu.supports_plan(plan) {
            if self
                .projected_scene_failures
                .note(ProjectedSceneFailure::UnsupportedPlan)
            {
                tracing::warn!("Unsupported projected GPU scene plan; refusing CPU fallback");
            }
            return gpu_frame_without_cpu_fallback(
                width,
                height,
                None,
                &mut self.preview_surface_pool,
            );
        }
        match gpu.compose(plan, false, None) {
            Ok(composed) => {
                if let Some(failed_frames) = self.projected_scene_failures.clear() {
                    tracing::info!(failed_frames, "GPU projected scene composition recovered");
                }
                composed
            }
            Err(error) => {
                if self
                    .projected_scene_failures
                    .note(ProjectedSceneFailure::Composition(format!("{error:#}")))
                {
                    tracing::warn!(%error, "GPU projected scene composition failed");
                }
                gpu_frame_without_cpu_fallback(width, height, None, &mut self.preview_surface_pool)
            }
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn materialize_output_surface(
        &mut self,
        frame: ProducerFrame,
    ) -> Option<PublishedSurface> {
        if frame.width() == 0 || frame.height() == 0 {
            return None;
        }

        let output_request = PreviewSurfaceRequest {
            width: frame.width(),
            height: frame.height(),
        };
        let plan = CompositionPlan::single(
            output_request.width,
            output_request.height,
            CompositionLayer::replace(frame),
        )
        .with_cpu_replay_cacheable(false);
        let composed = self.compose_for_outputs(plan, false, Some(output_request));

        if composed.gpu_readback_failed {
            tracing::debug!(
                "GPU output surface materialization missed; retaining prior frame if available"
            );
        }

        composed.preview_surface.or(composed.sampling_surface)
    }

    /// Compose a GPU frame alone and read it back at `request`'s size,
    /// scaled on the GPU, for a consumer that drives its own readbacks.
    /// The readback is encoded here and lands on a later
    /// [`Self::resolve_preview_surface`]; the surface returned now, if any,
    /// is one an earlier readback already finished.
    ///
    /// # Errors
    ///
    /// Returns an error when the composition failed, rather than the black
    /// stand-in the GPU fallback carries.
    #[cfg(feature = "wgpu")]
    pub(crate) fn materialize_scaled_surface(
        &mut self,
        frame: ProducerFrame,
        request: PreviewSurfaceRequest,
    ) -> Result<Option<PublishedSurface>> {
        if frame.width() == 0 || frame.height() == 0 || request.width == 0 || request.height == 0 {
            return Ok(None);
        }
        let plan = CompositionPlan::single(
            frame.width(),
            frame.height(),
            CompositionLayer::replace(frame),
        )
        .with_cpu_replay_cacheable(false);
        scaled_readback(self.compose_for_outputs(plan, false, Some(request)))
    }

    /// Close this render frame's GPU work. The empty submission marks where
    /// the frame's work ends for [`Self::wait_for_gpu_frame_budget`] and hands
    /// wgpu every queue write the frame made, so their staging buffers never
    /// wait on a submission that may not come. Drivers call this once on
    /// every exit from a frame that may have done GPU work; a no-op on the
    /// CPU backend.
    pub(crate) fn end_gpu_frame(&mut self) {
        #[cfg(feature = "wgpu")]
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.end_gpu_frame();
        }
    }

    /// The loss signal of the GPU device this compositor draws with, or
    /// `None` on the CPU backend.
    pub(crate) fn device_loss_signal(
        &self,
    ) -> Option<crate::render_thread::gpu_errors::DeviceLossSignal> {
        match &self.backend {
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.device_loss_signal()),
            SparkleFlingerBackend::Cpu(_) => None,
        }
    }

    /// Raise one uncaptured validation error on the compositor's GPU
    /// device, returning `false` on the CPU backend, which has none.
    #[cfg(feature = "persistence-test-hooks")]
    pub(crate) fn raise_uncaptured_validation_error(&self) -> bool {
        match &self.backend {
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.raise_uncaptured_validation_error();
                true
            }
            SparkleFlingerBackend::Cpu(_) => false,
        }
    }

    /// Wait for the GPU to finish an earlier frame before this one queues
    /// more work, so GPU latency stays bounded on a device slower than the
    /// frame cadence. A no-op on the CPU backend.
    pub(crate) fn wait_for_gpu_frame_budget(&mut self) {
        #[cfg(feature = "wgpu")]
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.wait_for_gpu_frame_budget();
        }
    }

    /// Display finalize readback slots held by finalizations in flight,
    /// across every display.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn display_finalize_readback_slots_in_use_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.display_finalize_readback_slots_in_use())
            }
        }
    }

    /// Block until the GPU backend's submissions have finished.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn wait_for_gpu_idle_for_test(&self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &self.backend {
            gpu.wait_for_gpu_idle();
        }
    }

    /// The RGBA bytes a compositor texture holds, read without taking one
    /// of the sampler's readback slots. `None` on the CPU backend.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn read_texture_for_test(&self, frame: &GpuTextureFrame) -> Option<Vec<u8>> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.read_texture(frame)),
        }
    }

    /// Lose the GPU backend's device the way a driver device loss does.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn lose_gpu_device_for_test(&self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &self.backend {
            gpu.lose_device();
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn gpu_frames_in_flight_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.gpu_frames_in_flight()),
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn begin_media_upload_frame(&mut self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.begin_media_upload_frame();
        }
    }

    pub(crate) fn prepare_projected_scene_resources(
        &self,
        requirements: &[ProjectedZoneTextureRequirement],
        gpu_projection_admitted: bool,
        scene_width: u32,
        scene_height: u32,
        canvas_preparation: Option<&SparkleFlingerCanvasPreparation>,
    ) -> SparkleFlingerProjectedScenePreparation {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = (
                    requirements,
                    gpu_projection_admitted,
                    scene_width,
                    scene_height,
                    canvas_preparation,
                );
                SparkleFlingerProjectedScenePreparation::Cpu
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                SparkleFlingerProjectedScenePreparation::Gpu(gpu.prepare_projected_scene_resources(
                    requirements,
                    gpu_projection_admitted,
                    scene_width,
                    scene_height,
                    canvas_preparation.and_then(SparkleFlingerCanvasPreparation::gpu_preparation),
                ))
            }
        }
    }

    pub(crate) fn apply_projected_scene_resources(
        &mut self,
        preparation: SparkleFlingerProjectedScenePreparation,
    ) {
        match (&mut self.backend, preparation) {
            (SparkleFlingerBackend::Cpu(_), SparkleFlingerProjectedScenePreparation::Cpu) => {}
            #[cfg(feature = "wgpu")]
            (
                SparkleFlingerBackend::Gpu { gpu, .. },
                SparkleFlingerProjectedScenePreparation::Gpu(preparation),
            ) => gpu.apply_projected_scene_resources(preparation),
            #[cfg(feature = "wgpu")]
            _ => unreachable!("projection preparation must belong to its SparkleFlinger backend"),
        }
    }

    pub(crate) fn has_projected_zone_resource(
        &self,
        key: impl Into<ZoneClassKey>,
        width: u32,
        height: u32,
    ) -> bool {
        let key = key.into();
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = (key, width, height);
                false
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.has_projected_zone_resource(key, width, height)
            }
        }
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the wrapper preserves the fallible GPU snapshot contract in CPU-only builds"
    )]
    pub(crate) fn stabilize_projected_zone_frame(
        &mut self,
        key: impl Into<ZoneClassKey>,
        frame: ProducerFrame,
    ) -> Result<ProducerFrame> {
        let key = key.into();
        #[cfg(feature = "wgpu")]
        {
            return match (&mut self.backend, frame) {
                (
                    SparkleFlingerBackend::Gpu { gpu, .. },
                    ProducerFrame::GpuTexture(gpu_frame),
                ) if gpu_frame.origin
                    == crate::render_thread::producer_queue::GpuTextureFrameOrigin::CompositorOutput =>
                {
                    gpu.snapshot_projected_zone_frame(key, gpu_frame)
                        .map(ProducerFrame::GpuTexture)
                }
                (_, frame) => Ok(frame),
            };
        }
        #[cfg(not(feature = "wgpu"))]
        {
            let _ = key;
            Ok(frame)
        }
    }

    /// Whether the GPU sampler can run every output's sampling mode in
    /// `prepared_zones` (it has no Gaussian-area sampler).
    #[cfg(feature = "wgpu")]
    pub(crate) fn gpu_samples_plan_modes(prepared_zones: &[PreparedZonePlan]) -> bool {
        gpu_sampling::GpuSamplingPlan::supports_prepared_zones(prepared_zones)
    }

    pub(crate) fn supports_gpu_output_frames(&self) -> bool {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => false,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.canvas_gpu_admitted(),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn max_texture_dimension_2d(&self) -> Option<u32> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.max_texture_dimension_2d()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn gpu_backend_name_for_test(&self) -> Option<&str> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.backend_name()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn snapshot_texture_allocation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.snapshot_texture_allocation_count()),
        }
    }

    /// Summed-area tables the GPU sampler has allocated for area-sampled
    /// plans.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn summed_area_table_allocation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.summed_area_table_allocation_count())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn compositor_surface_allocation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.compositor_surface_allocation_count())
            }
        }
    }

    /// Full-target compose passes the GPU compositor dispatched since the
    /// last call.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn take_compose_dispatches_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.take_compose_dispatch_count()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn projected_bind_group_creation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.projected_bind_group_creation_count())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn sample_bind_group_creation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.sample_bind_group_creation_count()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn projected_bind_group_entry_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.projected_bind_group_entry_count()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn projected_bind_group_source_storage_ids_for_test(&self) -> Option<Vec<u64>> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.projected_bind_group_source_storage_ids())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn retired_projected_bind_group_entry_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.retired_projected_bind_group_entry_count())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn projected_snapshot_retained_bytes_for_test(&self) -> Option<u64> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.projected_snapshot_retained_bytes()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn compositor_surface_cache_entry_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.compositor_surface_cache_entry_count())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn screen_layer_host_allocation_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                Some(gpu.screen_layer_host_allocation_count())
            }
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn active_surface_generation_for_test(&self) -> Option<u64> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.active_surface_generation(),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn fail_next_projected_scene_preparation_for_test(&self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &self.backend {
            gpu.fail_next_projected_scene_preparation();
        }
    }

    #[allow(
        dead_code,
        reason = "display-face composition keeps the reusable surface path beside the slice path"
    )]
    pub(crate) fn compose_face_overlay(
        &mut self,
        scene: &PublishedSurface,
        face: &PublishedSurface,
        blend_mode: BlendMode,
        opacity: f32,
    ) -> PublishedSurface {
        face_overlay::compose_face_overlay(
            scene,
            face,
            blend_mode,
            opacity,
            &mut self.face_overlay_surface_pool,
        )
    }

    pub(crate) fn blend_face_overlay_rgba(
        scene_rgba: &mut [u8],
        face_rgba: &[u8],
        blend_mode: BlendMode,
        opacity: f32,
    ) {
        face_overlay::blend_face_overlay_rgba(scene_rgba, face_rgba, blend_mode, opacity);
    }

    /// Submit the display lanes together, preserving one result per request.
    #[cfg(feature = "wgpu")]
    pub(crate) fn begin_display_finalizations<'a>(
        &mut self,
        requests: impl ExactSizeIterator<Item = DisplayFinalizeRequest<'a>> + Clone,
    ) -> Vec<Result<DisplayFinalizeDispatch>> {
        let results = match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => requests
                .map(|_| Ok(GpuDisplayFinalizeDispatch::Unsupported))
                .collect(),
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.begin_display_finalizations(requests),
        };
        results
            .into_iter()
            .map(|result| result.map(map_gpu_display_finalize_dispatch))
            .collect()
    }

    /// Finalize a screen's backdrop alone, in the route's frame format.
    #[cfg(feature = "wgpu")]
    pub(crate) fn begin_finalize_display_backdrop(
        &mut self,
        backdrop: &ProducerFrame,
        params: DisplayFinalizeParams,
    ) -> Result<DisplayFinalizeDispatch> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(DisplayFinalizeDispatch::Unsupported),
            SparkleFlingerBackend::Gpu { gpu, .. } => Ok(map_gpu_display_finalize_dispatch(
                if params.cache_key.frame_format == DisplayFrameFormat::Jpeg {
                    gpu.begin_finalize_display_backdrop_yuv420(backdrop, params)?
                } else {
                    gpu.begin_finalize_display_backdrop(backdrop, params)?
                },
            )),
        }
    }

    /// Whether this compositor finalizes display frames itself. One that
    /// does not leaves the crop, the blend, and the encode to the display
    /// workers.
    #[cfg(feature = "wgpu")]
    pub(crate) fn finalizes_display_frames(&self) -> bool {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => false,
            SparkleFlingerBackend::Gpu { .. } => true,
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn try_finish_pending_display_finalization(
        &mut self,
        pending: &mut PendingDisplayFinalization,
    ) -> Result<Option<DisplayFinalizeFrame>> {
        match (&mut self.backend, pending) {
            (SparkleFlingerBackend::Cpu(_), _) => Ok(None),
            (SparkleFlingerBackend::Gpu { gpu, .. }, PendingDisplayFinalization(pending)) => {
                Ok(gpu
                    .try_finish_pending_display_finalization(pending)?
                    .map(map_gpu_display_finalize_frame))
            }
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn discard_pending_display_finalization(
        &mut self,
        pending: PendingDisplayFinalization,
    ) {
        match (&mut self.backend, pending) {
            (SparkleFlingerBackend::Cpu(_), _) => {}
            (SparkleFlingerBackend::Gpu { gpu, .. }, PendingDisplayFinalization(pending)) => {
                gpu.discard_pending_display_finalization(pending);
            }
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn retain_display_finalize_zones(&mut self, active_zone_ids: &[ZoneId]) {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {}
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.retain_display_finalize_zones(active_zone_ids);
            }
        }
    }

    /// Drop the scene preview readbacks the GPU has not finished.
    pub(crate) fn discard_scene_preview(&mut self) {
        #[cfg(feature = "wgpu")]
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.discard_preview_work();
        }
    }

    /// Mark the newest scene preview readback as made for `lanes`. `false`
    /// when none is in flight.
    pub(crate) fn assign_scene_preview(&mut self, lanes: ScenePreviewLanes) -> bool {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = lanes;
                false
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.assign_scene_preview(lanes),
        }
    }

    /// The lanes with a scene preview readback the GPU has not finished.
    pub(crate) fn scene_previews_in_flight(&self) -> ScenePreviewLanes {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => ScenePreviewLanes::default(),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.scene_previews_in_flight(),
        }
    }

    /// The lanes the scene previews finished since the last call were made
    /// for.
    pub(crate) fn take_landed_scene_previews(&mut self) -> ScenePreviewLanes {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => ScenePreviewLanes::default(),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.take_landed_scene_previews(),
        }
    }

    pub(crate) fn preview_only_frame(
        &mut self,
        frame: ProducerFrame,
        preview_surface_request: Option<PreviewSurfaceRequest>,
        keep_scene_preview: bool,
    ) -> ComposedFrameSet {
        let backend = self.backend_kind();
        if !keep_scene_preview {
            self.discard_scene_preview();
        }
        self.active_preview_request = preview_surface_request;

        ComposedFrameSet {
            sampling_canvas: None,
            sampling_surface: None,
            preview_surface: preview_surface_for_frame(
                &frame,
                preview_surface_request,
                &mut self.preview_surface_pool,
            ),
            bypassed: true,
            backend,
            gpu_readback_failed: false,
            compositor_acceleration_downgraded: false,
        }
    }

    pub fn sample_zone_plan(
        &mut self,
        prepared_zones: &[PreparedZonePlan],
    ) -> Result<Option<Vec<ZoneColors>>> {
        let mut zones = Vec::new();
        if self.sample_zone_plan_into(prepared_zones, &mut zones)? {
            return Ok(Some(zones));
        }
        Ok(None)
    }

    #[cfg_attr(
        not(feature = "wgpu"),
        allow(
            unused_variables,
            reason = "GPU-only parameters still present in the CPU-only build"
        )
    )]
    #[allow(
        clippy::ptr_arg,
        reason = "GPU sampling appends zone results through the shared Vec buffer"
    )]
    pub fn sample_zone_plan_into(
        &mut self,
        prepared_zones: &[PreparedZonePlan],
        zones: &mut Vec<ZoneColors>,
    ) -> Result<bool> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(false),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.sample_zone_plan_into(prepared_zones, zones)
            }
        }
    }

    /// Tell the LED samples dispatched from here on from the ones already in
    /// flight, which are of the scene before.
    pub(crate) fn begin_led_sample_epoch(&mut self) {
        self.led_sample_epoch = self.led_sample_epoch.wrapping_add(1);
    }

    /// Whether `sample` was dispatched in the current epoch.
    pub(crate) fn sampled_in_current_epoch(&self, sample: &PendingZoneSampling) -> bool {
        match sample {
            #[cfg(feature = "wgpu")]
            PendingZoneSampling::Gpu { epoch, .. } => *epoch == self.led_sample_epoch,
            #[allow(unreachable_patterns)]
            _ => true,
        }
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the public wrapper mirrors the GPU backend signature even when only the CPU path is compiled"
    )]
    pub(crate) fn begin_sample_zones_into(
        &mut self,
        request: ZoneSamplingRequest<'_>,
        zones: &mut Vec<ZoneColors>,
    ) -> Result<ZoneSamplingDispatch> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = request;
                let _ = zones;
                Ok(ZoneSamplingDispatch::Unsupported)
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                let passes_before = gpu.sample_pass_count();
                let dispatch = match request {
                    ZoneSamplingRequest::Output {
                        prepared_zones,
                        textures,
                    } => gpu.begin_sample_output_into(prepared_zones, textures, zones),
                    ZoneSamplingRequest::ZoneTextures(textures) => {
                        gpu.begin_sample_zone_textures_into(textures, zones)
                    }
                };
                let encoded = gpu.sample_pass_count().saturating_sub(passes_before);
                self.led_sample_passes = self
                    .led_sample_passes
                    .saturating_add(u32::try_from(encoded).unwrap_or(u32::MAX));
                Ok(match dispatch? {
                    GpuZoneSamplingDispatch::Unsupported => ZoneSamplingDispatch::Unsupported,
                    GpuZoneSamplingDispatch::Ready => ZoneSamplingDispatch::Ready,
                    GpuZoneSamplingDispatch::Saturated => ZoneSamplingDispatch::Saturated,
                    GpuZoneSamplingDispatch::Pending(pending) => {
                        ZoneSamplingDispatch::Pending(PendingZoneSampling::Gpu {
                            pending,
                            epoch: self.led_sample_epoch,
                        })
                    }
                })
            }
        }
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the public wrapper mirrors the GPU backend signature even when only the CPU path is compiled"
    )]
    pub(crate) fn try_finish_pending_zone_sampling(
        &mut self,
        pending: &mut PendingZoneSampling,
        zones: &mut Vec<ZoneColors>,
    ) -> Result<bool> {
        #[cfg(not(feature = "wgpu"))]
        let _ = zones;
        match (&mut self.backend, pending) {
            (SparkleFlingerBackend::Cpu(_), _) => Ok(false),
            #[cfg(feature = "wgpu")]
            (SparkleFlingerBackend::Gpu { gpu, .. }, PendingZoneSampling::Gpu { pending, .. }) => {
                #[cfg(test)]
                if self.settles_led_samples_for_test {
                    gpu.wait_for_gpu_idle();
                }
                gpu.try_finish_pending_zone_sampling(pending, zones)
            }
            #[allow(unreachable_patterns)]
            _ => Ok(false),
        }
    }

    pub(crate) fn discard_pending_zone_sampling(&mut self, pending: PendingZoneSampling) {
        match (&mut self.backend, pending) {
            (SparkleFlingerBackend::Cpu(_), _) => {}
            #[cfg(feature = "wgpu")]
            (SparkleFlingerBackend::Gpu { gpu, .. }, PendingZoneSampling::Gpu { pending, .. }) => {
                gpu.discard_pending_zone_sampling(pending);
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    #[cfg_attr(
        not(feature = "wgpu"),
        allow(
            unused_variables,
            reason = "GPU-only parameter still present in the CPU-only build"
        )
    )]
    pub(crate) fn pending_zone_sampling_matches_request(
        &self,
        pending: &PendingZoneSampling,
        request: ZoneSamplingRequest<'_>,
    ) -> bool {
        match (&self.backend, pending) {
            (SparkleFlingerBackend::Cpu(_), _) => false,
            #[cfg(feature = "wgpu")]
            (SparkleFlingerBackend::Gpu { gpu, .. }, PendingZoneSampling::Gpu { pending, .. }) => {
                match request {
                    ZoneSamplingRequest::Output {
                        prepared_zones,
                        textures,
                    } => gpu.pending_zone_sampling_matches_current_work(
                        pending,
                        prepared_zones,
                        textures,
                    ),
                    ZoneSamplingRequest::ZoneTextures(textures) => {
                        gpu::GpuSparkleFlinger::pending_zone_texture_sampling_matches(
                            pending, textures,
                        )
                    }
                }
            }
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    /// Whether a completed sample was taken with `request`'s plans. Its
    /// content may be a frame old, which deferred sampling accepts; its plans
    /// must be the current ones, or its colors belong to other outputs.
    #[cfg_attr(
        not(feature = "wgpu"),
        allow(
            unused_variables,
            reason = "GPU-only parameter still present in the CPU-only build"
        )
    )]
    pub(crate) fn completed_zone_sampling_used_request_plans(
        &self,
        completed: &PendingZoneSampling,
        request: ZoneSamplingRequest<'_>,
    ) -> bool {
        match completed {
            #[cfg(feature = "wgpu")]
            PendingZoneSampling::Gpu {
                pending: completed, ..
            } => match request {
                ZoneSamplingRequest::Output {
                    prepared_zones,
                    textures,
                } => gpu::GpuSparkleFlinger::pending_zone_sampling_used_output_plan(
                    completed,
                    prepared_zones,
                    textures,
                ),
                ZoneSamplingRequest::ZoneTextures(textures) => {
                    gpu::GpuSparkleFlinger::pending_zone_sampling_used_texture_plan(
                        completed, textures,
                    )
                }
            },
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    #[cfg_attr(
        not(feature = "wgpu"),
        allow(
            unused_variables,
            reason = "GPU-only parameter still present in the CPU-only build"
        )
    )]
    pub fn can_sample_zone_plan(&mut self, prepared_zones: &[PreparedZonePlan]) -> bool {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => false,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.can_sample_zone_plan(prepared_zones),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn withhold_readback_polls_for_test(&mut self, polls: u32) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.withhold_readback_polls(polls);
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn fail_next_gpu_sampling_preparation(&mut self) -> bool {
        match &mut self.backend {
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.fail_next_sampling_preparation();
                true
            }
            SparkleFlingerBackend::Cpu(_) => false,
        }
    }

    pub(crate) fn max_pending_zone_sampling(&self) -> usize {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => 0,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.max_pending_zone_sampling(),
        }
    }

    pub fn resolve_preview_surface(&mut self) -> Result<Option<PublishedSurface>> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(None),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.resolve_preview_surface(),
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn output_for_snapshot(&self) -> Option<GpuTextureFrame> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.output_for_snapshot(),
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn current_output_frame(&mut self) -> Result<Option<GpuTextureFrame>> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(None),
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.current_output_frame(),
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn sample_texture_zone_plan(
        &mut self,
        frame: &GpuTextureFrame,
        prepared_zones: &[PreparedZonePlan],
    ) -> Result<Option<Vec<ZoneColors>>> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(None),
            SparkleFlingerBackend::Gpu { gpu, .. } => {
                gpu.sample_texture_zone_plan(frame, prepared_zones)
            }
        }
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the wrapper preserves the fallible GPU snapshot contract in CPU-only builds"
    )]
    pub(crate) fn stabilize_scene_frame(&mut self, frame: ProducerFrame) -> Result<ProducerFrame> {
        #[cfg(feature = "wgpu")]
        {
            return match (&mut self.backend, frame) {
                (SparkleFlingerBackend::Gpu { gpu, .. }, ProducerFrame::GpuTexture(gpu_frame)) => {
                    gpu.snapshot_scene_frame(gpu_frame)
                        .map(ProducerFrame::GpuTexture)
                }
                (_, frame) => Ok(frame),
            };
        }
        #[cfg(not(feature = "wgpu"))]
        {
            Ok(frame)
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn opaque_black_gpu_frame(&self) -> Option<ProducerFrame> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } if gpu.canvas_gpu_admitted() => {
                gpu.opaque_black_frame().map(ProducerFrame::GpuTexture)
            }
            SparkleFlingerBackend::Gpu { .. } => None,
        }
    }

    /// An imported effect frame, or one whose pixels are on the CPU, composed
    /// into an immutable compositor snapshot. The GPU sampler reads only
    /// compositor-owned textures, so a transition that samples such a scene
    /// per zone samples this copy. `None` when `frame` is a compositor texture
    /// already or the GPU cannot compose it.
    #[cfg(feature = "wgpu")]
    pub(crate) fn sampleable_frame(
        &mut self,
        frame: &ProducerFrame,
    ) -> Result<Option<ProducerFrame>> {
        if matches!(frame, ProducerFrame::GpuTexture(_)) || !self.supports_gpu_output_frames() {
            return Ok(None);
        }
        let plan = CompositionPlan::single(
            frame.width(),
            frame.height(),
            CompositionLayer::replace(frame.clone()),
        )
        .with_cpu_replay_cacheable(false)
        .preserving_scene_preview();
        let composed = self.compose_for_outputs(plan, false, None);
        if composed.backend != CompositorBackendKind::Gpu || composed.gpu_readback_failed {
            return Ok(None);
        }
        self.immutable_current_output_frame()
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn immutable_current_output_frame(&mut self) -> Result<Option<ProducerFrame>> {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            return gpu
                .snapshot_current_output_frame()
                .map(|frame| frame.map(ProducerFrame::GpuTexture));
        }
        Ok(None)
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the wrapper preserves the fallible GPU restore contract in CPU-only builds"
    )]
    pub(crate) fn restore_scene_frame(&mut self, frame: &ProducerFrame) -> Result<bool> {
        #[cfg(feature = "wgpu")]
        if let (SparkleFlingerBackend::Gpu { gpu, .. }, ProducerFrame::GpuTexture(gpu_frame)) =
            (&mut self.backend, frame)
        {
            gpu.restore_scene_frame(gpu_frame)?;
            return Ok(true);
        }
        #[cfg(not(feature = "wgpu"))]
        let _ = frame;
        Ok(false)
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn upload_canvas_frame(&mut self, canvas: &Canvas) -> Option<GpuTextureFrame> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.upload_canvas_frame(canvas),
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn upload_media_canvas_frame(
        &mut self,
        source: MediaTextureSourceKey,
        canvas: &Canvas,
    ) -> Option<GpuTextureFrame> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.upload_media_canvas_frame(source, canvas),
        }
    }

    /// Leave the next display finalization unfinished for one resolve, the
    /// way a GPU still busy with the frame leaves it.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn defer_next_display_finalize_resolve_for_test(&mut self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.defer_next_display_finalize_resolve();
        }
    }

    /// Leave the next scene preview map unfinished for one resolve, the way
    /// a GPU still busy with the frame leaves it.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn defer_next_preview_map_resolve_for_test(&mut self) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.defer_next_preview_map_resolve();
        }
    }

    /// Leave every scene preview map unfinished for its first `polls`
    /// resolves, the way a GPU that finishes frames late leaves them.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn withhold_preview_map_polls_for_test(&mut self, polls: u32) {
        if let SparkleFlingerBackend::Gpu { gpu, .. } = &mut self.backend {
            gpu.withhold_preview_map_polls(polls);
        }
    }

    /// Whether a scene preview readback is mapping and not yet finished.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn has_pending_preview_map_for_test(&self) -> bool {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => false,
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.has_pending_preview_map(),
        }
    }

    /// Preview readback sets allocated so far, and scale bind groups built
    /// for the current one.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn preview_resource_allocations_for_test(&self) -> Option<(usize, usize)> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.preview_resource_allocations()),
        }
    }

    pub fn submit_pending_preview_work(&mut self) -> Result<()> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => Ok(()),
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.submit_pending_preview_work(),
        }
    }

    /// Texture passes the GPU sampler encoded for LED sampling since the
    /// last call: one per sampled zone texture, or one for the compositor
    /// output, and none when the sample cache answered the dispatch.
    pub(crate) fn take_led_sample_passes(&mut self) -> u32 {
        std::mem::take(&mut self.led_sample_passes)
    }

    pub(crate) fn take_last_sample_readback_wait_blocked(&mut self) -> bool {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => false,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.take_last_sample_readback_wait_blocked(),
        }
    }

    fn backend_kind(&self) -> CompositorBackendKind {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => CompositorBackendKind::Cpu,
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { .. } => CompositorBackendKind::Gpu,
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

#[cfg(feature = "wgpu")]
fn map_gpu_display_finalize_dispatch(
    dispatch: GpuDisplayFinalizeDispatch,
) -> DisplayFinalizeDispatch {
    match dispatch {
        GpuDisplayFinalizeDispatch::Unsupported => DisplayFinalizeDispatch::Unsupported,
        GpuDisplayFinalizeDispatch::Saturated => DisplayFinalizeDispatch::Saturated,
        GpuDisplayFinalizeDispatch::Pending(pending) => {
            DisplayFinalizeDispatch::Pending(PendingDisplayFinalization(pending))
        }
    }
}

#[cfg(feature = "wgpu")]
fn map_gpu_display_finalize_frame(frame: GpuDisplayFinalizeFrame) -> DisplayFinalizeFrame {
    match frame {
        GpuDisplayFinalizeFrame::Rgba(surface) => DisplayFinalizeFrame::Rgba(surface),
        GpuDisplayFinalizeFrame::Yuv420(frame) => DisplayFinalizeFrame::Yuv420(frame),
    }
}

/// A scaled readback's surface, or the failure its composition hit. A
/// failed GPU composition stands in a black preview for a smaller request,
/// which must never pass for the frame.
#[cfg(feature = "wgpu")]
fn scaled_readback(composed: ComposedFrameSet) -> Result<Option<PublishedSurface>> {
    anyhow::ensure!(
        !composed.gpu_readback_failed,
        "GPU composition failed before its readback"
    );
    Ok(composed.preview_surface)
}

#[cfg(feature = "wgpu")]
fn gpu_frame_without_cpu_fallback(
    width: u32,
    height: u32,
    preview_surface_request: Option<PreviewSurfaceRequest>,
    preview_surface_pool: &mut RenderSurfacePool,
) -> ComposedFrameSet {
    let preview_surface = preview_surface_request
        .filter(|request| request.width < width || request.height < height)
        .and_then(|request| black_preview_surface(request, preview_surface_pool));
    ComposedFrameSet {
        sampling_canvas: None,
        sampling_surface: None,
        preview_surface,
        bypassed: false,
        backend: CompositorBackendKind::GpuFallback,
        gpu_readback_failed: true,
        compositor_acceleration_downgraded: false,
    }
}

#[cfg(feature = "wgpu")]
fn new_gpu_backend(
    render_device: Option<GpuRenderDevice>,
    progress: Option<&StartupProgress>,
) -> Result<SparkleFlingerBackend> {
    let gpu = if let Some(render_device) = render_device {
        gpu::GpuSparkleFlinger::with_render_device_reporting(render_device, progress)?
    } else {
        gpu::GpuSparkleFlinger::new()?
    };
    Ok(SparkleFlingerBackend::Gpu {
        gpu,
        cpu_fallback: cpu::CpuSparkleFlinger::new(),
    })
}

/// Compile one compute pipeline as a reported startup step named by its
/// label, so a slow shader compile still advances startup progress when it
/// completes, and a hung one is named in the startup report.
#[cfg(feature = "wgpu")]
fn compile_compute_pipeline(
    device: &wgpu::Device,
    progress: Option<&StartupProgress>,
    descriptor: &wgpu::ComputePipelineDescriptor<'_>,
) -> wgpu::ComputePipeline {
    crate::startup::startup_step(
        progress,
        descriptor.label.unwrap_or("SparkleFlinger GPU pipeline"),
        || device.create_compute_pipeline(descriptor),
    )
}

#[cfg(not(feature = "wgpu"))]
fn new_gpu_backend() -> Result<SparkleFlingerBackend> {
    bail!(
        "gpu compositor acceleration is not available yet; rebuild hypercolor-daemon with the `wgpu` feature or use cpu/auto"
    )
}

pub(super) fn publish_composed_frame(
    frame: RenderFrame,
    bypassed: bool,
    requires_cpu_sampling_canvas: bool,
    requires_published_surface: bool,
) -> ComposedFrameSet {
    let (sampling_canvas, sampling_surface) = frame;
    if let Some(sampling_surface) = sampling_surface {
        let sampling_canvas = requires_cpu_sampling_canvas.then_some(sampling_canvas);
        let sampling_surface = requires_published_surface.then_some(sampling_surface);
        return ComposedFrameSet {
            sampling_canvas,
            sampling_surface,
            preview_surface: None,
            bypassed,
            backend: CompositorBackendKind::Cpu,
            gpu_readback_failed: false,
            compositor_acceleration_downgraded: false,
        };
    }

    if !requires_published_surface {
        return ComposedFrameSet {
            sampling_canvas: requires_cpu_sampling_canvas.then_some(sampling_canvas),
            sampling_surface: None,
            preview_surface: None,
            bypassed,
            backend: CompositorBackendKind::Cpu,
            gpu_readback_failed: false,
            compositor_acceleration_downgraded: false,
        };
    }

    let sampling_surface = PublishedSurface::from_owned_canvas(sampling_canvas, 0, 0);
    let sampling_canvas =
        requires_cpu_sampling_canvas.then(|| Canvas::from_published_surface(&sampling_surface));
    ComposedFrameSet {
        sampling_canvas,
        sampling_surface: Some(sampling_surface),
        preview_surface: None,
        bypassed,
        backend: CompositorBackendKind::Cpu,
        gpu_readback_failed: false,
        compositor_acceleration_downgraded: false,
    }
}

fn preview_surface_for_frame(
    frame: &ProducerFrame,
    preview_surface_request: Option<PreviewSurfaceRequest>,
    preview_surface_pool: &mut RenderSurfacePool,
) -> Option<PublishedSurface> {
    let request = preview_surface_request?;
    match frame {
        ProducerFrame::Surface(surface) => {
            if preview_request_matches_dimensions(request, surface.width(), surface.height()) {
                return Some(surface.clone());
            }
            scaled_preview_surface_from_rgba(
                surface.rgba_bytes(),
                surface.width(),
                surface.height(),
                request,
                preview_surface_pool,
            )
        }
        ProducerFrame::Canvas(canvas) => {
            if preview_request_matches_dimensions(request, canvas.width(), canvas.height()) {
                return Some(PublishedSurface::from_owned_canvas(canvas.clone(), 0, 0));
            }
            scaled_preview_surface_from_rgba(
                canvas.as_rgba_bytes(),
                canvas.width(),
                canvas.height(),
                request,
                preview_surface_pool,
            )
        }
        ProducerFrame::ScreenPublication(publication) => {
            let surface = publication.published_surface();
            if preview_request_matches_dimensions(request, surface.width(), surface.height()) {
                return Some(surface.clone());
            }
            scaled_preview_surface_from_rgba(
                surface.rgba_bytes(),
                surface.width(),
                surface.height(),
                request,
                preview_surface_pool,
            )
        }
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
    }
}

fn new_preview_surface_pool() -> RenderSurfacePool {
    RenderSurfacePool::with_slot_count(SurfaceDescriptor::rgba8888(1, 1), 2)
}

fn new_composition_surface_pool() -> RenderSurfacePool {
    RenderSurfacePool::with_slot_count(SurfaceDescriptor::rgba8888(1, 1), 2)
}

fn preview_request_matches_dimensions(
    request: PreviewSurfaceRequest,
    width: u32,
    height: u32,
) -> bool {
    request.width == width && request.height == height
}

pub(super) fn scaled_preview_surface_from_rgba(
    rgba: &[u8],
    source_width: u32,
    source_height: u32,
    request: PreviewSurfaceRequest,
    preview_surface_pool: &mut RenderSurfacePool,
) -> Option<PublishedSurface> {
    if request.width == 0
        || request.height == 0
        || preview_request_matches_dimensions(request, source_width, source_height)
    {
        return None;
    }

    let mut lease = dequeue_preview_lease(request, preview_surface_pool)?;
    let preview_bytes = lease.canvas_mut().as_rgba_bytes_mut();
    let source_width_usize = usize::try_from(source_width).ok()?;
    let source_height_usize = usize::try_from(source_height).ok()?;
    let target_width_usize = usize::try_from(request.width).ok()?;
    let target_height_usize = usize::try_from(request.height).ok()?;

    // Nearest-neighbor scale: precompute the source byte offset per target
    // column once instead of redoing the divide for every pixel.
    let mut source_x_offsets = Vec::with_capacity(target_width_usize);
    for x in 0..target_width_usize {
        let source_x = x
            .saturating_mul(source_width_usize)
            .checked_div(target_width_usize.max(1))?
            .min(source_width_usize.saturating_sub(1));
        source_x_offsets.push(source_x.checked_mul(4)?);
    }

    let target_row_bytes = target_width_usize.checked_mul(4)?;
    for (y, target_row) in preview_bytes
        .chunks_exact_mut(target_row_bytes.max(1))
        .take(target_height_usize)
        .enumerate()
    {
        let source_y = y
            .saturating_mul(source_height_usize)
            .checked_div(target_height_usize.max(1))?
            .min(source_height_usize.saturating_sub(1));
        let source_row_offset = source_y.checked_mul(source_width_usize)?.checked_mul(4)?;
        for (x, source_x_offset) in source_x_offsets.iter().enumerate() {
            let source_offset = source_row_offset.checked_add(*source_x_offset)?;
            let target_offset = x * 4;
            target_row[target_offset..target_offset + 4]
                .copy_from_slice(&rgba[source_offset..source_offset + 4]);
        }
    }

    Some(lease.submit(0, 0))
}

#[cfg(feature = "wgpu")]
fn black_preview_surface(
    request: PreviewSurfaceRequest,
    preview_surface_pool: &mut RenderSurfacePool,
) -> Option<PublishedSurface> {
    if request.width == 0 || request.height == 0 {
        return None;
    }
    let mut lease = dequeue_preview_lease(request, preview_surface_pool)?;
    lease.canvas_mut().fill(Rgba::new(0, 0, 0, 255));
    Some(lease.submit(0, 0))
}

fn dequeue_preview_lease(
    request: PreviewSurfaceRequest,
    preview_surface_pool: &mut RenderSurfacePool,
) -> Option<SurfaceLease<'_>> {
    let descriptor = SurfaceDescriptor::rgba8888(request.width, request.height);
    if preview_surface_pool.descriptor() != descriptor {
        *preview_surface_pool = RenderSurfacePool::try_with_slot_count(descriptor, 2).ok()?;
    }
    preview_surface_pool.try_dequeue().ok().flatten()
}

#[cfg(test)]
mod tests;
