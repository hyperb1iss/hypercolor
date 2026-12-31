//! Spatial layout catalog, mutation, activation, and durability authority.

mod auto_layout;
mod catalog;
mod control;
mod convergence;
mod exclusions;
pub(crate) mod portable;
pub(crate) mod portable_renderer;
mod publication;
mod render_canvas;
mod workflows;

use std::collections::{HashMap, HashSet};
#[cfg(feature = "persistence-test-hooks")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "persistence-test-hooks")]
use std::sync::Mutex as StdMutex;

use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::device::manager::OutputRoutes;
use hypercolor_types::api::layouts::LayoutSummary;
use hypercolor_types::canvas::SurfaceDescriptor;
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::HypercolorEvent;
use hypercolor_types::scene::{Zone, ZoneId, ZoneRecord};
use hypercolor_types::spatial::{Output, SamplingMode, SpatialLayout};
#[cfg(feature = "persistence-test-hooks")]
use tokio::sync::{Notify, RwLock, Semaphore};

use crate::discovery::DiscoveryRuntime;
use crate::domain::context::RuntimeSessionProjection;
use crate::domain::context::{
    PersistedRuntimeSessionDeviceBindingMigration, RuntimeSessionDeviceBindingMigration,
};
use crate::domain::device_binding::{
    DeviceBindingRemaps, MigrationPersistence, PersistedBindingEvidence,
};
use crate::domain::scene::{
    PersistedSceneDeviceBindingMigration, SceneDeviceBindingMigration,
    SceneDeviceBindingMigrationPublication, SceneService,
};
use crate::domain::spatial::SpatialService;
use crate::domain::{DomainError, ResourceKind};
use crate::layout_auto_exclusions;
use crate::network::DaemonDriverHost;
#[cfg(feature = "persistence-test-hooks")]
use crate::scene_transactions::LayoutPublicationTestExecutor;
use crate::scene_transactions::{
    LayoutTransactionRejection, LayoutUpdateError, LayoutUpdateGuard, SceneActivationGuard,
    SceneTransactionQueue,
};

use self::catalog::{
    LayoutCatalog, LayoutCatalogBindingMigration, LayoutCatalogBindingPublication,
    PersistedLayoutCatalogBindingMigration,
};
pub(crate) use self::control::ConnectionLease;
use self::convergence::LayoutConvergence;
use self::exclusions::{
    LayoutExclusions, LayoutExclusionsBindingMigration, LayoutExclusionsBindingPublication,
    PersistedLayoutExclusionsBindingMigration,
};
use self::publication::{ActiveLayoutBindingMigration, LayoutPublication};
pub(crate) use self::render_canvas::RenderCanvas;

pub(crate) struct LayoutDeviceBindingMigration {
    update_guard: LayoutUpdateGuard,
    catalog: Option<LayoutCatalogBindingMigration>,
    exclusions: Option<LayoutExclusionsBindingMigration>,
    scene: SceneDeviceBindingMigration,
    runtime: RuntimeSessionDeviceBindingMigration,
    active: Option<ActiveLayoutBindingMigration>,
    migrated: usize,
}

pub(crate) struct PersistedLayoutDeviceBindingMigration {
    update_guard: LayoutUpdateGuard,
    catalog: Option<PersistedLayoutCatalogBindingMigration>,
    exclusions: Option<PersistedLayoutExclusionsBindingMigration>,
    scene: PersistedSceneDeviceBindingMigration,
    _runtime: PersistedRuntimeSessionDeviceBindingMigration,
    active: Option<ActiveLayoutBindingMigration>,
    migrated: usize,
}

pub(crate) struct LayoutDeviceBindingPublication {
    _update_guard: LayoutUpdateGuard,
    catalog: Option<LayoutCatalogBindingPublication>,
    exclusions: Option<LayoutExclusionsBindingPublication>,
    scene: SceneDeviceBindingMigrationPublication,
    active: Option<ActiveLayoutBindingMigration>,
    migrated: usize,
}

/// What mirroring a primary-zone Save into the active layout did.
#[derive(Debug)]
pub(crate) struct MirroredZoneSave {
    /// Whether a layout was published.
    pub(crate) published: bool,
    /// What that publication committed to the scene, when it committed.
    pub(crate) scene_commit: Option<crate::domain::scene::LayoutSceneReceipt>,
}

/// Check the final partition across all zones. Existing conflicts can be
/// repaired independently, even when several predate the device's topology.
pub(super) fn validate_placement_changes<'a>(
    routes: &OutputRoutes,
    previous: impl IntoIterator<Item = &'a Output>,
    candidate: impl IntoIterator<Item = &'a Output>,
) -> Result<(), DomainError> {
    let previous: HashMap<_, _> = previous
        .into_iter()
        .map(|output| (&output.id, output))
        .collect();
    let outputs: Vec<_> = candidate.into_iter().collect();
    let mut ids = HashSet::with_capacity(outputs.len());
    for output in &outputs {
        if !ids.insert(&output.id) {
            return Err(DomainError::validation(format!(
                "Output {} is placed more than once.",
                output.id
            )));
        }
        if previous.get(&output.id).is_some_and(|prior| {
            prior.shares_segment(output) && prior.led_run() == output.led_run()
        }) {
            continue;
        }
        if let Some(other) = outputs
            .iter()
            .find(|other| other.id != output.id && routes.overlap(output, other))
        {
            return Err(DomainError::validation(format!(
                "{} ({}) and {} ({}) drive the same LEDs. Remove one placement or choose a different segment.",
                output.name, output.id, other.name, other.id
            )));
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct LayoutRuntime {
    discovery: DiscoveryRuntime,
    driver_host: Arc<DaemonDriverHost>,
}

impl LayoutRuntime {
    pub(crate) fn new(discovery: DiscoveryRuntime, driver_host: Arc<DaemonDriverHost>) -> Self {
        Self {
            discovery,
            driver_host,
        }
    }

    const fn discovery(&self) -> &DiscoveryRuntime {
        &self.discovery
    }

    fn driver_host(&self) -> Arc<DaemonDriverHost> {
        Arc::clone(&self.driver_host)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutPersistenceStatus {
    Synchronized,
    Pending,
}

pub(crate) struct LayoutMutationResult<T> {
    pub data: T,
    pub persistence: LayoutPersistenceStatus,
}

#[cfg(feature = "persistence-test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutMutationTestPoint {
    BeforeGuard,
    AfterMemoryMutation,
    AfterRendererMutation,
    AfterWorkflow,
}

#[cfg(feature = "persistence-test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutMutationTestOperation {
    Create,
    Update,
    Apply,
    Preview,
    Delete,
    ConfigResize,
    SimulatorPrune,
}

#[cfg(feature = "persistence-test-hooks")]
#[derive(Debug)]
pub struct LayoutMutationTestBarrier {
    entered: Notify,
    release: Semaphore,
}

#[cfg(feature = "persistence-test-hooks")]
impl LayoutMutationTestBarrier {
    pub async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub fn release(&self) {
        self.release.add_permits(1);
    }
}

#[cfg(feature = "persistence-test-hooks")]
#[derive(Debug, Clone, Default)]
pub struct LayoutMutationTestHooks {
    barriers: Arc<StdMutex<HashMap<LayoutMutationTestKey, Arc<LayoutMutationTestBarrier>>>>,
}

#[cfg(feature = "persistence-test-hooks")]
pub struct LayoutTestFixture<'a> {
    context: &'a LayoutContext,
}

/// Narrow test composition facade for exercising complete layout workflows.
#[cfg(feature = "persistence-test-hooks")]
#[doc(hidden)]
pub struct LayoutTestWorkflows<'a> {
    context: &'a LayoutContext,
}

#[cfg(feature = "persistence-test-hooks")]
impl<'a> LayoutTestFixture<'a> {
    #[must_use]
    pub fn hooks(&self) -> &'a LayoutMutationTestHooks {
        &self.context.test_hooks
    }

    #[must_use]
    pub fn catalog(&self) -> &'a RwLock<HashMap<String, SpatialLayout>> {
        self.context.catalog.entries()
    }

    #[must_use]
    pub fn catalog_path(&self) -> &'a Path {
        self.context.catalog.path()
    }

    #[must_use]
    pub fn auto_exclusions(&self) -> &'a RwLock<layout_auto_exclusions::LayoutAutoExclusionStore> {
        self.context.exclusions.entries()
    }

    pub fn replace_current(&self, layout: SpatialLayout) {
        self.context.publication.replace_current(layout);
    }

    pub fn append_auto_zones(
        &self,
        layout: &mut SpatialLayout,
        layout_device_id: &str,
        device_info: &hypercolor_types::device::DeviceInfo,
    ) -> usize {
        auto_layout::append_auto_layout_zones_for_device(layout, layout_device_id, device_info)
    }

    pub fn reconcile_auto_zones(
        &self,
        layout: &mut SpatialLayout,
        layout_device_id: &str,
        device_info: &hypercolor_types::device::DeviceInfo,
    ) -> usize {
        auto_layout::reconcile_auto_layout_zones_for_device(layout, layout_device_id, device_info)
    }
}

#[cfg(feature = "persistence-test-hooks")]
impl LayoutTestWorkflows<'_> {
    /// Exercise the same canvas authority workflow as a live render config update.
    pub async fn resize_active_canvas(&self, width: u32, height: u32) -> Result<bool, String> {
        self.context
            .resize_active_canvas(width, height)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn publish(&self, layout: SpatialLayout) -> Result<(), String> {
        let guard = self.context.acquire_update_guard().await;
        self.context
            .publication
            .apply_prepared_under_guard(&guard, layout)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn sync_active_layout_for_renderable_devices(
        &self,
        runtime: DiscoveryRuntime,
        limit_to_devices: Option<HashSet<DeviceId>>,
    ) {
        self.context
            .sync_active_layout_for_renderable_devices(runtime, limit_to_devices)
            .await;
    }

    pub async fn sync_connectivity(
        &self,
        runtime: DiscoveryRuntime,
        limit_to_devices: Option<HashSet<DeviceId>>,
    ) {
        self.context
            .sync_connectivity(runtime, limit_to_devices)
            .await;
    }
}

#[cfg(feature = "persistence-test-hooks")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LayoutMutationTestKey {
    point: LayoutMutationTestPoint,
    operation: LayoutMutationTestOperation,
    reference: String,
}

#[cfg(feature = "persistence-test-hooks")]
impl LayoutMutationTestHooks {
    pub fn install(
        &self,
        point: LayoutMutationTestPoint,
        operation: LayoutMutationTestOperation,
        reference: impl Into<String>,
    ) -> Arc<LayoutMutationTestBarrier> {
        let barrier = Arc::new(LayoutMutationTestBarrier {
            entered: Notify::new(),
            release: Semaphore::new(0),
        });
        self.barriers
            .lock()
            .expect("layout mutation test hooks should lock")
            .insert(
                LayoutMutationTestKey {
                    point,
                    operation,
                    reference: reference.into(),
                },
                Arc::clone(&barrier),
            );
        barrier
    }

    async fn wait(
        &self,
        point: LayoutMutationTestPoint,
        operation: LayoutMutationTestOperation,
        reference: &str,
    ) {
        let barrier = self
            .barriers
            .lock()
            .expect("layout mutation test hooks should lock")
            .remove(&LayoutMutationTestKey {
                point,
                operation,
                reference: reference.to_owned(),
            });
        if let Some(barrier) = barrier {
            barrier.entered.notify_one();
            let _permit = barrier
                .release
                .acquire()
                .await
                .expect("layout mutation test barrier should remain open");
        }
    }
}

pub(crate) struct LayoutContextResources {
    layouts: HashMap<String, SpatialLayout>,
    layouts_path: PathBuf,
    layout_auto_exclusions: layout_auto_exclusions::LayoutAutoExclusionStore,
    layout_auto_exclusions_path: PathBuf,
    render_canvas: RenderCanvas,
}

impl LayoutContextResources {
    /// `render_canvas` is the configured render resolution; every stored
    /// layout is put on it, whatever size it was saved with.
    pub(crate) fn new(
        mut layouts: HashMap<String, SpatialLayout>,
        layouts_path: PathBuf,
        layout_auto_exclusions: layout_auto_exclusions::LayoutAutoExclusionStore,
        layout_auto_exclusions_path: PathBuf,
        render_canvas: RenderCanvas,
    ) -> Self {
        stamp_catalog(&mut layouts, &render_canvas);
        Self {
            layouts,
            layouts_path,
            layout_auto_exclusions,
            layout_auto_exclusions_path,
            render_canvas,
        }
    }

    /// Load the stored catalog. `default_layout` carries the configured
    /// render resolution, which every stored layout takes on load: a layout
    /// saved at another size (before layouts stopped carrying one) is
    /// rewritten instead of changing the resolution when it is applied.
    pub(crate) fn load(
        layouts_path: PathBuf,
        layout_auto_exclusions_path: PathBuf,
        default_layout: &SpatialLayout,
    ) -> Self {
        let render_canvas =
            RenderCanvas::new(default_layout.canvas_width, default_layout.canvas_height);
        let mut layouts = crate::layout_store::load(&layouts_path).unwrap_or_else(|error| {
            tracing::warn!(
                path = %layouts_path.display(),
                %error,
                "Failed to load persisted layouts; starting with empty store"
            );
            HashMap::new()
        });
        let legacy_sizes = layouts
            .values()
            .any(|layout| layout.canvas_width != 0 || layout.canvas_height != 0);
        let resized = stamp_catalog(&mut layouts, &render_canvas);
        if legacy_sizes {
            if let Err(error) = crate::layout_store::save(&layouts_path, &layouts) {
                tracing::warn!(
                    path = %layouts_path.display(),
                    %error,
                    "Failed to persist layouts moved onto the render resolution"
                );
            } else {
                tracing::info!(
                    path = %layouts_path.display(),
                    resized,
                    "Moved stored layouts onto the render resolution"
                );
            }
        }
        if crate::layout_store::ensure_default_layout(&mut layouts, default_layout) {
            if let Err(error) = crate::layout_store::save(&layouts_path, &layouts) {
                tracing::warn!(
                    path = %layouts_path.display(),
                    %error,
                    "Failed to persist inserted default layout"
                );
            } else {
                tracing::info!(
                    path = %layouts_path.display(),
                    "Inserted missing default layout into persisted layout store"
                );
            }
        }
        let layout_auto_exclusions = layout_auto_exclusions::load(&layout_auto_exclusions_path)
            .unwrap_or_else(|error| {
                tracing::warn!(
                    path = %layout_auto_exclusions_path.display(),
                    %error,
                    "Failed to load layout auto-exclusions; starting with empty store"
                );
                HashMap::new()
            });
        tracing::info!(
            path = %layouts_path.display(),
            count = layouts.len(),
            "Layout store ready"
        );
        tracing::info!(
            path = %layout_auto_exclusions_path.display(),
            "Layout auto-exclusion store ready"
        );
        Self::new(
            layouts,
            layouts_path,
            layout_auto_exclusions,
            layout_auto_exclusions_path,
            render_canvas,
        )
    }

    pub(crate) fn catalog(&self) -> &HashMap<String, SpatialLayout> {
        &self.layouts
    }

    /// See [`layout_auto_exclusions::rehome`].
    pub(crate) fn rehome_exclusions(&mut self, zones: &[ZoneRecord]) {
        layout_auto_exclusions::rehome(
            &self.layout_auto_exclusions_path,
            &mut self.layout_auto_exclusions,
            zones,
        );
    }
}

#[derive(Clone)]
pub struct LayoutContext {
    control: Arc<control::ZoneControl>,
    catalog: LayoutCatalog,
    exclusions: LayoutExclusions,
    publication: LayoutPublication,
    convergence: LayoutConvergence,
    events: Arc<HypercolorBus>,
    render_canvas: RenderCanvas,
    #[cfg(feature = "persistence-test-hooks")]
    test_hooks: LayoutMutationTestHooks,
}

impl LayoutContext {
    pub(crate) fn new(
        resources: LayoutContextResources,
        spatial: SpatialService,
        scenes: SceneService,
        transactions: SceneTransactionQueue,
        runtime_state_path: PathBuf,
        runtime_projection: RuntimeSessionProjection,
    ) -> Self {
        let catalog = LayoutCatalog::new(resources.layouts, resources.layouts_path);
        let events = Arc::clone(scenes.event_bus());
        let exclusions = LayoutExclusions::new(
            resources.layout_auto_exclusions,
            resources.layout_auto_exclusions_path,
            scenes.clone(),
        );
        let render_canvas = resources.render_canvas;
        let publication = LayoutPublication::new(
            spatial,
            scenes,
            transactions,
            runtime_state_path,
            runtime_projection,
            render_canvas.clone(),
        );
        let convergence = LayoutConvergence::new(
            catalog.clone(),
            exclusions.clone(),
            publication.clone(),
            Arc::clone(&events),
        );
        Self {
            control: Arc::default(),
            catalog,
            exclusions,
            publication,
            convergence,
            events,
            render_canvas,
            #[cfg(feature = "persistence-test-hooks")]
            test_hooks: LayoutMutationTestHooks::default(),
        }
    }

    /// Publish one [`HypercolorEvent::LayoutChanged`] for a persisted
    /// catalog mutation or an active-layout switch.
    ///
    /// `current` is the layout the change touched; `previous` is the
    /// layout that was active before, present only when the active
    /// selection moved. Workflows call this after the store write and
    /// any active publication have landed, so a subscriber that re-reads
    /// the catalog on receipt sees the state the event describes.
    fn publish_layout_changed(&self, previous: Option<String>, current: String) {
        self.events
            .publish(HypercolorEvent::LayoutChanged { previous, current });
    }

    pub(crate) async fn collect_binding_evidence(&self) -> PersistedBindingEvidence {
        let mut evidence = PersistedBindingEvidence::default();
        for layout in self.catalog.entries().read().await.values() {
            evidence.observe_layout(layout);
        }
        let scenes = self.publication.scenes().snapshot().await;
        for scene in scenes.list() {
            for zone in &scene.zones {
                evidence.observe_layout(&zone.layout);
                evidence.observe_display_target(zone);
            }
        }
        for zone in scenes.default_display_zones() {
            evidence.observe_layout(&zone.layout);
            evidence.observe_display_target(zone);
        }
        evidence
    }

    pub(crate) async fn prepare_device_binding_migration(
        &self,
        remaps: &DeviceBindingRemaps,
    ) -> anyhow::Result<LayoutDeviceBindingMigration> {
        let update_guard = self.acquire_update_guard().await;
        let runtime = self
            .publication
            .begin_runtime_device_binding_migration()
            .await;
        let scene = self
            .publication
            .scenes()
            .prepare_device_binding_migration(remaps)
            .await?;
        let migrated = scene.migrated();
        let runtime = runtime
            .prepare(scene.candidate())
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let catalog = self.catalog.prepare_binding_migration(remaps).await?;
        let exclusions = self.exclusions.prepare_binding_migration(remaps).await?;
        let active = self
            .publication
            .prepare_active_binding_migration(remaps)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(LayoutDeviceBindingMigration {
            update_guard,
            catalog,
            exclusions,
            scene,
            runtime,
            active,
            migrated,
        })
    }

    pub(crate) async fn prepare_device_binding_publication(
        &self,
        migration: PersistedLayoutDeviceBindingMigration,
    ) -> anyhow::Result<LayoutDeviceBindingPublication> {
        if let Some(active) = migration.active.as_ref() {
            anyhow::ensure!(
                self.publication.active_binding_migration_is_current(active),
                "device binding migration was superseded by a newer active layout"
            );
        }
        let catalog = match migration.catalog {
            Some(catalog) => Some(self.catalog.prepare_binding_publication(catalog).await?),
            None => None,
        };
        let exclusions = match migration.exclusions {
            Some(exclusions) => Some(
                self.exclusions
                    .prepare_binding_publication(exclusions)
                    .await?,
            ),
            None => None,
        };
        let scene = self
            .publication
            .scenes()
            .prepare_device_binding_migration_publication(migration.scene)
            .await?;
        Ok(LayoutDeviceBindingPublication {
            _update_guard: migration.update_guard,
            catalog,
            exclusions,
            scene,
            active: migration.active,
            migrated: migration.migrated,
        })
    }

    pub(crate) async fn converge_persisted_device_binding(
        &self,
        migration: &PersistedLayoutDeviceBindingMigration,
    ) -> anyhow::Result<()> {
        let Some(active) = migration.active.as_ref() else {
            return Ok(());
        };
        self.publication
            .apply_renderer_only_under_guard(&migration.update_guard, active.candidate_layout())
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }

    #[cfg(feature = "persistence-test-hooks")]
    #[allow(
        clippy::too_many_arguments,
        reason = "the fixture mirrors the production composition boundary"
    )]
    pub fn new_test_context(
        layouts: HashMap<String, SpatialLayout>,
        layouts_path: PathBuf,
        layout_auto_exclusions: layout_auto_exclusions::LayoutAutoExclusionStore,
        layout_auto_exclusions_path: PathBuf,
        spatial: SpatialService,
        scenes: SceneService,
        transactions: SceneTransactionQueue,
        runtime_state_path: PathBuf,
    ) -> Self {
        let output_power = crate::output_power::OutputPower::new(
            crate::device_settings::DeviceSettingsStore::new(
                runtime_state_path.with_file_name("device-settings.json"),
            ),
        );
        let projection =
            RuntimeSessionProjection::new(scenes.clone(), spatial.clone(), output_power);
        let current = spatial.layout();
        let render_canvas = RenderCanvas::new(current.canvas_width, current.canvas_height);
        Self::new(
            LayoutContextResources::new(
                layouts,
                layouts_path,
                layout_auto_exclusions,
                layout_auto_exclusions_path,
                render_canvas,
            ),
            spatial,
            scenes,
            transactions,
            runtime_state_path,
            projection,
        )
    }

    /// Create a narrow facade that drives the production layout workflows.
    #[cfg(feature = "persistence-test-hooks")]
    #[doc(hidden)]
    #[must_use]
    pub const fn test_workflows(&self) -> LayoutTestWorkflows<'_> {
        LayoutTestWorkflows { context: self }
    }

    #[cfg(feature = "persistence-test-hooks")]
    #[doc(hidden)]
    #[must_use]
    pub fn layout_publication_test_executor(&self) -> LayoutPublicationTestExecutor {
        self.publication.test_executor()
    }

    pub(crate) async fn restore_startup_layout(
        &self,
        layout_id: &str,
    ) -> Result<Option<SpatialLayout>, DomainError> {
        let Some(layout) = self.catalog.entries().read().await.get(layout_id).cloned() else {
            return Ok(None);
        };
        self.publication
            .restore_startup_layout(layout.clone())
            .await?;
        Ok(Some(layout))
    }

    /// Adopt into `layout` the outputs a persisted primary zone holds that
    /// it lacks; see [`auto_layout::adopt_primary_zone_outputs`].
    pub(crate) fn adopt_primary_zone_outputs(
        &self,
        layout: &mut SpatialLayout,
        zones: &[Zone],
    ) -> usize {
        auto_layout::adopt_primary_zone_outputs(layout, zones)
    }

    /// Publish a layout the startup restore merged (the store's entry plus
    /// outputs the persisted scene held) and write it back to the catalog so
    /// the two agree from now on.
    pub(crate) async fn adopt_startup_layout(
        &self,
        layout: SpatialLayout,
    ) -> Result<(), DomainError> {
        self.catalog
            .entries()
            .write()
            .await
            .insert(layout.id.clone(), layout.clone());
        self.catalog.persist_best_effort().await;
        self.publication.restore_startup_layout(layout).await
    }

    pub(crate) async fn acquire_scene_activation_guard(&self) -> SceneActivationGuard {
        self.publication.acquire_scene_activation_guard().await
    }

    pub(crate) async fn acquire_update_guard(&self) -> LayoutUpdateGuard {
        self.publication.acquire_update_guard().await
    }

    /// Publish `layout` through the renderer, answering with what the
    /// publication committed to the scene.
    pub(crate) async fn admit_persisted_update_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        layout: SpatialLayout,
        runtime: &LayoutRuntime,
    ) -> Result<Option<crate::domain::scene::LayoutSceneReceipt>, LayoutUpdateError> {
        self.publication
            .admit_persisted_under_guard(guard, layout, runtime.driver_host())
            .await
    }

    pub(crate) async fn apply_selected_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        layout: SpatialLayout,
        expected: super::scene_activation::ObservedScene,
        runtime: &LayoutRuntime,
    ) -> super::scene_activation::SelectedLayoutOutcome {
        self.publication
            .apply_selected_under_guard(guard, layout, expected, runtime.driver_host())
            .await
    }

    pub(crate) async fn converge_persisted_update(
        &self,
        runtime: &LayoutRuntime,
    ) -> LayoutPersistenceStatus {
        self.sync_connectivity(runtime.discovery().clone(), None)
            .await;
        self.publication
            .persist_convergence(runtime.driver_host())
            .await
    }

    pub(crate) async fn resolved_layout_device_id(
        &self,
        runtime: &LayoutRuntime,
        device_info: &hypercolor_types::device::DeviceInfo,
    ) -> String {
        self.convergence
            .resolved_layout_device_id(runtime.discovery(), device_info)
            .await
    }

    /// Placement can precede connection. Complete the live routes with the
    /// hardware topology discovery used to offer the available segments.
    pub(crate) async fn output_routes(&self, runtime: &LayoutRuntime) -> OutputRoutes {
        use hypercolor_core::device::manager::SegmentRange;

        let discovery = runtime.discovery();
        let mut routes = discovery.backend_manager.lock().await.output_routes();
        let logical = discovery.logical_devices.read().await.clone();
        for device in discovery.device_registry.list().await {
            for entry in logical
                .values()
                .filter(|entry| entry.physical_device_id == device.info.id)
            {
                let segment = SegmentRange::new(entry.led_start as usize, entry.led_count as usize);
                routes.include_device(entry.id.clone(), &device.info, Some(segment));
            }
            let id = self.resolved_layout_device_id(runtime, &device.info).await;
            routes.include_device(id, &device.info, None);
        }
        routes
    }

    pub(crate) async fn layout_outputs_for(
        &self,
        runtime: &LayoutRuntime,
        requested_layout_id: &str,
    ) -> Vec<Output> {
        self.convergence
            .layout_outputs_for(
                runtime.discovery(),
                requested_layout_id,
                self.render_canvas.get(),
            )
            .await
    }

    /// The panels among `outputs` whose device has not been seen yet.
    pub(crate) async fn absent_screen_surfaces(
        &self,
        runtime: &LayoutRuntime,
        outputs: &[Output],
    ) -> hypercolor_core::scene::screens::ScreenSurfaces {
        self.convergence
            .absent_screen_surfaces(runtime.discovery(), outputs)
            .await
    }

    /// Every registered screen, as the scene manager's surface table.
    pub(crate) async fn known_screen_surfaces(
        &self,
        runtime: &LayoutRuntime,
    ) -> hypercolor_core::scene::screens::ScreenSurfaces {
        self.convergence
            .known_screen_surfaces(runtime.discovery())
            .await
    }

    pub(crate) async fn active_layout_targets_enabled_device(
        &self,
        runtime: &DiscoveryRuntime,
        physical_id: DeviceId,
        layout_device_id: &str,
    ) -> bool {
        if self.is_released(physical_id) {
            return false;
        }
        self.convergence
            .active_layout_targets_enabled_device(runtime, physical_id, layout_device_id)
            .await
    }

    pub(crate) async fn sync_connectivity(
        &self,
        runtime: DiscoveryRuntime,
        limit_to_devices: Option<HashSet<DeviceId>>,
    ) {
        self.convergence
            .sync_connectivity(runtime, limit_to_devices)
            .await;
    }

    pub(crate) async fn sync_runtime_connectivity(&self, runtime: &LayoutRuntime) {
        self.sync_connectivity(runtime.discovery().clone(), None)
            .await;
    }

    pub(crate) async fn sync_active_layout_for_renderable_devices(
        &self,
        runtime: DiscoveryRuntime,
        limit_to_devices: Option<HashSet<DeviceId>>,
    ) {
        self.convergence
            .sync_active_layout(runtime, limit_to_devices)
            .await;
    }

    pub(crate) async fn persist_catalog_best_effort(&self) {
        self.catalog.persist_best_effort().await;
    }

    /// Reconcile discovery exclusions after zone layouts change.
    pub async fn reconcile_zone_auto_exclusions(
        &self,
        previous_zones: &[ZoneRecord],
        updated_zones: &[ZoneRecord],
    ) {
        let context = self.clone();
        let previous_zones = previous_zones.to_vec();
        let updated_zones = updated_zones.to_vec();
        if let Err(error) = crate::audit_log::spawn_attributed(async move {
            context
                .exclusions
                .reconcile_zones(&previous_zones, &updated_zones)
                .await;
        })
        .await
        {
            tracing::warn!(%error, "zone layout exclusion reconciliation failed");
        }
    }

    /// Drop discovery exclusions owned by a removed zone.
    pub async fn remove_zone_auto_exclusions(&self, zone_id: ZoneId) {
        let context = self.clone();
        if let Err(error) = crate::audit_log::spawn_attributed(async move {
            context.exclusions.remove_zone(zone_id).await;
        })
        .await
        {
            tracing::warn!(%error, "zone layout exclusion removal failed");
        }
    }

    #[cfg(feature = "persistence-test-hooks")]
    /// Create the explicit non-production layout fixture capability.
    pub fn test_fixture(&self) -> LayoutTestFixture<'_> {
        LayoutTestFixture { context: self }
    }

    #[cfg(feature = "persistence-test-hooks")]
    /// Wait at one installed persistence integration barrier.
    pub(crate) async fn wait_test_hook(
        &self,
        point: LayoutMutationTestPoint,
        operation: LayoutMutationTestOperation,
        reference: &str,
    ) {
        self.test_hooks.wait(point, operation, reference).await;
    }

    #[cfg(not(feature = "persistence-test-hooks"))]
    fn wait_test_hook(
        &self,
        _point: LayoutMutationTestPoint,
        _operation: LayoutMutationTestOperation,
        _reference: &str,
    ) -> std::future::Ready<()> {
        std::future::ready(())
    }
}

impl LayoutDeviceBindingMigration {
    pub(crate) fn persist(
        self,
    ) -> (
        Option<PersistedLayoutDeviceBindingMigration>,
        Vec<MigrationPersistence>,
    ) {
        let Self {
            update_guard,
            catalog,
            exclusions,
            scene,
            runtime,
            active,
            migrated,
        } = self;
        let mut persistence = Vec::new();
        let (scene, scene_persistence) = scene.admit().persist();
        let stop = !matches!(scene_persistence, MigrationPersistence::Durable);
        persistence.push(scene_persistence);
        if stop {
            return (None, persistence);
        }
        let (runtime, runtime_persistence) = runtime.admit().persist();
        let stop = !matches!(runtime_persistence, MigrationPersistence::Durable);
        persistence.push(runtime_persistence);
        if stop {
            return (None, persistence);
        }
        let (exclusions, exclusion_persistence) = exclusions.map_or_else(
            || (None, MigrationPersistence::Durable),
            |migration| {
                let (persisted, persistence) = migration.admit().persist();
                (Some(persisted), persistence)
            },
        );
        let stop = !matches!(exclusion_persistence, MigrationPersistence::Durable);
        persistence.push(exclusion_persistence);
        if stop {
            return (None, persistence);
        }
        let (catalog, catalog_persistence) = catalog.map_or_else(
            || (None, MigrationPersistence::Durable),
            |migration| {
                let (persisted, persistence) = migration.admit().persist();
                (Some(persisted), persistence)
            },
        );
        let stop = !matches!(catalog_persistence, MigrationPersistence::Durable);
        persistence.push(catalog_persistence);
        if stop {
            return (None, persistence);
        }
        (
            Some(PersistedLayoutDeviceBindingMigration {
                update_guard,
                catalog,
                exclusions,
                scene,
                _runtime: runtime,
                active,
                migrated,
            }),
            persistence,
        )
    }
}

impl LayoutDeviceBindingPublication {
    pub(crate) fn publish(&mut self, context: &LayoutContext) -> usize {
        let mut migrated = self.migrated;
        let mut rebound_layout_ids = Vec::new();
        if let Some(catalog) = self.catalog.as_mut() {
            let (count, layout_ids) = catalog.publish();
            migrated += count;
            rebound_layout_ids = layout_ids;
        }
        if let Some(exclusions) = self.exclusions.as_mut() {
            migrated += exclusions.publish();
        }
        let _ = context
            .publication
            .scenes()
            .publish_device_binding_migration(&mut self.scene);
        if let Some(active) = self.active.take() {
            context.publication.publish_active_binding_migration(active);
        }
        for layout_id in rebound_layout_ids {
            context.publish_layout_changed(None, layout_id);
        }
        migrated
    }
}

#[cfg(not(feature = "persistence-test-hooks"))]
#[derive(Clone, Copy)]
enum LayoutMutationTestPoint {
    BeforeGuard,
    AfterMemoryMutation,
    AfterRendererMutation,
    AfterWorkflow,
}

#[cfg(not(feature = "persistence-test-hooks"))]
#[derive(Clone, Copy)]
enum LayoutMutationTestOperation {
    Create,
    Update,
    Apply,
    Preview,
    Delete,
    ConfigResize,
    SimulatorPrune,
}

async fn await_layout_workflow<T>(
    workflow: tokio::task::JoinHandle<Result<T, DomainError>>,
) -> Result<T, DomainError> {
    workflow.await.map_err(|error| {
        DomainError::Internal(anyhow::anyhow!("layout mutation workflow failed: {error}"))
    })?
}

/// Put every stored layout on the render canvas. Returns how many changed.
fn stamp_catalog(
    layouts: &mut HashMap<String, SpatialLayout>,
    render_canvas: &RenderCanvas,
) -> usize {
    layouts
        .values_mut()
        .map(|layout| render_canvas.stamp(layout))
        .filter(|changed| *changed)
        .count()
}

fn layout_summary(layout: &SpatialLayout, is_active: bool) -> LayoutSummary {
    LayoutSummary {
        id: layout.id.clone(),
        name: layout.name.clone(),
        zone_count: layout.zones.len(),
        is_active,
    }
}

fn resolve_layout_key(
    layouts: &HashMap<String, SpatialLayout>,
    id_or_name: &str,
) -> Result<String, DomainError> {
    if layouts.contains_key(id_or_name) {
        return Ok(id_or_name.to_owned());
    }
    let matches: Vec<String> = layouts
        .iter()
        .filter(|(_, layout)| layout.name.eq_ignore_ascii_case(id_or_name))
        .map(|(id, _)| id.clone())
        .collect();
    match matches.as_slice() {
        [] => Err(DomainError::not_found(ResourceKind::Layout, id_or_name)),
        [key] => Ok(key.clone()),
        _ => Err(DomainError::conflict(format!(
            "Layout name is ambiguous: {id_or_name}"
        ))),
    }
}

fn normalize_layout_name(raw: &str) -> Result<String, DomainError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DomainError::validation("Layout name must not be empty"));
    }
    Ok(trimmed.to_owned())
}

fn validate_canvas_dimensions(width: u32, height: u32) -> Result<(), DomainError> {
    SurfaceDescriptor::rgba8888(width, height)
        .try_non_empty_byte_len()
        .map(|_| ())
        .map_err(|error| DomainError::validation(error.to_string()))
}

pub(crate) fn validate_layout_sampling_radii(layout: &SpatialLayout) -> Result<(), String> {
    validate_sampling_mode_radii(&layout.default_sampling_mode, "default sampling mode")?;
    for output in &layout.zones {
        validate_output_sampling_radii_text(output)?;
    }
    Ok(())
}

pub(crate) fn validate_output_sampling_radii(output: &Output) -> Result<(), DomainError> {
    validate_output_sampling_radii_text(output).map_err(DomainError::validation)
}

fn validate_output_sampling_radii_text(output: &Output) -> Result<(), String> {
    let Some(mode) = &output.sampling_mode else {
        return Ok(());
    };
    validate_sampling_mode_radii(mode, &format!("sampling mode for output '{}'", output.id))
}

fn validate_sampling_mode_radii(mode: &SamplingMode, field: &str) -> Result<(), String> {
    match mode {
        SamplingMode::AreaAverage { radius_x, radius_y } => {
            for (axis, radius) in [("radius_x", radius_x), ("radius_y", radius_y)] {
                if !radius.is_finite() || *radius < 0.0 {
                    return Err(format!(
                        "{field} {axis} must be finite and greater than or equal to 0"
                    ));
                }
            }
        }
        SamplingMode::GaussianArea { sigma, .. } => {
            if !sigma.is_finite() || *sigma < 0.0 {
                return Err(format!(
                    "{field} sigma must be finite and greater than or equal to 0"
                ));
            }
        }
        SamplingMode::Nearest | SamplingMode::Bilinear => {}
    }
    Ok(())
}

fn empty_default_layout(previous: &SpatialLayout) -> SpatialLayout {
    SpatialLayout {
        id: "default".to_owned(),
        name: "Default Layout".to_owned(),
        description: None,
        canvas_width: previous.canvas_width,
        canvas_height: previous.canvas_height,
        zones: Vec::new(),
        default_sampling_mode: previous.default_sampling_mode.clone(),
        default_edge_behavior: previous.default_edge_behavior,
        version: previous.version,
    }
}

fn layout_store_persistence_error(
    action: &str,
    error: anyhow::Error,
    rollback_errors: impl IntoIterator<Item = String>,
) -> DomainError {
    let mut message = format!("failed to persist layout store during {action}: {error}");
    for rollback_error in rollback_errors {
        message.push_str("; ");
        message.push_str(&rollback_error);
    }
    DomainError::Internal(anyhow::anyhow!(message))
}

fn layout_update_domain_error(error: LayoutUpdateError) -> DomainError {
    match &error {
        LayoutUpdateError::SpatialPlan(_)
        | LayoutUpdateError::Transaction(LayoutTransactionRejection::PreparationFailed {
            ..
        }) => DomainError::validation(error.to_string()),
        LayoutUpdateError::Transaction(LayoutTransactionRejection::Superseded)
        | LayoutUpdateError::PersistenceSuperseded => DomainError::conflict(error.to_string()),
        LayoutUpdateError::Transaction(LayoutTransactionRejection::RendererStopped)
        | LayoutUpdateError::Coordinator(_)
        | LayoutUpdateError::Persistence(_)
        | LayoutUpdateError::PersistenceRollback(_) => {
            DomainError::Internal(anyhow::anyhow!(error.to_string()))
        }
    }
}
