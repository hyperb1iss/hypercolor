#[cfg(feature = "wgpu")]
use std::collections::HashMap;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Result;
use hypercolor_core::asset::AssetLibrary;
#[cfg(feature = "wgpu")]
use hypercolor_core::bus::DisplayZoneOutputRoute;
use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::effect::{EffectRegistry, InputSourceAvailability};
use hypercolor_core::engine::FpsTier;
use hypercolor_core::input::routing::{
    ConsumerIncarnation, InteractionRouteCatalog, InteractionRouter, RoutedInteraction,
};
use hypercolor_core::input::screen::ScreenPublicationExecutorRequest;
use hypercolor_core::input::screen::consumer::PixelExtent;
use hypercolor_core::input::screen::implementer::ScreenBranchPublication;
use hypercolor_core::input::screen::planner::{
    ResolvedScreenPublicationDescriptor, ScreenBranchDeliveryState, ScreenBranchLease,
    ScreenNativeExecutionTarget, ScreenNativeExecutionTargetId, ScreenPlanGeneration,
};
use hypercolor_core::input::screen::planner::{
    ScreenNativeExecutionPolicy, ScreenNativeExecutionUnavailableReason,
    ScreenRendererExecutionState,
};
use hypercolor_core::input::{
    DataSourceKind, InputData, InputGraphSnapshot, InputSourceSlot, InteractionData,
    MotionAggregate, PointerMode, SourceKind, SourceState, SourceStatusAvailability,
};
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_types::audio::{AudioData, CHROMA_BINS, MEL_BANDS, SPECTRUM_BINS};
use hypercolor_types::canvas::{Canvas, PublishedSurface, Rgba, SurfaceResourceError};
use hypercolor_types::config::RenderAccelerationMode;
#[cfg(feature = "wgpu")]
use hypercolor_types::device::DisplayFrameFormat;
use hypercolor_types::event::ZoneColors;
use hypercolor_types::event::{FrameData, HypercolorEvent};
use hypercolor_types::scene::SceneId;
#[cfg(feature = "wgpu")]
use hypercolor_types::scene::{DisplayFaceTarget, ZoneId};
use hypercolor_types::sensor::SystemSnapshot;
use hypercolor_types::spatial::{Output, SpatialLayout};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::warn;

use super::composition_planner::CompositionPlanner;
use super::frame_composer::RenderStageStats;
use super::frame_policy::FramePolicy;
use super::frame_policy::SkipDecision;
#[cfg(feature = "wgpu")]
use super::gpu_device::GpuRenderDevice;
use super::input_publication::InputScreenBranchRequest;
use super::input_publication::{
    InputPublicationConsumer, InputPublicationDemand, InputPublicationDemandHandle,
    InputPublicationDemandRegistration, InputPublicationReader, OwnedInputPublicationDemand,
};
use super::led_transition::LedTransition;
use super::producer_queue::ProducerQueue;
#[cfg(feature = "wgpu")]
use super::render_zones::ZoneContentRevision;
use super::render_zones::{
    PreparedZoneReconcile, RenderSceneContext, ZoneFrameInputs, ZoneResult, ZoneRuntime,
};
use super::scene_dependency::SceneDependencyKey;
use super::scene_snapshot::{EffectDemand, FrameSceneSnapshot, SceneSnapshotCache};
use super::scene_state::RenderSceneState;
use super::screen_canvas::ScreenZonesSnapshot;
#[cfg(feature = "wgpu")]
use super::screen_fade::ScreenFadeStep;
#[cfg(feature = "wgpu")]
use super::screen_parity_diagnostics::ScreenParityDiagnosticMailbox;
#[cfg(feature = "wgpu")]
use super::sparkleflinger::PendingDisplayFinalization;
use super::sparkleflinger::{
    PendingZoneSampling, ScenePreviewLanes, SparkleFlinger, SparkleFlingerCanvasPreparation,
    SparkleFlingerSamplingPreparation,
};
use super::zone_brightness::SceneZoneBrightnessCache;
use super::{RenderThreadState, micros_u32};
use crate::interaction_routing::{
    InteractionRoutingControl, selected_host_statuses, selected_input_availability,
};
use crate::scene_transactions::{LayoutActivationControl, LayoutTransactionRejection};
use crate::startup::{StartupProgress, startup_step};

const AUDIO_LEVEL_EVENT_INTERVAL_MS: u64 = 100;
const BACKGROUND_INPUT_HZ: u32 = 1;
const AUTHORITATIVE_INPUT_CONSUMER: ConsumerIncarnation = ConsumerIncarnation::new(1);

/// Strictly increasing delivery order for input events across all frames.
fn next_input_event_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

pub(crate) struct FrameInputs {
    pub(crate) audio: AudioData,
    pub(crate) audio_was_published: bool,
    pub(crate) interaction: hypercolor_core::input::InteractionData,
    pub(crate) screen_publication: Option<Arc<ScreenBranchPublication>>,
    /// Whether there is no publication yet and a source that can still
    /// deliver one.
    pub(crate) screen_starting: bool,
    pub(crate) screen_zones: Option<ScreenZonesSnapshot>,
    pub(crate) screen_delivery_state: Option<ScreenBranchDeliveryState>,
    pub(crate) screen_invalidation_epoch: u64,
    pub(crate) screen_compositor_epoch: u64,
    pub(crate) screen_descriptor: Option<ResolvedScreenPublicationDescriptor>,
    pub(crate) sensors: Arc<SystemSnapshot>,
    pub(crate) input_availability: InputSourceAvailability,
    empty_sensors: Arc<SystemSnapshot>,
    /// Latest media snapshot, carried across frames — the source only emits
    /// on change.
    pub(crate) media: Option<Arc<hypercolor_types::media::MediaState>>,
    /// Latest net snapshot, carried across frames between 1 Hz refreshes.
    pub(crate) net: Option<Arc<hypercolor_types::net::NetStats>>,
    /// Lighting state assembled per frame by the executor before composing.
    pub(crate) lighting: Option<Arc<hypercolor_types::lighting::LightingState>>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameTick {
    pub(crate) frame_interval_us: u32,
    pub(crate) frame_interval: Duration,
    pub(crate) delta_secs: f32,
}

#[derive(Debug)]
pub(crate) struct FrameClockState {
    last_tick: Instant,
    /// The time every frame takes as the effects and the transitions see it,
    /// for a test that compares two runs frame by frame.
    #[cfg(test)]
    pub(crate) step_for_test: Option<Duration>,
}

impl Default for FrameClockState {
    fn default() -> Self {
        Self {
            last_tick: Instant::now(),
            #[cfg(test)]
            step_for_test: None,
        }
    }
}

impl FrameClockState {
    pub(crate) fn rebase(&mut self, frame_start: Instant) {
        self.last_tick = frame_start;
    }

    pub(crate) fn advance(&mut self, frame_start: Instant) -> FrameTick {
        let frame_interval = frame_start.saturating_duration_since(self.last_tick);
        #[cfg(test)]
        let frame_interval = self.step_for_test.unwrap_or(frame_interval);
        self.last_tick = frame_start;
        FrameTick {
            frame_interval_us: micros_u32(frame_interval),
            frame_interval,
            delta_secs: frame_interval.as_secs_f32(),
        }
    }
}

pub(crate) struct InputReuseState {
    cached_inputs: FrameInputs,
    routes: InputRouteCache,
}

impl InputReuseState {
    fn with_routing(
        reader: InputPublicationReader,
        interaction_routing: InteractionRoutingControl,
    ) -> Self {
        Self {
            cached_inputs: FrameInputs::silence(),
            routes: InputRouteCache::new(reader, interaction_routing),
        }
    }

    pub(crate) fn observe_screen_plan(
        &mut self,
        state: &RenderThreadState,
        screen_target: Option<&ScreenNativeExecutionTarget>,
    ) -> ScreenPlanGeneration {
        let screen_extent = PixelExtent::new(state.canvas_dims.width(), state.canvas_dims.height())
            .expect("render canvas dimensions are non-empty");
        let (generation, publication, delivery_state) =
            self.routes.read_screen(screen_target, screen_extent);
        self.cached_inputs.screen_starting =
            publication.is_none() && self.routes.screen_can_deliver();
        self.cached_inputs.screen_publication = publication;
        self.cached_inputs.screen_zones = self.routes.read_screen_zones();
        self.cached_inputs.screen_invalidation_epoch =
            delivery_state.map_or(0, ScreenBranchDeliveryState::invalidation_epoch);
        self.cached_inputs.screen_delivery_state = delivery_state;
        self.cached_inputs.screen_descriptor = self.routes.screen_descriptor().cloned();
        generation
    }

    pub(crate) fn inputs_for_frame<'a>(
        &'a mut self,
        state: &RenderThreadState,
        skip_decision: SkipDecision,
        _delta_secs: f32,
    ) -> &'a mut FrameInputs {
        if matches!(skip_decision, SkipDecision::None) {
            self.routes.read_into(state, &mut self.cached_inputs);
        } else {
            self.cached_inputs.audio.beat_detected = false;
            self.cached_inputs.audio.onset_detected = false;
            self.cached_inputs.clear_transient_interaction();
            self.cached_inputs.input_availability = self.routes.refresh_interaction_availability();
        }

        &mut self.cached_inputs
    }
}

/// Whether a source is set up and nothing keeps it from delivering: it is on,
/// allowed, and has not failed. One that has yet to start still can.
fn source_can_deliver(source: &SourceStatusAvailability) -> bool {
    !source.retired
        && source.configured
        && source.consented
        && !matches!(source.state, SourceState::Unavailable | SourceState::Failed)
}

#[derive(Clone)]
struct CachedInputRoute {
    slot: InputSourceSlot,
}

struct InputRouteCache {
    reader: InputPublicationReader,
    interaction_routing: InteractionRoutingControl,
    graph_generation: Option<u64>,
    routes: Vec<CachedInputRoute>,
    audio_routes: Vec<usize>,
    media_routes: Vec<usize>,
    network_routes: Vec<usize>,
    sensor_routes: Vec<usize>,
    interaction_catalog: InteractionRouteCatalog,
    interaction_router: InteractionRouter,
    routed_interaction: RoutedInteraction,
    screen_publication_route: Option<ScreenPublicationRoute>,
    screen_zones_route: Option<ScreenZonesRoute>,
    last_screen_observation: Option<(bool, bool, bool)>,
}

struct ScreenPublicationRoute {
    plan_generation: ScreenPlanGeneration,
    target_id: Option<ScreenNativeExecutionTargetId>,
    extent: PixelExtent,
    lease: Option<ScreenBranchLease>,
}

struct ScreenZonesRoute {
    plan_generation: ScreenPlanGeneration,
    lease: Option<ScreenBranchLease>,
}

#[cfg(test)]
impl Default for InputRouteCache {
    fn default() -> Self {
        Self::new(
            InputPublicationReader::empty(),
            InteractionRoutingControl::default(),
        )
    }
}

impl InputRouteCache {
    fn new(reader: InputPublicationReader, interaction_routing: InteractionRoutingControl) -> Self {
        Self {
            reader,
            interaction_routing,
            graph_generation: None,
            routes: Vec::new(),
            audio_routes: Vec::new(),
            media_routes: Vec::new(),
            network_routes: Vec::new(),
            sensor_routes: Vec::new(),
            interaction_catalog: InteractionRouteCatalog::default(),
            interaction_router: InteractionRouter::default(),
            routed_interaction: RoutedInteraction::new(AUTHORITATIVE_INPUT_CONSUMER),
            screen_publication_route: None,
            screen_zones_route: None,
            last_screen_observation: None,
        }
    }

    fn read_into(&mut self, state: &RenderThreadState, inputs: &mut FrameInputs) {
        let graph = self.reader.graph_snapshot();
        let graph_changed = self.graph_generation != Some(graph.generation());
        if graph_changed {
            self.rebuild_routes(&graph);
        }
        let browser_registry = self.interaction_routing.browser_registry_snapshot();
        let device_registry = self.interaction_routing.device_registry_snapshot();
        self.interaction_catalog.refresh(
            &graph,
            &browser_registry,
            &device_registry,
            Instant::now(),
        );

        inputs.prepare_for_sample(None);
        self.route_latest_into(&graph, inputs);
        self.route_interaction_into(&state.event_bus, inputs);
    }

    fn read_screen(
        &mut self,
        target: Option<&ScreenNativeExecutionTarget>,
        extent: PixelExtent,
    ) -> (
        ScreenPlanGeneration,
        Option<Arc<ScreenBranchPublication>>,
        Option<ScreenBranchDeliveryState>,
    ) {
        let target_id = target.map(ScreenNativeExecutionTarget::id);
        let (plan_generation, observed_lease) = self.reader.screen_observation(target, extent);
        let route_is_current = self.screen_publication_route.as_ref().is_some_and(|route| {
            route.plan_generation == plan_generation
                && route.target_id == target_id
                && route.extent == extent
        });
        if !route_is_current {
            self.screen_publication_route = Some(ScreenPublicationRoute {
                plan_generation,
                target_id,
                extent,
                lease: observed_lease,
            });
        }
        let observation = self
            .screen_publication_route
            .as_ref()
            .and_then(|route| route.lease.as_ref())
            .map(|lease| lease.observe(Instant::now()));
        let (publication, delivery_state) = observation.unzip();
        let publication = publication.flatten();
        // Transition-only log: silent gaps between a healthy hub and a
        // black compositor have cost hours; state changes here name the
        // broken link (no lease = plan/observation mismatch, lease
        // without publication = starved or stale deliveries).
        let observed = (
            target_id.is_some(),
            self.screen_publication_route
                .as_ref()
                .is_some_and(|route| route.lease.is_some()),
            publication.is_some(),
        );
        if self.last_screen_observation != Some(observed) {
            self.last_screen_observation = Some(observed);
            tracing::debug!(
                target = observed.0,
                lease = observed.1,
                publication = observed.2,
                "screen publication observation changed"
            );
        }
        (plan_generation, publication, delivery_state)
    }

    fn screen_can_deliver(&self) -> bool {
        let now = Instant::now();
        self.reader
            .graph_snapshot()
            .slots()
            .iter()
            .filter(|slot| slot.kind() == SourceKind::Screen)
            .any(|slot| source_can_deliver(&slot.status().availability_at(now)))
    }

    /// Observe the exact zones branch leased for the WebSocket zones relay.
    ///
    /// The lease is re-resolved only when the committed plan generation
    /// moves, so steady-state frames pay one atomic authority load.
    fn read_screen_zones(&mut self) -> Option<ScreenZonesSnapshot> {
        let (plan_generation, observed_lease) = self.reader.screen_zones_observation();
        let route_is_current = self
            .screen_zones_route
            .as_ref()
            .is_some_and(|route| route.plan_generation == plan_generation);
        if !route_is_current {
            self.screen_zones_route = Some(ScreenZonesRoute {
                plan_generation,
                lease: observed_lease,
            });
        }
        let lease = self.screen_zones_route.as_ref()?.lease.as_ref()?;
        let publication = lease.read()?;
        Some(ScreenZonesSnapshot {
            publication,
            source_extent: lease.descriptor().source_extent(),
        })
    }

    fn screen_descriptor(&self) -> Option<&ResolvedScreenPublicationDescriptor> {
        self.screen_publication_route
            .as_ref()
            .and_then(|route| route.lease.as_ref())
            .map(ScreenBranchLease::descriptor)
    }

    fn route_interaction_into(&mut self, event_bus: &HypercolorBus, inputs: &mut FrameInputs) {
        let routing = self.interaction_routing.snapshot();
        self.interaction_catalog.resolve_into(
            &mut self.interaction_router,
            AUTHORITATIVE_INPUT_CONSUMER,
            routing.daemon_request(),
            routing.config_generation,
            hypercolor_core::input::input_mono_ms(),
            &mut self.routed_interaction,
        );
        std::mem::swap(
            &mut inputs.interaction,
            &mut self.routed_interaction.interaction,
        );
        inputs.input_availability = selected_input_availability(
            selected_host_statuses(&self.routed_interaction.diagnostics.selected),
            Instant::now(),
        );
        for event in &mut inputs.interaction.batch.events {
            event.seq = next_input_event_seq();
            event_bus.publish(HypercolorEvent::InputEventReceived {
                event: event.clone(),
            });
        }
    }

    fn refresh_interaction_availability(&mut self) -> InputSourceAvailability {
        let graph = self.reader.graph_snapshot();
        if self.graph_generation != Some(graph.generation()) {
            self.rebuild_routes(&graph);
        }
        let browser = self.interaction_routing.browser_registry_snapshot();
        let device = self.interaction_routing.device_registry_snapshot();
        let now = Instant::now();
        self.interaction_catalog
            .refresh(&graph, &browser, &device, now);
        self.interaction_availability(now)
    }

    fn interaction_availability(&self, now: Instant) -> InputSourceAvailability {
        selected_input_availability(
            selected_host_statuses(&self.routed_interaction.diagnostics.selected),
            now,
        )
    }

    fn route_latest_into(&mut self, graph: &InputGraphSnapshot, inputs: &mut FrameInputs) {
        // Last published audio route wins. Only that route may advance
        // the pulse history, even if another source is publishing silence.
        for &route_index in self.audio_routes.iter().rev() {
            if let Some(sample) = self.routes[route_index].slot.latest()
                && let InputData::Audio(snapshot) = sample.as_ref()
            {
                inputs.latch_audio(snapshot);
                break;
            }
        }
        if !inputs.audio_was_published {
            inputs.clear_audio();
        }
        for &route_index in &self.media_routes {
            if let Some(sample) = self.routes[route_index].slot.latest()
                && let InputData::Media(snapshot) = sample.as_ref()
            {
                inputs.media = Some(Arc::clone(snapshot));
            }
        }
        for &route_index in &self.network_routes {
            if let Some(sample) = self.routes[route_index].slot.latest()
                && let InputData::Net(snapshot) = sample.as_ref()
            {
                inputs.net = Some(Arc::clone(snapshot));
            }
        }
        if !self.sensor_routes.is_empty()
            && let Some(sample) = graph.latest_data_source(DataSourceKind::Sensors)
            && let InputData::Sensors(snapshot) = sample.as_ref()
        {
            inputs.sensors = Arc::clone(snapshot);
        }
    }

    fn rebuild_routes(&mut self, graph: &InputGraphSnapshot) {
        self.routes.clear();
        self.routes
            .reserve(graph.slots().len().saturating_sub(self.routes.capacity()));
        self.clear_typed_routes();
        for slot in graph.slots() {
            let route_index = self.routes.len();
            self.routes.push(CachedInputRoute { slot: slot.clone() });
            match slot.kind() {
                SourceKind::Audio => self.audio_routes.push(route_index),
                SourceKind::Screen | SourceKind::Interaction => {}
                SourceKind::Media => self.media_routes.push(route_index),
                SourceKind::Network => self.network_routes.push(route_index),
                SourceKind::Sensors => self.sensor_routes.push(route_index),
            }
        }
        self.graph_generation = Some(graph.generation());
    }

    fn clear_typed_routes(&mut self) {
        self.audio_routes.clear();
        self.media_routes.clear();
        self.network_routes.clear();
        self.sensor_routes.clear();
    }
}

fn reset_audio_vector(values: &mut Vec<f32>, len: usize) {
    values.resize(len, 0.0);
    values.fill(0.0);
}

impl FrameInputs {
    fn latch_audio(&mut self, snapshot: &AudioData) {
        // A 10 ms analysis window can fall between two render frames.
        // The pulse only rises on a hit, so its first visible rise retains
        // that edge even when the latest snapshot already shows the decay.
        let beat = snapshot.beat_pulse > self.audio.beat_pulse;
        let onset = snapshot.onset_pulse > self.audio.onset_pulse;
        self.audio.clone_from(snapshot);
        if snapshot.beat_pulse > 0.0 {
            self.audio.beat_detected = beat;
        }
        if snapshot.onset_pulse > 0.0 {
            self.audio.onset_detected = onset;
        }
        self.audio_was_published = true;
    }

    fn clear_audio(&mut self) {
        reset_audio_vector(&mut self.audio.spectrum, SPECTRUM_BINS);
        reset_audio_vector(&mut self.audio.mel_bands, MEL_BANDS);
        reset_audio_vector(&mut self.audio.chromagram, CHROMA_BINS);
        self.audio.beat_detected = false;
        self.audio.beat_confidence = 0.0;
        self.audio.beat_phase = 0.0;
        self.audio.beat_pulse = 0.0;
        self.audio.bpm = 0.0;
        self.audio.rms_level = 0.0;
        self.audio.peak_level = 0.0;
        self.audio.spectral_centroid = 0.0;
        self.audio.spectral_flux = 0.0;
        self.audio.onset_detected = false;
        self.audio.onset_pulse = 0.0;
    }

    fn prepare_for_sample(&mut self, sensors: Option<Arc<SystemSnapshot>>) {
        self.audio_was_published = false;
        self.interaction.keyboard.pressed_keys.clear();
        self.interaction.keyboard.recent_keys.clear();
        self.interaction.mouse.x = 0;
        self.interaction.mouse.y = 0;
        self.interaction.mouse.buttons.clear();
        self.interaction.mouse.down = false;
        self.interaction.mouse.norm_x = 0.0;
        self.interaction.mouse.norm_y = 0.0;
        self.interaction.mouse.mode = PointerMode::None;
        self.interaction.mouse.injected = false;
        self.clear_transient_interaction();
        self.sensors = sensors.unwrap_or_else(|| Arc::clone(&self.empty_sensors));
        self.media = None;
        self.net = None;
        self.lighting = None;
    }

    fn clear_transient_interaction(&mut self) {
        self.interaction.batch.events.clear();
        self.interaction.batch.scroll = hypercolor_core::input::ScrollAggregate::default();
        self.interaction.batch.motion = MotionAggregate::default();
        self.interaction.batch.window_secs = 0.0;
        self.interaction.batch.dropped_events = 0;
    }

    pub(crate) fn silence() -> Self {
        let empty_sensors = Arc::new(SystemSnapshot::empty());
        Self {
            audio: AudioData::silence(),
            audio_was_published: false,
            interaction: InteractionData::default(),
            screen_publication: None,
            screen_starting: false,
            screen_zones: None,
            screen_delivery_state: None,
            screen_invalidation_epoch: 0,
            screen_compositor_epoch: 0,
            screen_descriptor: None,
            sensors: Arc::clone(&empty_sensors),
            input_availability: InputSourceAvailability::default(),
            empty_sensors,
            media: None,
            net: None,
            lighting: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StaticSurfaceKey {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) color: [u8; 3],
}

#[derive(Clone)]
pub(crate) struct CachedStaticSurface {
    pub(crate) key: StaticSurfaceKey,
    pub(crate) surface: PublishedSurface,
}

pub(crate) struct OutputArtifactsState {
    static_surface_cache: Vec<CachedStaticSurface>,
    recycled_frame: FrameData,
    pub(crate) unassigned_output_cache: UnassignedOutputCache,
    pub(crate) scene_zone_brightness: SceneZoneBrightnessCache,
}

impl Default for OutputArtifactsState {
    fn default() -> Self {
        Self {
            static_surface_cache: Vec::new(),
            recycled_frame: FrameData::empty(),
            unassigned_output_cache: UnassignedOutputCache::default(),
            scene_zone_brightness: SceneZoneBrightnessCache::default(),
        }
    }
}

impl OutputArtifactsState {
    pub(crate) fn static_surface(
        &mut self,
        width: u32,
        height: u32,
        color: [u8; 3],
    ) -> PublishedSurface {
        let key = StaticSurfaceKey {
            width,
            height,
            color,
        };

        if let Some(cached) = self
            .static_surface_cache
            .iter()
            .find(|cached| cached.key == key)
        {
            return cached.surface.clone();
        }

        let mut canvas = Canvas::new(width, height);
        if color != [0, 0, 0] {
            canvas.fill(Rgba::new(color[0], color[1], color[2], 255));
        }

        let surface = PublishedSurface::from_owned_canvas(canvas, 0, 0);
        self.static_surface_cache.push(CachedStaticSurface {
            key,
            surface: surface.clone(),
        });
        surface
    }

    fn prepare_static_surfaces(
        width: u32,
        height: u32,
        colors: &[[u8; 3]],
    ) -> Result<Vec<CachedStaticSurface>, SurfaceResourceError> {
        let mut prepared = Vec::with_capacity(colors.len());
        for color in colors.iter().copied() {
            let key = StaticSurfaceKey {
                width,
                height,
                color,
            };
            if prepared
                .iter()
                .any(|cached: &CachedStaticSurface| cached.key == key)
            {
                continue;
            }
            let mut canvas = Canvas::try_new(width, height)?;
            if color != [0, 0, 0] {
                canvas.fill(Rgba::new(color[0], color[1], color[2], 255));
            }
            prepared.push(CachedStaticSurface {
                key,
                surface: PublishedSurface::from_owned_canvas(canvas, 0, 0),
            });
        }
        Ok(prepared)
    }

    pub(crate) fn reset_for_canvas_resize(&mut self, static_surfaces: Vec<CachedStaticSurface>) {
        self.static_surface_cache = static_surfaces;
        self.unassigned_output_cache.clear();
    }

    pub(crate) fn clear_zones(&mut self) {
        self.recycled_frame.zones.clear();
    }

    pub(crate) fn zones(&self) -> &[ZoneColors] {
        &self.recycled_frame.zones
    }

    pub(crate) fn zones_mut(&mut self) -> &mut Vec<ZoneColors> {
        &mut self.recycled_frame.zones
    }

    pub(crate) fn frame_mut(&mut self) -> &mut FrameData {
        &mut self.recycled_frame
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnassignedOutputCacheKey {
    layout_ptr: usize,
    mapping_generation: u64,
}

impl UnassignedOutputCacheKey {
    #[expect(
        clippy::as_conversions,
        reason = "Arc pointer identity is the cheapest stable key for the active layout"
    )]
    pub(crate) fn new(layout: &Arc<SpatialLayout>, mapping_generation: u64) -> Self {
        Self {
            layout_ptr: Arc::as_ptr(layout) as usize,
            mapping_generation,
        }
    }
}

#[derive(Clone)]
pub(crate) struct CachedUnassignedOutput {
    pub(crate) source_layout: Arc<SpatialLayout>,
    pub(crate) merged_layout: Arc<SpatialLayout>,
    pub(crate) zones: Arc<[Output]>,
    pub(crate) black_zones: Arc<[ZoneColors]>,
}

pub(crate) struct CachedUnassignedOutputEntry {
    key: UnassignedOutputCacheKey,
    value: CachedUnassignedOutput,
}

#[derive(Default)]
pub(crate) struct UnassignedOutputCache {
    entry: Option<CachedUnassignedOutputEntry>,
    fallback_spatial_engine: Option<CachedFallbackSpatialEngine>,
    /// The fallback plan the next LED dispatch samples beside the scene,
    /// registered while the fallback zone's frame is a GPU texture.
    #[cfg(feature = "wgpu")]
    gpu_fallback: Option<GpuFallbackSampling>,
    /// The last fallback colors a GPU dispatch returned, and their zone.
    #[cfg(feature = "wgpu")]
    gpu_fallback_colors: Option<(ZoneId, Vec<ZoneColors>)>,
}

/// Unassigned outputs sampled from a GPU-backed fallback zone's texture in
/// the frame's own LED dispatch, so their colors join its readback instead
/// of materializing the zone on the CPU (Spec 86 §4.3).
#[cfg(feature = "wgpu")]
#[derive(Clone)]
pub(crate) struct GpuFallbackSampling {
    pub(crate) zone_id: ZoneId,
    /// The unassigned outputs laid out over the zone's texture extent.
    pub(crate) engine: SpatialEngine,
}

struct CachedFallbackSpatialEngine {
    unassigned_zones: Arc<[Output]>,
    engine: SpatialEngine,
}

impl UnassignedOutputCache {
    pub(crate) fn get(&self, key: UnassignedOutputCacheKey) -> Option<CachedUnassignedOutput> {
        self.entry
            .as_ref()
            .filter(|entry| entry.key == key)
            .map(|entry| entry.value.clone())
    }

    pub(crate) fn store(
        &mut self,
        key: UnassignedOutputCacheKey,
        value: CachedUnassignedOutput,
    ) -> CachedUnassignedOutput {
        // The fallback engine stays: its own cache compares sampling
        // inputs by value, so it survives a source layout that only
        // changed identity, and with it the plan identity GPU sampling keys on.
        self.entry = Some(CachedUnassignedOutputEntry {
            key,
            value: value.clone(),
        });
        value
    }

    pub(crate) fn clear(&mut self) {
        self.entry = None;
        self.fallback_spatial_engine = None;
        #[cfg(feature = "wgpu")]
        {
            self.gpu_fallback = None;
            self.gpu_fallback_colors = None;
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn gpu_fallback(&self) -> Option<&GpuFallbackSampling> {
        self.gpu_fallback.as_ref()
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn set_gpu_fallback(&mut self, fallback: Option<GpuFallbackSampling>) {
        self.gpu_fallback = fallback;
    }

    /// Keep the fallback colors a GPU dispatch returned for `zone_id`.
    #[cfg(feature = "wgpu")]
    pub(crate) fn store_gpu_fallback_colors(&mut self, zone_id: ZoneId, colors: Vec<ZoneColors>) {
        self.gpu_fallback_colors = Some((zone_id, colors));
    }

    /// The last GPU-sampled fallback colors for `zone_id`, when they have the
    /// shape of `expected` (the unassigned outputs in black).
    #[cfg(feature = "wgpu")]
    pub(crate) fn gpu_fallback_colors(
        &self,
        zone_id: ZoneId,
        expected: &[ZoneColors],
    ) -> Option<&[ZoneColors]> {
        let (sampled_zone, colors) = self.gpu_fallback_colors.as_ref()?;
        (*sampled_zone == zone_id
            && colors.len() == expected.len()
            && colors.iter().zip(expected).all(|(colors, expected)| {
                colors.zone_id == expected.zone_id && colors.colors.len() == expected.colors.len()
            }))
        .then_some(colors.as_slice())
    }

    pub(crate) fn fallback_spatial_engine(
        &self,
        zone_layout: &SpatialLayout,
        unassigned_zones: &Arc<[Output]>,
        width: u32,
        height: u32,
    ) -> Option<SpatialEngine> {
        let cached = self.fallback_spatial_engine.as_ref()?;
        let layout = cached.engine.layout();
        // Only sampling defaults, dimensions and the substituted outputs
        // affect the fallback plan. The authored outputs never participate.
        (layout.canvas_width == width
            && layout.canvas_height == height
            && layout.default_sampling_mode == zone_layout.default_sampling_mode
            && layout.default_edge_behavior == zone_layout.default_edge_behavior
            && (Arc::ptr_eq(&cached.unassigned_zones, unassigned_zones)
                || cached.unassigned_zones.as_ref() == unassigned_zones.as_ref()))
        .then(|| cached.engine.clone())
    }

    pub(crate) fn store_fallback_spatial_engine(
        &mut self,
        unassigned_zones: Arc<[Output]>,
        engine: SpatialEngine,
    ) {
        self.fallback_spatial_engine = Some(CachedFallbackSpatialEngine {
            unassigned_zones,
            engine,
        });
    }
}

pub(crate) enum PendingZoneSamplingStatus {
    Completed(PendingZoneSampling),
    Stale(PendingZoneSampling),
}

#[derive(Default)]
pub(crate) struct DeferredSamplingState {
    pending: Option<PendingZoneSampling>,
    retired: VecDeque<PendingZoneSampling>,
    scratch: Vec<ZoneColors>,
    /// The newest retired sample that finished, with its colors. A GPU slower
    /// than the frame cadence finishes every sample only after the next frame
    /// retired it, so the next frame publishes this one instead of dropping
    /// every result.
    finished_retired: Option<(PendingZoneSampling, Vec<ZoneColors>)>,
    retired_scratch: Vec<ZoneColors>,
}

impl DeferredSamplingState {
    pub(crate) fn scratch(&self) -> &[ZoneColors] {
        &self.scratch
    }

    pub(crate) fn scratch_mut(&mut self) -> &mut Vec<ZoneColors> {
        &mut self.scratch
    }

    pub(crate) fn clone_scratch_into(&self, target: &mut Vec<ZoneColors>) {
        target.clone_from(&self.scratch);
    }

    pub(crate) fn store_pending(&mut self, pending: PendingZoneSampling) {
        debug_assert!(
            self.pending.is_none(),
            "a pending sample still owns its slot"
        );
        self.pending = Some(pending);
    }

    pub(crate) fn take_pending_status(
        &mut self,
        sparkleflinger: &mut SparkleFlinger,
        error_message: &'static str,
    ) -> Option<PendingZoneSamplingStatus> {
        let mut pending = self.pending.take()?;
        match sparkleflinger.try_finish_pending_zone_sampling(&mut pending, &mut self.scratch) {
            Ok(true) => Some(PendingZoneSamplingStatus::Completed(pending)),
            Ok(false) => Some(PendingZoneSamplingStatus::Stale(pending)),
            Err(error) => {
                tracing::warn!(%error, "{error_message}");
                None
            }
        }
    }

    pub(crate) fn finish_retired(
        &mut self,
        sparkleflinger: &mut SparkleFlinger,
        error_message: &'static str,
    ) {
        let retired_count = self.retired.len();
        for _ in 0..retired_count {
            let Some(mut retired_sampling) = self.retired.pop_front() else {
                break;
            };
            match sparkleflinger
                .try_finish_pending_zone_sampling(&mut retired_sampling, &mut self.retired_scratch)
            {
                // Retired samples finish in dispatch order, so the last one
                // to finish is the newest.
                Ok(true) => {
                    let colors = match self.finished_retired.take() {
                        Some((_, mut colors)) => {
                            colors.clone_from(&self.retired_scratch);
                            colors
                        }
                        None => self.retired_scratch.clone(),
                    };
                    self.finished_retired = Some((retired_sampling, colors));
                }
                Ok(false) => {
                    self.retired.push_back(retired_sampling);
                }
                Err(error) => {
                    tracing::warn!(%error, "{error_message}");
                }
            }
        }
    }

    pub(crate) fn retire_or_return(
        &mut self,
        sparkleflinger: &mut SparkleFlinger,
        pending: PendingZoneSampling,
    ) -> Option<PendingZoneSampling> {
        self.finish_retired(
            sparkleflinger,
            "Retired GPU spatial sampling cleanup failed; dropping stale deferred sample result",
        );

        let retired_capacity = sparkleflinger.max_pending_zone_sampling().saturating_sub(1);
        if self.retired.len() >= retired_capacity {
            return Some(pending);
        }

        self.retired.push_back(pending);
        None
    }

    pub(crate) fn discard_backlog(&mut self, sparkleflinger: &mut SparkleFlinger) {
        self.finished_retired = None;
        if let Some(pending) = self.pending.take() {
            sparkleflinger.discard_pending_zone_sampling(pending);
        }
        while let Some(pending) = self.retired.pop_front() {
            sparkleflinger.discard_pending_zone_sampling(pending);
        }
    }

    pub(crate) fn clear_for_canvas_resize(&mut self, sparkleflinger: &mut SparkleFlinger) {
        self.discard_backlog(sparkleflinger);
        self.scratch.clear();
    }
}

/// The render interval a preview cadence assumes until the loop has
/// rendered two frames: the engine's default 60 fps.
const DEFAULT_RENDER_INTERVAL_US: u64 = 16_667;

/// Distance from a whole-frame ratio that preserves integer alignment.
const PREVIEW_STRIDE_SLACK: f64 = 0.1;

/// Render gaps the interval estimate keeps.
const RENDER_GAP_WINDOW: usize = 8;

/// A gap longer than this is a pause (idle, sleep, a stall), not the loop's
/// cadence, and stays out of the estimate.
const MAX_RENDER_GAP_US: u64 = 250_000;

/// Where a preview lane last published: the render frame count and the
/// render loop's elapsed time then.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LanePublication {
    frames: u64,
    elapsed_us: u64,
    next_elapsed_us: u64,
    ratio: f64,
    target_fps: Option<u32>,
}

/// Preview lanes publish on whole render frames. The frame loop reports
/// each rendered frame's elapsed time; the cadence counts frames and
/// estimates the loop's real frame interval from the mean of its recent
/// gaps, which can be longer than its tier's when frames overrun.
#[derive(Debug)]
#[allow(clippy::struct_field_names)]
pub(crate) struct PublicationCadenceState {
    pub(crate) last_audio_level_update_ms: Option<u64>,
    audio_publication_observed: bool,
    render_frames: u64,
    render_time_us: u64,
    previous_render_time_us: Option<u64>,
    render_gaps_us: VecDeque<u64>,
    latest_render_gap_us: Option<u64>,
    pub(crate) last_canvas_preview_publish: Option<LanePublication>,
    pub(crate) last_scene_canvas_publish: Option<LanePublication>,
    pub(crate) last_screen_canvas_preview_publish: Option<LanePublication>,
    pub(crate) screen_preview_plan: ScreenPlanGeneration,
    pub(crate) last_web_viewport_preview_publish: Option<LanePublication>,
    pub(crate) last_zone_preview_publish: Option<LanePublication>,
    canvas_readback: PreviewReadback,
    screen_canvas_readback: PreviewReadback,
    scene_previews_retired: bool,
    scene_live: bool,
}

/// Where a preview lane's GPU readbacks stand. A preview whose readback
/// outlives its frame counts from the frame that composed it, so a late
/// readback delays that picture without moving the ones after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PreviewReadback {
    /// A counted preview has not landed yet.
    in_flight: bool,
    /// The current frame holds a finished preview made for the lane, which
    /// publishes whether or not the cadence is due.
    landed: bool,
}

/// What became of the scene preview readbacks on one rendered frame.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ScenePreviewReadbacks {
    /// The lanes this frame started a readback for.
    pub(crate) started: ScenePreviewLanes,
    /// The lanes the preview that finished this frame was made for.
    pub(crate) landed: ScenePreviewLanes,
    /// The lanes with a readback the GPU has not finished.
    pub(crate) in_flight: ScenePreviewLanes,
}

/// A preview lane's subscribers and the fastest rate they ask for.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PreviewLaneDemand {
    pub(crate) total_receivers: usize,
    pub(crate) tracked_receivers: usize,
    pub(crate) max_fps: u32,
}

/// How one frame's readbacks move a preview lane's cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewCount {
    /// The cadence counts the preview this frame composed.
    Composed,
    /// A counted preview was lost, so the lane is owed another.
    Lost,
    Unchanged,
}

impl PreviewReadback {
    fn settle(&mut self, started: bool, landed: bool, in_flight: bool) -> PreviewCount {
        let lost = self.in_flight && !in_flight && !landed;
        *self = Self { in_flight, landed };
        if started && in_flight {
            PreviewCount::Composed
        } else if lost {
            PreviewCount::Lost
        } else {
            PreviewCount::Unchanged
        }
    }
}

impl Default for PublicationCadenceState {
    fn default() -> Self {
        Self {
            last_audio_level_update_ms: None,
            audio_publication_observed: false,
            render_frames: 0,
            render_time_us: 0,
            previous_render_time_us: None,
            render_gaps_us: VecDeque::with_capacity(RENDER_GAP_WINDOW),
            latest_render_gap_us: None,
            last_canvas_preview_publish: None,
            last_scene_canvas_publish: None,
            last_screen_canvas_preview_publish: None,
            screen_preview_plan: ScreenPlanGeneration::default(),
            last_web_viewport_preview_publish: None,
            last_zone_preview_publish: None,
            canvas_readback: PreviewReadback::default(),
            screen_canvas_readback: PreviewReadback::default(),
            scene_previews_retired: false,
            scene_live: false,
        }
    }
}

impl PublicationCadenceState {
    /// A pause can split a frame anywhere. Keep the measured rate, but
    /// exclude the partial interval and replace the static pause picture.
    pub(crate) fn resume_previews(&mut self) {
        self.previous_render_time_us = None;
        self.latest_render_gap_us = None;
        self.retire_scene_previews();
        self.make_scene_previews_due();
        self.last_web_viewport_preview_publish = None;
        self.last_zone_preview_publish = None;
    }

    /// Starts a rendered frame at `elapsed_us` of render-loop time. Its gap
    /// from the frame before joins the interval estimate unless it is a
    /// pause. A clock that ran backwards (a restarted loop) forgets the
    /// estimate and makes every lane due.
    pub(crate) fn begin_render_frame(&mut self, elapsed_us: u64) {
        match self
            .previous_render_time_us
            .map(|previous| elapsed_us.checked_sub(previous))
        {
            Some(None) => {
                self.resume_previews();
                self.render_gaps_us.clear();
            }
            Some(Some(gap)) if gap > 0 && gap <= MAX_RENDER_GAP_US => {
                if self.render_gaps_us.len() == RENDER_GAP_WINDOW {
                    self.render_gaps_us.pop_front();
                }
                self.render_gaps_us.push_back(gap);
                self.latest_render_gap_us = Some(gap);
            }
            Some(Some(_)) => self.latest_render_gap_us = None,
            None => {}
        }
        self.canvas_readback.landed = false;
        self.screen_canvas_readback.landed = false;
        self.previous_render_time_us = Some(elapsed_us);
        self.render_frames = self.render_frames.saturating_add(1);
        self.render_time_us = elapsed_us;
    }

    /// Average a full window so paired early/late frames cancel. Until the
    /// window fills, retain the startup median and whole-frame stride.
    fn render_interval_us(&self) -> u64 {
        if self.render_gaps_us.is_empty() {
            return DEFAULT_RENDER_INTERVAL_US;
        }
        if self.render_gaps_us.len() == RENDER_GAP_WINDOW {
            return self.render_gaps_us.iter().sum::<u64>() / RENDER_GAP_WINDOW as u64;
        }
        let mut gaps: Vec<u64> = self.render_gaps_us.iter().copied().collect();
        gaps.sort_unstable();
        gaps[gaps.len() / 2]
    }

    // Compare half-window spans, not individual gaps: paired timestamp jitter
    // cancels while a tier transition keeps the elapsed-time guard engaged.
    fn render_rate_stable(&self) -> bool {
        if self.render_gaps_us.len() < RENDER_GAP_WINDOW {
            return false;
        }
        let first = self
            .render_gaps_us
            .iter()
            .take(RENDER_GAP_WINDOW / 2)
            .sum::<u64>();
        let second = self
            .render_gaps_us
            .iter()
            .skip(RENDER_GAP_WINDOW / 2)
            .sum::<u64>();
        first.abs_diff(second) as f64 <= first.max(second) as f64 * (2.0 * PREVIEW_STRIDE_SLACK)
    }

    fn lane_due(
        &self,
        last: Option<LanePublication>,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        if total_receivers == 0 {
            return false;
        }
        let render_interval_us = self.render_interval_us();
        should_publish_preview_frame(
            PreviewClock {
                frames: self.render_frames,
                elapsed_us: self.render_time_us,
                render_interval_us,
                fractional_ready: self.render_gaps_us.len() == RENDER_GAP_WINDOW,
                rate_stable: self.render_rate_stable(),
                latest_gap_us: self
                    .latest_render_gap_us
                    .map_or(render_interval_us, |gap| gap.min(render_interval_us)),
            },
            last,
            preview_publish_fps_limit(total_receivers, tracked_receivers, tracked_max_fps),
        )
    }

    fn publication(
        &self,
        last: Option<LanePublication>,
        target_fps: Option<u32>,
    ) -> LanePublication {
        let ratio = preview_ratio(
            target_fps.unwrap_or(1),
            self.render_interval_us(),
            self.render_gaps_us.len() == RENDER_GAP_WINDOW,
        );
        let interval_us = 1_000_000 / u64::from(target_fps.unwrap_or(1).max(1));
        let next_elapsed_us = last
            .filter(|last| {
                target_fps.is_some()
                    && last.target_fps == target_fps
                    && ratio.fract() > 1e-9
                    && last.ratio.fract() > 1e-9
                    && self.render_rate_stable()
            })
            .map_or(self.render_time_us.saturating_add(interval_us), |last| {
                let next = last.next_elapsed_us.saturating_add(interval_us);
                if next > self.render_time_us {
                    next
                } else {
                    self.render_time_us.saturating_add(interval_us)
                }
            });
        LanePublication {
            frames: self.render_frames,
            elapsed_us: self.render_time_us,
            next_elapsed_us,
            ratio,
            target_fps,
        }
    }

    pub(crate) fn observe_audio_publication(&mut self, published: bool) {
        self.audio_publication_observed |= published;
    }

    pub(crate) const fn audio_publication_observed(&self) -> bool {
        self.audio_publication_observed
    }

    pub(crate) fn should_publish_audio_level(
        &self,
        elapsed_ms: u64,
        has_event_subscribers: bool,
    ) -> bool {
        has_event_subscribers
            && !self.last_audio_level_update_ms.is_some_and(|last_sent| {
                elapsed_ms.saturating_sub(last_sent) < AUDIO_LEVEL_EVENT_INTERVAL_MS
            })
    }

    pub(crate) fn record_audio_level_update(&mut self, elapsed_ms: u64) {
        self.last_audio_level_update_ms = Some(elapsed_ms);
    }

    pub(crate) fn canvas_preview_due(
        &self,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        self.lane_due(
            self.last_canvas_preview_publish,
            total_receivers,
            tracked_receivers,
            tracked_max_fps,
        )
    }

    pub(crate) fn record_canvas_publication(&mut self, total: usize, tracked: usize, max_fps: u32) {
        self.last_canvas_preview_publish = Some(self.publication(
            self.last_canvas_preview_publish,
            preview_publish_fps_limit(total, tracked, max_fps),
        ));
    }

    /// The lanes with a counted preview that has not landed. A frame that
    /// composes no preview leaves that readback alone, and one that composes
    /// a preview for another lane keeps to a size that serves both.
    pub(crate) const fn scene_previews_in_flight(&self) -> ScenePreviewLanes {
        ScenePreviewLanes {
            canvas: self.canvas_readback.in_flight,
            screen_canvas: self.screen_canvas_readback.in_flight,
        }
    }

    /// Stop waiting for the scene previews in flight, whose pictures a dark
    /// or static frame has replaced. The next rendered frame drops them.
    pub(crate) fn retire_scene_previews(&mut self) {
        self.canvas_readback = PreviewReadback::default();
        self.screen_canvas_readback = PreviewReadback::default();
        self.scene_previews_retired = true;
    }

    /// Whether scene previews were retired since the last call.
    pub(crate) fn take_scene_previews_retired(&mut self) -> bool {
        std::mem::take(&mut self.scene_previews_retired)
    }

    /// Note whether this frame renders an effect or a capture. `true` on the
    /// frame that stops.
    pub(crate) fn scene_went_dark(&mut self, live: bool) -> bool {
        std::mem::replace(&mut self.scene_live, live) && !live
    }

    /// Whether this frame publishes the `canvas` preview it holds: the
    /// cadence is due, or a preview counted on an earlier frame landed.
    pub(crate) fn canvas_preview_publishes(&self, demand: PreviewLaneDemand) -> bool {
        self.canvas_readback.landed
            || self.canvas_preview_due(
                demand.total_receivers,
                demand.tracked_receivers,
                demand.max_fps,
            )
    }

    /// [`Self::canvas_preview_publishes`] for the screen canvas lane.
    pub(crate) fn screen_canvas_preview_publishes(&self, demand: PreviewLaneDemand) -> bool {
        self.screen_canvas_readback.landed
            || self.screen_canvas_preview_due(
                demand.total_receivers,
                demand.tracked_receivers,
                demand.max_fps,
            )
    }

    /// Count the scene previews this frame composed whose readbacks outlive
    /// it, and make a lane whose readback was lost due again.
    pub(crate) fn settle_scene_previews(
        &mut self,
        frame: ScenePreviewReadbacks,
        canvas: PreviewLaneDemand,
        screen_canvas: PreviewLaneDemand,
    ) {
        match self.canvas_readback.settle(
            frame.started.canvas,
            frame.landed.canvas,
            frame.in_flight.canvas,
        ) {
            PreviewCount::Composed => self.record_canvas_publication(
                canvas.total_receivers,
                canvas.tracked_receivers,
                canvas.max_fps,
            ),
            PreviewCount::Lost => self.last_canvas_preview_publish = None,
            PreviewCount::Unchanged => {}
        }
        match self.screen_canvas_readback.settle(
            frame.started.screen_canvas,
            frame.landed.screen_canvas,
            frame.in_flight.screen_canvas,
        ) {
            PreviewCount::Composed => self.record_screen_canvas_publication(
                screen_canvas.total_receivers,
                screen_canvas.tracked_receivers,
                screen_canvas.max_fps,
            ),
            PreviewCount::Lost => self.last_screen_canvas_preview_publish = None,
            PreviewCount::Unchanged => {}
        }
    }

    pub(crate) fn scene_canvas_due(
        &self,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        self.lane_due(
            self.last_scene_canvas_publish,
            total_receivers,
            tracked_receivers,
            tracked_max_fps,
        )
    }

    pub(crate) fn record_scene_canvas_publication(
        &mut self,
        total: usize,
        tracked: usize,
        max_fps: u32,
    ) {
        self.last_scene_canvas_publish = Some(self.publication(
            self.last_scene_canvas_publish,
            preview_publish_fps_limit(total, tracked, max_fps),
        ));
    }

    /// Make every preview of the scene canvas due on the current frame,
    /// whatever their cadence. A lane nobody watches still publishes
    /// nothing.
    pub(crate) fn make_scene_previews_due(&mut self) {
        self.last_canvas_preview_publish = None;
        self.last_scene_canvas_publish = None;
        self.last_screen_canvas_preview_publish = None;
    }

    pub(crate) fn screen_canvas_preview_due(
        &self,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        self.lane_due(
            self.last_screen_canvas_preview_publish,
            total_receivers,
            tracked_receivers,
            tracked_max_fps,
        )
    }

    pub(crate) fn record_screen_canvas_publication(
        &mut self,
        total: usize,
        tracked: usize,
        max_fps: u32,
    ) {
        self.last_screen_canvas_preview_publish = Some(self.publication(
            self.last_screen_canvas_preview_publish,
            preview_publish_fps_limit(total, tracked, max_fps),
        ));
    }

    pub(crate) fn web_viewport_preview_due(
        &self,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        self.lane_due(
            self.last_web_viewport_preview_publish,
            total_receivers,
            tracked_receivers,
            tracked_max_fps,
        )
    }

    pub(crate) fn record_web_viewport_publication(
        &mut self,
        total: usize,
        tracked: usize,
        max_fps: u32,
    ) {
        self.last_web_viewport_preview_publish = Some(self.publication(
            self.last_web_viewport_preview_publish,
            preview_publish_fps_limit(total, tracked, max_fps),
        ));
    }

    pub(crate) fn zone_preview_due(
        &self,
        total_receivers: usize,
        tracked_receivers: usize,
        tracked_max_fps: u32,
    ) -> bool {
        self.lane_due(
            self.last_zone_preview_publish,
            total_receivers,
            tracked_receivers,
            tracked_max_fps,
        )
    }

    pub(crate) fn record_zone_preview_publication(
        &mut self,
        total: usize,
        tracked: usize,
        max_fps: u32,
    ) {
        self.last_zone_preview_publish = Some(self.publication(
            self.last_zone_preview_publish,
            preview_publish_fps_limit(total, tracked, max_fps),
        ));
    }
}

/// What decides which screens an idle frame hands a backdrop: the screens
/// display output drives, and the zones that place them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreenPlacementRevision {
    pub(crate) routes: u64,
    pub(crate) zones: u64,
}

#[derive(Debug, Default)]
pub(crate) struct ThrottleState {
    /// The screens the idle frame was published for. The loop publishes
    /// nothing while it idles, so a screen that connects, or that a scene
    /// edit places, after that frame would wait for a backdrop until
    /// something rendered again.
    idle_black_pushed_for: Option<ScreenPlacementRevision>,
    /// The screens the frame that took output off was published for. A
    /// screen that connects while output is off needs its dark lane too.
    sleep_black_pushed_for: Option<ScreenPlacementRevision>,
}

impl ThrottleState {
    pub(crate) fn reset_for_canvas_resize(&mut self) {
        self.idle_black_pushed_for = None;
        self.sleep_black_pushed_for = None;
    }

    pub(crate) fn note_effect_running(&mut self) {
        self.idle_black_pushed_for = None;
    }

    /// Whether the idle frame is out, and still covers `screens`.
    pub(crate) fn idle_black_pushed(&self, screens: ScreenPlacementRevision) -> bool {
        self.idle_black_pushed_for == Some(screens)
    }

    pub(crate) fn note_idle_frame_without_effect(&mut self, screens: ScreenPlacementRevision) {
        self.idle_black_pushed_for = Some(screens);
    }

    pub(crate) fn clear_sleep(&mut self) {
        self.sleep_black_pushed_for = None;
    }

    /// Whether the frame that took output off is out, and still covers
    /// `screens`.
    pub(crate) fn sleep_black_pushed(&self, screens: ScreenPlacementRevision) -> bool {
        self.sleep_black_pushed_for == Some(screens)
    }

    /// Whether the frame that took output off is out, for any screens.
    pub(crate) const fn sleep_frame_published(&self) -> bool {
        self.sleep_black_pushed_for.is_some()
    }

    pub(crate) fn note_sleep_frame_published(&mut self, screens: ScreenPlacementRevision) {
        self.sleep_black_pushed_for = Some(screens);
    }
}

#[derive(Debug, Default)]
pub(crate) struct OutputReuseState {
    pub(crate) last_key: Option<OutputReuseKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputReuseKey {
    pub(crate) output_brightness_bits: u32,
    pub(crate) device_output_brightness_generation: u64,
    pub(crate) routing_signature: u64,
    pub(crate) zone_shape_signature: u64,
    pub(crate) unassigned_behavior_generation: u64,
}

impl OutputReuseKey {
    pub(crate) const fn new(
        output_brightness_bits: u32,
        device_output_brightness_generation: u64,
        routing_signature: u64,
        zone_shape_signature: u64,
        unassigned_behavior_generation: u64,
    ) -> Self {
        Self {
            output_brightness_bits,
            device_output_brightness_generation,
            routing_signature,
            zone_shape_signature,
            unassigned_behavior_generation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFrameSource {
    RoutedReuse,
    PublishedFrame,
    CurrentFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputReuseDecision {
    key: OutputReuseKey,
    source: OutputFrameSource,
}

impl OutputReuseDecision {
    pub(crate) const fn source(self) -> OutputFrameSource {
        self.source
    }

    pub(crate) const fn key(self) -> OutputReuseKey {
        self.key
    }
}

impl OutputReuseState {
    pub(crate) fn matches(&self, key: OutputReuseKey) -> bool {
        self.last_key == Some(key)
    }

    pub(crate) fn decide_frame_source(
        &self,
        reuses_published_frame: bool,
        key: OutputReuseKey,
        routed_outputs_reusable: impl FnOnce() -> bool,
    ) -> OutputReuseDecision {
        let source = if reuses_published_frame && self.matches(key) && routed_outputs_reusable() {
            OutputFrameSource::RoutedReuse
        } else if reuses_published_frame {
            OutputFrameSource::PublishedFrame
        } else {
            OutputFrameSource::CurrentFrame
        };

        OutputReuseDecision { key, source }
    }

    pub(crate) fn record_decision(&mut self, decision: OutputReuseDecision) {
        self.record(decision.key);
    }

    fn record(&mut self, key: OutputReuseKey) {
        self.last_key = Some(key);
    }
}

fn preview_publish_fps_limit(
    total_receivers: usize,
    tracked_receivers: usize,
    tracked_max_fps: u32,
) -> Option<u32> {
    (total_receivers > 0 && total_receivers == tracked_receivers).then_some(tracked_max_fps.max(1))
}

/// The render loop as a preview lane sees it this frame.
#[derive(Debug, Clone, Copy)]
struct PreviewClock {
    frames: u64,
    elapsed_us: u64,
    render_interval_us: u64,
    fractional_ready: bool,
    rate_stable: bool,
    /// The gap before this frame, capped at the interval estimate.
    latest_gap_us: u64,
}

/// Frames per publication. Snap near-integer ratios so ordinary render jitter
/// cannot move a 60-to-30 fps lane away from every second source frame.
fn preview_ratio(target_fps: u32, render_interval_us: u64, fractional_ready: bool) -> f64 {
    let target_interval = 1_000_000 / u64::from(target_fps.max(1));
    let ratio = (target_interval as f64 / render_interval_us.max(1) as f64).max(1.0);
    if !fractional_ready {
        return (ratio - PREVIEW_STRIDE_SLACK - 1e-9).ceil().max(1.0);
    }
    let whole = ratio.round();
    if (ratio - whole).abs() <= PREVIEW_STRIDE_SLACK + 1e-9 {
        whole
    } else {
        ratio
    }
}

fn should_publish_preview_frame(
    clock: PreviewClock,
    last: Option<LanePublication>,
    target_fps: Option<u32>,
) -> bool {
    let Some(target_fps) = target_fps else {
        return true;
    };
    let Some(last) = last else {
        return true;
    };
    let Some(waited_us) = clock.elapsed_us.checked_sub(last.elapsed_us) else {
        return true;
    };
    let ratio = preview_ratio(target_fps, clock.render_interval_us, clock.fractional_ready);
    // Integer ratios stay locked to source frames despite timestamp jitter.
    // Fractional ratios carry a relative deadline across publications, so a
    // short gap compensates the preceding long gap instead of losing rate.
    let stable_fractional = ratio.fract() > 1e-9
        && last.target_fps == Some(target_fps)
        && (last.ratio - ratio).abs() <= PREVIEW_STRIDE_SLACK
        && clock.rate_stable;
    if stable_fractional {
        return clock
            .elapsed_us
            .saturating_add(clock.render_interval_us / 2)
            >= last.next_elapsed_us;
    }
    let frames = clock.frames.saturating_sub(last.frames) as f64;
    frames + 1e-9 >= ratio
        && waited_us.saturating_add(clock.latest_gap_us / 2)
            > 1_000_000 / u64::from(target_fps.max(1))
}

pub(crate) struct FrameLoopState {
    pub(crate) clock: FrameClockState,
    pub(crate) inputs: InputReuseState,
    pub(crate) throttle: ThrottleState,
    pub(crate) output_gate: super::output_gate::OutputGate,
    pub(crate) publication_cadence: PublicationCadenceState,
    pub(crate) output_reuse: OutputReuseState,
    pub(crate) lighting_feed: super::lighting_feed::LightingFeedState,
    pub(crate) input_demands: InputPublicationDemandHandle,
    pub(crate) authoritative_input_demand: OwnedInputPublicationDemand,
    pub(crate) screen_native_demand: ScreenNativeDemandState,
    _sensor_baseline_input_demand: InputPublicationDemandRegistration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScreenNativeUnavailable {
    MissingTarget(InputScreenBranchRequest),
}

/// Renderer-side view of a required native screen execution demand.
///
/// Stays `Inactive` whenever the screen source only prefers native
/// execution, because a missing target then falls back to CPU reduction
/// instead of waiting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScreenNativeDemandState {
    Inactive,
    Ready(ScreenNativeExecutionTargetId),
    Unavailable(ScreenNativeUnavailable),
}

impl ScreenNativeDemandState {
    const fn renderer_execution_state(&self) -> ScreenRendererExecutionState {
        match self {
            Self::Inactive => ScreenRendererExecutionState::Inactive,
            Self::Ready(target_id) => ScreenRendererExecutionState::NativeReady(*target_id),
            Self::Unavailable(ScreenNativeUnavailable::MissingTarget(_)) => {
                ScreenRendererExecutionState::NativeUnavailable(
                    ScreenNativeExecutionUnavailableReason::MissingTarget,
                )
            }
        }
    }
}

struct AuthoritativeInputDemand {
    demand: InputPublicationDemand,
    screen_native: ScreenNativeDemandState,
}

impl FrameLoopState {
    pub(crate) fn publish_input_demands(
        &mut self,
        effect_demand: EffectDemand,
        requested_hz: u32,
        screen_extent: PixelExtent,
        screen_target: Option<&ScreenNativeExecutionTarget>,
    ) {
        let authoritative = authoritative_input_demand(
            effect_demand,
            requested_hz,
            screen_extent,
            screen_target,
            self.input_demands.native_execution_policy(),
        );
        self.authoritative_input_demand
            .publish(authoritative.demand);
        self.screen_native_demand = authoritative.screen_native;
    }

    pub(crate) fn clear_input_demands(&mut self) {
        self.authoritative_input_demand.clear();
        self.screen_native_demand = ScreenNativeDemandState::Inactive;
    }

    /// Whether any consumer needs the render loop awake for frame-rate input.
    ///
    /// Background telemetry (media, network, sensors) is pumped at its own
    /// cadence independent of the frame loop, and the render thread itself
    /// keeps a 1 Hz sensor baseline registered, so only the frame-rate
    /// capture domains decide whether an idle scene may throttle.
    pub(crate) fn has_active_input_demand(&self) -> bool {
        [
            SourceKind::Audio,
            SourceKind::Screen,
            SourceKind::Interaction,
        ]
        .into_iter()
        .any(|source| self.input_demands.requested_hz(source) > 0)
    }

    pub(crate) fn has_screen_input_demand(&self) -> bool {
        self.input_demands.requested_hz(SourceKind::Screen) > 0
    }
}

fn authoritative_input_demand(
    effect_demand: EffectDemand,
    requested_hz: u32,
    screen_extent: PixelExtent,
    screen_target: Option<&ScreenNativeExecutionTarget>,
    policy: ScreenNativeExecutionPolicy,
) -> AuthoritativeInputDemand {
    let mut demand = InputPublicationDemand::default();
    let mut screen_native = ScreenNativeDemandState::Inactive;
    if effect_demand.audio_capture_active {
        demand = demand.with_source(SourceKind::Audio, requested_hz);
    }
    if effect_demand.screen_capture_active {
        match policy {
            ScreenNativeExecutionPolicy::Required => {
                if let Some(request) =
                    InputScreenBranchRequest::surface(requested_hz, screen_extent)
                {
                    if let Some(target) = screen_target {
                        let target_id = target.id();
                        demand =
                            demand.with_screen_branches([request.bind_native_required(target)]);
                        screen_native = ScreenNativeDemandState::Ready(target_id);
                    } else {
                        screen_native = ScreenNativeDemandState::Unavailable(
                            ScreenNativeUnavailable::MissingTarget(request),
                        );
                    }
                }
            }
            ScreenNativeExecutionPolicy::Preferred => {
                demand = demand.with_screen_executor(
                    requested_hz,
                    screen_extent,
                    screen_target.map_or(ScreenPublicationExecutorRequest::Cpu, |target| {
                        ScreenPublicationExecutorRequest::SourceNative(target.clone())
                    }),
                );
            }
        }
    }
    if effect_demand.interaction_capture_active {
        demand = demand.with_source(SourceKind::Interaction, requested_hz);
    }
    if effect_demand.media_input_active {
        demand = demand.with_source(SourceKind::Media, BACKGROUND_INPUT_HZ);
    }
    if effect_demand.network_input_active {
        demand = demand.with_source(SourceKind::Network, BACKGROUND_INPUT_HZ);
    }
    if effect_demand.sensor_input_active {
        demand = demand.with_source(SourceKind::Sensors, BACKGROUND_INPUT_HZ);
    }
    demand = demand
        .with_screen_renderer_target(screen_target, screen_extent)
        .with_screen_renderer_execution(screen_native.renderer_execution_state());
    AuthoritativeInputDemand {
        demand,
        screen_native,
    }
}

pub(crate) struct RenderCaches {
    pub(crate) screen_queue: ProducerQueue,
    pub(crate) composition_planner: CompositionPlanner,
    pub(crate) sparkleflinger: SparkleFlinger,
    #[cfg(feature = "wgpu")]
    pub(crate) screen_parity_mailbox: ScreenParityDiagnosticMailbox,
    #[cfg(feature = "wgpu")]
    pub(crate) display_sparkleflinger: SparkleFlinger,
    #[cfg(feature = "wgpu")]
    pub(crate) display_finalize_runtime: DisplayFinalizeRuntime,
    pub(crate) deferred_sampling: DeferredSamplingState,
    pub(crate) led_transition: LedTransition,
    pub(crate) render_zone_runtime: ZoneRuntime,
    pub(crate) output_artifacts: OutputArtifactsState,
    pub(crate) pending_layout_activation: Option<PreparedLayoutActivation>,
    effect_delta_clock: EffectDeltaClock,
}

pub(crate) struct PreparedCanvasResize {
    render_zone_runtime: super::render_zones::PreparedSceneResize,
    static_surfaces: Vec<CachedStaticSurface>,
    sparkleflinger_preparation: SparkleFlingerCanvasPreparation,
    sampling_preparation: SparkleFlingerSamplingPreparation,
    #[cfg(feature = "wgpu")]
    display_sparkleflinger_preparation: SparkleFlingerCanvasPreparation,
}

impl PreparedCanvasResize {
    #[cfg(feature = "wgpu")]
    pub(crate) const fn render_gpu_output_admitted(&self) -> bool {
        self.sparkleflinger_preparation.gpu_output_admitted()
    }

    pub(crate) const fn render_preparation(&self) -> &SparkleFlingerCanvasPreparation {
        &self.sparkleflinger_preparation
    }

    pub(crate) fn prepare_scene_cpu_backing(&mut self) -> Result<()> {
        self.render_zone_runtime.prepare_cpu_backing()?;
        Ok(())
    }
}

pub(crate) struct PreparedLayoutActivation {
    pub(crate) portable_snapshot:
        Option<Arc<crate::scene_transactions::portable::PortableRendererSnapshot>>,
    pub(crate) scene_fence: Option<Arc<crate::domain::scene_activation::LayoutSceneFence>>,
    pub(crate) spatial_engine: SpatialEngine,
    pub(crate) expected_layout: SpatialLayout,
    pub(crate) active_scene_id: Option<SceneId>,
    pub(crate) source_resolved_zones_revision: u64,
    pub(crate) publication_mode: crate::scene_transactions::LayoutPublicationMode,
    pub(crate) prepared_resize: Option<PreparedCanvasResize>,
    pub(crate) sampling_preparation: Option<SparkleFlingerSamplingPreparation>,
    pub(crate) prepared_zones: PreparedZoneReconcile,
    pub(crate) prepared_projected_scene:
        super::sparkleflinger::SparkleFlingerProjectedScenePreparation,
    pub(crate) activation: LayoutActivationControl,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Drop for RenderCaches {
    fn drop(&mut self) {
        if let Some(prepared) = self.pending_layout_activation.take() {
            prepared
                .activation
                .complete(Err(LayoutTransactionRejection::RendererStopped));
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct EffectDeltaClock {
    retained_delta: Duration,
}

impl EffectDeltaClock {
    fn record_retained_frame(&mut self, frame_delta: Duration) {
        self.retained_delta = self.retained_delta.saturating_add(frame_delta);
    }

    /// The time since effects last rendered. A change of scene does not
    /// forgive the frames skipped before it: an effect that runs on through
    /// the change would fall behind by them. One that starts with it is owed
    /// none of them.
    fn take_render_delta(&mut self, frame_delta: Duration) -> f32 {
        let retained_delta = std::mem::take(&mut self.retained_delta);
        retained_delta.saturating_add(frame_delta).as_secs_f32()
    }

    fn clear(&mut self) {
        self.retained_delta = Duration::ZERO;
    }
}

pub(crate) struct ComposeRuntime<'a> {
    pub(crate) screen_queue: &'a mut ProducerQueue,
    pub(crate) composition_planner: &'a mut CompositionPlanner,
    pub(crate) sparkleflinger: &'a mut SparkleFlinger,
    #[cfg(feature = "wgpu")]
    pub(crate) display_sparkleflinger: &'a mut SparkleFlinger,
    #[cfg(feature = "wgpu")]
    pub(crate) display_finalize_runtime: &'a mut DisplayFinalizeRuntime,
    pub(crate) render_zone_runtime: &'a mut ZoneRuntime,
    pub(crate) output_artifacts: &'a mut OutputArtifactsState,
    pub(crate) effect_delta_clock: &'a mut EffectDeltaClock,
}

#[cfg(feature = "wgpu")]
pub(crate) struct PendingDisplayFinalizeWork {
    pub(crate) dependency_key: SceneDependencyKey,
    pub(crate) display_target: DisplayFaceTarget,
    pub(crate) display_route: DisplayZoneOutputRoute,
    pub(crate) frame_format: DisplayFrameFormat,
    /// What the lane's zone showed when this finalization was dispatched,
    /// for a lane that shows a zone's frame alone.
    pub(crate) content: Option<ZoneContentRevision>,
    /// The step of its screen's fade this finalization draws, if any.
    pub(crate) fade: Option<ScreenFadeStep>,
    pub(crate) pending: PendingDisplayFinalization,
}

#[cfg(feature = "wgpu")]
impl PendingDisplayFinalizeWork {
    pub(crate) fn matches(
        &self,
        dependency_key: SceneDependencyKey,
        display_target: &DisplayFaceTarget,
        display_route: &DisplayZoneOutputRoute,
        frame_format: DisplayFrameFormat,
    ) -> bool {
        self.dependency_key == dependency_key
            && self.display_target == *display_target
            && self.display_route == *display_route
            && self.frame_format == frame_format
    }
}

#[cfg(feature = "wgpu")]
#[derive(Default)]
pub(crate) struct DisplayFinalizeRuntime {
    pending: HashMap<ZoneId, PendingDisplayFinalizeWork>,
    /// Finalize passes submitted to the GPU, each with its readback.
    #[cfg(test)]
    dispatches: u64,
}

#[cfg(feature = "wgpu")]
impl DisplayFinalizeRuntime {
    pub(crate) fn take(&mut self, zone_id: ZoneId) -> Option<PendingDisplayFinalizeWork> {
        self.pending.remove(&zone_id)
    }

    pub(crate) fn insert(&mut self, zone_id: ZoneId, work: PendingDisplayFinalizeWork) {
        self.pending.insert(zone_id, work);
    }

    pub(crate) fn drain(&mut self) -> impl Iterator<Item = PendingDisplayFinalizeWork> + '_ {
        self.pending.drain().map(|(_, pending)| pending)
    }

    /// Display zones whose finalization is still in flight.
    #[cfg(test)]
    pub(crate) fn pending_zone_count(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    pub(crate) fn note_dispatch(&mut self) {
        self.dispatches += 1;
    }

    #[cfg(test)]
    pub(crate) fn dispatch_count(&self) -> u64 {
        self.dispatches
    }

    pub(crate) fn take_inactive(
        &mut self,
        active_zone_ids: &[ZoneId],
    ) -> Vec<PendingDisplayFinalizeWork> {
        let inactive_zone_ids = self
            .pending
            .keys()
            .copied()
            .filter(|zone_id| !active_zone_ids.iter().any(|active| active == zone_id))
            .collect::<Vec<_>>();

        inactive_zone_ids
            .into_iter()
            .filter_map(|zone_id| self.pending.remove(&zone_id))
            .collect()
    }
}

impl ComposeRuntime<'_> {
    /// The scene renders no zones: release their resources and forget any
    /// effect error, which no longer describes a running effect. Display
    /// finalizations are left to the display lanes materialized next, which
    /// retire every lane but the screens' backdrops.
    pub(crate) fn clear_inactive_zones(&mut self) {
        self.render_zone_runtime.clear_inactive_zones();
        self.render_zone_runtime.forget_effect_error();
        self.effect_delta_clock.clear();
    }

    /// Give up what a frame that failed without a retained frame cannot
    /// use: display finalizations in flight, which no display frame of this
    /// black frame claims, and a retained scene from an earlier dependency,
    /// which must not resume once black is published.
    ///
    /// Zone resources admitted for `dependency_key` stay, so a render
    /// failure that persists retries the same scene with them instead of
    /// tearing them down and rebuilding them every frame, the way a failure
    /// covered by a retained frame already does. Resources still admitted
    /// for an earlier dependency belong to a scene this frame failed to
    /// replace, so they go, as they would for an idle scene; once released
    /// there is nothing left to release on the frames after.
    pub(crate) fn release_failed_frame_outputs(&mut self, dependency_key: SceneDependencyKey) {
        #[cfg(feature = "wgpu")]
        self.discard_display_finalizations_except(&[]);
        self.render_zone_runtime.release_retained_scene_frame();
        self.render_zone_runtime.forget_loading_zones();
        if self.render_zone_runtime.needs_reconcile(dependency_key) {
            self.render_zone_runtime.clear_inactive_zones();
        }
    }

    #[cfg(feature = "wgpu")]
    pub(crate) fn discard_display_finalizations_except(&mut self, active_zone_ids: &[ZoneId]) {
        for pending in self.display_finalize_runtime.take_inactive(active_zone_ids) {
            self.display_sparkleflinger
                .discard_pending_display_finalization(pending.pending);
        }
        self.display_sparkleflinger
            .retain_display_finalize_zones(active_zone_ids);
    }

    pub(crate) fn reuse_or_render_scene(
        &mut self,
        scene_snapshot: &FrameSceneSnapshot,
        dependency_key: SceneDependencyKey,
        registry: &EffectRegistry,
        skip_decision: SkipDecision,
        frame_delta: Duration,
        inputs: &FrameInputs,
    ) -> (Result<ZoneResult>, bool) {
        if skip_decision == SkipDecision::ReuseCanvas
            && let Some(retained) = self.render_zone_runtime.reuse_scene_with_pictures(
                dependency_key,
                scene_snapshot.scene_runtime.resolved_zones.as_ref(),
                self.sparkleflinger,
            )
        {
            self.effect_delta_clock.record_retained_frame(frame_delta);
            return (Ok(retained), true);
        }

        let delta_secs = self.effect_delta_clock.take_render_delta(frame_delta);

        if let Err(error) = self.render_zone_runtime.admit_reconcile(
            scene_snapshot.scene_runtime.resolved_zones.as_ref(),
            scene_snapshot.scene_runtime.active_scene_id,
            dependency_key,
            registry,
            &scene_snapshot.scene_runtime.active_display_zone_descriptors,
            Some(&scene_snapshot.spatial_engine),
            self.sparkleflinger,
        ) {
            return (Err(error), false);
        }

        let zones = self.output_artifacts.zones_mut();
        let context = RenderSceneContext {
            zones: scene_snapshot.scene_runtime.resolved_zones.as_ref(),
            active_scene_id: scene_snapshot.scene_runtime.active_scene_id,
            dependency_key,
            elapsed_ms: scene_snapshot.elapsed_ms,
            media_time: scene_snapshot.presentation_time,
            display_zone_target_fps: &scene_snapshot.scene_runtime.active_display_zone_target_fps,
            display_zone_descriptors: &scene_snapshot.scene_runtime.active_display_zone_descriptors,
            registry,
            authoritative_spatial_engine: Some(&scene_snapshot.spatial_engine),
            inputs: ZoneFrameInputs {
                delta_secs,
                audio: &inputs.audio,
                interaction: &inputs.interaction,
                input_availability: inputs.input_availability,
                screen: inputs.screen_publication.as_ref(),
                screen_starting: inputs.screen_starting,
                sensors: inputs.sensors.as_ref(),
                media: inputs.media.as_deref(),
                net: inputs.net.as_deref(),
                lighting: inputs.lighting.as_deref(),
            },
        };
        (
            self.render_zone_runtime.render_scene_after_skips(
                frame_delta.as_secs_f32(),
                context,
                self.sparkleflinger,
                zones,
            ),
            false,
        )
    }
}

pub(crate) struct SamplingRuntime<'a> {
    pub(crate) sparkleflinger: &'a mut SparkleFlinger,
    pub(crate) deferred_sampling: &'a mut DeferredSamplingState,
    pub(crate) led_transition: &'a mut LedTransition,
    pub(crate) output_artifacts: &'a mut OutputArtifactsState,
    pub(crate) render_zone_runtime: &'a ZoneRuntime,
}

#[derive(Default)]
pub(crate) struct PendingSamplingWork {
    pub(crate) completed: Option<PendingZoneSampling>,
    pub(crate) stale: Option<PendingZoneSampling>,
}

impl SamplingRuntime<'_> {
    pub(crate) fn take_pending_status(
        &mut self,
        error_message: &'static str,
    ) -> Option<PendingZoneSamplingStatus> {
        self.deferred_sampling
            .take_pending_status(self.sparkleflinger, error_message)
    }

    pub(crate) fn finish_retired(&mut self, error_message: &'static str) {
        self.deferred_sampling
            .finish_retired(self.sparkleflinger, error_message);
    }

    pub(crate) fn prepare_pending_work(
        &mut self,
        retired_error_message: &'static str,
        pending_error_message: &'static str,
    ) -> PendingSamplingWork {
        self.finish_retired(retired_error_message);

        let mut work = PendingSamplingWork::default();
        match self.take_pending_status(pending_error_message) {
            Some(PendingZoneSamplingStatus::Completed(deferred_sampling)) => {
                // The pending sample is the newest dispatch, so any finished
                // retired sample is older than what this frame publishes.
                self.deferred_sampling.finished_retired = None;
                work.completed = Some(deferred_sampling);
            }
            Some(PendingZoneSamplingStatus::Stale(deferred_sampling)) => {
                if let Some(finished) = self.take_finished_retired() {
                    // Publish the finished sample and keep the newer one in
                    // flight, retired, so it publishes once it finishes.
                    self.deferred_sampling.retired.push_back(deferred_sampling);
                    work.completed = Some(finished);
                } else {
                    work.stale = Some(deferred_sampling);
                }
            }
            None => work.completed = self.take_finished_retired(),
        }

        work
    }

    pub(crate) fn retire_or_return(
        &mut self,
        pending: PendingZoneSampling,
    ) -> Option<PendingZoneSampling> {
        self.deferred_sampling
            .retire_or_return(self.sparkleflinger, pending)
    }

    /// The newest finished retired sample, its colors moved into the scratch
    /// the resolver reads a completed sample from.
    fn take_finished_retired(&mut self) -> Option<PendingZoneSampling> {
        let (finished, colors) = self.deferred_sampling.finished_retired.take()?;
        self.deferred_sampling.scratch = colors;
        Some(finished)
    }

    pub(crate) fn discard_backlog(&mut self) {
        self.deferred_sampling.discard_backlog(self.sparkleflinger);
    }
}

pub(crate) struct PreviewRuntime<'a> {
    pub(super) sparkleflinger: &'a mut SparkleFlinger,
}

impl PreviewRuntime<'_> {
    pub(crate) fn advance_gpu_preview(&mut self, render_stage: &mut RenderStageStats) {
        if !needs_gpu_preview_advance(render_stage) {
            return;
        }

        if let Err(error) = self.sparkleflinger.submit_pending_preview_work() {
            warn!(
                %error,
                "GPU preview submit failed; continuing without an overlapped preview finalize"
            );
        }

        self.resolve_gpu_preview(
            render_stage,
            "GPU preview early finalize failed; continuing without an early preview surface",
        );
    }

    pub(crate) fn finalize_gpu_preview(&mut self, render_stage: &mut RenderStageStats) {
        self.resolve_gpu_preview(
            render_stage,
            "GPU preview finalize failed; continuing without a preview surface",
        );
    }

    fn resolve_gpu_preview(
        &mut self,
        render_stage: &mut RenderStageStats,
        error_message: &'static str,
    ) {
        if !needs_gpu_preview_advance(render_stage)
            || render_stage.composed_frame.preview_surface.is_some()
        {
            return;
        }

        match self.sparkleflinger.resolve_preview_surface() {
            Ok(Some(preview_surface)) => {
                render_stage.composed_frame.preview_surface = Some(preview_surface);
            }
            Ok(None) => {}
            Err(error) => {
                warn!(%error, "{error_message}");
            }
        }
    }
}

pub(crate) fn needs_gpu_preview_advance(render_stage: &RenderStageStats) -> bool {
    (render_stage.preview_requested || render_stage.awaits_earlier_preview)
        && render_stage.composed_frame.preview_surface.is_none()
        && matches!(
            render_stage.composed_frame.backend,
            crate::performance::CompositorBackendKind::Gpu
        )
}

pub(crate) struct SceneSnapshotState {
    pub(crate) snapshot_cache: SceneSnapshotCache,
    pub(crate) render_state: RenderSceneState,
}

impl SceneSnapshotState {
    pub(crate) fn new(
        initial_spatial_engine: SpatialEngine,
        screen_capture_configured: bool,
    ) -> Self {
        Self {
            snapshot_cache: SceneSnapshotCache::new(),
            render_state: RenderSceneState::new(initial_spatial_engine, screen_capture_configured),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RenderSurfaceSnapshot {
    pub(crate) canvas_receivers: u32,
    /// Monotonic counter from the render-zone runtime's scene surface pool:
    /// how many times a dequeue had to reuse a still-shared Published
    /// slot and allocate a fresh canvas. Only fires at the pool's cap.
    pub(crate) scene_pool_saturation_reallocs: u64,
    /// Same counter summed across per-zone direct-canvas pools.
    pub(crate) direct_pool_saturation_reallocs: u64,
    /// Current slot count above the scene surface pool's initial size. Grows
    /// once per high-water mark, then settles.
    pub(crate) scene_pool_grown_slots: u32,
    /// Same gauge summed across per-zone direct-canvas pools.
    pub(crate) direct_pool_grown_slots: u32,
    pub(crate) scene_pool_slot_count: u32,
    pub(crate) scene_pool_max_slots: u32,
    pub(crate) direct_pool_slot_count: u32,
    pub(crate) direct_pool_max_slots: u32,
    pub(crate) scene_pool_shared_published_slots: u32,
    pub(crate) scene_pool_max_ref_count: u32,
    pub(crate) direct_pool_shared_published_slots: u32,
    pub(crate) direct_pool_max_ref_count: u32,
    pub(crate) scene_pool_free_slots: u32,
    pub(crate) scene_pool_published_slots: u32,
    pub(crate) scene_pool_dequeued_slots: u32,
    pub(crate) direct_pool_free_slots: u32,
    pub(crate) direct_pool_published_slots: u32,
    pub(crate) direct_pool_dequeued_slots: u32,
    pub(crate) preview_pool_slot_count: u32,
    pub(crate) preview_pool_free_slots: u32,
    pub(crate) preview_pool_published_slots: u32,
    pub(crate) preview_pool_dequeued_slots: u32,
    pub(crate) compositor_pool_slot_count: u32,
    pub(crate) compositor_pool_free_slots: u32,
    pub(crate) compositor_pool_published_slots: u32,
    pub(crate) compositor_pool_dequeued_slots: u32,
}

impl RenderCaches {
    #[cfg(feature = "wgpu")]
    pub(crate) fn service_screen_parity(
        &mut self,
        render_device: &GpuRenderDevice,
        publication: Option<&Arc<ScreenBranchPublication>>,
        descriptor: Option<&ResolvedScreenPublicationDescriptor>,
        spatial_engine: &SpatialEngine,
    ) {
        self.screen_parity_mailbox.service(
            render_device,
            &mut self.sparkleflinger,
            publication,
            descriptor,
            spatial_engine,
        );
    }

    pub(crate) fn clear_inactive_zones(&mut self) {
        #[cfg(feature = "wgpu")]
        for pending in self.display_finalize_runtime.drain() {
            self.display_sparkleflinger
                .discard_pending_display_finalization(pending.pending);
        }
        #[cfg(feature = "wgpu")]
        self.display_sparkleflinger
            .retain_display_finalize_zones(&[]);
        self.render_zone_runtime.clear_inactive_zones();
        self.render_zone_runtime.forget_effect_error();
        self.effect_delta_clock.clear();
    }

    pub(crate) fn compose_runtime(&mut self) -> ComposeRuntime<'_> {
        ComposeRuntime {
            screen_queue: &mut self.screen_queue,
            composition_planner: &mut self.composition_planner,
            sparkleflinger: &mut self.sparkleflinger,
            #[cfg(feature = "wgpu")]
            display_sparkleflinger: &mut self.display_sparkleflinger,
            #[cfg(feature = "wgpu")]
            display_finalize_runtime: &mut self.display_finalize_runtime,
            render_zone_runtime: &mut self.render_zone_runtime,
            output_artifacts: &mut self.output_artifacts,
            effect_delta_clock: &mut self.effect_delta_clock,
        }
    }

    pub(crate) fn sampling_runtime(&mut self) -> SamplingRuntime<'_> {
        SamplingRuntime {
            sparkleflinger: &mut self.sparkleflinger,
            deferred_sampling: &mut self.deferred_sampling,
            led_transition: &mut self.led_transition,
            output_artifacts: &mut self.output_artifacts,
            render_zone_runtime: &self.render_zone_runtime,
        }
    }

    pub(crate) fn preview_runtime(&mut self) -> PreviewRuntime<'_> {
        PreviewRuntime {
            sparkleflinger: &mut self.sparkleflinger,
        }
    }

    pub(crate) fn prepare_canvas_resize(
        &mut self,
        width: u32,
        height: u32,
        off_color: [u8; 3],
        spatial_engine: &SpatialEngine,
    ) -> Result<PreparedCanvasResize> {
        let render_zone_runtime = self
            .render_zone_runtime
            .prepare_scene_resize(width, height)?
            .expect("canvas resize preparation requires changed dimensions");
        let static_surfaces =
            OutputArtifactsState::prepare_static_surfaces(width, height, &[[0, 0, 0], off_color])?;
        let sampling_preparation = self.sparkleflinger.prepare_zone_sampling_plan(
            width,
            height,
            spatial_engine.sampling_plan().as_ref(),
        );
        #[cfg_attr(not(feature = "wgpu"), allow(unused_mut))]
        let mut sparkleflinger_preparation =
            self.sparkleflinger.prepare_canvas_resize(width, height)?;
        #[cfg(feature = "wgpu")]
        let mut display_sparkleflinger_preparation = self
            .display_sparkleflinger
            .prepare_canvas_resize(width, height)?;
        #[cfg(feature = "wgpu")]
        if !sparkleflinger_preparation.is_admitted()
            || !display_sparkleflinger_preparation.is_admitted()
        {
            sparkleflinger_preparation.force_cpu_fallback(width, height)?;
            display_sparkleflinger_preparation.force_cpu_fallback(width, height)?;
        }
        if sampling_preparation.requires_cpu_sampling()
            || sparkleflinger_preparation.requires_cpu_sampling()
        {
            spatial_engine.try_prepare_sampling_canvas(width, height)?;
        }
        Ok(PreparedCanvasResize {
            render_zone_runtime,
            static_surfaces,
            sparkleflinger_preparation,
            sampling_preparation,
            #[cfg(feature = "wgpu")]
            display_sparkleflinger_preparation,
        })
    }

    pub(crate) fn commit_canvas_resize(&mut self, prepared: PreparedCanvasResize) {
        self.deferred_sampling
            .clear_for_canvas_resize(&mut self.sparkleflinger);
        #[cfg(feature = "wgpu")]
        for pending in self.display_finalize_runtime.drain() {
            self.display_sparkleflinger
                .discard_pending_display_finalization(pending.pending);
        }
        self.sparkleflinger
            .apply_canvas_resize(prepared.sparkleflinger_preparation);
        self.sparkleflinger
            .apply_zone_sampling_plan(prepared.sampling_preparation);
        #[cfg(feature = "wgpu")]
        self.display_sparkleflinger
            .apply_canvas_resize(prepared.display_sparkleflinger_preparation);
        self.render_zone_runtime
            .commit_scene_resize(prepared.render_zone_runtime);
        self.composition_planner = CompositionPlanner::new();
        self.output_artifacts
            .reset_for_canvas_resize(prepared.static_surfaces);
    }

    pub(crate) fn prepare_spatial_sampling_plan(
        &mut self,
        spatial_engine: &SpatialEngine,
    ) -> Result<SparkleFlingerSamplingPreparation> {
        let layout = spatial_engine.layout();
        let preparation = self.sparkleflinger.prepare_zone_sampling_plan(
            layout.canvas_width,
            layout.canvas_height,
            spatial_engine.sampling_plan().as_ref(),
        );
        if preparation.requires_cpu_sampling() {
            spatial_engine
                .try_prepare_sampling_canvas(layout.canvas_width, layout.canvas_height)?;
        }
        Ok(preparation)
    }

    pub(crate) fn commit_spatial_sampling_plan(
        &mut self,
        preparation: SparkleFlingerSamplingPreparation,
    ) {
        self.sparkleflinger.apply_zone_sampling_plan(preparation);
    }

    #[cfg(test)]
    pub(crate) fn apply_spatial_sampling_plan(
        &mut self,
        spatial_engine: &SpatialEngine,
    ) -> Result<bool> {
        let preparation = self.prepare_spatial_sampling_plan(spatial_engine)?;
        #[cfg(feature = "wgpu")]
        let admitted = preparation.is_admitted();
        #[cfg(not(feature = "wgpu"))]
        let admitted = false;
        self.commit_spatial_sampling_plan(preparation);
        Ok(admitted)
    }

    pub(crate) fn render_surface_snapshot(
        &mut self,
        canvas_receiver_count: usize,
    ) -> RenderSurfaceSnapshot {
        let scene_counts = self.render_zone_runtime.scene_surface_pool_state_counts();
        let direct_counts = self.render_zone_runtime.direct_surface_pool_state_counts();
        let sparkleflinger_counts = self.sparkleflinger.surface_pool_counts();
        #[cfg(feature = "wgpu")]
        let sparkleflinger_counts =
            sparkleflinger_counts.merged(self.display_sparkleflinger.surface_pool_counts());
        let count = |value| u32::try_from(value).unwrap_or(u32::MAX);
        let scene_slot_count = count(
            scene_counts
                .free
                .saturating_add(scene_counts.published)
                .saturating_add(scene_counts.dequeued),
        );
        let preview_slot_count = count(
            sparkleflinger_counts
                .preview
                .free
                .saturating_add(sparkleflinger_counts.preview.published)
                .saturating_add(sparkleflinger_counts.preview.dequeued),
        );
        let compositor_slot_count = count(
            sparkleflinger_counts
                .compositor
                .free
                .saturating_add(sparkleflinger_counts.compositor.published)
                .saturating_add(sparkleflinger_counts.compositor.dequeued),
        );
        let mut snapshot = RenderSurfaceSnapshot {
            canvas_receivers: u32::try_from(canvas_receiver_count).unwrap_or(u32::MAX),
            scene_pool_free_slots: count(scene_counts.free),
            scene_pool_published_slots: count(scene_counts.published),
            scene_pool_dequeued_slots: count(scene_counts.dequeued),
            direct_pool_free_slots: count(direct_counts.free),
            direct_pool_published_slots: count(direct_counts.published),
            direct_pool_dequeued_slots: count(direct_counts.dequeued),
            preview_pool_slot_count: preview_slot_count,
            preview_pool_free_slots: count(sparkleflinger_counts.preview.free),
            preview_pool_published_slots: count(sparkleflinger_counts.preview.published),
            preview_pool_dequeued_slots: count(sparkleflinger_counts.preview.dequeued),
            compositor_pool_slot_count: compositor_slot_count,
            compositor_pool_free_slots: count(sparkleflinger_counts.compositor.free),
            compositor_pool_published_slots: count(sparkleflinger_counts.compositor.published),
            compositor_pool_dequeued_slots: count(sparkleflinger_counts.compositor.dequeued),
            ..RenderSurfaceSnapshot::default()
        };
        snapshot.scene_pool_saturation_reallocs = self
            .render_zone_runtime
            .scene_surface_pool_saturation_reallocs();
        snapshot.direct_pool_saturation_reallocs = self
            .render_zone_runtime
            .direct_surface_pool_saturation_reallocs();
        snapshot.scene_pool_grown_slots = self.render_zone_runtime.scene_surface_pool_grown_slots();
        snapshot.direct_pool_grown_slots =
            self.render_zone_runtime.direct_surface_pool_grown_slots();
        snapshot.scene_pool_slot_count = scene_slot_count;
        snapshot.scene_pool_max_slots = self.render_zone_runtime.scene_surface_pool_max_slots();
        snapshot.direct_pool_slot_count = self.render_zone_runtime.direct_surface_pool_slot_count();
        snapshot.direct_pool_max_slots = self.render_zone_runtime.direct_surface_pool_max_slots();
        snapshot.scene_pool_shared_published_slots = self
            .render_zone_runtime
            .scene_surface_pool_shared_published_slots();
        snapshot.scene_pool_max_ref_count =
            self.render_zone_runtime.scene_surface_pool_max_ref_count();
        snapshot.direct_pool_shared_published_slots = self
            .render_zone_runtime
            .direct_surface_pool_shared_published_slots();
        snapshot.direct_pool_max_ref_count =
            self.render_zone_runtime.direct_surface_pool_max_ref_count();

        snapshot
    }
}

pub(crate) struct PipelineRuntime {
    pub(crate) scene: SceneSnapshotState,
    pub(crate) frame_loop: FrameLoopState,
    pub(crate) render: RenderCaches,
    pub(crate) frame_policy: FramePolicy,
}

impl PipelineRuntime {
    #[cfg(all(target_os = "macos", feature = "wgpu", feature = "screen-capture"))]
    pub(crate) fn from_state(
        state: &RenderThreadState,
        input_reader: InputPublicationReader,
        input_demands: InputPublicationDemandHandle,
        #[cfg(feature = "wgpu")] screen_parity_mailbox: ScreenParityDiagnosticMailbox,
        progress: Option<&StartupProgress>,
    ) -> Result<Self> {
        let initial_spatial_engine = state.spatial_engine.snapshot().as_ref().clone();
        let pipeline = Self::new_with_gpu_device(
            state.canvas_dims.width(),
            state.canvas_dims.height(),
            initial_spatial_engine,
            state.screen_capture_configured,
            state.render_acceleration_mode,
            #[cfg(feature = "wgpu")]
            state.render_gpu_device.clone(),
            #[cfg(feature = "wgpu")]
            screen_parity_mailbox,
            Some(Arc::clone(&state.asset_library)),
            state.configured_max_fps_tier.get(),
            input_reader,
            input_demands,
            state.interaction_routing.clone(),
            progress,
        )?;
        for (feature, available) in pipeline
            .render
            .sparkleflinger
            .screen_source_capability_features()
        {
            state
                .input_manager
                .set_source_capability_feature(feature, available)?;
        }
        Ok(pipeline)
    }

    #[cfg(not(all(target_os = "macos", feature = "wgpu", feature = "screen-capture")))]
    pub(crate) fn from_state(
        state: &RenderThreadState,
        input_reader: InputPublicationReader,
        input_demands: InputPublicationDemandHandle,
        #[cfg(feature = "wgpu")] screen_parity_mailbox: ScreenParityDiagnosticMailbox,
        progress: Option<&StartupProgress>,
    ) -> Result<Self> {
        let initial_spatial_engine = state.spatial_engine.snapshot().as_ref().clone();
        Self::new_with_gpu_device(
            state.canvas_dims.width(),
            state.canvas_dims.height(),
            initial_spatial_engine,
            state.screen_capture_configured,
            state.render_acceleration_mode,
            #[cfg(feature = "wgpu")]
            state.render_gpu_device.clone(),
            #[cfg(feature = "wgpu")]
            screen_parity_mailbox,
            Some(Arc::clone(&state.asset_library)),
            state.configured_max_fps_tier.get(),
            input_reader,
            input_demands,
            state.interaction_routing.clone(),
            progress,
        )
    }

    #[cfg(test)]
    pub(crate) fn new(
        canvas_width: u32,
        canvas_height: u32,
        initial_spatial_engine: SpatialEngine,
        screen_capture_configured: bool,
        render_acceleration_mode: RenderAccelerationMode,
        configured_max_fps_tier: FpsTier,
    ) -> Result<Self> {
        let input_demands = InputPublicationDemandHandle::default();
        #[cfg(feature = "wgpu")]
        let (_, screen_parity_mailbox) =
            super::screen_parity_diagnostics::screen_parity_diagnostic_channel();
        Self::new_with_gpu_device(
            canvas_width,
            canvas_height,
            initial_spatial_engine,
            screen_capture_configured,
            render_acceleration_mode,
            #[cfg(feature = "wgpu")]
            None,
            #[cfg(feature = "wgpu")]
            screen_parity_mailbox,
            None,
            configured_max_fps_tier,
            InputPublicationReader::empty(),
            input_demands,
            InteractionRoutingControl::default(),
            None,
        )
    }

    fn new_with_gpu_device(
        canvas_width: u32,
        canvas_height: u32,
        initial_spatial_engine: SpatialEngine,
        screen_capture_configured: bool,
        render_acceleration_mode: RenderAccelerationMode,
        #[cfg(feature = "wgpu")] render_gpu_device: Option<GpuRenderDevice>,
        #[cfg(feature = "wgpu")] screen_parity_mailbox: ScreenParityDiagnosticMailbox,
        asset_library: Option<Arc<RwLock<AssetLibrary>>>,
        configured_max_fps_tier: FpsTier,
        input_reader: InputPublicationReader,
        input_demands: InputPublicationDemandHandle,
        interaction_routing: InteractionRoutingControl,
        progress: Option<&StartupProgress>,
    ) -> Result<Self> {
        // The display compositor finalizes faces over the scene compositor's
        // GPU output, so both must live on one device. Startup always hands
        // one in; a caller that leaves it unset gets one opened here rather
        // than two compositors that cannot read each other's textures.
        #[cfg(feature = "wgpu")]
        let render_gpu_device = match render_gpu_device {
            None if render_acceleration_mode == RenderAccelerationMode::Gpu => {
                Some(GpuRenderDevice::new_with_backend_preference(
                    "SparkleFlinger GPU compositor",
                    super::gpu_device::GpuBackendPreference::Default,
                )?)
            }
            device => device,
        };
        let mut sparkleflinger = SparkleFlinger::new_with_gpu_device(
            render_acceleration_mode,
            #[cfg(feature = "wgpu")]
            render_gpu_device.clone(),
            progress,
        )?;
        #[cfg(feature = "wgpu")]
        let mut display_sparkleflinger = SparkleFlinger::new_with_gpu_device(
            render_acceleration_mode,
            render_gpu_device,
            progress,
        )?;
        #[cfg_attr(not(feature = "wgpu"), allow(unused_mut))]
        let mut sparkleflinger_preparation =
            startup_step(progress, "scene compositor canvas", || {
                sparkleflinger.prepare_canvas_resize(canvas_width, canvas_height)
            })?;
        let sampling_preparation = startup_step(progress, "zone sampling plan", || {
            sparkleflinger.prepare_zone_sampling_plan(
                canvas_width,
                canvas_height,
                initial_spatial_engine.sampling_plan().as_ref(),
            )
        });
        #[cfg(feature = "wgpu")]
        let mut display_sparkleflinger_preparation =
            startup_step(progress, "display compositor canvas", || {
                display_sparkleflinger.prepare_canvas_resize(canvas_width, canvas_height)
            })?;
        #[cfg(feature = "wgpu")]
        if !sparkleflinger_preparation.is_admitted()
            || !display_sparkleflinger_preparation.is_admitted()
        {
            sparkleflinger_preparation.force_cpu_fallback(canvas_width, canvas_height)?;
            display_sparkleflinger_preparation.force_cpu_fallback(canvas_width, canvas_height)?;
        }
        if sampling_preparation.requires_cpu_sampling()
            || sparkleflinger_preparation.requires_cpu_sampling()
        {
            initial_spatial_engine.try_prepare_sampling_canvas(canvas_width, canvas_height)?;
        }
        sparkleflinger.apply_canvas_resize(sparkleflinger_preparation);
        sparkleflinger.apply_zone_sampling_plan(sampling_preparation);
        #[cfg(feature = "wgpu")]
        display_sparkleflinger.apply_canvas_resize(display_sparkleflinger_preparation);
        let sensor_baseline_input_demand = input_demands.register(
            InputPublicationConsumer::PassiveStream,
            InputPublicationDemand::default().with_source(SourceKind::Sensors, BACKGROUND_INPUT_HZ),
        );

        Ok(Self {
            scene: SceneSnapshotState::new(initial_spatial_engine, screen_capture_configured),
            frame_loop: FrameLoopState {
                clock: FrameClockState::default(),
                inputs: InputReuseState::with_routing(input_reader, interaction_routing),
                throttle: ThrottleState::default(),
                output_gate: super::output_gate::OutputGate::default(),
                publication_cadence: PublicationCadenceState::default(),
                output_reuse: OutputReuseState::default(),
                lighting_feed: super::lighting_feed::LightingFeedState::default(),
                input_demands: input_demands.clone(),
                authoritative_input_demand: OwnedInputPublicationDemand::new(
                    &input_demands,
                    InputPublicationConsumer::Authoritative,
                ),
                screen_native_demand: ScreenNativeDemandState::Inactive,
                _sensor_baseline_input_demand: sensor_baseline_input_demand,
            },
            render: RenderCaches {
                screen_queue: ProducerQueue::new(),
                composition_planner: CompositionPlanner::new(),
                sparkleflinger,
                #[cfg(feature = "wgpu")]
                screen_parity_mailbox,
                #[cfg(feature = "wgpu")]
                display_sparkleflinger,
                #[cfg(feature = "wgpu")]
                display_finalize_runtime: DisplayFinalizeRuntime::default(),
                deferred_sampling: DeferredSamplingState::default(),
                led_transition: LedTransition::default(),
                render_zone_runtime: match asset_library {
                    Some(asset_library) => ZoneRuntime::try_with_asset_library(
                        canvas_width,
                        canvas_height,
                        asset_library,
                    )?,
                    None => ZoneRuntime::try_new(canvas_width, canvas_height)?,
                },
                output_artifacts: OutputArtifactsState::default(),
                pending_layout_activation: None,
                effect_delta_clock: EffectDeltaClock::default(),
            },
            frame_policy: FramePolicy::new(configured_max_fps_tier),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::mem::size_of;
    use std::num::{NonZeroU32, NonZeroU64};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use hypercolor_core::bus::HypercolorBus;
    use hypercolor_core::engine::FpsTier;
    use hypercolor_core::input::browser::{
        BrowserConnectionIncarnation, BrowserInputChildKey, BrowserInputEdge, BrowserInputHandle,
        BrowserPreviewId,
    };
    use hypercolor_core::input::screen::consumer::PixelExtent;
    use hypercolor_core::input::screen::implementer::PlatformGpuApi;
    use hypercolor_core::input::screen::planner::{
        ScreenNativeExecutionPolicy, ScreenNativeExecutionUnavailableReason,
        ScreenRendererExecutionState,
    };
    use hypercolor_core::input::screen::planner::{
        ScreenNativeExecutionTarget, ScreenNativeExecutionTargetId, ScreenNativePreparationPayload,
        ScreenNativeTargetPreparation, ScreenNativeTargetPreparer, ScreenPhysicalGpuDeviceIdentity,
        ScreenPublicationExecutorRequest,
    };
    use hypercolor_core::input::{
        DataSource, DataSourceKind, DataSourceRole, InputData, InputGraphSnapshot, InputManager,
        InputSourceSlot, InteractionData, InteractionSource, InteractionSourceRole, ManagedSource,
        ManagedSourceKey, ManagedSourceRole, MotionAggregate, Q16_16_SCALE, ScrollAggregate,
        SourceIssue, SourceKind, SourceRoleBinding, SourceStatusReporter, SourceStatusWriter,
        SourceSwapTarget,
    };
    use hypercolor_core::spatial::{
        SpatialEngine, SpatialSamplingCapacity, SpatialSamplingWorkspaceUsage,
    };
    use hypercolor_types::config::{InteractionRoutePolicy, RenderAccelerationMode};
    use hypercolor_types::event::{
        InputButtonState, InputEvent, PointerScrollPhase, PointerScrollUnit, TimedInputEvent,
    };
    use hypercolor_types::sensor::SystemSnapshot;
    use hypercolor_types::spatial::{
        EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    };

    use super::{
        EffectDeltaClock, FrameClockState, FrameInputs, InputRouteCache, OutputFrameSource,
        OutputReuseKey, OutputReuseState, PipelineRuntime, PublicationCadenceState,
        authoritative_input_demand,
    };
    use super::{ScreenNativeDemandState, ScreenNativeUnavailable};
    use crate::interaction_routing::{InteractionRoutingControl, selected_input_availability};
    use crate::render_thread::input_publication::{InputPublicationDemand, InputPublicationReader};
    use crate::render_thread::scene_snapshot::EffectDemand;

    #[test]
    fn frame_clock_rebase_excludes_paused_wall_time() {
        let start = Instant::now();
        let mut clock = FrameClockState {
            last_tick: start,
            step_for_test: None,
        };
        let resumed_at = start + Duration::from_secs(30);

        clock.rebase(resumed_at);
        let resumed = clock.advance(resumed_at);

        assert_eq!(resumed.frame_interval, Duration::ZERO);
        assert_eq!(resumed.delta_secs, 0.0);
    }

    struct FixedInteractionSource {
        sample: InteractionData,
        events: Vec<TimedInputEvent>,
        running: bool,
    }

    struct WarmingSensorSource {
        snapshot: Arc<SystemSnapshot>,
        samples: usize,
        running: bool,
    }

    struct EventOnceSource {
        events: Vec<TimedInputEvent>,
        running: bool,
    }

    struct InertNativeTargetPreparer;

    impl ScreenNativeTargetPreparer for InertNativeTargetPreparer {
        fn quote_retained_bytes(
            &self,
            _descriptor: &hypercolor_core::input::screen::ResolvedScreenPublicationDescriptor,
            _platform: &ScreenNativePreparationPayload,
        ) -> anyhow::Result<u64> {
            anyhow::bail!("test target does not quote renderer resources")
        }

        fn prepare(
            &self,
            _descriptor: &hypercolor_core::input::screen::ResolvedScreenPublicationDescriptor,
            _platform: &ScreenNativePreparationPayload,
        ) -> anyhow::Result<ScreenNativeTargetPreparation> {
            anyhow::bail!("test target does not prepare renderer resources")
        }
    }

    impl EventOnceSource {
        fn new(key: &str) -> Self {
            Self {
                events: vec![TimedInputEvent {
                    event: InputEvent::Key {
                        source_id: "route-cache".into(),
                        key: key.to_owned(),
                        state: InputButtonState::Pressed,
                    },
                    at_ms: 1,
                    seq: 0,
                    physical_code: None,
                    repeat_count: 1,
                }],
                running: false,
            }
        }
    }

    impl ManagedSource for EventOnceSource {
        fn name(&self) -> &'static str {
            "event-once"
        }

        fn start(&mut self) -> anyhow::Result<()> {
            self.running = true;
            Ok(())
        }

        fn stop(&mut self) {
            self.running = false;
        }

        fn sample(&mut self) -> anyhow::Result<InputData> {
            Ok(InputData::None)
        }

        fn is_running(&self) -> bool {
            self.running
        }

        fn drain_events(&mut self) -> Vec<TimedInputEvent> {
            std::mem::take(&mut self.events)
        }
    }

    impl SourceRoleBinding for EventOnceSource {
        type Role = InteractionSourceRole;
    }

    impl InteractionSource for EventOnceSource {}

    impl WarmingSensorSource {
        fn new(snapshot: Arc<SystemSnapshot>) -> Self {
            Self {
                snapshot,
                samples: 0,
                running: false,
            }
        }
    }

    impl ManagedSource for WarmingSensorSource {
        fn name(&self) -> &'static str {
            "warming-sensor"
        }

        fn start(&mut self) -> anyhow::Result<()> {
            self.running = true;
            Ok(())
        }

        fn stop(&mut self) {
            self.running = false;
        }

        fn sample(&mut self) -> anyhow::Result<InputData> {
            if !self.running {
                return Ok(InputData::None);
            }
            self.samples += 1;
            match self.samples {
                1 => Ok(InputData::None),
                2 => Ok(InputData::Sensors(Arc::clone(&self.snapshot))),
                _ => Ok(InputData::None),
            }
        }

        fn is_running(&self) -> bool {
            self.running
        }
    }

    impl SourceRoleBinding for WarmingSensorSource {
        type Role = DataSourceRole;
    }

    impl DataSource for WarmingSensorSource {
        fn data_source_kind(&self) -> DataSourceKind {
            DataSourceKind::Sensors
        }
    }

    impl FixedInteractionSource {
        fn new(key: &str, generation: u64) -> Self {
            let mut sample = InteractionData::default();
            sample.keyboard.pressed_keys.push(key.to_owned());
            sample.generation = generation;
            Self {
                sample,
                events: vec![TimedInputEvent {
                    event: InputEvent::Key {
                        source_id: "fixed-interaction".into(),
                        key: key.to_owned(),
                        state: InputButtonState::Pressed,
                    },
                    at_ms: 1,
                    seq: 0,
                    physical_code: None,
                    repeat_count: 1,
                }],
                running: false,
            }
        }
    }

    impl ManagedSource for FixedInteractionSource {
        fn name(&self) -> &'static str {
            "fixed-interaction"
        }

        fn start(&mut self) -> anyhow::Result<()> {
            self.running = true;
            Ok(())
        }

        fn stop(&mut self) {
            self.running = false;
        }

        fn sample(&mut self) -> anyhow::Result<InputData> {
            if self.running {
                Ok(InputData::Interaction(self.sample.clone()))
            } else {
                Ok(InputData::None)
            }
        }

        fn is_running(&self) -> bool {
            self.running
        }

        fn drain_events(&mut self) -> Vec<TimedInputEvent> {
            std::mem::take(&mut self.events)
        }
    }

    impl SourceRoleBinding for FixedInteractionSource {
        type Role = InteractionSourceRole;
    }

    impl InteractionSource for FixedInteractionSource {}

    fn empty_layout() -> SpatialLayout {
        SpatialLayout {
            id: "test".into(),
            name: "Test Layout".into(),
            description: None,
            canvas_width: 320,
            canvas_height: 200,
            zones: Vec::new(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    fn area_layout(width: u32, height: u32) -> SpatialLayout {
        SpatialLayout {
            id: "area-test".into(),
            name: "Area Test".into(),
            description: None,
            canvas_width: width,
            canvas_height: height,
            zones: vec![Output {
                id: "zone".into(),
                name: "zone".into(),
                device_id: "device:zone".into(),
                zone_name: None,
                position: NormalizedPosition::new(0.5, 0.5),
                size: NormalizedPosition::new(1.0, 1.0),
                rotation: 0.0,
                scale: 1.0,
                orientation: None,
                topology: LedTopology::Point,
                led_positions: Vec::new(),
                led_mapping: None,
                sampling_mode: Some(SamplingMode::AreaAverage {
                    radius_x: 1.0,
                    radius_y: 1.0,
                }),
                edge_behavior: Some(EdgeBehavior::Clamp),
                shape: None,
                shape_preset: None,
                display_order: 0,
                attachment: None,
                brightness: None,
            }],
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    fn preview_key(connection: u64, preview: &str) -> BrowserInputChildKey {
        BrowserInputChildKey::new(
            BrowserConnectionIncarnation::new(connection),
            BrowserPreviewId::new(Arc::<str>::from(preview)),
        )
    }

    fn resolve_authoritative(
        routes: &mut InputRouteCache,
        graph: &InputGraphSnapshot,
        event_bus: &HypercolorBus,
        inputs: &mut FrameInputs,
    ) {
        let graph_changed = routes.graph_generation != Some(graph.generation());
        if graph_changed {
            routes.rebuild_routes(graph);
        }
        let registry = routes.interaction_routing.browser_registry_snapshot();
        let devices = routes.interaction_routing.device_registry_snapshot();
        routes
            .interaction_catalog
            .refresh(graph, &registry, &devices, Instant::now());
        inputs.prepare_for_sample(None);
        routes.route_latest_into(graph, inputs);
        routes.route_interaction_into(event_bus, inputs);
    }

    #[test]
    fn a_silent_route_does_not_retrigger_a_held_kick_from_the_winning_route() {
        use hypercolor_core::input::audio::AudioInput;
        use hypercolor_types::audio::{AudioPipelineConfig, AudioSourceType};

        let manager = InputManager::new();
        for amplitude in [0.0, 0.5] {
            let mut source = AudioInput::new(&AudioPipelineConfig {
                source: AudioSourceType::None,
                ..AudioPipelineConfig::default()
            });
            source.start().expect("manual source");
            source.set_capture_active(true).expect("activate");
            let samples: Vec<_> = (0..1024_u16)
                .map(|i| amplitude * (std::f32::consts::TAU * f32::from(i) / 480.0).sin())
                .collect();
            source.push_samples(&samples);
            manager
                .add_source(ManagedSourceRole::audio(Box::new(source)))
                .expect("register audio");
        }
        manager.sample_sources(1.0 / 60.0);
        let graph = manager.input_graph_handle().snapshot();
        let mut routes = InputRouteCache::default();
        routes.rebuild_routes(&graph);
        let mut inputs = FrameInputs::silence();
        for expected in [true, false] {
            inputs.prepare_for_sample(None);
            routes.route_latest_into(&graph, &mut inputs);
            assert!(inputs.audio.beat_pulse > 0.0);
            assert_eq!(inputs.audio.beat_detected, expected);
        }
    }

    #[test]
    fn render_observes_short_attacks_once_across_skipped_audio_windows() {
        let mut inputs = FrameInputs::silence();
        let mut audio = hypercolor_types::audio::AudioData::silence();
        for (beat, onset, direct, expected) in [
            (0.95, 0.95, false, (true, true)),
            (0.95, 0.95, false, (false, false)),
            (0.45, 0.45, false, (false, false)),
            (0.25, 0.90, false, (false, true)),
            (1.00, 1.00, true, (true, true)),
            (1.00, 1.00, true, (false, false)),
            (0.00, 0.00, false, (false, false)),
            (0.00, 0.00, true, (true, true)),
        ] {
            inputs.prepare_for_sample(None);
            audio.beat_pulse = beat;
            audio.onset_pulse = onset;
            audio.beat_detected = direct;
            audio.onset_detected = direct;
            inputs.latch_audio(&audio);
            assert_eq!(
                (inputs.audio.beat_detected, inputs.audio.onset_detected),
                expected
            );
        }
    }

    #[test]
    fn interaction_availability_tracks_idle_health_and_terminal_failure() {
        let (writer, handle) = SourceStatusWriter::new(
            "test_interaction",
            SourceKind::Interaction,
            "test",
            true,
            true,
            true,
        );
        let session = writer
            .begin_session(1)
            .expect("eligible source should begin");
        assert!(session.mark_event_driven_live_without_deadline(1));

        let idle = selected_input_availability(std::slice::from_ref(&handle), Instant::now());
        assert_eq!(
            idle,
            hypercolor_core::effect::InputSourceAvailability {
                routed: true,
                healthy: true,
                fresh: true,
                degraded: false,
            }
        );

        assert!(session.failed(SourceIssue::new(
            "worker_failed",
            "interaction worker stopped",
            true,
        )));
        let failed = selected_input_availability(&[handle], Instant::now());
        assert_eq!(
            failed,
            hypercolor_core::effect::InputSourceAvailability {
                routed: true,
                healthy: false,
                fresh: false,
                degraded: false,
            }
        );
    }

    #[test]
    fn statusless_interaction_source_is_routed_through_its_graph_slot() {
        let manager = InputManager::new();
        manager
            .add_source(ManagedSourceRole::interaction(Box::new(
                EventOnceSource::new("KeyA"),
            )))
            .expect("statusless interaction source should register");
        manager
            .start_all()
            .expect("statusless interaction source should start");
        let graph = manager.input_graph_handle().snapshot();

        let availability = selected_input_availability(
            graph.slots().iter().map(InputSourceSlot::status),
            Instant::now(),
        );

        assert_eq!(
            availability,
            hypercolor_core::effect::InputSourceAvailability {
                routed: true,
                healthy: true,
                fresh: true,
                degraded: false,
            }
        );
    }

    #[test]
    fn authoritative_route_selects_host_exact_browser_and_merge_with_releases() {
        let manager = InputManager::new();
        manager
            .add_source(ManagedSourceRole::interaction(Box::new(
                FixedInteractionSource::new("KeyA", 7),
            )))
            .expect("host interaction source should register");
        let browser = BrowserInputHandle::new();
        manager.start_all().expect("input sources should start");
        manager
            .set_interaction_capture_active(true)
            .expect("interaction demand should activate");
        let selected = browser
            .attach(preview_key(1, "selected"))
            .expect("selected preview should attach");
        let suppressed = browser
            .attach(preview_key(2, "suppressed"))
            .expect("suppressed preview should attach");
        let control = InteractionRoutingControl::new(
            browser.registry(),
            1,
            InteractionRoutePolicy::Host,
            InteractionRoutePolicy::Browser,
        );
        let mut routes = InputRouteCache::new(InputPublicationReader::empty(), control.clone());
        let mut inputs = FrameInputs::silence();
        let event_bus = HypercolorBus::new();

        let graph = manager.input_graph_handle().snapshot();
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        manager.sample_sources(1.0 / 60.0);
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        assert_eq!(inputs.interaction.keyboard.pressed_keys, ["KeyA"]);

        assert_eq!(
            control.claim_authoritative(&selected),
            Ok(crate::interaction_routing::AuthoritativeClaimOutcome::Granted)
        );
        control.publish_policies(
            2,
            InteractionRoutePolicy::Merge,
            InteractionRoutePolicy::Browser,
        );
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        selected
            .inject([BrowserInputEdge::Key {
                key: "KeyB".to_owned(),
                state: InputButtonState::Pressed,
            }])
            .expect("selected preview input should publish");
        suppressed
            .inject([BrowserInputEdge::Key {
                key: "KeyC".to_owned(),
                state: InputButtonState::Pressed,
            }])
            .expect("suppressed preview input should publish");
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        assert_eq!(
            inputs.interaction.keyboard.pressed_keys,
            ["KeyA".to_owned(), "KeyB".to_owned()]
        );
        assert!(
            !inputs
                .interaction
                .keyboard
                .pressed_keys
                .contains(&"KeyC".to_owned())
        );

        control.publish_policies(
            3,
            InteractionRoutePolicy::Browser,
            InteractionRoutePolicy::Browser,
        );
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        assert_eq!(inputs.interaction.keyboard.pressed_keys, ["KeyB"]);
        assert!(inputs.interaction.batch.events.iter().any(|event| matches!(
            &event.event,
            InputEvent::Key { key, state, .. }
                if key == "KeyA" && *state == InputButtonState::Released
        )));

        control.publish_policies(
            4,
            InteractionRoutePolicy::Host,
            InteractionRoutePolicy::Browser,
        );
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        assert!(inputs.interaction.keyboard.pressed_keys.is_empty());
        assert!(inputs.interaction.batch.events.iter().any(|event| matches!(
            &event.event,
            InputEvent::Key { key, state, .. }
                if key == "KeyB" && *state == InputButtonState::Released
        )));
    }

    /// A scene that shows the screen waits for capture that is starting, and
    /// not for capture that is off, refused, or has failed.
    #[test]
    fn only_a_source_that_can_still_start_is_waited_for() {
        let now = Instant::now();
        let screen = |configured, consented| {
            let mut reporter = SourceStatusReporter::new(
                "test-screen",
                SourceKind::Screen,
                "test",
                configured,
                consented,
                true,
            );
            reporter.set_source_graph_generation(1);
            reporter
        };
        let can_deliver = |reporter: &SourceStatusReporter| {
            super::source_can_deliver(&reporter.handle().availability_at(now))
        };

        let mut reporter = screen(true, true);
        assert!(can_deliver(&reporter), "not started yet");
        let session = reporter
            .begin_session()
            .expect("the session should begin")
            .expect("a bound source creates a session");
        assert!(can_deliver(&reporter), "starting");
        session.unavailable(SourceIssue::new("test", "no portal", true));
        assert!(!can_deliver(&reporter), "unavailable");
        session.failed(SourceIssue::new("test", "capture failed", false));
        assert!(!can_deliver(&reporter), "failed");
        assert!(!can_deliver(&screen(false, true)), "turned off");
        assert!(!can_deliver(&screen(true, false)), "not allowed");
    }

    #[test]
    fn sensor_source_is_routed_after_warming_up_without_a_graph_change() {
        let snapshot = Arc::new(SystemSnapshot::empty());
        let manager = InputManager::new();
        manager
            .add_source(ManagedSourceRole::data(Box::new(WarmingSensorSource::new(
                Arc::clone(&snapshot),
            ))))
            .expect("warming sensor source should register");
        manager.start_all().expect("sensor source should start");
        let graph = manager.input_graph_handle();
        let mut routes = InputRouteCache::default();
        let mut inputs = FrameInputs::silence();

        manager.sample_sources(1.0 / 60.0);
        let graph = graph.snapshot();
        routes.rebuild_routes(&graph);
        inputs.prepare_for_sample(None);
        routes.route_latest_into(&graph, &mut inputs);
        assert!(!Arc::ptr_eq(&inputs.sensors, &snapshot));

        manager.sample_sources(1.0 / 60.0);
        inputs.prepare_for_sample(None);
        routes.route_latest_into(&graph, &mut inputs);
        assert!(Arc::ptr_eq(&inputs.sensors, &snapshot));

        manager.sample_sources(1.0 / 60.0);
        inputs.prepare_for_sample(None);
        routes.route_latest_into(&graph, &mut inputs);
        assert!(Arc::ptr_eq(&inputs.sensors, &snapshot));
    }

    #[test]
    fn source_replacement_and_availability_changes_invalidate_reuse_identity() {
        let manager = InputManager::new();
        manager
            .add_source(ManagedSourceRole::interaction(Box::new(
                FixedInteractionSource::new("KeyA", 7),
            )))
            .expect("host interaction source should register");
        manager.start_all().expect("first source should start");
        manager
            .set_interaction_capture_active(true)
            .expect("interaction demand should activate");
        let mut routes = InputRouteCache::default();
        let mut inputs = FrameInputs::silence();
        let event_bus = HypercolorBus::new();

        let first_graph = manager.input_graph_handle().snapshot();
        resolve_authoritative(&mut routes, &first_graph, &event_bus, &mut inputs);
        manager.sample_sources(1.0 / 60.0);
        resolve_authoritative(&mut routes, &first_graph, &event_bus, &mut inputs);
        let live_reuse = routes.routed_interaction.reuse_key.clone();
        assert_eq!(inputs.interaction.keyboard.pressed_keys, ["KeyA"]);

        manager
            .set_interaction_capture_active(false)
            .expect("interaction demand should deactivate");
        let inactive_graph = manager.input_graph_handle().snapshot();
        resolve_authoritative(&mut routes, &inactive_graph, &event_bus, &mut inputs);
        let inactive_reuse = routes.routed_interaction.reuse_key.clone();
        assert_ne!(inactive_reuse, live_reuse);
        assert!(!inputs.input_availability.routed);

        let plan = manager
            .plan_source_swap(
                ManagedSourceKey::Interaction,
                SourceSwapTarget::Present { running: true },
            )
            .expect("host source has one exact replacement target");
        let mut replacement = Some(ManagedSourceRole::interaction(Box::new(
            FixedInteractionSource::new("KeyB", 7),
        )));
        replacement
            .as_mut()
            .expect("replacement exists")
            .source_mut()
            .start()
            .expect("replacement source starts before graph commit");
        let mut prepared = plan
            .prepare(&mut replacement)
            .expect("replacement binds to the planned host role");
        manager
            .commit_source_swap(&mut prepared)
            .expect("replacement graph fences remain current")
            .retire();
        manager
            .set_interaction_capture_active(true)
            .expect("replacement demand should activate");
        manager.sample_sources(1.0 / 60.0);
        let replacement_graph = manager.input_graph_handle().snapshot();
        resolve_authoritative(&mut routes, &replacement_graph, &event_bus, &mut inputs);
        assert!(inputs.interaction.keyboard.pressed_keys.is_empty());
        assert_ne!(routes.routed_interaction.reuse_key, inactive_reuse);
        assert!(inputs.interaction.batch.events.iter().any(|event| matches!(
            &event.event,
            InputEvent::Key { key, state, .. }
                if key == "KeyA" && *state == InputButtonState::Released
        )));
    }

    #[test]
    fn browser_transients_and_wheel_are_delivered_once_across_superseded_publications() {
        let manager = InputManager::new();
        let browser = BrowserInputHandle::new();
        manager.start_all().expect("browser source should start");
        manager
            .set_interaction_capture_active(true)
            .expect("empty manager should accept browser-only demand");
        let preview = browser
            .attach(preview_key(7, "motion"))
            .expect("preview should attach");
        let control = InteractionRoutingControl::new(
            browser.registry(),
            1,
            InteractionRoutePolicy::Browser,
            InteractionRoutePolicy::Browser,
        );
        assert!(control.claim_authoritative(&preview).is_ok());
        let mut routes = InputRouteCache::new(InputPublicationReader::empty(), control);
        let mut inputs = FrameInputs::silence();
        let event_bus = HypercolorBus::new();
        let graph = manager.input_graph_handle().snapshot();

        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        preview
            .inject([BrowserInputEdge::Move {
                norm_x: 0.1,
                norm_y: 0.2,
            }])
            .expect("initial pointer should publish");
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);

        preview
            .inject([
                BrowserInputEdge::Move {
                    norm_x: 0.3,
                    norm_y: 0.4,
                },
                BrowserInputEdge::Scroll {
                    delta_x_q16_16: 0,
                    delta_y_q16_16: 120 * Q16_16_SCALE,
                    unit: PointerScrollUnit::Line120,
                    phase: PointerScrollPhase::None,
                    momentum_phase: PointerScrollPhase::None,
                },
            ])
            .expect("first transient batch should publish");
        preview
            .inject([
                BrowserInputEdge::Move {
                    norm_x: 0.5,
                    norm_y: 0.6,
                },
                BrowserInputEdge::Scroll {
                    delta_x_q16_16: 0,
                    delta_y_q16_16: -40 * Q16_16_SCALE,
                    unit: PointerScrollUnit::Line120,
                    phase: PointerScrollPhase::None,
                    momentum_phase: PointerScrollPhase::None,
                },
            ])
            .expect("superseding transient batch should publish");
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);

        assert!((inputs.interaction.batch.motion.dx - 0.4).abs() < 0.000_1);
        assert!((inputs.interaction.batch.motion.dy - 0.4).abs() < 0.000_1);
        assert_eq!(
            inputs.interaction.batch.scroll.line120_y_q16_16,
            80 * Q16_16_SCALE
        );
        assert_eq!(
            inputs
                .interaction
                .batch
                .events
                .iter()
                .filter(|event| matches!(event.event, InputEvent::PointerScroll { .. }))
                .count(),
            2
        );
        resolve_authoritative(&mut routes, &graph, &event_bus, &mut inputs);
        assert_eq!(inputs.interaction.batch.motion, MotionAggregate::default());
        assert_eq!(inputs.interaction.batch.scroll, ScrollAggregate::default());
        assert!(inputs.interaction.batch.events.is_empty());
    }

    #[test]
    fn authoritative_demand_survives_output_sleep_policy() {
        let effect_demand = EffectDemand {
            effect_running: true,
            audio_capture_active: true,
            screen_capture_active: true,
            interaction_capture_active: true,
            media_input_active: true,
            network_input_active: true,
            sensor_input_active: true,
        };

        let screen_extent = PixelExtent::new(5_120, 2_160)
            .expect("test screen publication extent should be non-empty");
        let baseline = InputPublicationDemand::default()
            .with_source(SourceKind::Audio, 60)
            .with_source(SourceKind::Interaction, 60)
            .with_source(SourceKind::Media, 1)
            .with_source(SourceKind::Network, 1)
            .with_source(SourceKind::Sensors, 1);

        let preferred = authoritative_input_demand(
            effect_demand,
            60,
            screen_extent,
            None,
            ScreenNativeExecutionPolicy::Preferred,
        );
        assert_eq!(
            preferred.demand,
            baseline.clone().with_screen(60, screen_extent)
        );
        assert_eq!(preferred.screen_native, ScreenNativeDemandState::Inactive);

        let authoritative = authoritative_input_demand(
            effect_demand,
            60,
            screen_extent,
            None,
            ScreenNativeExecutionPolicy::Required,
        );
        let expected = baseline.with_screen_renderer_execution(
            ScreenRendererExecutionState::NativeUnavailable(
                ScreenNativeExecutionUnavailableReason::MissingTarget,
            ),
        );
        assert_eq!(authoritative.demand, expected);
        {
            let ScreenNativeDemandState::Unavailable(ScreenNativeUnavailable::MissingTarget(
                request,
            )) = authoritative.screen_native
            else {
                panic!("missing current Metal target must be typed as native unavailable");
            };
            assert_eq!(
                request.kind(),
                hypercolor_core::input::screen::ScreenPublicationKind::Surface
            );
            assert_eq!(request.requested_hz().get(), 60);
            assert_eq!(
                request.extent().bounded_extent().map(|bounded| (
                    bounded.max_width().map(NonZeroU32::get),
                    bounded.max_height().map(NonZeroU32::get),
                )),
                Some((Some(5_120), Some(2_160)))
            );
            assert!(matches!(
                request.processing_profile().hdr(),
                hypercolor_core::input::screen::ScreenHdrPolicy::ToneMap(_)
            ));
        }
    }

    #[test]
    fn authoritative_screen_demand_binds_the_renderer_target() {
        let effect_demand = EffectDemand {
            effect_running: true,
            audio_capture_active: false,
            screen_capture_active: true,
            interaction_capture_active: false,
            media_input_active: false,
            network_input_active: false,
            sensor_input_active: false,
        };
        let screen_extent = PixelExtent::new(7_680, 4_320)
            .expect("test screen publication extent should be non-empty");
        let target = ScreenNativeExecutionTarget::new(
            ScreenNativeExecutionTargetId::new(NonZeroU64::MIN),
            PlatformGpuApi::Metal,
            ScreenPhysicalGpuDeviceIdentity::MetalRegistryId(7),
            NonZeroU32::new(16_384).expect("test texture limit is non-zero"),
            Arc::new(InertNativeTargetPreparer),
        );

        let preferred = authoritative_input_demand(
            effect_demand,
            144,
            screen_extent,
            Some(&target),
            ScreenNativeExecutionPolicy::Preferred,
        );
        let expected_preferred = InputPublicationDemand::default()
            .with_screen_executor(
                144,
                screen_extent,
                ScreenPublicationExecutorRequest::SourceNative(target.clone()),
            )
            .with_screen_renderer_target(Some(&target), screen_extent);
        assert!(
            preferred
                .demand
                .same_publication_request(&expected_preferred)
        );
        assert_eq!(preferred.screen_native, ScreenNativeDemandState::Inactive);

        let authoritative = authoritative_input_demand(
            effect_demand,
            144,
            screen_extent,
            Some(&target),
            ScreenNativeExecutionPolicy::Required,
        );
        let expected = InputPublicationDemand::default()
            .with_screen_executor(
                144,
                screen_extent,
                ScreenPublicationExecutorRequest::SourceNativeRequired(target.clone()),
            )
            .with_screen_renderer_execution(ScreenRendererExecutionState::NativeReady(target.id()))
            .with_screen_renderer_target(Some(&target), screen_extent);

        assert!(authoritative.demand.same_publication_request(&expected));
        assert_eq!(
            authoritative.screen_native,
            ScreenNativeDemandState::Ready(target.id())
        );
    }

    #[test]
    fn pipeline_runtime_rejects_unresolved_auto_acceleration_mode() {
        let Err(error) = PipelineRuntime::new(
            320,
            200,
            SpatialEngine::new(empty_layout()),
            false,
            RenderAccelerationMode::Auto,
            FpsTier::Full,
        ) else {
            panic!("render runtime should only receive a resolved acceleration mode");
        };

        assert!(
            error
                .to_string()
                .contains("must be resolved before constructing SparkleFlinger")
        );
    }

    #[test]
    fn cpu_sampling_workspace_is_resident_before_runtime_acceptance() {
        let engine = SpatialEngine::new(area_layout(4, 4));
        assert_eq!(
            engine.sampling_workspace_usage(),
            SpatialSamplingWorkspaceUsage::default()
        );

        let _runtime = PipelineRuntime::new(
            4,
            4,
            engine.clone(),
            false,
            RenderAccelerationMode::Cpu,
            FpsTier::Full,
        )
        .expect("CPU runtime admission should prepare exact area sampling");

        assert_eq!(engine.sampling_workspace_usage().retained_workspaces, 1);
    }

    #[test]
    fn spatial_plan_cpu_fallback_is_prepared_before_apply_returns() {
        let mut runtime = PipelineRuntime::new(
            4,
            4,
            SpatialEngine::new(empty_layout()),
            false,
            RenderAccelerationMode::Cpu,
            FpsTier::Full,
        )
        .expect("CPU runtime should initialize");
        let candidate = SpatialEngine::new(area_layout(4, 4));

        let gpu_admitted = runtime
            .render
            .apply_spatial_sampling_plan(&candidate)
            .expect("CPU fallback workspace should prepare transactionally");

        assert!(!gpu_admitted);
        assert_eq!(candidate.sampling_workspace_usage().retained_workspaces, 1);
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn transient_gpu_fallback_prepares_cpu_workspace_before_plan_acceptance() {
        let mut runtime = match PipelineRuntime::new(
            4,
            4,
            SpatialEngine::new(empty_layout()),
            false,
            RenderAccelerationMode::Gpu,
            FpsTier::Full,
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("GPU test environment unavailable: {error}");
                return;
            }
        };
        let candidate = SpatialEngine::new(area_layout(4, 4));
        assert!(
            runtime
                .render
                .sparkleflinger
                .fail_next_gpu_sampling_preparation()
        );

        let gpu_admitted = runtime
            .render
            .apply_spatial_sampling_plan(&candidate)
            .expect("transient GPU fallback should prepare its CPU workspace");

        assert!(!gpu_admitted);
        assert_eq!(candidate.sampling_workspace_usage().retained_workspaces, 1);
    }

    #[test]
    fn failed_resize_cpu_workspace_preparation_preserves_last_good_workspace() {
        let initial_bytes = 5 * 5 * size_of::<[u64; 3]>();
        let engine = SpatialEngine::try_new_with_sampling_capacity(
            area_layout(4, 4),
            SpatialSamplingCapacity::new(initial_bytes),
        )
        .expect("initial area layout should fit its exact workspace capacity");
        let mut runtime = PipelineRuntime::new(
            4,
            4,
            engine.clone(),
            false,
            RenderAccelerationMode::Cpu,
            FpsTier::Full,
        )
        .expect("initial CPU runtime should prepare its area workspace");

        let active_engine = runtime.scene.render_state.spatial_engine().clone();
        let Err(error) = runtime
            .render
            .prepare_canvas_resize(8, 8, [0, 0, 0], &active_engine)
        else {
            panic!("larger fallback workspace must exceed the configured capacity");
        };

        assert!(error.to_string().contains("capacity is 600 bytes"));
        assert_eq!(engine.sampling_workspace_usage().retained_workspaces, 1);
        engine
            .try_prepare_sampling_canvas(4, 4)
            .expect("the last-good workspace must remain resident after rejection");
    }

    #[test]
    fn render_surface_snapshot_reports_actual_runtime_pools() {
        let mut runtime = PipelineRuntime::new(
            320,
            200,
            SpatialEngine::new(empty_layout()),
            false,
            RenderAccelerationMode::Cpu,
            FpsTier::Full,
        )
        .expect("CPU render runtime should initialize");

        let lazy_snapshot = runtime.render.render_surface_snapshot(3);
        assert_eq!(lazy_snapshot.scene_pool_slot_count, 0);
        assert_eq!(lazy_snapshot.scene_pool_free_slots, 0);

        runtime
            .render
            .render_zone_runtime
            .try_resize_scene(321, 200)
            .expect("CPU scene resize should prepare its surface pool");
        let snapshot = runtime.render.render_surface_snapshot(3);

        assert_eq!(snapshot.canvas_receivers, 3);
        assert_eq!(snapshot.scene_pool_slot_count, 8);
        assert_eq!(snapshot.scene_pool_free_slots, 8);
        assert_eq!(snapshot.direct_pool_slot_count, 0);
        #[cfg(not(feature = "wgpu"))]
        let (preview_slots, compositor_slots) = (2, 4);
        #[cfg(feature = "wgpu")]
        let (preview_slots, compositor_slots) = (4, 8);
        assert_eq!(snapshot.preview_pool_slot_count, preview_slots);
        assert_eq!(snapshot.preview_pool_free_slots, preview_slots);
        assert_eq!(snapshot.compositor_pool_slot_count, compositor_slots);
        assert_eq!(snapshot.compositor_pool_free_slots, compositor_slots);
    }

    #[test]
    fn retained_canvas_delta_is_applied_to_the_next_effect_render() {
        let mut clock = EffectDeltaClock::default();
        clock.record_retained_frame(Duration::from_millis(16));
        clock.record_retained_frame(Duration::from_millis(17));

        let render_delta = clock.take_render_delta(Duration::from_millis(18));
        assert!((render_delta - 0.051).abs() < f32::EPSILON);

        let next_delta = clock.take_render_delta(Duration::from_millis(16));
        assert!((next_delta - 0.016).abs() < f32::EPSILON);
    }

    /// Publish intervals, in microseconds, of a lane at `target_fps` on a
    /// loop whose frames start `gap_at(frame)` microseconds after the
    /// frame before, over `frames`.
    fn published_intervals(gap_at: impl Fn(u64) -> u64, target_fps: u32, frames: u64) -> Vec<u64> {
        let mut cadence = PublicationCadenceState::default();
        let mut published_at = Vec::new();
        let mut now_us = 0_u64;
        for frame in 0..frames {
            if frame > 0 {
                now_us += gap_at(frame);
            }
            cadence.begin_render_frame(now_us);
            if cadence.canvas_preview_due(1, 1, target_fps) {
                cadence.record_canvas_publication(1, 1, target_fps);
                published_at.push(now_us);
            }
        }
        published_at
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect()
    }

    const fn every(fps: u64) -> impl Fn(u64) -> u64 {
        move |_| 1_000_000 / fps
    }

    /// A frame that lands an old picture and composes the next counts once,
    /// for the picture it composed.
    #[test]
    fn a_picture_that_lands_as_the_next_is_composed_counts_once() {
        use super::{PreviewLaneDemand, ScenePreviewLanes, ScenePreviewReadbacks};

        let mut cadence = PublicationCadenceState::default();
        let demand = PreviewLaneDemand {
            total_receivers: 1,
            tracked_receivers: 1,
            max_fps: 15,
        };
        let canvas = ScenePreviewLanes {
            canvas: true,
            screen_canvas: false,
        };
        let mut due = Vec::new();
        let mut counted_twice = Vec::new();
        for frame in 0..20_u64 {
            cadence.begin_render_frame(frame * 16_667);
            let started = cadence.canvas_preview_due(1, 1, 15);
            if started {
                due.push(frame);
            }
            // Each picture lands on the frame that composes the next one.
            let landed = frame % 4 == 0 && frame > 0;
            cadence.settle_scene_previews(
                ScenePreviewReadbacks {
                    started: if started {
                        canvas
                    } else {
                        ScenePreviewLanes::default()
                    },
                    landed: if landed {
                        canvas
                    } else {
                        ScenePreviewLanes::default()
                    },
                    in_flight: canvas,
                },
                demand,
                demand,
            );
            assert_eq!(cadence.canvas_preview_publishes(demand), landed);
            if cadence.canvas_preview_due(1, 1, 15) {
                counted_twice.push(frame);
            }
        }
        assert_eq!(due, [0, 4, 8, 12, 16]);
        assert_eq!(counted_twice, [0_u64; 0]);
    }

    /// The frame a sleep publishes reaches every preview of the scene,
    /// the screen canvas included, however recently each published.
    #[test]
    fn making_scene_previews_due_covers_each_lane_and_keeps_readbacks() {
        use super::{PreviewLaneDemand, ScenePreviewLanes, ScenePreviewReadbacks};

        let mut cadence = PublicationCadenceState::default();
        let demand = PreviewLaneDemand {
            total_receivers: 1,
            tracked_receivers: 1,
            max_fps: 15,
        };
        let both = ScenePreviewLanes {
            canvas: true,
            screen_canvas: true,
        };
        cadence.begin_render_frame(0);
        cadence.settle_scene_previews(
            ScenePreviewReadbacks {
                started: both,
                landed: ScenePreviewLanes::default(),
                in_flight: both,
            },
            demand,
            demand,
        );
        assert_eq!(cadence.scene_previews_in_flight(), both);
        assert!(!cadence.canvas_preview_publishes(demand));
        assert!(!cadence.screen_canvas_preview_publishes(demand));

        cadence.make_scene_previews_due();
        assert!(cadence.canvas_preview_publishes(demand));
        assert!(cadence.screen_canvas_preview_publishes(demand));
        assert_eq!(cadence.scene_previews_in_flight(), both);
        assert!(!cadence.take_scene_previews_retired());

        cadence.retire_scene_previews();
        assert!(!cadence.scene_previews_in_flight().any());
        assert!(cadence.take_scene_previews_retired());
        assert!(!cadence.take_scene_previews_retired());
    }

    #[test]
    fn preview_rate_excludes_the_partial_frame_across_a_pause() {
        let mut cadence = PublicationCadenceState::default();
        let interval = 16_667;
        for frame in 0..=10 {
            cadence.begin_render_frame(frame * interval);
            cadence.record_canvas_publication(1, 1, 60);
        }

        // The active clock stopped two milliseconds into the next frame.
        let resumed_at = 10 * interval + 2_000;
        cadence.record_zone_preview_publication(1, 1, 1);
        cadence.resume_previews();
        cadence.begin_render_frame(resumed_at);
        assert!(cadence.canvas_preview_due(1, 1, 60));
        assert!(cadence.zone_preview_due(1, 1, 1));
        cadence.record_canvas_publication(1, 1, 60);
        cadence.record_zone_preview_publication(1, 1, 1);
        for frame in 1..=10 {
            cadence.begin_render_frame(resumed_at + frame * interval);
            assert!(cadence.canvas_preview_due(1, 1, 60), "frame {frame}");
            assert!(!cadence.zone_preview_due(1, 1, 1), "frame {frame}");
            cadence.record_canvas_publication(1, 1, 60);
        }
    }

    #[test]
    fn preview_cadence_publishes_at_one_even_interval() {
        // Integer ratios retain exact source-frame alignment.
        for (render_fps, target_fps, expected_us) in [
            (60, 15, 66_664),
            (60, 30, 33_332),
            (60, 60, 16_666),
            (30, 30, 33_333),
        ] {
            let intervals = published_intervals(every(render_fps), target_fps, 600);
            assert!(!intervals.is_empty());
            let (min, max) = (
                *intervals.iter().min().expect("intervals"),
                *intervals.iter().max().expect("intervals"),
            );
            assert_eq!(
                (min, max),
                (expected_us, expected_us),
                "{render_fps} fps at a {target_fps} fps target"
            );
        }
    }

    #[test]
    fn render_jitter_keeps_a_whole_number_of_frames_per_publication() {
        // A 60 fps loop whose frames start up to 3 ms early or late still
        // publishes every second frame at a 30 fps target.
        let jitter = [0_i64, 3_000, -2_500, 1_500, -3_000, 2_000];
        let mut cadence = PublicationCadenceState::default();
        let mut published = Vec::new();
        for frame in 0..600_i64 {
            let at = frame * 16_667 + jitter[(frame % 6) as usize];
            cadence.begin_render_frame(u64::try_from(at.max(0)).expect("time"));
            if cadence.canvas_preview_due(1, 1, 30) {
                cadence.record_canvas_publication(1, 1, 30);
                published.push(frame);
            }
        }
        assert!(
            published.windows(2).all(|pair| pair[1] - pair[0] == 2),
            "{published:?}"
        );
    }

    #[test]
    fn render_jitter_at_the_render_rate_keeps_every_frame() {
        // A 60 fps receiver on a 60 fps loop whose frames alternate 3 ms late
        // and on time: every frame goes out, not every second one.
        let gap = |frame: u64| if frame % 2 == 1 { 19_667 } else { 13_667 };
        let intervals = published_intervals(gap, 60, 600);
        assert_eq!(intervals.len(), 599);
    }

    #[test]
    fn fractional_preview_cadence_preserves_the_requested_average() {
        for (render_fps, target_fps) in [(45, 30), (60, 24), (144, 30)] {
            let gap = 1_000_000 / render_fps;
            let intervals = published_intervals(every(render_fps), target_fps, render_fps * 60);
            let ratio = render_fps as f64 / f64::from(target_fps);
            assert!(
                intervals.iter().all(|&interval| {
                    interval == ratio.floor() as u64 * gap || interval == ratio.ceil() as u64 * gap
                }),
                "{render_fps} -> {target_fps}: {intervals:?}"
            );
            let rate = intervals.len() as f64 * 1_000_000.0 / intervals.iter().sum::<u64>() as f64;
            assert!(
                (rate - f64::from(target_fps)).abs() < 0.05,
                "{render_fps} -> {target_fps}: {rate}"
            );
        }
    }

    #[test]
    fn preview_cadence_bounds_the_average_rate() {
        for render_fps in [10, 20, 30, 45, 60, 120, 144] {
            for target_fps in [1, 2, 10, 15, 24, 30, 45, 60] {
                let intervals = published_intervals(every(render_fps), target_fps, 1_200);
                let mean = intervals.iter().sum::<u64>() as f64 / intervals.len() as f64;
                let target_interval = 1_000_000.0 / f64::from(target_fps);
                let slack = 1_000_000.0 / render_fps as f64 * super::PREVIEW_STRIDE_SLACK;
                assert!(
                    mean + slack + 1.0 >= target_interval,
                    "{render_fps} -> {target_fps}: {mean}"
                );
            }
        }
    }

    #[test]
    fn fractional_preview_cadence_tolerates_render_jitter() {
        let jitter = [0_i64, 3_000, -2_500, 1_500, -3_000, 2_000];
        let intervals = published_intervals(
            |frame| {
                let i = (frame % 6) as usize;
                u64::try_from(22_222 + jitter[i] - jitter[(i + 5) % 6]).expect("positive gap")
            },
            30,
            2_700,
        );
        let rate = intervals.len() as f64 * 1_000_000.0 / intervals.iter().sum::<u64>() as f64;
        assert!((rate - 30.0).abs() < 0.2, "{rate}");
    }

    #[test]
    fn fractional_preview_lanes_keep_independent_phase() {
        let mut cadence = PublicationCadenceState::default();
        let mut canvas = 0;
        let mut zone = 0;
        for frame in 0..2_700 {
            cadence.begin_render_frame(frame * 22_222);
            if cadence.canvas_preview_due(1, 1, 30) {
                assert!(cadence.canvas_preview_due(1, 1, 30));
                cadence.record_canvas_publication(1, 1, 30);
                canvas += 1;
            }
            if frame >= 450 && cadence.zone_preview_due(1, 1, 24) {
                cadence.record_zone_preview_publication(1, 1, 24);
                zone += 1;
            }
        }
        assert!((1_799..=1_801).contains(&canvas), "{canvas}");
        assert!((1_199..=1_201).contains(&zone), "{zone}");
    }

    #[test]
    fn fractional_preview_demand_changes_reset_the_old_phase() {
        let mut cadence = PublicationCadenceState::default();
        let mut counts = [0_i32; 3];
        for frame in 0..1_350_u64 {
            let phase = (frame / 450) as usize;
            let fps = [30, 15, 24][phase];
            cadence.begin_render_frame(frame * 22_222);
            if cadence.canvas_preview_due(1, 1, fps) {
                cadence.record_canvas_publication(1, 1, fps);
                counts[phase] += 1;
            }
        }
        for (count, expected) in counts.into_iter().zip([300, 150, 240]) {
            assert!((count - expected).abs() <= 2, "{count} vs {expected}");
        }
    }

    #[test]
    fn fractional_preview_pause_does_not_create_catchup_publications() {
        let intervals =
            published_intervals(|frame| if frame == 90 { 500_000 } else { 22_222 }, 30, 450);
        let settled = &intervals[intervals.len() - 120..];
        assert!(settled.iter().all(|&gap| gap == 22_222 || gap == 44_444));
        let rate = settled.len() as f64 * 1_000_000.0 / settled.iter().sum::<u64>() as f64;
        assert!((rate - 30.0).abs() < 0.1, "{rate}");
    }

    #[test]
    fn a_loop_slower_than_its_tier_keeps_every_frame_it_renders() {
        // Frames that overrun a 60 fps tier come every 31 ms; a 30 fps lane
        // takes each of them rather than every second one.
        let intervals = published_intervals(|_| 31_000, 30, 120);
        assert!(intervals.iter().all(|&gap| gap == 31_000), "{intervals:?}");
    }

    #[test]
    fn a_tier_change_keeps_the_interval_already_waited() {
        // A 1 fps lane through a drop from 60 to 30 fps, and a 10 fps lane
        // through a climb from 10 to 20 fps.
        let down = published_intervals(|frame| if frame < 30 { 16_667 } else { 33_333 }, 1, 120);
        assert!(!down.is_empty());
        assert!(down.iter().all(|&gap| gap >= 875_000), "{down:?}");
        let up = published_intervals(|frame| if frame < 10 { 100_000 } else { 50_000 }, 10, 60);
        assert!(!up.is_empty());
        assert!(up.iter().all(|&gap| gap == 100_000), "{up:?}");
    }

    #[test]
    fn a_tier_climb_settles_into_fractional_cadence() {
        let intervals =
            published_intervals(|frame| if frame < 30 { 33_333 } else { 22_222 }, 30, 480);
        let settled = &intervals[intervals.len() - 240..];
        assert!(settled.iter().all(|&gap| gap == 22_222 || gap == 44_444));
        let rate = settled.len() as f64 * 1_000_000.0 / settled.iter().sum::<u64>() as f64;
        assert!((rate - 30.0).abs() < 0.1, "{rate}");
    }

    #[test]
    fn fractional_to_integer_tier_change_restores_exact_alignment() {
        let intervals =
            published_intervals(|frame| if frame < 90 { 22_222 } else { 16_667 }, 30, 450);
        let settled = &intervals[intervals.len() - 120..];
        assert!(settled.iter().all(|&gap| gap == 33_334), "{settled:?}");
    }

    #[test]
    fn a_loop_that_starts_overrunning_settles_on_every_frame() {
        // Warm at 60 fps, then frames overrun to 30,303 us: once the estimate
        // has caught up, a 30 fps lane takes every frame.
        let intervals =
            published_intervals(|frame| if frame < 60 { 16_667 } else { 30_303 }, 30, 240);
        let settled = &intervals[intervals.len() - 60..];
        assert!(settled.iter().all(|&gap| gap == 30_303), "{settled:?}");
    }

    #[test]
    fn pauses_stay_out_of_the_interval_estimate() {
        // A 60 fps loop that idles for half a second and comes back: the 30
        // fps lane keeps every second frame rather than taking every one.
        let intervals =
            published_intervals(|frame| if frame == 60 { 500_000 } else { 16_667 }, 30, 180);
        let after = &intervals[intervals.len() - 50..];
        assert!(after.iter().all(|&gap| gap == 33_334), "{after:?}");
    }

    #[test]
    fn huge_gaps_never_overflow() {
        let mut cadence = PublicationCadenceState::default();
        cadence.begin_render_frame(0);
        cadence.record_canvas_publication(1, 1, 30);
        cadence.begin_render_frame(u64::MAX - 1);
        // One frame after a pause is not a 1 fps lane's whole stride; what
        // matters is that the arithmetic holds.
        assert!(!cadence.canvas_preview_due(1, 1, 1));
    }

    #[test]
    fn a_restarted_loop_clock_publishes_at_once() {
        // The clock runs backwards relative to the frame before, not only
        // relative to the last publication.
        let mut cadence = PublicationCadenceState::default();
        cadence.begin_render_frame(0);
        cadence.record_canvas_publication(1, 1, 30);
        cadence.begin_render_frame(16_667);
        assert!(!cadence.canvas_preview_due(1, 1, 1));
        cadence.begin_render_frame(10_000);
        assert!(cadence.canvas_preview_due(1, 1, 1));
        // Untracked receivers take every frame.
        cadence.record_canvas_publication(1, 1, 30);
        assert!(cadence.canvas_preview_due(2, 1, 30));
    }

    #[test]
    fn output_frame_source_reuses_routed_outputs_when_dependencies_match() {
        let mut reuse = OutputReuseState::default();
        let key = OutputReuseKey::new(1, 7, 11, 13, 17);
        reuse.record(key);

        let source = reuse.decide_frame_source(true, key, || true).source();

        assert_eq!(source, OutputFrameSource::RoutedReuse);
    }

    #[test]
    fn output_frame_source_falls_back_to_published_frame_when_route_reuse_is_unavailable() {
        let mut reuse = OutputReuseState::default();
        let key = OutputReuseKey::new(1, 7, 11, 13, 17);
        reuse.record(key);

        let source = reuse.decide_frame_source(true, key, || false).source();

        assert_eq!(source, OutputFrameSource::PublishedFrame);
    }

    #[test]
    fn output_frame_source_skips_route_reuse_probe_without_published_frame_reuse() {
        let reuse = OutputReuseState::default();
        let route_probe_calls = Cell::new(0_u32);
        let key = OutputReuseKey::new(1, 7, 11, 13, 17);

        let source = reuse
            .decide_frame_source(false, key, || {
                route_probe_calls.set(route_probe_calls.get() + 1);
                true
            })
            .source();

        assert_eq!(source, OutputFrameSource::CurrentFrame);
        assert_eq!(route_probe_calls.get(), 0);
    }

    #[test]
    fn output_frame_source_skips_route_reuse_probe_when_reuse_metadata_mismatches() {
        let mut reuse = OutputReuseState::default();
        reuse.record(OutputReuseKey::new(1, 7, 11, 13, 17));
        let route_probe_calls = Cell::new(0_u32);

        let source = reuse
            .decide_frame_source(true, OutputReuseKey::new(1, 8, 11, 13, 17), || {
                route_probe_calls.set(route_probe_calls.get() + 1);
                true
            })
            .source();

        assert_eq!(source, OutputFrameSource::PublishedFrame);
        assert_eq!(route_probe_calls.get(), 0);
    }

    #[test]
    fn output_frame_source_uses_published_frame_when_routing_signature_changes() {
        let mut reuse = OutputReuseState::default();
        reuse.record(OutputReuseKey::new(1, 7, 11, 13, 17));
        let route_probe_calls = Cell::new(0_u32);

        let source = reuse
            .decide_frame_source(true, OutputReuseKey::new(1, 7, 12, 13, 17), || {
                route_probe_calls.set(route_probe_calls.get() + 1);
                true
            })
            .source();

        assert_eq!(source, OutputFrameSource::PublishedFrame);
        assert_eq!(route_probe_calls.get(), 0);
    }

    #[test]
    fn output_frame_source_uses_published_frame_when_zone_shape_changes() {
        let mut reuse = OutputReuseState::default();
        reuse.record(OutputReuseKey::new(1, 7, 11, 13, 17));
        let route_probe_calls = Cell::new(0_u32);

        let source = reuse
            .decide_frame_source(true, OutputReuseKey::new(1, 7, 11, 14, 17), || {
                route_probe_calls.set(route_probe_calls.get() + 1);
                true
            })
            .source();

        assert_eq!(source, OutputFrameSource::PublishedFrame);
        assert_eq!(route_probe_calls.get(), 0);
    }

    #[test]
    fn output_frame_source_uses_published_frame_when_unassigned_behavior_changes() {
        let mut reuse = OutputReuseState::default();
        reuse.record(OutputReuseKey::new(1, 7, 11, 13, 17));
        let route_probe_calls = Cell::new(0_u32);

        let source = reuse
            .decide_frame_source(true, OutputReuseKey::new(1, 7, 11, 13, 18), || {
                route_probe_calls.set(route_probe_calls.get() + 1);
                true
            })
            .source();

        assert_eq!(source, OutputFrameSource::PublishedFrame);
        assert_eq!(route_probe_calls.get(), 0);
    }

    #[test]
    fn output_frame_source_records_reuse_metadata_after_decision() {
        let mut reuse = OutputReuseState::default();
        let key = OutputReuseKey::new(1, 7, 11, 13, 17);

        let decision = reuse.decide_frame_source(false, key, || true);
        reuse.record_decision(decision);

        assert!(reuse.matches(key));
    }
}
