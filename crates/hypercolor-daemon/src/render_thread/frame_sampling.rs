use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tracing::warn;

use hypercolor_core::scene::TransitionScope;
#[cfg(test)]
use hypercolor_core::spatial::generate_positions;
#[cfg(test)]
use hypercolor_core::spatial::is_led_sampled_zone;
use hypercolor_core::spatial::{PreparedZonePlan, SpatialEngine};
use hypercolor_types::canvas::Canvas;
#[cfg(test)]
use hypercolor_types::event::FrameData;
use hypercolor_types::event::ZoneColors;
#[cfg(feature = "wgpu")]
use hypercolor_types::scene::ZoneId;
#[cfg(test)]
use hypercolor_types::spatial::Output;
use hypercolor_types::spatial::SpatialLayout;

use super::frame_composer::RenderStageStats;
#[cfg(feature = "wgpu")]
use super::pipeline_runtime::GpuFallbackSampling;
use super::pipeline_runtime::SamplingRuntime;
#[cfg(feature = "wgpu")]
use super::producer_queue::GpuTextureFrame;
use super::producer_queue::ProducerFrame;
use super::scene_snapshot::{FrameSceneSnapshot, SceneTransitionSnapshot};
use super::sparkleflinger::{PendingZoneSampling, ZoneSamplingDispatch, ZoneSamplingRequest};
#[cfg(feature = "wgpu")]
use super::sparkleflinger::{SparkleFlinger, ZoneTextureSample};
use super::{RenderThreadState, micros_between};

/// Per-zone LED sampling for a multi-zone scene on the GPU backend: each
/// zone's LEDs read that zone's own composed pixels with that zone's own plan
/// (Spec 86).
#[cfg(feature = "wgpu")]
pub(super) struct ZoneSamplingSet {
    /// Every scene zone's outputs merged, used to shape and route the result.
    pub(super) layout: Arc<SpatialLayout>,
    /// Scene zones in zone order.
    pub(super) zones: Vec<ZoneSampling>,
    /// The `Gpu` zones' textures in zone order: what one dispatch reads.
    pub(super) gpu_textures: Vec<ZoneTextureSample>,
}

#[cfg(feature = "wgpu")]
pub(super) struct ZoneSampling {
    /// `None` for the frame of a scene that renders no zone.
    pub(super) zone_id: Option<ZoneId>,
    pub(super) prepared_zones: Arc<[PreparedZonePlan]>,
    pub(super) source: ZoneSampleSource,
}

#[cfg(feature = "wgpu")]
pub(super) enum ZoneSampleSource {
    /// Sampled from the zone's snapshot in the frame's GPU dispatch.
    Gpu,
    /// A CPU-backed zone, already sampled on the CPU from its canvas.
    Cpu(Vec<ZoneColors>),
    /// A zone with nothing to sample yet (no frame, or an imported GPU frame
    /// the sampler cannot bind): its outputs hold their published colors when
    /// the shape matches, and are black otherwise.
    Held,
}

/// How the zones of a frame's per-zone sampling set took their colors, by
/// source. All zero when the frame sampled no zone set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ZoneSourceCounts {
    pub(crate) gpu: u32,
    pub(crate) cpu: u32,
    pub(crate) held: u32,
}

#[cfg(feature = "wgpu")]
impl ZoneSamplingSet {
    pub(super) fn source_counts(&self) -> ZoneSourceCounts {
        let mut counts = ZoneSourceCounts::default();
        for zone in &self.zones {
            let count = match zone.source {
                ZoneSampleSource::Gpu => &mut counts.gpu,
                ZoneSampleSource::Cpu(_) => &mut counts.cpu,
                ZoneSampleSource::Held => &mut counts.held,
            };
            *count = count.saturating_add(1);
        }
        counts
    }

    /// Whether a zone of `scope` had nothing to sample this frame.
    fn holds_zone_of(&self, scope: &TransitionScope) -> bool {
        self.zones.iter().any(|zone| {
            matches!(zone.source, ZoneSampleSource::Held)
                && zone.zone_id.is_none_or(|zone_id| scope.includes(zone_id))
        })
    }

    /// The colors of every zone that was sampled on the CPU.
    fn cpu_colors(&self) -> impl Iterator<Item = &[ZoneColors]> + '_ {
        self.zones.iter().filter_map(|zone| match &zone.source {
            ZoneSampleSource::Cpu(colors) => Some(colors.as_slice()),
            ZoneSampleSource::Gpu | ZoneSampleSource::Held => None,
        })
    }

    fn output_shape(&self) -> impl Iterator<Item = (&str, usize)> + Clone + '_ {
        self.zones
            .iter()
            .flat_map(|zone| zone.prepared_zones.iter())
            .map(prepared_zone_shape)
    }

    fn samples_only_on_gpu(&self) -> bool {
        self.zones
            .iter()
            .all(|zone| matches!(zone.source, ZoneSampleSource::Gpu))
    }

    /// Whether every zone's colors are already on the CPU, so the set
    /// resolves with no GPU dispatch at all.
    #[cfg(feature = "wgpu")]
    fn samples_nothing_on_gpu(&self) -> bool {
        self.gpu_textures.is_empty()
            && !self
                .zones
                .iter()
                .any(|zone| matches!(zone.source, ZoneSampleSource::Gpu))
    }

    /// Rebuild `zones` in output order from a GPU result holding only the
    /// `Gpu` zones' colors, splicing in CPU-sampled and held zones.
    pub(super) fn assemble_into(&self, zones: &mut Vec<ZoneColors>, published: &[ZoneColors]) {
        if self.samples_only_on_gpu() {
            return;
        }
        let mut gpu_colors = std::mem::take(zones).into_iter();
        for zone in &self.zones {
            match &zone.source {
                ZoneSampleSource::Gpu => {
                    zones.extend(gpu_colors.by_ref().take(zone.prepared_zones.len()));
                }
                ZoneSampleSource::Cpu(colors) => zones.extend(colors.iter().cloned()),
                ZoneSampleSource::Held => {
                    zones.extend(zone.prepared_zones.iter().map(|plan| {
                        held_or_black(&plan.zone_id, plan.sample_positions.len(), published)
                    }));
                }
            }
        }
    }

    /// Every output held or black, for frames with no GPU sample whose
    /// published frame has another shape.
    fn hold_into(&self, zones: &mut Vec<ZoneColors>, published: &[ZoneColors]) {
        hold_published_outputs(
            self.zones
                .iter()
                .flat_map(|zone| zone.prepared_zones.iter()),
            published,
            zones,
        );
    }
}

/// The colors of an output with nothing to sample this frame: the colors the
/// published frame carries for it when they have the same shape, and black
/// otherwise. An output the published frame never held, or held at another
/// LED count, has no colors of its own to keep.
pub(super) fn held_or_black(
    output_id: &str,
    led_count: usize,
    published: &[ZoneColors],
) -> ZoneColors {
    published
        .iter()
        .find(|published| published.zone_id == output_id && published.colors.len() == led_count)
        .cloned()
        .unwrap_or_else(|| ZoneColors {
            zone_id: output_id.into(),
            colors: vec![[0, 0, 0]; led_count],
        })
}

/// Fill `zones` in the shape of `plans` for a frame with nothing to sample,
/// each output held or black by itself. The LED shape changed, so the
/// published frame cannot be held whole, but the outputs the change left
/// alone keep their colors until a sample of the new shape lands.
fn hold_published_outputs<'a>(
    plans: impl IntoIterator<Item = &'a PreparedZonePlan>,
    published: &[ZoneColors],
    zones: &mut Vec<ZoneColors>,
) {
    zones.clear();
    zones.extend(
        plans
            .into_iter()
            .map(|plan| held_or_black(&plan.zone_id, plan.sample_positions.len(), published)),
    );
}

/// Unassigned outputs sampled from the fallback zone's texture in the same
/// dispatch as the scene's own LEDs (Spec 86 §4.3). Their colors are the
/// tail of the GPU result.
#[cfg(feature = "wgpu")]
struct FallbackPass {
    zone_id: ZoneId,
    /// The textures the dispatch reads besides the compositor output: a zone
    /// set's own textures, then the fallback zone's texture.
    textures: Vec<ZoneTextureSample>,
    ranges: usize,
}

#[cfg(feature = "wgpu")]
impl FallbackPass {
    /// The pass for `fallback` over `frame`, when `frame` is the GPU texture
    /// the registered plan was laid out for.
    fn new(
        base: &[ZoneTextureSample],
        frame: &ProducerFrame,
        fallback: &GpuFallbackSampling,
    ) -> Option<Self> {
        let ProducerFrame::GpuTexture(texture) = frame else {
            return None;
        };
        let layout = fallback.engine.layout();
        let prepared_zones = fallback.engine.sampling_plan();
        if texture.width != layout.canvas_width
            || texture.height != layout.canvas_height
            || prepared_zones.is_empty()
            || !SparkleFlinger::gpu_samples_plan_modes(&prepared_zones)
        {
            return None;
        }
        let ranges = prepared_zones.len();
        let mut textures = Vec::with_capacity(base.len().saturating_add(1));
        textures.extend_from_slice(base);
        textures.push(ZoneTextureSample {
            frame: GpuTextureFrame {
                immutable_lease: None,
                ..texture.clone()
            },
            prepared_zones,
        });
        Some(Self {
            zone_id: fallback.zone_id,
            textures,
            ranges,
        })
    }
}

/// What `resolve_led_sampling` samples on the GPU: the compositor's output
/// with one engine, or a zone set's textures with their own engines.
enum GpuSampleTarget {
    Output {
        engine: SpatialEngine,
        prepared_zones: Arc<[PreparedZonePlan]>,
        #[cfg(feature = "wgpu")]
        fallback: Option<FallbackPass>,
    },
    #[cfg(feature = "wgpu")]
    Zones {
        set: Arc<ZoneSamplingSet>,
        fallback: Option<FallbackPass>,
    },
}

impl GpuSampleTarget {
    fn layout(&self) -> Arc<SpatialLayout> {
        match self {
            Self::Output { engine, .. } => engine.layout(),
            #[cfg(feature = "wgpu")]
            Self::Zones { set, .. } => Arc::clone(&set.layout),
        }
    }

    fn request(&self) -> ZoneSamplingRequest<'_> {
        match self {
            Self::Output {
                prepared_zones,
                #[cfg(feature = "wgpu")]
                fallback,
                ..
            } => ZoneSamplingRequest::Output {
                prepared_zones,
                #[cfg(feature = "wgpu")]
                textures: fallback.as_ref().map_or(&[], |pass| &pass.textures),
            },
            #[cfg(feature = "wgpu")]
            Self::Zones { set, fallback } => {
                ZoneSamplingRequest::ZoneTextures(dispatched_textures(set, fallback.as_ref()))
            }
        }
    }

    /// Whether `zones` has the shape of this target's published output.
    fn output_shape_matches(&self, zones: &[ZoneColors]) -> bool {
        match self {
            Self::Output { prepared_zones, .. } => {
                can_hold_zone_colors_for_prepared_sampling(prepared_zones, zones)
            }
            #[cfg(feature = "wgpu")]
            Self::Zones { set, .. } => zone_shapes_match(set.output_shape(), zones),
        }
    }

    /// Whether `zones` has the shape of one GPU sample of this target.
    fn gpu_shape_matches(&self, zones: &[ZoneColors]) -> bool {
        match self {
            #[cfg(feature = "wgpu")]
            Self::Output {
                prepared_zones,
                fallback: Some(pass),
                ..
            } => zone_shapes_match(
                prepared_zones.iter().map(prepared_zone_shape).chain(
                    pass.textures
                        .iter()
                        .flat_map(|texture| texture.prepared_zones.iter())
                        .map(prepared_zone_shape),
                ),
                zones,
            ),
            Self::Output { prepared_zones, .. } => {
                can_hold_zone_colors_for_prepared_sampling(prepared_zones, zones)
            }
            #[cfg(feature = "wgpu")]
            Self::Zones { set, fallback } => zone_shapes_match(
                dispatched_textures(set, fallback.as_ref())
                    .iter()
                    .flat_map(|texture| texture.prepared_zones.iter())
                    .map(prepared_zone_shape),
                zones,
            ),
        }
    }

    fn output_shape_signature(&self) -> u64 {
        match self {
            Self::Output { prepared_zones, .. } => {
                zone_shape_signature_for_prepared_sampling(prepared_zones)
            }
            #[cfg(feature = "wgpu")]
            Self::Zones { set, .. } => hash_zone_shapes(set.output_shape()),
        }
    }
}

#[cfg(feature = "wgpu")]
impl GpuSampleTarget {
    fn fallback(&self) -> Option<&FallbackPass> {
        match self {
            Self::Output { fallback, .. } | Self::Zones { fallback, .. } => fallback.as_ref(),
        }
    }
}

/// The textures one dispatch of a zone set reads.
#[cfg(feature = "wgpu")]
fn dispatched_textures<'a>(
    set: &'a ZoneSamplingSet,
    fallback: Option<&'a FallbackPass>,
) -> &'a [ZoneTextureSample] {
    fallback.map_or(&set.gpu_textures, |pass| &pass.textures)
}

#[cfg(feature = "wgpu")]
fn prepared_zone_shape(zone: &PreparedZonePlan) -> (&str, usize) {
    (zone.zone_id.as_str(), zone.sample_positions.len())
}

#[derive(Clone)]
pub(super) enum LedSamplingStrategy {
    SparkleFlinger(SpatialEngine),
    /// Per-zone GPU sampling of a multi-zone scene (Spec 86).
    #[cfg(feature = "wgpu")]
    SparkleFlingerZones(Arc<ZoneSamplingSet>),
    PreSampled(Arc<SpatialLayout>),
    RetainedPreSampled {
        layout: Arc<SpatialLayout>,
        zones: Arc<[ZoneColors]>,
    },
    ReusePublished(Arc<SpatialLayout>),
}

impl LedSamplingStrategy {
    pub(super) fn requires_full_composition(&self, transition_active: bool) -> bool {
        transition_active || matches!(self, Self::SparkleFlinger(_))
    }

    pub(super) fn sparkleflinger_engine(&self) -> Option<&SpatialEngine> {
        match self {
            Self::SparkleFlinger(spatial_engine) => Some(spatial_engine),
            #[cfg(feature = "wgpu")]
            Self::SparkleFlingerZones(_) => None,
            Self::PreSampled(_) | Self::RetainedPreSampled { .. } | Self::ReusePublished(_) => None,
        }
    }

    pub(super) fn from_retained(retained: &RetainedLedSamplingStrategy) -> Self {
        match retained {
            RetainedLedSamplingStrategy::SparkleFlinger(spatial_engine) => {
                Self::SparkleFlinger(spatial_engine.clone())
            }
            RetainedLedSamplingStrategy::PreSampled { layout, zones } => Self::RetainedPreSampled {
                layout: Arc::clone(layout),
                zones: Arc::clone(zones),
            },
        }
    }

    pub(super) fn retain(
        &self,
        zones: &[ZoneColors],
        recycled: Option<RetainedLedSamplingStrategy>,
    ) -> RetainedLedSamplingStrategy {
        match self {
            Self::PreSampled(layout) => RetainedLedSamplingStrategy::PreSampled {
                layout: Arc::clone(layout),
                zones: recycle_retained_zones(recycled, zones),
            },
            Self::SparkleFlinger(spatial_engine) => {
                RetainedLedSamplingStrategy::SparkleFlinger(spatial_engine.clone())
            }
            // A zone set's colors resolve on the GPU after the scene renders,
            // and its snapshots move on every frame, so a retained zone set
            // holds the published frame instead of re-sampling (Spec 86 §4.2).
            #[cfg(feature = "wgpu")]
            Self::SparkleFlingerZones(set) => RetainedLedSamplingStrategy::PreSampled {
                layout: Arc::clone(&set.layout),
                zones: Arc::new([]),
            },
            Self::RetainedPreSampled { layout, zones } => RetainedLedSamplingStrategy::PreSampled {
                layout: Arc::clone(layout),
                zones: Arc::clone(zones),
            },
            Self::ReusePublished(layout) => RetainedLedSamplingStrategy::PreSampled {
                layout: Arc::clone(layout),
                zones: Arc::new([]),
            },
        }
    }
}

/// Reuses the previous retained zone allocation when it is uniquely owned and
/// shape-compatible; `clone_from` keeps the per-zone String and color Vec
/// capacities, so steady-state retention of an animating scene allocates
/// nothing.
fn recycle_retained_zones(
    recycled: Option<RetainedLedSamplingStrategy>,
    zones: &[ZoneColors],
) -> Arc<[ZoneColors]> {
    if let Some(RetainedLedSamplingStrategy::PreSampled {
        zones: mut previous,
        ..
    }) = recycled
        && previous.len() == zones.len()
        && let Some(slots) = Arc::get_mut(&mut previous)
    {
        for (slot, zone) in slots.iter_mut().zip(zones) {
            slot.zone_id.clone_from(&zone.zone_id);
            slot.colors.clone_from(&zone.colors);
        }
        return previous;
    }
    zones.to_vec().into()
}

#[derive(Clone)]
pub(super) enum RetainedLedSamplingStrategy {
    SparkleFlinger(SpatialEngine),
    PreSampled {
        layout: Arc<SpatialLayout>,
        zones: Arc<[ZoneColors]>,
    },
}

pub(crate) struct LedSamplingOutcome {
    pub(crate) layout: Arc<SpatialLayout>,
    pub(crate) gpu_zone_sampling: bool,
    pub(crate) gpu_sample_deferred: bool,
    pub(crate) gpu_sample_stale: bool,
    pub(crate) gpu_sample_retry_hit: bool,
    pub(crate) gpu_sample_queue_saturated: bool,
    pub(crate) gpu_sample_wait_blocked: bool,
    pub(crate) gpu_sample_cpu_fallback: bool,
    pub(crate) refresh_reused_frame_metadata: bool,
    pub(crate) reuses_published_frame: bool,
    pub(crate) zone_shape_signature: u64,
    /// The sources of the zone set this frame's LEDs were resolved from.
    pub(crate) zone_sources: ZoneSourceCounts,
    /// Whether the frame sampled everything a transition brings in and
    /// nothing in it is still loading, so one waiting for the scene's colors
    /// can run. The black or screen frame of a scene that renders no zone
    /// counts: it is all the scene shows.
    pub(crate) scene_has_colors: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CpuSamplingCanvasStatus {
    Ready,
    Unavailable,
}

const CPU_SAMPLING_CANVAS_WARN_INTERVAL: u64 = 300;

/// Rate-limits the no-resident-canvas fallback warning. This state is
/// expected on a stream's first frame and on the first frame after the LED
/// shape changes; the frames that follow reuse what that one published until
/// a GPU sample of the new shape lands. Steady-state repetition indicates a
/// real regression, and the limit reports it without spamming a warn per
/// frame.
fn warn_cpu_sampling_canvas_unavailable(message: &str) {
    static OCCURRENCES: AtomicU64 = AtomicU64::new(0);
    let occurrence = OCCURRENCES.fetch_add(1, Ordering::Relaxed);
    if occurrence.is_multiple_of(CPU_SAMPLING_CANVAS_WARN_INTERVAL) {
        warn!(occurrence, "{message}");
    }
}

#[cfg(test)]
pub(crate) fn can_reuse_published_frame_for_deferred_sampling(
    render_stage: &RenderStageStats,
    layout: &SpatialLayout,
    published_frame: &FrameData,
) -> bool {
    render_stage.screen_retained
        && can_hold_published_frame_for_deferred_sampling(layout, published_frame)
}

#[cfg(test)]
pub(crate) fn can_hold_published_frame_for_deferred_sampling(
    layout: &SpatialLayout,
    published_frame: &FrameData,
) -> bool {
    can_hold_zone_colors_for_deferred_sampling(layout, &published_frame.zones)
}

#[cfg(test)]
pub(crate) fn can_hold_zone_colors_for_deferred_sampling(
    layout: &SpatialLayout,
    zones: &[ZoneColors],
) -> bool {
    zone_shapes_match(
        layout
            .zones
            .iter()
            .filter(|zone| is_led_sampled_zone(zone))
            .map(|zone| (zone.id.as_str(), expected_zone_sample_count(zone))),
        zones,
    )
}

pub(crate) fn can_hold_zone_colors_for_prepared_sampling(
    prepared_zones: &[PreparedZonePlan],
    zones: &[ZoneColors],
) -> bool {
    zone_shapes_match(
        prepared_zones
            .iter()
            .map(|zone| (zone.zone_id.as_str(), zone.sample_positions.len())),
        zones,
    )
}

pub(crate) fn zone_shape_signature_for_prepared_sampling(
    prepared_zones: &[PreparedZonePlan],
) -> u64 {
    hash_zone_shapes(
        prepared_zones
            .iter()
            .map(|zone| (zone.zone_id.as_str(), zone.sample_positions.len())),
    )
}

pub(crate) fn zone_shape_signature_for_zone_colors(zones: &[ZoneColors]) -> u64 {
    hash_zone_shapes(
        zones
            .iter()
            .map(|zone| (zone.zone_id.as_str(), zone.colors.len())),
    )
}

fn zone_shapes_match<'a>(
    expected: impl IntoIterator<Item = (&'a str, usize)>,
    zones: &[ZoneColors],
) -> bool {
    let mut published_zones = zones.iter();
    for (zone_id, sample_count) in expected {
        let Some(zone_colors) = published_zones.next() else {
            return false;
        };
        if zone_colors.zone_id != zone_id || zone_colors.colors.len() != sample_count {
            return false;
        }
    }
    published_zones.next().is_none()
}

fn hash_zone_shapes<'a>(shapes: impl IntoIterator<Item = (&'a str, usize)>) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut count = 0_usize;
    for (zone_id, sample_count) in shapes {
        zone_id.hash(&mut hasher);
        sample_count.hash(&mut hasher);
        count = count.saturating_add(1);
    }
    count.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
fn expected_zone_sample_count(zone: &Output) -> usize {
    if zone.led_positions.is_empty() {
        return generate_positions(&zone.topology).len();
    }
    zone.led_positions.len()
}

fn try_retire_stale_zone_sampling(
    sampling: &mut SamplingRuntime<'_>,
    pending: PendingZoneSampling,
) -> Option<PendingZoneSampling> {
    sampling.retire_or_return(pending)
}

fn discard_zone_sampling_backlog(sampling: &mut SamplingRuntime<'_>) {
    sampling.discard_backlog();
}

fn ensure_cpu_sampling_canvas(
    state: &RenderThreadState,
    sampling: &mut SamplingRuntime<'_>,
    render_stage: &mut RenderStageStats,
) -> CpuSamplingCanvasStatus {
    if render_stage.composed_frame.sampling_canvas.is_some() {
        return CpuSamplingCanvasStatus::Ready;
    }

    let canvas_width = state.canvas_dims.width();
    let canvas_height = state.canvas_dims.height();
    if let Some(surface) = render_stage
        .composed_frame
        .sampling_surface
        .as_ref()
        .filter(|surface| surface.width() == canvas_width && surface.height() == canvas_height)
    {
        render_stage.composed_frame.sampling_canvas = Some(Canvas::from_published_surface(surface));
        return CpuSamplingCanvasStatus::Ready;
    }

    // If GPU sampling failed, give an already requested full-size preview
    // a chance to supply the CPU fallback before holding older colors.
    super::pipeline_runtime::PreviewRuntime {
        sparkleflinger: sampling.sparkleflinger,
    }
    .advance_gpu_preview(render_stage);
    if let Some(surface) = render_stage
        .composed_frame
        .preview_surface
        .as_ref()
        .filter(|surface| surface.width() == canvas_width && surface.height() == canvas_height)
    {
        render_stage.composed_frame.sampling_canvas = Some(Canvas::from_published_surface(surface));
        return CpuSamplingCanvasStatus::Ready;
    }

    CpuSamplingCanvasStatus::Unavailable
}

#[expect(
    clippy::too_many_lines,
    reason = "sampling orchestration keeps the deferred GPU and retained-scene state machine in one place"
)]
pub(crate) fn resolve_led_sampling(
    state: &RenderThreadState,
    sampling: &mut SamplingRuntime<'_>,
    scene_snapshot: &FrameSceneSnapshot,
    render_stage: &mut RenderStageStats,
    completed_deferred_sampling: Option<PendingZoneSampling>,
    mut stale_deferred_sampling: Option<PendingZoneSampling>,
) -> LedSamplingOutcome {
    let fade = scene_snapshot
        .scene_runtime
        .active_transition
        .as_ref()
        .and_then(SceneTransitionSnapshot::led_fade);
    let scene_zones = &scene_snapshot.scene_runtime.resolved_zones;
    let scope = fade
        .as_ref()
        .map_or(&TransitionScope::WholeRig, |fade| &fade.scope);
    if sampling.led_transition.observe(
        fade.as_ref(),
        &scene_snapshot.scene_runtime,
        &state.event_bus,
    ) {
        // A zone keeps its sampling plan from one scene to the next, so a
        // late readback of the look it had would pass for the one it has.
        sampling.sparkleflinger.begin_led_sample_epoch();
        // One of a rig that moves as a whole is of no use to any output.
        if fade.is_some() && *scope == TransitionScope::WholeRig {
            if let Some(stale) = stale_deferred_sampling.take() {
                sampling.sparkleflinger.discard_pending_zone_sampling(stale);
            }
            discard_zone_sampling_backlog(sampling);
        }
    }
    if fade.is_some() {
        sample_cpu_transition_source(render_stage, sampling.output_artifacts.zones_mut());
    }
    let gpu_sample_target = match &render_stage.led_sampling_strategy {
        LedSamplingStrategy::SparkleFlinger(spatial_engine) => Some(GpuSampleTarget::Output {
            engine: spatial_engine.clone(),
            prepared_zones: spatial_engine.sampling_plan(),
            #[cfg(feature = "wgpu")]
            fallback: None,
        }),
        #[cfg(feature = "wgpu")]
        LedSamplingStrategy::SparkleFlingerZones(set) => Some(GpuSampleTarget::Zones {
            set: Arc::clone(set),
            fallback: None,
        }),
        LedSamplingStrategy::PreSampled(_)
        | LedSamplingStrategy::RetainedPreSampled { .. }
        | LedSamplingStrategy::ReusePublished(_) => None,
    };
    // LEDs never sample the composed crossfade, whose base is a picture of
    // the outgoing scene: in a transition a single-zone scene, or the black or
    // screen frame of a frame that renders none, samples its own frame. One
    // with none to sample, a zone held while it loads or an imported frame the
    // compositor failed to copy, holds.
    #[cfg(feature = "wgpu")]
    let gpu_sample_target = match gpu_sample_target {
        Some(GpuSampleTarget::Output {
            engine,
            prepared_zones,
            ..
        }) if fade.is_some() => Some(GpuSampleTarget::Zones {
            set: Arc::new(one_zone_transition_set(
                &engine,
                &prepared_zones,
                render_stage.led_transition_zone,
                render_stage.led_transition_source.as_ref(),
            )),
            fallback: None,
        }),
        other => other,
    };
    #[cfg(feature = "wgpu")]
    let gpu_sample_target = with_unassigned_fallback(
        gpu_sample_target,
        sampling
            .output_artifacts
            .unassigned_output_cache
            .gpu_fallback(),
        &render_stage.zone_canvases,
    );
    #[cfg(feature = "wgpu")]
    let samples_zone_set = matches!(gpu_sample_target, Some(GpuSampleTarget::Zones { .. }));
    #[cfg(not(feature = "wgpu"))]
    let samples_zone_set = false;
    #[cfg(feature = "wgpu")]
    let zone_sources = match gpu_sample_target.as_ref() {
        Some(GpuSampleTarget::Zones { set, .. }) => set.source_counts(),
        _ => ZoneSourceCounts::default(),
    };
    #[cfg(not(feature = "wgpu"))]
    let zone_sources = ZoneSourceCounts::default();
    #[cfg(feature = "wgpu")]
    let incoming_zone_held = match gpu_sample_target.as_ref() {
        Some(GpuSampleTarget::Zones { set, .. }) => {
            for colors in set.cpu_colors() {
                sampling.led_transition.carry_over(true, colors);
            }
            set.holds_zone_of(scope)
        }
        _ => false,
    };
    #[cfg(not(feature = "wgpu"))]
    let incoming_zone_held = false;
    let mut gpu_zone_sampling = false;
    let mut gpu_sample_deferred = false;
    let gpu_sample_stale = stale_deferred_sampling.is_some();
    let mut gpu_sample_retry_hit = false;
    let mut gpu_sample_queue_saturated = false;
    let mut gpu_sample_wait_blocked = false;
    let mut gpu_sample_cpu_fallback = false;
    let mut refresh_reused_frame_metadata = false;
    let mut zone_shape_signature = None::<u64>;
    let mut pending_gpu_zone_sampling = None;
    let mut can_reuse_published_frame = false;
    let mut can_hold_published_frame = false;
    let uses_scene_sampled_zones = matches!(
        render_stage.led_sampling_strategy,
        LedSamplingStrategy::PreSampled(_) | LedSamplingStrategy::RetainedPreSampled { .. }
    );
    let retained_scene_zones = matches!(
        render_stage.led_sampling_strategy,
        LedSamplingStrategy::RetainedPreSampled { .. }
    );
    let layout = if let LedSamplingStrategy::PreSampled(layout)
    | LedSamplingStrategy::ReusePublished(layout) =
        &render_stage.led_sampling_strategy
    {
        Arc::clone(layout)
    } else if let LedSamplingStrategy::RetainedPreSampled { layout, .. } =
        &render_stage.led_sampling_strategy
    {
        Arc::clone(layout)
    } else {
        let target = gpu_sample_target
            .as_ref()
            .expect("SparkleFlinger-owned LED sampling requires a sampling target");
        render_stage.sampled_us = 0;
        let completed_sampling_matches_current =
            completed_deferred_sampling
                .as_ref()
                .is_some_and(|completed| {
                    let current = sampling.sparkleflinger.sampled_in_current_epoch(completed);
                    let matches = current
                        && target.gpu_shape_matches(sampling.deferred_sampling.scratch())
                        && sampling
                            .sparkleflinger
                            .completed_zone_sampling_used_request_plans(
                                completed,
                                target.request(),
                            );
                    if !matches {
                        sampling.led_transition.salvage(
                            current,
                            sampling.deferred_sampling.scratch(),
                            &state.event_bus,
                        );
                    }
                    matches
                });
        let layout = target.layout();
        zone_shape_signature = Some(target.output_shape_signature());
        can_hold_published_frame =
            target.output_shape_matches(&sampling.led_transition.held(&state.event_bus));
        // A frame whose shape the held colors do not have takes its sample at
        // once if the GPU is done with it. The zones that did not change would
        // get that one a frame early and show it twice.
        #[cfg(feature = "wgpu")]
        if !can_hold_published_frame {
            can_hold_published_frame = match target {
                GpuSampleTarget::Output { prepared_zones, .. } => sampling.led_transition.fit(
                    prepared_zones.iter().map(prepared_zone_shape),
                    &state.event_bus,
                ),
                GpuSampleTarget::Zones { set, .. } => sampling
                    .led_transition
                    .fit(set.output_shape(), &state.event_bus),
            };
        }
        can_reuse_published_frame = render_stage.screen_retained && can_hold_published_frame;
        let mut should_queue_followup_sampling = false;
        if completed_sampling_matches_current {
            sampling
                .deferred_sampling
                .clone_scratch_into(sampling.output_artifacts.zones_mut());
            gpu_zone_sampling = true;
            gpu_sample_retry_hit = true;
            should_queue_followup_sampling = true;
        }
        let mut stale_sampling_matches_current = false;
        if !gpu_zone_sampling && let Some(mut pending) = stale_deferred_sampling.take() {
            if sampling.sparkleflinger.sampled_in_current_epoch(&pending)
                && sampling
                    .sparkleflinger
                    .pending_zone_sampling_matches_request(&pending, target.request())
            {
                stale_sampling_matches_current = true;
                let stale_sample_finish = Instant::now();
                match sampling.sparkleflinger.try_finish_pending_zone_sampling(
                    &mut pending,
                    sampling.output_artifacts.zones_mut(),
                ) {
                    Ok(true) => {
                        gpu_zone_sampling = true;
                        gpu_sample_retry_hit = true;
                        should_queue_followup_sampling = true;
                        gpu_sample_wait_blocked = sampling
                            .sparkleflinger
                            .take_last_sample_readback_wait_blocked();
                        render_stage.sampled_us = render_stage
                            .sampled_us
                            .saturating_add(micros_between(stale_sample_finish, Instant::now()));
                    }
                    Ok(false) => {
                        render_stage.sampled_us = render_stage
                            .sampled_us
                            .saturating_add(micros_between(stale_sample_finish, Instant::now()));
                        stale_deferred_sampling = Some(pending);
                    }
                    Err(error) => {
                        warn!(%error, "Deferred GPU spatial sampling retry failed; resampling current frame");
                    }
                }
            } else {
                stale_deferred_sampling = Some(pending);
            }
        }
        if !gpu_zone_sampling && stale_sampling_matches_current && can_hold_published_frame {
            if let Some(pending) = stale_deferred_sampling.take() {
                sampling.deferred_sampling.store_pending(pending);
            }
            gpu_sample_deferred = true;
            render_stage.led_sampling_strategy =
                LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
            refresh_reused_frame_metadata = render_stage.screen_retained;
        } else if let Some(pending) = stale_deferred_sampling.take()
            && let Some(pending) = try_retire_stale_zone_sampling(sampling, pending)
        {
            stale_deferred_sampling = Some(pending);
            gpu_sample_queue_saturated = true;
        }
        if !gpu_zone_sampling && gpu_sample_queue_saturated {
            if let Some(pending) = stale_deferred_sampling.take() {
                sampling.deferred_sampling.store_pending(pending);
            }
            if can_hold_published_frame {
                gpu_sample_deferred = true;
                render_stage.led_sampling_strategy =
                    LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                refresh_reused_frame_metadata = render_stage.screen_retained;
            }
        } else if !gpu_zone_sampling {
            gpu_zone_sampling = if matches!(
                render_stage.composed_frame.backend,
                crate::performance::CompositorBackendKind::Gpu
            ) {
                let gpu_sample_start = Instant::now();
                match sampling.sparkleflinger.begin_sample_zones_into(
                    target.request(),
                    sampling.output_artifacts.zones_mut(),
                ) {
                    Ok(ZoneSamplingDispatch::Unsupported) => false,
                    Ok(ZoneSamplingDispatch::Ready) => {
                        render_stage.sampled_us = render_stage
                            .sampled_us
                            .saturating_add(micros_between(gpu_sample_start, Instant::now()));
                        true
                    }
                    Ok(ZoneSamplingDispatch::Saturated) => {
                        render_stage.sampled_us = render_stage
                            .sampled_us
                            .saturating_add(micros_between(gpu_sample_start, Instant::now()));
                        gpu_sample_queue_saturated = true;
                        if can_hold_published_frame {
                            false
                        } else {
                            discard_zone_sampling_backlog(sampling);
                            match sampling.sparkleflinger.begin_sample_zones_into(
                                target.request(),
                                sampling.output_artifacts.zones_mut(),
                            ) {
                                Ok(ZoneSamplingDispatch::Ready) => true,
                                Ok(ZoneSamplingDispatch::Pending(pending)) => {
                                    pending_gpu_zone_sampling = Some(pending);
                                    true
                                }
                                Ok(ZoneSamplingDispatch::Unsupported)
                                | Ok(ZoneSamplingDispatch::Saturated) => false,
                                Err(error) => {
                                    warn!(%error, "GPU spatial sampling retry after saturation failed; trying resident CPU sampling");
                                    false
                                }
                            }
                        }
                    }
                    Ok(ZoneSamplingDispatch::Pending(pending)) => {
                        render_stage.sampled_us = render_stage
                            .sampled_us
                            .saturating_add(micros_between(gpu_sample_start, Instant::now()));
                        pending_gpu_zone_sampling = Some(pending);
                        true
                    }
                    Err(error) => {
                        warn!(%error, "GPU spatial sampling failed; trying resident CPU sampling");
                        false
                    }
                }
            } else {
                false
            };
        }
        if should_queue_followup_sampling
            && matches!(
                render_stage.composed_frame.backend,
                crate::performance::CompositorBackendKind::Gpu
            )
        {
            let gpu_sample_start = Instant::now();
            match sampling
                .sparkleflinger
                .begin_sample_zones_into(target.request(), sampling.deferred_sampling.scratch_mut())
            {
                Ok(ZoneSamplingDispatch::Ready) => {
                    sampling
                        .deferred_sampling
                        .clone_scratch_into(sampling.output_artifacts.zones_mut());
                    gpu_sample_retry_hit = false;
                }
                Ok(ZoneSamplingDispatch::Pending(pending)) => {
                    sampling.deferred_sampling.store_pending(pending);
                    gpu_sample_deferred = true;
                }
                Ok(ZoneSamplingDispatch::Saturated) => {
                    gpu_sample_queue_saturated = true;
                }
                Ok(ZoneSamplingDispatch::Unsupported) => {}
                Err(error) => {
                    warn!(%error, "Follow-up GPU spatial sampling dispatch failed");
                }
            }
            render_stage.sampled_us = render_stage
                .sampled_us
                .saturating_add(micros_between(gpu_sample_start, Instant::now()));
        }
        layout
    };

    if let Some(pending) = pending_gpu_zone_sampling.take() {
        let gpu_sample_finish = Instant::now();
        if can_reuse_published_frame {
            let mut pending = pending;
            match sampling.sparkleflinger.try_finish_pending_zone_sampling(
                &mut pending,
                sampling.deferred_sampling.scratch_mut(),
            ) {
                Ok(true) => {
                    sampling
                        .deferred_sampling
                        .clone_scratch_into(sampling.output_artifacts.zones_mut());
                    gpu_sample_retry_hit = true;
                    gpu_sample_wait_blocked = sampling
                        .sparkleflinger
                        .take_last_sample_readback_wait_blocked();
                }
                Ok(false) => {
                    sampling.deferred_sampling.store_pending(pending);
                    gpu_zone_sampling = false;
                    gpu_sample_deferred = true;
                    render_stage.led_sampling_strategy =
                        LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                    refresh_reused_frame_metadata = true;
                }
                Err(error) => {
                    warn!(%error, "Deferred GPU spatial sampling finalize failed; reusing retained frame zones");
                    gpu_zone_sampling = false;
                    render_stage.led_sampling_strategy =
                        LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                    refresh_reused_frame_metadata = true;
                }
            }
        } else if can_hold_published_frame {
            sampling.deferred_sampling.store_pending(pending);
            gpu_zone_sampling = false;
            gpu_sample_deferred = true;
            render_stage.led_sampling_strategy =
                LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
        } else {
            let mut pending = pending;
            match sampling.sparkleflinger.try_finish_pending_zone_sampling(
                &mut pending,
                sampling.output_artifacts.zones_mut(),
            ) {
                Ok(true) => {
                    gpu_sample_wait_blocked = sampling
                        .sparkleflinger
                        .take_last_sample_readback_wait_blocked();
                }
                Ok(false) => {
                    sampling.deferred_sampling.store_pending(pending);
                    gpu_zone_sampling = false;
                    gpu_sample_deferred = true;
                }
                Err(error) => {
                    warn!(%error, "GPU spatial sampling finalize failed; trying resident CPU sampling");
                    gpu_zone_sampling = false;
                }
            }
        }
        render_stage.sampled_us = render_stage
            .sampled_us
            .saturating_add(micros_between(gpu_sample_finish, Instant::now()));
    }
    #[cfg(feature = "wgpu")]
    let mut zone_set_resolved_on_cpu = false;
    #[cfg(not(feature = "wgpu"))]
    let zone_set_resolved_on_cpu = false;
    if !gpu_zone_sampling
        && !uses_scene_sampled_zones
        && !matches!(
            render_stage.led_sampling_strategy,
            LedSamplingStrategy::ReusePublished(_)
        )
    {
        gpu_sample_cpu_fallback = matches!(
            render_stage.composed_frame.backend,
            crate::performance::CompositorBackendKind::Gpu
        );
        let cpu_sample_start = Instant::now();
        let sampling_engine = match gpu_sample_target
            .as_ref()
            .expect("CPU spatial sampling requires a SparkleFlinger-owned sampling target")
        {
            GpuSampleTarget::Output {
                engine,
                prepared_zones,
                ..
            } => Some((engine, prepared_zones)),
            // A set sampled wholly on the CPU has its colors in hand, on
            // either compositor backend.
            #[cfg(feature = "wgpu")]
            GpuSampleTarget::Zones {
                set,
                fallback: None,
            } if set.samples_nothing_on_gpu() => {
                let zones = sampling.output_artifacts.zones_mut();
                zones.clear();
                set.assemble_into(zones, &sampling.led_transition.held(&state.event_bus));
                zone_set_resolved_on_cpu = true;
                None
            }
            // Zone snapshots never reach the CPU (Spec 48 §4.1): without a GPU
            // sample, a zone set holds its published frame, or each output
            // by itself when the frame's shape changed.
            #[cfg(feature = "wgpu")]
            GpuSampleTarget::Zones { set, .. } => {
                if can_hold_published_frame {
                    render_stage.led_sampling_strategy =
                        LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                    refresh_reused_frame_metadata = true;
                } else {
                    set.hold_into(
                        sampling.output_artifacts.zones_mut(),
                        &sampling.led_transition.held(&state.event_bus),
                    );
                }
                None
            }
        };
        if let Some((sampling_engine, prepared_zones)) = sampling_engine {
            let canvas_status = ensure_cpu_sampling_canvas(state, sampling, render_stage);
            match canvas_status {
                CpuSamplingCanvasStatus::Ready => {
                    if let Some(canvas) = render_stage.composed_frame.sampling_canvas.as_ref()
                        && let Err(error) = sampling_engine
                            .try_sample_into(canvas, sampling.output_artifacts.zones_mut())
                    {
                        warn!(%error, "CPU spatial sampling fallback failed; preserving published output");
                        if can_hold_published_frame {
                            render_stage.led_sampling_strategy =
                                LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                            refresh_reused_frame_metadata = render_stage.screen_retained;
                        } else {
                            // Recycled slots still contain an older layout's outputs.
                            hold_published_outputs(
                                prepared_zones.iter(),
                                &sampling.led_transition.held(&state.event_bus),
                                sampling.output_artifacts.zones_mut(),
                            );
                        }
                    }
                }
                CpuSamplingCanvasStatus::Unavailable if can_hold_published_frame => {
                    warn_cpu_sampling_canvas_unavailable(
                        "CPU spatial sampling fallback has no resident canvas; reusing published frame",
                    );
                    render_stage.led_sampling_strategy =
                        LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
                    refresh_reused_frame_metadata = true;
                }
                // No canvas exists to sample, and sampling an invented black
                // one would blank outputs the shape change never touched.
                CpuSamplingCanvasStatus::Unavailable => {
                    warn_cpu_sampling_canvas_unavailable(
                        "CPU spatial sampling fallback has no resident canvas; holding each output's published colors",
                    );
                    hold_published_outputs(
                        prepared_zones.iter(),
                        &sampling.led_transition.held(&state.event_bus),
                        sampling.output_artifacts.zones_mut(),
                    );
                }
            }
        }
        render_stage.sampled_us = micros_between(cpu_sample_start, Instant::now());
    }

    // A fresh GPU sample ends with any unassigned fallback outputs: keep
    // their colors for the output stage. A zone set's sample covers only its
    // `Gpu` zones; splice the CPU-sampled and held zones back into zone
    // order.
    #[cfg(feature = "wgpu")]
    if gpu_zone_sampling
        && let Some(target) = gpu_sample_target.as_ref()
        && !matches!(
            render_stage.led_sampling_strategy,
            LedSamplingStrategy::ReusePublished(_)
        )
    {
        if let Some(pass) = target.fallback() {
            let zones = sampling.output_artifacts.zones_mut();
            let fallback_colors = zones.split_off(zones.len().saturating_sub(pass.ranges));
            sampling
                .output_artifacts
                .unassigned_output_cache
                .store_gpu_fallback_colors(pass.zone_id, fallback_colors);
        }
        if let GpuSampleTarget::Zones { set, .. } = target {
            set.assemble_into(
                sampling.output_artifacts.zones_mut(),
                &sampling.led_transition.held(&state.event_bus),
            );
        }
    }

    // The scene's own colors, held when they are already published or, in a
    // transition, when the last ones stand.
    if retained_scene_zones {
        render_stage.led_sampling_strategy =
            LedSamplingStrategy::ReusePublished(Arc::clone(&layout));
    }
    let holds = matches!(
        render_stage.led_sampling_strategy,
        LedSamplingStrategy::ReusePublished(_)
    );
    let sampled = !holds && (gpu_zone_sampling || zone_set_resolved_on_cpu || !samples_zone_set);
    let scene_has_colors = sampled
        && !incoming_zone_held
        && !sampling
            .render_zone_runtime
            .scene_loading(scene_zones, scope);
    let held_outputs = sampling.render_zone_runtime.held_outputs(scene_zones);
    if !holds && !held_outputs.is_empty() {
        let last = sampling.led_transition.held(&state.event_bus);
        for zone in sampling
            .output_artifacts
            .zones_mut()
            .iter_mut()
            .filter(|zone| held_outputs.contains(zone.zone_id.as_str()))
        {
            *zone = held_or_black(&zone.zone_id, zone.colors.len(), &last);
        }
    }
    if sampling.led_transition.publish(
        fade.as_ref(),
        holds,
        sampled,
        sampling.output_artifacts.zones_mut(),
    ) {
        render_stage.led_sampling_strategy = LedSamplingStrategy::PreSampled(Arc::clone(&layout));
    }

    let reuses_published_frame = matches!(
        render_stage.led_sampling_strategy,
        LedSamplingStrategy::ReusePublished(_)
    );
    let zone_shape_signature = zone_shape_signature.unwrap_or_else(|| {
        if reuses_published_frame {
            let published_frame = state.event_bus.frame_lane().borrow();
            zone_shape_signature_for_zone_colors(&published_frame.zones)
        } else {
            zone_shape_signature_for_zone_colors(sampling.output_artifacts.zones())
        }
    });

    LedSamplingOutcome {
        layout,
        gpu_zone_sampling,
        gpu_sample_deferred,
        gpu_sample_stale,
        gpu_sample_retry_hit,
        gpu_sample_queue_saturated,
        gpu_sample_wait_blocked,
        gpu_sample_cpu_fallback,
        refresh_reused_frame_metadata,
        reuses_published_frame,
        zone_shape_signature,
        zone_sources,
        scene_has_colors,
    }
}

/// Add the unassigned fallback pass the output stage registered (Spec 86
/// §4.3). A zone set samples it beside its own textures; a single-zone scene
/// samples it beside the compositor output.
#[cfg(feature = "wgpu")]
fn with_unassigned_fallback(
    target: Option<GpuSampleTarget>,
    fallback: Option<&GpuFallbackSampling>,
    zone_canvases: &[(ZoneId, ProducerFrame)],
) -> Option<GpuSampleTarget> {
    let Some(fallback) = fallback else {
        return target;
    };
    let Some(frame) = zone_canvases
        .iter()
        .find(|(zone_id, _)| *zone_id == fallback.zone_id)
        .map(|(_, frame)| frame)
    else {
        return target;
    };
    match target {
        Some(GpuSampleTarget::Zones {
            set,
            fallback: None,
        }) => {
            let pass = FallbackPass::new(&set.gpu_textures, frame, fallback);
            Some(GpuSampleTarget::Zones {
                set,
                fallback: pass,
            })
        }
        Some(GpuSampleTarget::Output {
            engine,
            prepared_zones,
            fallback: None,
        }) => {
            let pass = FallbackPass::new(&[], frame, fallback);
            Some(GpuSampleTarget::Output {
                engine,
                prepared_zones,
                fallback: pass,
            })
        }
        other => other,
    }
}

/// Sample the frame of a single-zone scene in a transition where its pixels
/// already are, on the CPU.
fn sample_cpu_transition_source(render_stage: &mut RenderStageStats, zones: &mut Vec<ZoneColors>) {
    let (LedSamplingStrategy::SparkleFlinger(engine), Some(frame)) = (
        &render_stage.led_sampling_strategy,
        render_stage.led_transition_source.as_ref(),
    ) else {
        return;
    };
    let canvas = match frame {
        ProducerFrame::Canvas(canvas) => canvas.clone(),
        ProducerFrame::Surface(surface) => Canvas::from_published_surface(surface),
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => return,
        other => match other.clone().into_cpu_render_frame() {
            Some((canvas, _)) => canvas,
            None => return,
        },
    };
    if engine.try_sample_into(&canvas, zones).is_ok() {
        render_stage.led_sampling_strategy = LedSamplingStrategy::PreSampled(engine.layout());
    }
}

/// A single-zone scene's own frame as a one-zone set, for a transition: its
/// texture, or held when the sampler cannot read it. The texture drops its
/// snapshot lease, because the dispatch that reads it is queued this frame,
/// before the snapshot can be reused.
#[cfg(feature = "wgpu")]
fn one_zone_transition_set(
    engine: &SpatialEngine,
    prepared_zones: &Arc<[PreparedZonePlan]>,
    zone_id: Option<ZoneId>,
    frame: Option<&ProducerFrame>,
) -> ZoneSamplingSet {
    let texture = match frame {
        Some(ProducerFrame::GpuTexture(texture))
            if SparkleFlinger::gpu_samples_plan_modes(prepared_zones) =>
        {
            Some(ZoneTextureSample {
                frame: GpuTextureFrame {
                    immutable_lease: None,
                    ..texture.clone()
                },
                prepared_zones: Arc::clone(prepared_zones),
            })
        }
        _ => None,
    };
    ZoneSamplingSet {
        layout: engine.layout(),
        zones: vec![ZoneSampling {
            zone_id,
            prepared_zones: Arc::clone(prepared_zones),
            source: if texture.is_some() {
                ZoneSampleSource::Gpu
            } else {
                ZoneSampleSource::Held
            },
        }],
        gpu_textures: texture.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use hypercolor_types::event::ZoneColors;
    use hypercolor_types::spatial::{
        EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
        StripDirection,
    };

    use super::can_hold_zone_colors_for_deferred_sampling;

    fn test_zone(id: &str) -> Output {
        Output {
            id: id.to_owned(),
            name: id.to_owned(),
            device_id: format!("device:{id}"),
            zone_name: None,
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(1.0, 1.0),
            rotation: 0.0,
            scale: 1.0,
            orientation: None,
            topology: LedTopology::Strip {
                count: 2,
                direction: StripDirection::LeftToRight,
            },
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: Some(SamplingMode::Bilinear),
            edge_behavior: Some(EdgeBehavior::Clamp),
            shape: None,
            shape_preset: None,
            display_order: 0,
            attachment: None,
            brightness: None,
        }
    }

    fn test_layout(mut zones: Vec<Output>) -> SpatialLayout {
        if let Some(display) = zones.iter_mut().find(|zone| zone.id == "display") {
            display.zone_name = Some("Display".to_owned());
        }
        SpatialLayout {
            id: "layout".to_owned(),
            name: "Layout".to_owned(),
            description: None,
            canvas_width: 4,
            canvas_height: 4,
            zones,
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    fn zone_colors(id: &str) -> ZoneColors {
        zone_colors_with_count(id, 2)
    }

    fn zone_colors_with_count(id: &str, count: usize) -> ZoneColors {
        ZoneColors {
            zone_id: id.to_owned(),
            colors: vec![[1, 2, 3]; count],
        }
    }

    #[test]
    fn frame_sampling_accepts_matching_deferred_zone_colors() {
        let layout = test_layout(vec![test_zone("left"), test_zone("right")]);
        let zones = vec![zone_colors("left"), zone_colors("right")];

        assert!(can_hold_zone_colors_for_deferred_sampling(&layout, &zones));
    }

    #[test]
    fn frame_sampling_rejects_stale_deferred_zone_colors() {
        let layout = test_layout(vec![test_zone("left"), test_zone("right")]);
        let zones = vec![zone_colors("right"), zone_colors("left")];

        assert!(!can_hold_zone_colors_for_deferred_sampling(&layout, &zones));
    }

    #[test]
    fn frame_sampling_rejects_same_zone_ids_with_different_sample_counts() {
        let layout = test_layout(vec![test_zone("left"), test_zone("right")]);
        let zones = vec![
            zone_colors_with_count("left", 2),
            zone_colors_with_count("right", 3),
        ];

        assert!(!can_hold_zone_colors_for_deferred_sampling(&layout, &zones));
    }

    #[test]
    fn frame_sampling_rejects_missing_extra_and_resized_zones() {
        let layout = test_layout(vec![test_zone("left"), test_zone("right")]);
        let missing = vec![zone_colors("left")];
        let extra = vec![
            zone_colors("left"),
            zone_colors("right"),
            zone_colors("third"),
        ];
        let resized = vec![zone_colors_with_count("left", 1), zone_colors("right")];

        assert!(!can_hold_zone_colors_for_deferred_sampling(
            &layout, &missing
        ));
        assert!(!can_hold_zone_colors_for_deferred_sampling(&layout, &extra));
        assert!(!can_hold_zone_colors_for_deferred_sampling(
            &layout, &resized
        ));
    }

    #[test]
    fn frame_sampling_ignores_display_zones_for_deferred_match() {
        let layout = test_layout(vec![test_zone("left"), test_zone("display")]);
        let zones = vec![zone_colors("left")];

        assert!(can_hold_zone_colors_for_deferred_sampling(&layout, &zones));
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn zone_sampling_set_counts_each_zone_by_its_source() {
        use std::sync::Arc;

        use super::{ZoneSampleSource, ZoneSampling, ZoneSamplingSet, ZoneSourceCounts};

        let zone = |source| ZoneSampling {
            zone_id: None,
            prepared_zones: Arc::from(Vec::new()),
            source,
        };
        let set = ZoneSamplingSet {
            layout: Arc::new(test_layout(Vec::new())),
            zones: vec![
                zone(ZoneSampleSource::Gpu),
                zone(ZoneSampleSource::Cpu(vec![zone_colors("cpu")])),
                zone(ZoneSampleSource::Held),
                zone(ZoneSampleSource::Gpu),
            ],
            gpu_textures: Vec::new(),
        };

        assert_eq!(
            set.source_counts(),
            ZoneSourceCounts {
                gpu: 2,
                cpu: 1,
                held: 1,
            }
        );
    }
}
