use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use thiserror::Error;
use tokio::sync::RwLock;

use hypercolor_core::asset::AssetLibrary;
#[cfg(test)]
use hypercolor_core::bus::{DisplayZoneFrame, DisplayZoneOutputRoute, DisplayZoneTarget};
use hypercolor_core::effect::{EffectPool, EffectRegistry};
use hypercolor_core::scene::TransitionScope;
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_core::spatial::SpatialPlanError;
#[cfg(test)]
use hypercolor_core::spatial::sample_led;
use hypercolor_types::asset::AssetId;
#[cfg(test)]
use hypercolor_types::canvas::PublishedSurface;
use hypercolor_types::canvas::{
    Canvas, RenderSurfacePool, SurfaceDescriptor, SurfaceResourceError,
};
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::HypercolorEvent;
#[cfg(test)]
use hypercolor_types::event::LayerHealth;
use hypercolor_types::event::ZoneColors;
#[cfg(test)]
use hypercolor_types::layer::{BlendMode, LayerAdjust, LayerSource, LayerTransform};
#[cfg(test)]
use hypercolor_types::scene::DisplayFaceTarget;
use hypercolor_types::scene::{Zone, ZoneId};
#[cfg(test)]
use hypercolor_types::sensor::SystemSnapshot;
use hypercolor_types::spatial::SpatialLayout;
#[cfg(test)]
use hypercolor_types::spatial::{EdgeBehavior, SamplingMode};

use super::failure_log::FailureLog;
#[cfg(test)]
use super::frame_sampling::LedSamplingStrategy;
use super::layer_runtime::LayerRuntimeRegistry;
use super::producer_queue::ProducerFrame;
use super::scene_dependency::SceneDependencyKey;
#[cfg(test)]
use super::sparkleflinger::SparkleFlinger;
#[cfg(test)]
use super::sparkleflinger::{CompositionPlan, PreviewSurfaceRequest};
#[cfg(test)]
use crate::performance::FullFrameCopyMetrics;
use crate::preview_runtime::ZonePreviewSelection;
use device_surfaces::DeviceSurfaceCache;
pub(crate) use display_retention::RetainedBackdrop;
use frame_helpers::StaticLayerSurfaceCache;
#[cfg(all(test, feature = "wgpu"))]
use frame_helpers::media_mime_prefers_gpu_texture;
#[cfg(test)]
use frame_helpers::passthrough_effect_layer;
#[cfg(test)]
use frame_helpers::surface_backed_frame;
#[cfg(test)]
use frame_helpers::{color_fill_frame, transparent_black_frame};
pub(crate) use model::ZoneContentRevision;
use model::{
    CachedMediaProducer, RetainedBackdropFrame, RetainedDirectZoneFrame,
    RetainedMaterializedZoneFrame, RetainedRenderZoneFrame,
};
pub(crate) use model::{
    ClassFrames, DisplayZoneCanvasFrame, PendingDisplayZoneFrame, RenderSceneContext, ScenePicture,
    ZoneEffectError, ZoneFrameInputs, ZoneResult,
};
use projection::CachedZoneProjection;
#[cfg(test)]
use projection::{
    ProjectionBounds, blit_zone_projection, copy_full_scene_identity_projection,
    projection_composition_layers_for_zone, zone_local_position_for_scene_pixel,
};
use scope_classes::{ScopeClassIndex, multi_class};
pub(crate) use scope_classes::{ZoneClassKey, ZoneScopeClasses};
pub(super) use zone_state::zone_is_active;
use zone_state::{combined_led_state, empty_zone_layout, zone_contributes_to_scene_canvas};

/// Initial slot count for the full-resolution scene surface pool. Sized to absorb
/// typical downstream pins: the canvas watch channel, display-output
/// dispatch, and one in-flight JPEG encode per HTML-face worker. Undersizing
/// forces `begin_dequeue` to reallocate a fresh canvas every frame whenever
/// all slots are still shared downstream, which shows up as producer-stage
/// stalls proportional to `canvas_width * canvas_height * 4` bytes.
const SCENE_SURFACE_POOL_INITIAL_SLOTS: usize = 8;
const SCENE_SURFACE_POOL_MAX_SLOTS: usize = 64;
const PREVIEW_SCENE_SURFACE_POOL_INITIAL_SLOTS: usize = 2;
const PREVIEW_SCENE_SURFACE_POOL_MAX_SLOTS: usize = 16;

pub(crate) struct ZoneRuntime {
    asset_library: Option<Arc<RwLock<AssetLibrary>>>,
    effect_pool: EffectPool,
    effect_starts: effect_starts::EffectStarts,
    media_producers: HashMap<AssetId, CachedMediaProducer>,
    /// How many media producers have been opened.
    #[cfg(test)]
    media_opens: usize,
    /// The CPU canvas each scope class of a scene zone composes into.
    target_canvases: HashMap<ZoneClassKey, Canvas>,
    scene_projection_cache: HashMap<ZoneId, CachedZoneProjection>,
    spatial_engines: HashMap<ZoneId, SpatialEngine>,
    /// The classes of every zone with an enabled scoped layer. A zone with
    /// none has one class and no entry.
    scope_classes: HashMap<ZoneId, Arc<ZoneScopeClasses>>,
    /// The sampling engine of each class of a zone that has more than one,
    /// over that class's LED outputs alone.
    class_spatial_engines: HashMap<ZoneClassKey, SpatialEngine>,
    /// The zones whose picture this frame's previews read, or `None` on a
    /// frame no zone preview is due.
    pictured_zones: Option<ZonePreviewSelection>,
    /// Whether something reads this frame's scene canvas (Spec 86 §5.1).
    scene_picture_wanted: bool,
    /// Zones of the last pass with a layer still loading, so their frames are
    /// stand-ins for the scene (Spec 86 §4.1).
    loading_zones: Vec<ZoneId>,
    /// The part of the rig whose LEDs hold a loading zone's last colors instead
    /// of sampling it, if any do.
    loading_zones_held: Option<TransitionScope>,
    /// Scope classes whose layers had nothing to draw in the last pass that
    /// composed them on the CPU.
    unrendered_classes: Vec<ZoneClassKey>,
    /// A pass began after the retained one and did not replace it. The
    /// retained frame's GPU class frames alias per-class snapshots that pass
    /// may have rendered over, so no picture is composed from them until a
    /// pass is retained again.
    retained_textures_overwritten: bool,
    device_surfaces: DeviceSurfaceCache,
    direct_surface_pools: HashMap<ZoneId, RenderSurfacePool>,
    retained_direct_zone_frames: HashMap<ZoneId, RetainedDirectZoneFrame>,
    retained_materialized_zone_frames: HashMap<ZoneId, RetainedMaterializedZoneFrame>,
    retained_backdrop_frames: HashMap<DeviceId, RetainedBackdropFrame>,
    /// Each screen's fade through the scene transition in progress.
    pub(crate) screen_fades: super::screen_fade::ScreenFades,
    effect_registry_snapshot: Option<Arc<EffectRegistry>>,
    static_layer_surface_cache: StaticLayerSurfaceCache,
    scene_surface_pool: Option<RenderSurfacePool>,
    scene_surface_pool_initial_slots: usize,
    scene_surface_pool_max_slots: usize,
    projected_scene_layers: Vec<super::sparkleflinger::CompositionLayer>,
    /// The last stabilized frame of each scope class of a GPU-resident
    /// scene zone, which a class whose layers are all still loading keeps
    /// sampling (Spec 86 §2.2).
    last_zone_frames: HashMap<ZoneClassKey, ProducerFrame>,
    /// The layers whose composition each class's held frame shows.
    zone_composition_identities: HashMap<ZoneClassKey, model::ZoneCompositionIdentity>,
    /// Zones in the current scene pass whose layers matched their held
    /// frame's composition, so they reused it without composing.
    composition_skips: u32,
    /// What each scope class last rendered, for the screens that hold a
    /// picture of it.
    zone_content: HashMap<ZoneClassKey, model::ZoneContent>,
    /// The scene pass in progress, or the last one that ran.
    content_pass: u64,
    next_content_revision: u64,
    #[cfg(all(test, feature = "wgpu"))]
    projected_scene_layer_allocation_count: usize,
    reconciled_dependency_key: Option<SceneDependencyKey>,
    retained_frame: Option<RetainedRenderZoneFrame>,
    zone_sampling_scratch: Vec<ZoneColors>,
    last_effect_error: Option<ZoneEffectError>,
    recovered_effect_error: Option<ZoneEffectError>,
    /// The logged scene render failure's error and whether its frame fell
    /// back to the retained one. Survives `clear_inactive_zones`.
    scene_render_failure: FailureLog<(String, bool)>,
    layer_runtime: LayerRuntimeRegistry,
    combined_led_layout: Arc<SpatialLayout>,
    combined_led_spatial_engine: SpatialEngine,
    empty_led_spatial_engine: SpatialEngine,
    scene_width: u32,
    scene_height: u32,
    #[cfg(all(test, feature = "wgpu"))]
    fail_next_projected_scene_composition: bool,
    #[cfg(all(test, feature = "wgpu"))]
    fail_next_scene_render: bool,
    /// Every scene render fails with this effect error after its zones
    /// render, until cleared.
    #[cfg(all(test, feature = "wgpu"))]
    failing_scene_render_effect_error: Option<ZoneEffectError>,
    #[cfg(all(test, feature = "wgpu"))]
    injected_effect_layer_frames: HashMap<hypercolor_types::layer::SceneLayerId, ProducerFrame>,
    /// Effect renders each layer still reports `Pending` for.
    #[cfg(all(test, feature = "wgpu"))]
    pending_effect_layers: HashMap<hypercolor_types::layer::SceneLayerId, u32>,
    /// Effect layers that draw something else while they load.
    #[cfg(all(test, feature = "wgpu"))]
    stand_in_effect_layers: std::collections::HashSet<hypercolor_types::layer::SceneLayerId>,
}

pub(crate) struct PreparedSceneResize {
    scene_width: u32,
    scene_height: u32,
    scene_surface_pool: Option<RenderSurfacePool>,
    scene_surface_pool_initial_slots: usize,
    scene_surface_pool_max_slots: usize,
    empty_led_layout: Arc<SpatialLayout>,
    empty_led_spatial_engine: SpatialEngine,
}

impl PreparedSceneResize {
    pub(crate) fn prepare_cpu_backing(&mut self) -> Result<(), ZoneRuntimePreparationError> {
        if self.scene_surface_pool.is_none() {
            self.scene_surface_pool = Some(ZoneRuntime::prepare_scene_surface_pool(
                self.scene_width,
                self.scene_height,
                self.scene_surface_pool_initial_slots,
                self.scene_surface_pool_max_slots,
            )?);
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub(crate) enum ZoneRuntimePreparationError {
    #[error(transparent)]
    Surface(#[from] SurfaceResourceError),
    #[error(transparent)]
    Spatial(#[from] SpatialPlanError),
}

impl ZoneRuntime {
    #[cfg(test)]
    pub(crate) fn new(scene_width: u32, scene_height: u32) -> Self {
        Self::try_new(scene_width, scene_height)
            .expect("default scene dimensions must fit available memory")
    }

    pub(crate) fn try_new(
        scene_width: u32,
        scene_height: u32,
    ) -> Result<Self, ZoneRuntimePreparationError> {
        Self::try_with_scene_surface_pool(
            scene_width,
            scene_height,
            SCENE_SURFACE_POOL_INITIAL_SLOTS,
            SCENE_SURFACE_POOL_MAX_SLOTS,
        )
    }

    /// A runtime for an interactive preview lane.
    ///
    /// A lane composes on a GPU device of its own, or on the CPU, and an
    /// effect frame imported into the render thread's device is unreadable
    /// from either. Its effects render to CPU canvases.
    pub(crate) fn try_new_preview(
        scene_width: u32,
        scene_height: u32,
    ) -> Result<Self, ZoneRuntimePreparationError> {
        let mut runtime = Self::try_with_scene_surface_pool(
            scene_width,
            scene_height,
            PREVIEW_SCENE_SURFACE_POOL_INITIAL_SLOTS,
            PREVIEW_SCENE_SURFACE_POOL_MAX_SLOTS,
        )?;
        runtime.effect_pool = EffectPool::cpu_frames_only();
        Ok(runtime)
    }

    fn try_with_scene_surface_pool(
        scene_width: u32,
        scene_height: u32,
        initial_slots: usize,
        max_slots: usize,
    ) -> Result<Self, ZoneRuntimePreparationError> {
        let (combined_led_layout, combined_led_spatial_engine) =
            combined_led_state(empty_zone_layout(scene_width, scene_height))?;
        let empty_led_spatial_engine = combined_led_spatial_engine.clone();
        Ok(Self {
            asset_library: None,
            effect_pool: EffectPool::new(),
            effect_starts: effect_starts::EffectStarts::default(),
            media_producers: HashMap::new(),
            #[cfg(test)]
            media_opens: 0,
            target_canvases: HashMap::new(),
            scene_projection_cache: HashMap::new(),
            spatial_engines: HashMap::new(),
            scope_classes: HashMap::new(),
            class_spatial_engines: HashMap::new(),
            pictured_zones: None,
            scene_picture_wanted: true,
            loading_zones: Vec::new(),
            loading_zones_held: None,
            unrendered_classes: Vec::new(),
            retained_textures_overwritten: false,
            device_surfaces: DeviceSurfaceCache::default(),
            direct_surface_pools: HashMap::new(),
            retained_direct_zone_frames: HashMap::new(),
            retained_materialized_zone_frames: HashMap::new(),
            retained_backdrop_frames: HashMap::new(),
            screen_fades: super::screen_fade::ScreenFades::default(),
            effect_registry_snapshot: None,
            static_layer_surface_cache: StaticLayerSurfaceCache::default(),
            // 8 slots absorbs typical downstream fan-out (watch channel +
            // display-output dispatch + one pin per display worker mid-
            // encode). The higher cap lets preview/display bursts settle
            // into a larger working set instead of reallocating per frame.
            scene_surface_pool: None,
            scene_surface_pool_initial_slots: initial_slots,
            scene_surface_pool_max_slots: max_slots,
            projected_scene_layers: Vec::new(),
            #[cfg(all(test, feature = "wgpu"))]
            projected_scene_layer_allocation_count: 0,
            reconciled_dependency_key: None,
            retained_frame: None,
            last_zone_frames: HashMap::new(),
            zone_composition_identities: HashMap::new(),
            composition_skips: 0,
            zone_content: HashMap::new(),
            content_pass: 0,
            next_content_revision: 0,
            zone_sampling_scratch: Vec::new(),
            last_effect_error: None,
            recovered_effect_error: None,
            scene_render_failure: FailureLog::default(),
            layer_runtime: LayerRuntimeRegistry::default(),
            combined_led_layout,
            combined_led_spatial_engine,
            empty_led_spatial_engine,
            scene_width,
            scene_height,
            #[cfg(all(test, feature = "wgpu"))]
            fail_next_projected_scene_composition: false,
            #[cfg(all(test, feature = "wgpu"))]
            fail_next_scene_render: false,
            #[cfg(all(test, feature = "wgpu"))]
            failing_scene_render_effect_error: None,
            #[cfg(all(test, feature = "wgpu"))]
            injected_effect_layer_frames: HashMap::new(),
            #[cfg(all(test, feature = "wgpu"))]
            pending_effect_layers: HashMap::new(),
            #[cfg(all(test, feature = "wgpu"))]
            stand_in_effect_layers: std::collections::HashSet::new(),
        })
    }

    pub(crate) fn try_resize_scene(
        &mut self,
        scene_width: u32,
        scene_height: u32,
    ) -> Result<(), ZoneRuntimePreparationError> {
        let Some(mut prepared) = self.prepare_scene_resize(scene_width, scene_height)? else {
            return Ok(());
        };
        prepared.prepare_cpu_backing()?;
        self.commit_scene_resize(prepared);
        Ok(())
    }

    pub(crate) fn prepare_scene_resize(
        &self,
        scene_width: u32,
        scene_height: u32,
    ) -> Result<Option<PreparedSceneResize>, ZoneRuntimePreparationError> {
        if self.scene_width == scene_width && self.scene_height == scene_height {
            return Ok(None);
        }
        let (empty_led_layout, empty_led_spatial_engine) =
            combined_led_state(empty_zone_layout(scene_width, scene_height))?;
        Ok(Some(PreparedSceneResize {
            scene_width,
            scene_height,
            scene_surface_pool: None,
            scene_surface_pool_initial_slots: self.scene_surface_pool_initial_slots,
            scene_surface_pool_max_slots: self.scene_surface_pool_max_slots,
            empty_led_layout,
            empty_led_spatial_engine,
        }))
    }

    pub(crate) fn commit_scene_resize(&mut self, prepared: PreparedSceneResize) {
        self.scene_width = prepared.scene_width;
        self.scene_height = prepared.scene_height;
        self.scene_surface_pool = prepared.scene_surface_pool;
        self.retained_frame = None;
        self.reconciled_dependency_key = None;
        self.combined_led_layout = prepared.empty_led_layout;
        self.combined_led_spatial_engine = prepared.empty_led_spatial_engine.clone();
        self.empty_led_spatial_engine = prepared.empty_led_spatial_engine;
    }

    fn prepare_scene_surface_pool(
        scene_width: u32,
        scene_height: u32,
        initial_slots: usize,
        max_slots: usize,
    ) -> Result<RenderSurfacePool, ZoneRuntimePreparationError> {
        let mut pool = RenderSurfacePool::try_with_lazy_slot_count_and_cap(
            SurfaceDescriptor::rgba8888(scene_width, scene_height),
            initial_slots,
            max_slots,
        )?;
        pool.try_dequeue()?
            .expect("prepared scene surface pool must expose an initial slot")
            .release();
        Ok(pool)
    }

    #[cfg(test)]
    pub(crate) fn with_asset_library(
        scene_width: u32,
        scene_height: u32,
        asset_library: Arc<RwLock<AssetLibrary>>,
    ) -> Self {
        Self::try_with_asset_library(scene_width, scene_height, asset_library)
            .expect("default scene dimensions must fit available memory")
    }

    pub(crate) fn try_with_asset_library(
        scene_width: u32,
        scene_height: u32,
        asset_library: Arc<RwLock<AssetLibrary>>,
    ) -> Result<Self, ZoneRuntimePreparationError> {
        let mut runtime = Self::try_new(scene_width, scene_height)?;
        runtime
            .effect_pool
            .set_asset_library(Arc::clone(&asset_library));
        runtime.asset_library = Some(asset_library);
        Ok(runtime)
    }

    pub(crate) fn try_with_asset_library_preview(
        scene_width: u32,
        scene_height: u32,
        asset_library: Arc<RwLock<AssetLibrary>>,
    ) -> Result<Self, ZoneRuntimePreparationError> {
        let mut runtime = Self::try_new_preview(scene_width, scene_height)?;
        runtime
            .effect_pool
            .set_asset_library(Arc::clone(&asset_library));
        runtime.asset_library = Some(asset_library);
        Ok(runtime)
    }

    /// Park every producer while the render loop requests no frames.
    ///
    /// Effect producers quiesce in place. Live media streams decode on a
    /// worker of their own, so they are dropped instead and reconnect when
    /// a layer next renders; a live stream has no past frame worth keeping.
    /// Dropping one joins its decoder, which waits on the stream source, so
    /// the drop runs on a short-lived thread rather than the render thread.
    pub(crate) fn park_producers(&mut self) {
        self.effect_pool.park();
        let live_streams = self
            .media_producers
            .extract_if(|_, cached| cached.producer.is_live_stream())
            .map(|(_, cached)| cached)
            .collect::<Vec<_>>();
        if live_streams.is_empty() {
            return;
        }
        if let Err(error) = std::thread::Builder::new()
            .name("hypercolor-media-park".to_owned())
            .spawn(move || drop(live_streams))
        {
            tracing::warn!(%error, "Could not spawn the live stream teardown thread");
        }
    }

    /// Wait for every media producer to have a frame or a reason it has
    /// none. Media decodes off the render thread, so a layer is loading for
    /// the first frames it is drawn.
    #[cfg(test)]
    pub(crate) fn settle_media_for_test(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while self
            .media_producers
            .values()
            .any(|cached| cached.producer.is_loading())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Whether any producer has not yet shown its current content.
    pub(crate) fn producers_warming(&self) -> bool {
        self.effect_pool.any_warming()
            || self
                .media_producers
                .values()
                .any(|cached| cached.producer.is_loading())
    }

    pub(crate) fn drain_layer_runtime_events(&mut self) -> Vec<HypercolorEvent> {
        self.layer_runtime.drain_events()
    }

    /// Say which zones' previews this frame publishes: the zones a due
    /// zone preview selects, or `None` when no zone preview is due. A zone
    /// with several scope classes has no one frame that is its picture, so
    /// the scene pass makes one for each such zone `zones` selects, and for
    /// no other. Which zones have several classes is read when the pass
    /// renders, so a zone that gains a scope in that pass gets its picture.
    pub(crate) fn request_zone_pictures(&mut self, zones: Option<ZonePreviewSelection>) {
        self.pictured_zones = zones;
    }

    /// Say whether something reads this frame's scene canvas. A scene kept
    /// on the GPU projects its zones into one only when it does; LEDs and
    /// screens never read it. A runtime that is never told composes it on
    /// every pass.
    pub(crate) fn request_scene_picture(&mut self, wanted: bool) {
        self.scene_picture_wanted = wanted;
    }

    /// Say which zones' LEDs hold their last colors this frame while the zone
    /// loads, as a transition has the zones it moves do.
    pub(crate) fn hold_loading_zones(&mut self, held: Option<&TransitionScope>) {
        self.loading_zones_held = held.cloned();
    }

    /// Whether a zone of `scope` that renders into the scene is still loading.
    pub(crate) fn scene_loading(&self, zones: &[Zone], scope: &TransitionScope) -> bool {
        zones
            .iter()
            .filter(|zone| zone_contributes_to_scene_canvas(zone) && scope.includes(zone.id))
            .any(|zone| self.loading_zones.contains(&zone.id))
    }

    /// Whether this frame's LEDs hold `zone_id`'s last colors.
    pub(crate) fn holds_zone(&self, zone_id: ZoneId) -> bool {
        self.loading_zones_held
            .as_ref()
            .is_some_and(|scope| scope.includes(zone_id))
            && self.loading_zones.contains(&zone_id)
    }

    /// The LED outputs that keep their last colors this frame: those of a
    /// zone held while it loads, and those whose layers drew nothing.
    pub(crate) fn held_outputs<'a>(&self, zones: &'a [Zone]) -> HashSet<&'a str> {
        let mut held = HashSet::new();
        for zone in zones {
            let classes = multi_class(&self.scope_classes, zone.id);
            let whole_zone = self.holds_zone(zone.id);
            for (index, output) in zone.layout.zones.iter().enumerate() {
                let class = classes.map_or(ScopeClassIndex::BASE, |classes| {
                    classes.class_of_output(index)
                });
                if whole_zone
                    || self
                        .unrendered_classes
                        .contains(&ZoneClassKey::new(zone.id, class))
                {
                    held.insert(output.id.as_str());
                }
            }
        }
        held
    }

    /// Forget which zones were loading: a frame that renders none shows all
    /// it has.
    pub(crate) fn forget_loading_zones(&mut self) {
        self.loading_zones.clear();
        self.unrendered_classes.clear();
    }

    /// Adopt the layout-device bindings the output stage routes LEDs with,
    /// so touches resolve to the canvas point their device's LEDs sample.
    pub(crate) fn observe_device_bindings<'a>(
        &mut self,
        generation: u64,
        bindings: impl Iterator<Item = (&'a str, DeviceId)>,
    ) {
        self.device_surfaces.observe_bindings(generation, bindings);
    }
}

mod device_surfaces;
mod display_retention;
mod effect_errors;
mod effect_starts;
mod frame_helpers;
mod layer_rendering;
mod model;
mod projection;
mod reconcile;
mod zone_state;
pub(crate) use reconcile::PreparedZoneReconcile;
#[cfg(feature = "wgpu")]
pub(crate) use scene_retention::RetainedOutputFrame;
mod render_pass;
mod scene_assembly;
mod scene_output;
mod scene_retention;
mod scope_classes;
mod surface_pools;
#[cfg(test)]
mod tests;
