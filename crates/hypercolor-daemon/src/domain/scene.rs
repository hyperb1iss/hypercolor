//! Scene domain services: the owned-candidate mutation API, the commit
//! that admits it, and scene activation (Spec 76 §2.3).
//!
//! The mutation model matches the persistence layer's generation-based
//! convergence rather than fighting it. A [`SceneMutation`] is an owned
//! candidate: it is cloned out under a brief read lock, mutated with no
//! lock held at all, and either committed or dropped. Dropping one
//! discards a local candidate — there is nothing to roll back, because
//! nothing global ever changed.
//!
//! [`commit_scene`] is where the candidate becomes real. It takes the
//! scene write lock, compares the candidate's base revision against the
//! live one, retires transient previews for resources crossing the
//! mutation boundary, installs the candidate, admits the snapshot bytes,
//! and releases the lock. Only then
//! does it persist and publish. `Err` therefore means one thing and one
//! thing only: the mutation was rejected *before* admission. Everything
//! that can happen after admission is a [`CommitDurability`] on the
//! returned [`SceneCommit`], because after admission the retry
//! supervisor owns the bytes and the mutation is going to land.

mod composition;
pub(crate) use composition::compose_scene;
pub(crate) mod portable;
mod receipts;
pub(crate) use receipts::written_by;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use arc_swap::{ArcSwap, Guard};
use hypercolor_core::bus::{HypercolorBus, TimestampedEvent};
use hypercolor_core::scene::screens::{self, ScreenSurfaces, ScreenView};
use hypercolor_core::scene::{
    LayerMutationError, OutputPlacement, SceneManager, ScenePlanSnapshot, StackEntry,
    ZoneMetaPatch, ZoneMutationError, check_introduced_scope,
};
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_types::api::scene::{
    LayerMove, SceneFence, SideEffectOutcome, ZoneResource, ZoneSceneRef,
};
use hypercolor_types::api::scenes::{
    MediaLayerDetail, MediaProducerCaps, MediaProducerCounts, MediaProducerLayers,
    ReplaceSceneLayerRequest, ReplaceSceneRequest, ReplaceZoneRequest,
    SceneLayoutActivationOutcome,
};
use hypercolor_types::asset::AssetId;
use hypercolor_types::config::MediaConfig;
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::EffectMetadata;
use hypercolor_types::event::{
    ChangeTrigger, EffectRef, EffectStopReason, HypercolorEvent, LayerStackChangeKind,
    SceneChangeReason, SceneLibraryChangeKind, SceneSettingsChangeKind, Severity, ZoneChangeKind,
};
use hypercolor_types::layer::{BlendMode, LayerScope, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::library::PresetId;
use hypercolor_types::scene::{
    ColorInterpolation, EasingFunction, Scene, SceneId, SceneKind, SceneMutationMode,
    ScenePriority, TransitionSpec, UnassignedBehavior, Zone, ZoneId, ZoneLook, ZoneRecord,
    ZoneRole,
};
use hypercolor_types::spatial::{Output, SpatialLayout};
use tokio::sync::{OwnedRwLockWriteGuard, RwLock};

use crate::domain::commit::SceneCommitSequencer;
use crate::domain::commit::{CommitDurability, SceneCommit, SceneRevision};
use crate::domain::context::SceneContext;
use crate::domain::device_binding::{DeviceBindingRemaps, MigrationPersistence};
use crate::domain::effect::IdentityMigrationPersistence;
use crate::domain::layout::LayoutContext;
use crate::domain::output::OutputContext;
use crate::domain::scene_run::SceneRun;
use crate::domain::spatial::SpatialService;
use crate::domain::{DomainError, DomainErrorDetails, ResourceKind};
use crate::persistence::{AtomicFileWriter, AtomicWriteOutcome};
use crate::scene_store::{
    AdmittedSceneStoreSave, PreparedSceneStoreSave, SceneStore, SceneStoreSave, StoredRig,
};
use crate::scene_transactions::{LayoutTransactionRejection, LayoutUpdateGuard};
use crate::zone_layout_preview::ZoneLayoutPreviewStore;

// ── Owning service ───────────────────────────────────────────────────────

/// What an authority layout publication committed to the scene, read under
/// the write lock that admitted it: the revision that commit took and the
/// primary zones that follow the layout, as the commit left them.
///
/// A caller that answers with the state its own publication produced
/// reads it here, never from the live scene a later writer may have moved.
#[derive(Debug, Clone)]
pub(crate) struct LayoutSceneReceipt {
    pub(crate) revision: SceneRevision,
    pub(crate) scene_id: Option<SceneId>,
    pub(crate) followed_zones: Vec<Zone>,
}

/// Cloneable authority for scene state, commit order, and scene events.
#[derive(Clone)]
pub struct SceneService(Arc<SceneServiceInner>);

pub(crate) struct SceneEffectIdMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    store: Option<SceneStoreSave>,
    migrated: usize,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct AdmittedSceneEffectIdMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    store: Option<AdmittedSceneStoreSave>,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct PersistedSceneEffectIdMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    stored_scenes: Option<StoredRig>,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct SceneEffectIdMigrationPublication {
    manager: OwnedRwLockWriteGuard<SceneManager>,
    store: Option<OwnedRwLockWriteGuard<SceneStore>>,
    candidate: Option<SceneManager>,
    stored_scenes: Option<StoredRig>,
    _snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct SceneDeviceBindingMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    store: Option<SceneStoreSave>,
    migrated: usize,
    events: Vec<HypercolorEvent>,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct AdmittedSceneDeviceBindingMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    store: Option<AdmittedSceneStoreSave>,
    events: Vec<HypercolorEvent>,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct PersistedSceneDeviceBindingMigration {
    base_revision: SceneRevision,
    candidate: SceneManager,
    stored_scenes: Option<StoredRig>,
    events: Vec<HypercolorEvent>,
    snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

pub(crate) struct SceneDeviceBindingMigrationPublication {
    manager: OwnedRwLockWriteGuard<SceneManager>,
    store: Option<OwnedRwLockWriteGuard<SceneStore>>,
    candidate: Option<SceneManager>,
    stored_scenes: Option<StoredRig>,
    events: Vec<HypercolorEvent>,
    _snapshot_save_guard: OwnedRwLockWriteGuard<()>,
}

struct SceneServiceInner {
    manager: Arc<RwLock<SceneManager>>,
    store: Option<Arc<RwLock<SceneStore>>>,
    /// The store file's coordinator, so a commit reserves its generation
    /// under the scene write lock without also waiting on the store lock,
    /// which another commit may hold across its durable write.
    store_writer: Option<AtomicFileWriter>,
    /// What the store file holds, by this service's own receipts. A
    /// per-commit runtime-session save the receipts already cover has
    /// nothing to add to the store.
    store_durability: std::sync::Mutex<StoreDurability>,
    _temporary_store_root: Option<tempfile::TempDir>,
    snapshot_save_gate: Arc<RwLock<()>>,
    zone_layout_previews: Arc<ZoneLayoutPreviewStore>,
    commits: Arc<SceneCommitSequencer>,
    /// The opaque identity of the run this service's revisions belong to.
    run_epoch: Arc<str>,
    event_bus: Arc<HypercolorBus>,
    plan: ArcSwap<ScenePlanSnapshot>,
    /// Who made which scene in this run.
    receipts: receipts::SceneReceipts,
    #[cfg(all(test, feature = "persistence-test-hooks"))]
    persistence_test_barrier: std::sync::Mutex<Option<Arc<ScenePersistenceTestBarrier>>>,
}

/// How a store save decides that the file already holds the store.
#[derive(Debug, Clone, Copy)]
enum StoreCheck {
    /// Receipts covering the store revision are enough: the per-commit path.
    TrustReceipts,
    /// Receipts lead to reading and syncing the file before it is trusted.
    VerifyFile,
}

/// Where a zone's outputs sit, under whatever scene is on.
fn live_layout(manager: &SceneManager, zone_id: ZoneId) -> Option<&SpatialLayout> {
    let zones = &manager.active_scene()?.zones;
    zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .map(|zone| &zone.layout)
}

/// Whether two managers hold the same zones and the same named scenes,
/// which is what the store persists. The default scene lives in the runtime
/// projection instead.
fn store_content_equal(left: &SceneManager, right: &SceneManager) -> bool {
    if left.zone_records() != right.zone_records() {
        return false;
    }
    let left = stored_scenes(left);
    left.len() == stored_scenes(right).len()
        && left
            .iter()
            .all(|scene| right.get(&scene.id) == Some(*scene))
}

fn stored_scenes(manager: &SceneManager) -> Vec<&Scene> {
    manager
        .list()
        .into_iter()
        .filter(|scene| scene.kind == SceneKind::Named && !scene.id.is_default())
        .collect()
}

/// The scene service's own record of what the store file holds, kept from
/// its receipts rather than from the file.
#[derive(Debug, Default)]
struct StoreDurability {
    /// Advanced by store writes outside a commit (migrations), so a save
    /// reserved before one can never set `receipt`.
    epoch: u64,
    /// The newest scene revision that may have changed the named scenes the
    /// store holds: the in-memory store revision.
    projection: SceneRevision,
    /// The newest store revision a `Written` receipt of this service's own
    /// covers: a commit's durable write, or a store save that landed.
    receipt: Option<SceneRevision>,
}

#[cfg(all(test, feature = "persistence-test-hooks"))]
pub(crate) struct ScenePersistenceTestBarrier {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

/// Lock-free access to the latest admitted scene plan, for the render
/// thread and for output holds that publish while it is paused.
#[derive(Clone)]
pub struct ScenePlanReader(Arc<SceneServiceInner>);

/// Named scene library and activation authority shared by every transport.
#[derive(Clone)]
pub struct SceneLibraryContext {
    pub(super) scene: SceneContext,
    effects: crate::domain::effect::EffectContext,
    pub(super) layout: LayoutContext,
    pub(super) output: OutputContext,
    event_bus: Arc<HypercolorBus>,
}

impl SceneLibraryContext {
    pub(crate) fn new(
        scene: SceneContext,
        effects: crate::domain::effect::EffectContext,
        layout: LayoutContext,
        output: OutputContext,
        event_bus: Arc<HypercolorBus>,
    ) -> Self {
        Self {
            scene,
            effects,
            layout,
            output,
            event_bus,
        }
    }
}

impl ScenePlanReader {
    /// Borrow the latest admitted scene plan without cloning its `Arc`.
    #[must_use]
    pub fn load(&self) -> Guard<Arc<ScenePlanSnapshot>> {
        self.0.plan.load()
    }
}

impl SceneService {
    pub(crate) async fn guard_definition(
        &self,
        expected: &super::scene_activation::ObservedScene,
    ) -> Result<tokio::sync::RwLockReadGuard<'_, SceneManager>, DomainError> {
        let manager = self.0.manager.read().await;
        expected.validate(&manager, self.0.commits.revision())?;
        Ok(manager)
    }

    /// Own a non-durable scene manager for isolated consumers. Its
    /// revisions start at zero under a fresh epoch and persist nothing.
    #[must_use]
    pub fn in_memory(manager: SceneManager, event_bus: Arc<HypercolorBus>) -> Self {
        Self::build(
            manager,
            event_bus,
            None,
            None,
            Arc::new(ZoneLayoutPreviewStore::default()),
            SceneRun::ephemeral(),
        )
    }

    /// Own a temporary scene store for isolated persistence harnesses.
    ///
    /// # Errors
    ///
    /// Returns an error when the temporary store cannot be prepared.
    #[doc(hidden)]
    pub fn with_temporary_store(
        manager: SceneManager,
        event_bus: Arc<HypercolorBus>,
    ) -> anyhow::Result<Self> {
        let (store, root) = SceneStore::temporary()?;
        Ok(Self::build(
            manager,
            event_bus,
            Some(store),
            Some(root),
            Arc::new(ZoneLayoutPreviewStore::default()),
            SceneRun::ephemeral(),
        ))
    }

    /// Own a scene manager together with its durable and transient stores,
    /// continuing the revision sequence `run` resumed.
    #[must_use]
    pub(crate) fn new(
        manager: SceneManager,
        event_bus: Arc<HypercolorBus>,
        store: SceneStore,
        zone_layout_previews: Arc<ZoneLayoutPreviewStore>,
        run: SceneRun,
    ) -> Self {
        Self::build(
            manager,
            event_bus,
            Some(store),
            None,
            zone_layout_previews,
            run,
        )
    }

    fn build(
        manager: SceneManager,
        event_bus: Arc<HypercolorBus>,
        store: Option<SceneStore>,
        temporary_store_root: Option<tempfile::TempDir>,
        zone_layout_previews: Arc<ZoneLayoutPreviewStore>,
        run: SceneRun,
    ) -> Self {
        let (run_epoch, start) = run.into_parts();
        let commits = Arc::new(SceneCommitSequencer::resuming(start));
        let plan = ArcSwap::from_pointee(manager.plan_snapshot(commits.revision()));
        let store_writer = store.as_ref().map(SceneStore::file_writer);
        Self(Arc::new(SceneServiceInner {
            manager: Arc::new(RwLock::new(manager)),
            store: store.map(|store| Arc::new(RwLock::new(store))),
            store_writer,
            store_durability: std::sync::Mutex::new(StoreDurability::default()),
            _temporary_store_root: temporary_store_root,
            snapshot_save_gate: Arc::new(RwLock::new(())),
            zone_layout_previews,
            commits,
            run_epoch,
            event_bus,
            plan,
            receipts: receipts::SceneReceipts::default(),
            #[cfg(all(test, feature = "persistence-test-hooks"))]
            persistence_test_barrier: std::sync::Mutex::new(None),
        }))
    }

    /// Capture an owned scene-manager snapshot under one brief read lock.
    pub async fn snapshot(&self) -> SceneManager {
        self.0.manager.read().await.clone()
    }

    /// Project the live scene state under one brief read lock, for callers
    /// that need a part of it rather than an owned copy of all of it.
    pub(crate) async fn read_with<R>(&self, read: impl FnOnce(&SceneManager) -> R) -> R {
        read(&*self.0.manager.read().await)
    }

    /// Capture an owned scene-manager snapshot together with the revision
    /// it was committed at.
    ///
    /// Every commit installs its candidate and advances the revision while
    /// holding the scene write lock, so both reads here happen under one
    /// read lock and can never pair one commit's contents with another
    /// commit's revision.
    pub async fn snapshot_with_revision(&self) -> (SceneManager, SceneRevision) {
        let manager = self.0.manager.read().await;
        (manager.clone(), self.0.commits.revision())
    }

    /// [`read_with`](Self::read_with), also handing the projection the
    /// revision the state it reads was committed at.
    pub(crate) async fn read_with_revision<R>(
        &self,
        read: impl FnOnce(&SceneManager, SceneRevision) -> R,
    ) -> R {
        let manager = self.0.manager.read().await;
        read(&manager, self.0.commits.revision())
    }

    /// Return the current admitted scene revision.
    #[must_use]
    pub fn revision(&self) -> SceneRevision {
        self.0.commits.revision()
    }

    /// The opaque identity of the daemon run these revisions belong to.
    /// A revision means nothing beside a different epoch.
    #[must_use]
    pub fn run_epoch(&self) -> &str {
        &self.0.run_epoch
    }

    /// Create a lock-free reader for the render thread.
    #[must_use]
    pub fn plan_reader(&self) -> ScenePlanReader {
        ScenePlanReader(Arc::clone(&self.0))
    }

    /// Observe published events without gaining access to the event sink.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<TimestampedEvent> {
        self.0.event_bus.subscribe_all()
    }

    /// The event sink, for sibling domain contexts composed over this
    /// service that publish their own change events.
    pub(crate) fn event_bus(&self) -> &Arc<HypercolorBus> {
        &self.0.event_bus
    }

    /// Snapshot the live scene state into an owned candidate.
    pub async fn begin_mutation(&self) -> SceneMutation {
        let manager = self.0.manager.read().await;
        SceneMutation {
            screens_before: manager.screen_placements(),
            candidate: manager.clone(),
            base_revision: self.0.commits.revision(),
            run_epoch: Arc::clone(&self.0.run_epoch),
            events: Vec::new(),
            persists_scene_content: false,
            saved_zone_layouts: HashSet::new(),
            layout_at_commit: None,
        }
    }

    pub(crate) async fn prepare_effect_id_migration(
        &self,
        migrations: &HashMap<
            hypercolor_types::effect::EffectId,
            hypercolor_types::effect::EffectId,
        >,
    ) -> Result<SceneEffectIdMigration, DomainError> {
        let snapshot_save_guard = Arc::clone(&self.0.snapshot_save_gate).write_owned().await;
        let manager = self.0.manager.read().await;
        self.forget_store_durability();
        let mut candidate = manager.clone();
        let migrated = candidate.remap_effect_ids(migrations);
        let store = match self.0.store.as_ref() {
            Some(store) => Some(
                store
                    .read()
                    .await
                    .reserve_save(StoredRig::of(&candidate))
                    .map_err(|error| DomainError::Internal(error.into()))?,
            ),
            None => None,
        };
        Ok(SceneEffectIdMigration {
            base_revision: self.0.commits.revision(),
            candidate,
            store,
            migrated,
            snapshot_save_guard,
        })
    }

    pub(crate) async fn prepare_device_binding_migration(
        &self,
        remaps: &DeviceBindingRemaps,
    ) -> anyhow::Result<SceneDeviceBindingMigration> {
        let snapshot_save_guard = Arc::clone(&self.0.snapshot_save_gate).write_owned().await;
        let manager = self.0.manager.read().await;
        self.forget_store_durability();
        let mut candidate = manager.clone();
        let migrated =
            candidate.remap_device_bindings(&remaps.layout_device_ids, &remaps.physical_device_ids);
        let events = device_binding_migration_events(&manager, &candidate);
        let store = match self.0.store.as_ref() {
            Some(store) => Some(store.read().await.reserve_save(StoredRig::of(&candidate))?),
            None => None,
        };
        Ok(SceneDeviceBindingMigration {
            base_revision: self.0.commits.revision(),
            candidate,
            store,
            migrated,
            events,
            snapshot_save_guard,
        })
    }

    pub(crate) async fn prepare_device_binding_migration_publication(
        &self,
        migration: PersistedSceneDeviceBindingMigration,
    ) -> anyhow::Result<SceneDeviceBindingMigrationPublication> {
        let manager = Arc::clone(&self.0.manager).write_owned().await;
        anyhow::ensure!(
            self.0.commits.revision() == migration.base_revision,
            "device binding migration was superseded by newer scene state"
        );
        let store = if migration.stored_scenes.is_some() {
            let store = self
                .0
                .store
                .as_ref()
                .expect("persisted scene migration must retain its owning store");
            Some(Arc::clone(store).write_owned().await)
        } else {
            None
        };
        Ok(SceneDeviceBindingMigrationPublication {
            manager,
            store,
            candidate: Some(migration.candidate),
            stored_scenes: migration.stored_scenes,
            events: migration.events,
            _snapshot_save_guard: migration.snapshot_save_guard,
        })
    }

    pub(crate) fn publish_device_binding_migration(
        &self,
        publication: &mut SceneDeviceBindingMigrationPublication,
    ) -> SceneCommit {
        if let (Some(store), Some(stored_scenes)) =
            (publication.store.as_mut(), publication.stored_scenes.take())
        {
            store.replace_rig(stored_scenes);
        }
        *publication.manager = publication
            .candidate
            .take()
            .expect("scene binding migration must publish exactly once");
        let ticket = self.0.commits.admit(Arc::clone(&self.0.event_bus));
        self.move_store_projection(ticket.generation());
        self.0.plan.store(Arc::new(
            publication.manager.plan_snapshot(ticket.generation()),
        ));
        let generation = ticket.generation();
        ticket.release(std::mem::take(&mut publication.events));
        SceneCommit::new(generation, generation, CommitDurability::Written, None)
    }

    pub(crate) async fn prepare_effect_id_migration_publication(
        &self,
        migration: PersistedSceneEffectIdMigration,
    ) -> Result<SceneEffectIdMigrationPublication, DomainError> {
        let manager = Arc::clone(&self.0.manager).write_owned().await;
        let current_revision = self.0.commits.revision();
        if current_revision != migration.base_revision {
            return Err(DomainError::conflict_details(
                "effect ID migration was superseded by newer scene state",
                DomainErrorDetails::EffectIdMigrationSuperseded {
                    expected_revision: migration.base_revision,
                    current_revision,
                    run_epoch: Arc::clone(&self.0.run_epoch),
                },
            ));
        }

        let store = if migration.stored_scenes.is_some() {
            let store = self
                .0
                .store
                .as_ref()
                .expect("persisted scene migration must retain its owning store");
            Some(Arc::clone(store).write_owned().await)
        } else {
            None
        };

        let PersistedSceneEffectIdMigration {
            base_revision: _,
            candidate,
            stored_scenes,
            snapshot_save_guard,
        } = migration;
        Ok(SceneEffectIdMigrationPublication {
            manager,
            store,
            candidate: Some(candidate),
            stored_scenes,
            _snapshot_save_guard: snapshot_save_guard,
        })
    }

    pub(crate) fn publish_effect_id_migration(
        &self,
        publication: &mut SceneEffectIdMigrationPublication,
    ) -> SceneCommit {
        let SceneEffectIdMigrationPublication {
            manager,
            store,
            candidate,
            stored_scenes,
            _snapshot_save_guard: _,
        } = publication;

        if let (Some(store), Some(stored_scenes)) = (store.as_mut(), stored_scenes.take()) {
            store.replace_rig(stored_scenes);
        }

        **manager = candidate
            .take()
            .expect("scene migration publication must publish exactly once");
        let ticket = self.0.commits.admit(Arc::clone(&self.0.event_bus));
        self.move_store_projection(ticket.generation());
        self.0
            .plan
            .store(Arc::new(manager.plan_snapshot(ticket.generation())));
        let generation = ticket.generation();
        ticket.release(Vec::new());
        SceneCommit::new(generation, generation, CommitDurability::Written, None)
    }

    pub(crate) async fn stage_zone_layout_preview<E, F>(
        &self,
        owner: crate::zone_layout_preview::ZoneLayoutPreviewOwner,
        zone_id: ZoneId,
        validate: F,
    ) -> Result<(), E>
    where
        F: FnOnce(Option<&Scene>) -> Result<SpatialLayout, E>,
    {
        let manager = self.0.manager.read().await;
        let layout = validate(manager.active_scene())?;
        self.0
            .zone_layout_previews
            .set(owner, zone_id, layout)
            .await;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn scene_write_is_blocked_for_test(&self) -> bool {
        self.0.manager.try_write().is_err()
    }

    #[cfg(all(test, feature = "persistence-test-hooks"))]
    pub(crate) fn pause_next_persistence_for_test(&self) -> Arc<ScenePersistenceTestBarrier> {
        let barrier = Arc::new(ScenePersistenceTestBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        *self
            .0
            .persistence_test_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&barrier));
        barrier
    }

    /// Admit an owned candidate through persistence and ordered publication.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Conflict`] when the candidate revision is
    /// stale, or [`DomainError::Internal`] when persistence cannot be
    /// reserved before admission.
    pub async fn commit_mutation(
        &self,
        mutation: SceneMutation,
    ) -> Result<SceneCommit, DomainError> {
        // Every scene write ends here, so this is where each screen's stack
        // is put where its placement says it belongs, whatever the write
        // was. A service that answers with the scene settles earlier
        // itself; settling twice changes nothing.
        let mut mutation = mutation;
        mutation.settle_screens();
        let SceneMutation {
            screens_before: _,
            candidate,
            base_revision,
            run_epoch: _,
            mut events,
            persists_scene_content,
            saved_zone_layouts,
            layout_at_commit,
        } = mutation;

        // Whether this commit changes the named scenes the store holds, and
        // whether this service's receipts already cover the store revision it
        // starts from. The comparison means anything only while the manager
        // is still at the base revision; otherwise the commit conflicts below.
        let has_store = self.0.store_writer.is_some();
        let (store_changes, store_covered) = if has_store {
            let manager = self.0.manager.read().await;
            if self.0.commits.revision() == base_revision {
                (
                    !store_content_equal(&manager, &candidate),
                    self.store_projection_current(),
                )
            } else {
                (true, false)
            }
        } else {
            (false, false)
        };
        // An unchanged store the receipts cover needs no write at all. The
        // payload depends on nothing but the candidate, so when one is needed
        // it is serialized before the write lock; only its generation is
        // ordered under the lock.
        let prepare = || {
            PreparedSceneStoreSave::new(StoredRig::of(&candidate)).map_err(|error| {
                DomainError::Internal(anyhow::anyhow!("Failed to persist scene: {error}"))
            })
        };
        let mut prepared =
            if has_store && persists_scene_content && (store_changes || !store_covered) {
                Some(prepare()?)
            } else {
                None
            };

        let (ticket, pending) = {
            let mut manager = self.0.manager.write().await;
            let current_revision = self.0.commits.revision();
            if current_revision != base_revision {
                return Err(DomainError::conflict_details(
                    format!(
                        "Scene state changed while applying this request; current revision is {current_revision}"
                    ),
                    DomainErrorDetails::SceneCommitSuperseded {
                        expected_revision: base_revision,
                        current_revision,
                        run_epoch: Arc::clone(&self.0.run_epoch),
                    },
                ));
            }

            if persists_scene_content && !has_store {
                return Err(DomainError::Internal(anyhow::anyhow!(
                    "durable scene mutation has no owning scene store"
                )));
            }
            // A migration reserving since the check above forgets the
            // receipts; a commit that relied on them writes after all.
            if persists_scene_content && prepared.is_none() && !self.store_projection_current() {
                prepared = Some(prepare()?);
            }
            let ticket = self.0.commits.admit(Arc::clone(&self.0.event_bus));

            self.0
                .zone_layout_previews
                .retain_zones(|zone_id| {
                    !saved_zone_layouts.contains(&zone_id)
                        && live_layout(&manager, zone_id) == live_layout(&candidate, zone_id)
                })
                .await;
            announce_display_zones(listed_display_zones(&manager), &candidate, &mut events);
            announce_live_changes(&manager, &candidate, &mut events);
            self.0.receipts.follow(&manager, &candidate);
            *manager = candidate;
            if let Some(layout) = layout_at_commit {
                layout.spatial.replace(layout.engine);
            }
            if store_changes {
                self.move_store_projection(ticket.generation());
            }
            let pending = match (prepared, self.0.store_writer.as_ref()) {
                (Some(prepared), Some(writer)) => Some((
                    prepared.with_reservation(writer.reserve()),
                    self.store_epoch(),
                    self.store_projection(),
                )),
                _ => None,
            };
            self.0
                .plan
                .store(Arc::new(manager.plan_snapshot(ticket.generation())));
            (ticket, pending)
        };

        let generation = ticket.generation();
        let Some((pending, store_epoch, store_revision)) = pending else {
            ticket.release(events);
            return Ok(SceneCommit::new(
                generation,
                generation,
                CommitDurability::Written,
                None,
            ));
        };

        let store = self
            .0
            .store
            .as_ref()
            .expect("persistent scene commit must retain its owning store");
        #[cfg(all(test, feature = "persistence-test-hooks"))]
        self.pause_before_persistence_for_test().await;
        let outcome = save_store_reserved(store, pending).await;
        match outcome {
            Ok(AtomicWriteOutcome::Written) => {
                self.note_store_receipt(store_revision, store_epoch);
                ticket.release(events);
                Ok(SceneCommit::new(
                    generation,
                    generation,
                    CommitDurability::Written,
                    None,
                ))
            }
            Ok(AtomicWriteOutcome::Superseded) => {
                ticket.discard();
                Ok(SceneCommit::new(
                    generation,
                    generation,
                    CommitDurability::Superseded,
                    None,
                ))
            }
            Err(error) => {
                ticket.discard();
                Ok(SceneCommit::new(
                    generation,
                    generation,
                    CommitDurability::Retrying,
                    Some(error.to_string()),
                ))
            }
        }
    }

    #[cfg(all(test, feature = "persistence-test-hooks"))]
    async fn pause_before_persistence_for_test(&self) {
        let barrier = self
            .0
            .persistence_test_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(barrier) = barrier {
            barrier.entered.notify_one();
            barrier.release.notified().await;
        }
    }

    /// Persist the current named-scene projection through the owning store.
    pub async fn save_snapshot(&self) -> anyhow::Result<()> {
        self.persist_snapshot().await.map(|_| ())
    }

    pub(crate) async fn persist_snapshot(&self) -> anyhow::Result<Option<AtomicWriteOutcome>> {
        self.persist_store(StoreCheck::VerifyFile).await
    }

    /// Persist the store after a scene commit, trusting this service's own
    /// receipts: when they cover the in-memory store revision, nothing is
    /// read or written. An outside edit to the file between commits is left
    /// for the next store write to overwrite, and whole-session saves still
    /// verify the file itself.
    pub(crate) async fn persist_snapshot_after_commit(
        &self,
    ) -> anyhow::Result<Option<AtomicWriteOutcome>> {
        self.persist_store(StoreCheck::TrustReceipts).await
    }

    async fn persist_store(&self, check: StoreCheck) -> anyhow::Result<Option<AtomicWriteOutcome>> {
        let (Some(store), Some(writer)) = (self.0.store.as_ref(), self.0.store_writer.as_ref())
        else {
            return Ok(None);
        };
        #[cfg(all(test, feature = "persistence-test-hooks"))]
        self.pause_before_persistence_for_test().await;
        let _snapshot_save_guard = Arc::clone(&self.0.snapshot_save_gate).read_owned().await;
        if self.store_projection_current() {
            match check {
                StoreCheck::TrustReceipts => return Ok(Some(AtomicWriteOutcome::Written)),
                StoreCheck::VerifyFile => {
                    // Confirming the file reads, compares, and syncs it, so
                    // it runs on the blocking pool with no scene lock held;
                    // anything short of a confirmation saves for real.
                    let writer = writer.clone();
                    if tokio::task::spawn_blocking(move || writer.holds_durable_bytes())
                        .await
                        .unwrap_or(false)
                    {
                        return Ok(Some(AtomicWriteOutcome::Written));
                    }
                }
            }
        }
        let (rig, reservation, store_epoch, store_revision) = {
            let manager = self.0.manager.read().await;
            // Commits reserve under the write lock, so reserving under this
            // read lock gives the snapshot a generation no older state can
            // follow. Only what the store keeps is copied out of the lock.
            (
                StoredRig::of(&manager),
                writer.reserve(),
                self.store_epoch(),
                self.store_projection(),
            )
        };
        let pending = PreparedSceneStoreSave::new(rig)?.with_reservation(reservation);
        let outcome = save_store_reserved(store, pending).await?;
        if outcome == AtomicWriteOutcome::Written {
            self.note_store_receipt(store_revision, store_epoch);
        }
        Ok(Some(outcome))
    }

    fn store_durability(&self) -> std::sync::MutexGuard<'_, StoreDurability> {
        self.0
            .store_durability
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The current store epoch. Callers read it under the scene lock that
    /// orders their store reservation.
    fn store_epoch(&self) -> u64 {
        self.store_durability().epoch
    }

    /// The in-memory store revision. Moves only under the scene write lock.
    fn store_projection(&self) -> SceneRevision {
        self.store_durability().projection
    }

    /// Record that the commit admitted at `revision` may have changed the
    /// named scenes the store holds.
    fn move_store_projection(&self, revision: SceneRevision) {
        let mut durability = self.store_durability();
        durability.projection = durability.projection.max(revision);
    }

    /// Record a `Written` receipt for the store revision a save carried,
    /// unless a migration reserved its own store write after this save
    /// reserved (`epoch` names the epoch at reservation). Saves can land out
    /// of order, so the newest revision wins.
    fn note_store_receipt(&self, revision: SceneRevision, epoch: u64) {
        let mut durability = self.store_durability();
        if durability.epoch == epoch {
            durability.receipt = Some(
                durability
                    .receipt
                    .map_or(revision, |known| known.max(revision)),
            );
        }
    }

    /// Stop trusting the receipts before a migration writes the store file
    /// with content no commit admitted. The migration may persist and then
    /// never publish, which would leave the file ahead of what the receipts
    /// name. Called under the scene read lock the migration reserves under,
    /// so every save that reserved before it carries the old epoch and can
    /// no longer record a receipt.
    fn forget_store_durability(&self) {
        let mut durability = self.store_durability();
        durability.epoch = durability.epoch.wrapping_add(1);
        durability.receipt = None;
    }

    /// Whether this service's receipts cover the in-memory store revision.
    fn store_projection_current(&self) -> bool {
        let durability = self.store_durability();
        durability.receipt == Some(durability.projection)
    }

    #[cfg(test)]
    pub(crate) async fn publish_layout_activation<F>(
        &self,
        spatial_engine: &SpatialService,
        candidate_spatial_engine: SpatialEngine,
        expected_layout: &SpatialLayout,
        expected_active_scene_id: Option<SceneId>,
        expected_resolved_zones_revision: u64,
        publish_renderer_state: F,
    ) -> Result<(), LayoutTransactionRejection>
    where
        F: FnOnce(SpatialEngine) -> Result<(), LayoutTransactionRejection>,
    {
        self.publish_guarded_layout_activation(
            spatial_engine,
            candidate_spatial_engine,
            expected_layout,
            expected_active_scene_id,
            expected_resolved_zones_revision,
            None,
            publish_renderer_state,
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn publish_guarded_layout_activation<F>(
        &self,
        spatial_engine: &SpatialService,
        candidate_spatial_engine: SpatialEngine,
        expected_layout: &SpatialLayout,
        expected_active_scene_id: Option<SceneId>,
        expected_resolved_zones_revision: u64,
        fence: Option<&super::scene_activation::LayoutSceneFence>,
        publish_renderer_state: F,
    ) -> Result<LayoutSceneReceipt, LayoutTransactionRejection>
    where
        F: FnOnce(SpatialEngine) -> Result<(), LayoutTransactionRejection>,
    {
        let mut manager = self.0.manager.write().await;
        if let Some(fence) = fence {
            fence
                .expected
                .validate(&manager, self.0.commits.revision())
                .map_err(|_| LayoutTransactionRejection::Superseded)?;
        }
        let source_is_current = manager.active_scene_id().copied() == expected_active_scene_id
            && manager.resolved_zones_revision() == expected_resolved_zones_revision
            && spatial_engine.has_layout(expected_layout);
        if !source_is_current {
            return Err(LayoutTransactionRejection::Superseded);
        }

        publish_renderer_state(candidate_spatial_engine.clone())?;
        // A layout publication rewrites a primary zone that follows the
        // layout, which can take a screen's output away or bring one in.
        // It is a scene write like any other, so the screens are settled
        // and their zones announced here as a commit does. This runs on
        // the render thread, so it reads what the settle, the announcement
        // and the previews compare against and copies nothing else: all
        // three are empty for a rig with no screen and nobody trying out a
        // layout.
        let held_before = manager.screen_placements();
        let listed_before = listed_display_zones(&manager);
        let previews = &self.0.zone_layout_previews;
        let previewed = previews
            .zones()
            .await
            .into_iter()
            .map(|zone_id| (zone_id, live_layout(&manager, zone_id).cloned()))
            .collect::<HashMap<_, _>>();
        manager.sync_primary_zone_layout(candidate_spatial_engine.layout().as_ref());
        let settled = manager.settle_screens(&held_before);
        let mut events = Vec::new();
        if settled.changed()
            && let Some(scene) = manager.active_scene()
        {
            events.extend(settled_layer_events(scene, &settled));
        }
        announce_display_zones(listed_before, &manager, &mut events);
        previews
            .retain_zones(|zone_id| {
                previewed
                    .get(&zone_id)
                    .is_none_or(|layout| layout.as_ref() == live_layout(&manager, zone_id))
            })
            .await;
        let ticket = self.0.commits.admit(Arc::clone(&self.0.event_bus));
        // The synced primary zone may belong to a named scene, which only a
        // later store save persists.
        self.move_store_projection(ticket.generation());
        self.0
            .plan
            .store(Arc::new(manager.plan_snapshot(ticket.generation())));
        spatial_engine.replace(candidate_spatial_engine);
        if let Some(fence) = fence {
            fence.publish(&manager, ticket.generation());
        }
        let receipt = LayoutSceneReceipt {
            revision: ticket.generation(),
            scene_id: manager.active_scene_id().copied(),
            followed_zones: manager
                .active_scene()
                .map(|scene| {
                    scene
                        .zones
                        .iter()
                        .filter(|zone| {
                            zone.role == hypercolor_types::scene::ZoneRole::Primary
                                && zone.display_target.is_none()
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
        };
        ticket.release(events);
        Ok(receipt)
    }

    pub(crate) async fn publish_renderer_only_layout_activation<F>(
        &self,
        spatial_engine: &SpatialService,
        candidate_spatial_engine: SpatialEngine,
        expected_layout: &SpatialLayout,
        expected_active_scene_id: Option<SceneId>,
        expected_resolved_zones_revision: u64,
        publish_renderer_state: F,
    ) -> Result<(), LayoutTransactionRejection>
    where
        F: FnOnce(SpatialEngine) -> Result<(), LayoutTransactionRejection>,
    {
        let manager = self.0.manager.read().await;
        let source_is_current = manager.active_scene_id().copied() == expected_active_scene_id
            && manager.resolved_zones_revision() == expected_resolved_zones_revision
            && spatial_engine.has_layout(expected_layout);
        if !source_is_current {
            return Err(LayoutTransactionRejection::Superseded);
        }

        publish_renderer_state(candidate_spatial_engine)
    }
}

/// Commit a reserved store save on the blocking pool.
///
/// The store write lock is held until the attempt finishes, exactly as when
/// this ran inline. Admission and replacement under that one lock are what
/// keep a commit from admitting while the commit ahead of it is mid-write;
/// releasing it before the durability barrier would let the newer
/// admission supersede the older write at its final check, and a
/// superseded commit discards its events. The owned guard rides into the
/// blocking task, so a caller cancelled mid-write can neither release the
/// lock early nor skip the store's superseded rollback. The payload is
/// admitted before the hand-off, so a write task the runtime never starts
/// still leaves it with the retry supervisor, as the error reports.
async fn save_store_reserved(
    store: &Arc<RwLock<SceneStore>>,
    pending: SceneStoreSave,
) -> anyhow::Result<AtomicWriteOutcome> {
    let mut store = Arc::clone(store).write_owned().await;
    let admitted = pending.admit();
    crate::audit_log::run_blocking_attributed(move || store.commit_admitted(admitted))
        .await
        .map_err(|error| anyhow::anyhow!("scene store write task failed: {error}"))?
}

#[cfg(all(test, feature = "persistence-test-hooks"))]
impl ScenePersistenceTestBarrier {
    pub(crate) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(crate) fn release(&self) {
        self.release.notify_one();
    }
}

impl SceneEffectIdMigration {
    pub(crate) fn candidate(&self) -> &SceneManager {
        &self.candidate
    }

    pub(crate) fn migrated(&self) -> usize {
        self.migrated
    }

    pub(crate) fn admit(self) -> AdmittedSceneEffectIdMigration {
        AdmittedSceneEffectIdMigration {
            base_revision: self.base_revision,
            candidate: self.candidate,
            store: self.store.map(SceneStoreSave::admit),
            snapshot_save_guard: self.snapshot_save_guard,
        }
    }
}

impl SceneDeviceBindingMigration {
    pub(crate) fn candidate(&self) -> &SceneManager {
        &self.candidate
    }

    pub(crate) fn migrated(&self) -> usize {
        self.migrated
    }

    pub(crate) fn admit(self) -> AdmittedSceneDeviceBindingMigration {
        AdmittedSceneDeviceBindingMigration {
            base_revision: self.base_revision,
            candidate: self.candidate,
            store: self.store.map(SceneStoreSave::admit),
            events: self.events,
            snapshot_save_guard: self.snapshot_save_guard,
        }
    }
}

impl AdmittedSceneDeviceBindingMigration {
    pub(crate) fn persist(self) -> (PersistedSceneDeviceBindingMigration, MigrationPersistence) {
        let (stored_scenes, persistence) = self.store.map_or_else(
            || (None, MigrationPersistence::Durable),
            |store| {
                let (scenes, outcome) = store.commit_stage_aware();
                (Some(scenes), MigrationPersistence::from_commit(outcome))
            },
        );
        (
            PersistedSceneDeviceBindingMigration {
                base_revision: self.base_revision,
                candidate: self.candidate,
                stored_scenes,
                events: self.events,
                snapshot_save_guard: self.snapshot_save_guard,
            },
            persistence,
        )
    }
}

impl AdmittedSceneEffectIdMigration {
    pub(crate) fn persist(
        self,
    ) -> (
        PersistedSceneEffectIdMigration,
        IdentityMigrationPersistence,
    ) {
        let Self {
            base_revision,
            candidate,
            store,
            snapshot_save_guard,
        } = self;
        let (stored_scenes, persistence) = store.map_or_else(
            || (None, IdentityMigrationPersistence::Written),
            |store| {
                let (scenes, outcome) = store.commit_stage_aware();
                let persistence = match outcome {
                    crate::persistence::AtomicWriteCommitResult::DurableWritten => {
                        IdentityMigrationPersistence::Written
                    }
                    crate::persistence::AtomicWriteCommitResult::Superseded => {
                        IdentityMigrationPersistence::Superseded
                    }
                    crate::persistence::AtomicWriteCommitResult::FailedBeforeReplacement(error)
                    | crate::persistence::AtomicWriteCommitResult::ReplacementVisibleButNotDurable(error) => {
                        IdentityMigrationPersistence::Retrying(error.to_string())
                    }
                };
                (Some(scenes), persistence)
            },
        );
        (
            PersistedSceneEffectIdMigration {
                base_revision,
                candidate,
                stored_scenes,
                snapshot_save_guard,
            },
            persistence,
        )
    }
}

// ── Owned candidate ──────────────────────────────────────────────────────

/// An owned candidate scene state, its base revision, and the events its
/// intent methods recorded.
///
/// Nothing here is shared. The candidate is a full [`SceneManager`]
/// clone, so intent methods are ordinary `&mut self` calls with no
/// locking, and abandoning the mutation costs a drop.
#[derive(Debug)]
pub struct SceneMutation {
    /// The screen outputs the rig's zones held when the mutation began.
    /// Once a write removes an output, this is the only record of which
    /// screen it was, which the settle pass needs to return that screen's
    /// layers to a stored display zone.
    screens_before: screens::ScreenPlacements,
    candidate: SceneManager,
    base_revision: SceneRevision,
    /// The run `base_revision` belongs to, so a stale fence refusal can
    /// name the fence to rebase onto.
    run_epoch: Arc<str>,
    events: Vec<HypercolorEvent>,
    persists_scene_content: bool,
    /// Zones whose layout this mutation saves, which ends their previews
    /// even when the saved layout is the one the zone had.
    saved_zone_layouts: HashSet<ZoneId>,
    /// Boxed so a mutation, which many futures hold across an await, stays
    /// the size it was.
    layout_at_commit: Option<Box<LayoutAtCommit>>,
}

/// The active layout a mutation replaces in its own commit.
struct LayoutAtCommit {
    spatial: SpatialService,
    engine: SpatialEngine,
}

impl std::fmt::Debug for LayoutAtCommit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutAtCommit")
            .field("layout_id", &self.engine.layout().id)
            .finish_non_exhaustive()
    }
}

impl SceneMutation {
    /// Replace the active layout in this mutation's commit.
    ///
    /// A primary zone that follows the active layout is rebuilt from it, so
    /// a write that changes which outputs such a zone holds changes the
    /// layout too. Both land under the lock that admits the commit, at one
    /// revision, and neither lands when the commit is refused. The guard is
    /// the caller's proof that no layout publication can land between its
    /// read of the layout and the commit.
    pub(crate) fn replace_layout_at_commit(
        &mut self,
        _guard: &LayoutUpdateGuard,
        spatial: SpatialService,
        engine: SpatialEngine,
    ) {
        self.layout_at_commit = Some(Box::new(LayoutAtCommit { spatial, engine }));
    }

    fn record_zone_change(&mut self, scene_id: SceneId, zone: &Zone, kind: ZoneChangeKind) {
        self.events.retain(|event| {
            !matches!(
                event,
                HypercolorEvent::ZoneChanged {
                    scene_id: existing_scene_id,
                    zone_id,
                    ..
                } if *existing_scene_id == scene_id && *zone_id == zone.id
            )
        });
        self.events.push(zone_changed_event(scene_id, zone, kind));
    }

    fn record_layer_change(&mut self, scene_id: SceneId, zone: &Zone, kind: LayerStackChangeKind) {
        let zone_kind = if kind == LayerStackChangeKind::ControlsPatched {
            ZoneChangeKind::ControlsPatched
        } else {
            ZoneChangeKind::Updated
        };
        self.record_zone_change(scene_id, zone, zone_kind);
        self.record_layer_stack_event(scene_id, zone, kind);
    }

    fn record_layer_stack_event(
        &mut self,
        scene_id: SceneId,
        zone: &Zone,
        kind: LayerStackChangeKind,
    ) {
        self.events.retain(|event| {
            !matches!(
                event,
                HypercolorEvent::LayerStackChanged {
                    scene_id: existing_scene_id,
                    zone_id,
                    ..
                } if *existing_scene_id == scene_id && *zone_id == zone.id
            )
        });
        self.events.push(HypercolorEvent::LayerStackChanged {
            scene_id,
            zone_id: zone.id,
            revision: self.base_revision.saturating_add(1),
            kind,
        });
    }

    /// The revision this candidate was snapshotted from.
    #[must_use]
    pub const fn base_revision(&self) -> SceneRevision {
        self.base_revision
    }

    /// The daemon run [`base_revision`](Self::base_revision) belongs to.
    #[must_use]
    pub fn run_epoch(&self) -> &str {
        &self.run_epoch
    }

    /// Read the candidate. Every intent method's effect is visible here
    /// immediately, so callers compose reads and writes freely.
    #[must_use]
    pub const fn scenes(&self) -> &SceneManager {
        &self.candidate
    }

    /// The live scene's id, which every live edit names and every event of
    /// one carries. What a zone is belongs to the rig, so an edit of it asks
    /// for nothing more.
    ///
    /// # Errors
    ///
    /// [`DomainError::Internal`] when no scene is active, which the stack's
    /// Default entry rules out.
    pub fn live_scene_id(&self) -> Result<SceneId, DomainError> {
        self.candidate
            .active_scene_id()
            .copied()
            .ok_or_else(|| DomainError::Internal(anyhow::anyhow!("No active scene available")))
    }

    /// What the rig shows once this mutation commits.
    ///
    /// # Errors
    ///
    /// As [`Self::live_scene_id`].
    pub fn live_scene(&self) -> Result<&Scene, DomainError> {
        self.candidate
            .active_scene()
            .ok_or_else(|| DomainError::Internal(anyhow::anyhow!("No active scene available")))
    }

    /// The live scene's id, for an edit of what a zone shows. The zone may be
    /// a stored display zone or a screen's view.
    ///
    /// # Errors
    ///
    /// [`DomainError::Conflict`] when the scene that owns the zone is locked.
    /// A saved scene is a deliberate choice, so no live edit rewrites one.
    pub fn editable_zone(&self, zone_id: ZoneId, action: &str) -> Result<SceneId, DomainError> {
        let live = self.live_scene_id()?;
        let owner = match self.candidate.screen_of_view(&live, zone_id) {
            Some(device_id) => self.candidate.screen_owner(device_id),
            None => self.candidate.zone_owner(zone_id),
        };
        self.ensure_open(owner, action)?;
        Ok(live)
    }

    /// The live scene's id, for an edit of what a screen shows.
    ///
    /// # Errors
    ///
    /// As [`Self::editable_zone`], for the scene that speaks for the screen.
    pub fn editable_screen(
        &self,
        device_id: DeviceId,
        action: &str,
    ) -> Result<SceneId, DomainError> {
        self.ensure_open(self.candidate.screen_owner(device_id), action)?;
        self.live_scene_id()
    }

    /// The live scene's id, for an edit of what is about no one zone.
    ///
    /// # Errors
    ///
    /// As [`Self::editable_zone`], for the scene that owns the rig settings.
    pub fn editable_rig(&self, action: &str) -> Result<SceneId, DomainError> {
        self.ensure_open(self.candidate.rig_owner(), action)?;
        self.live_scene_id()
    }

    fn ensure_open(&self, owner: Option<SceneId>, action: &str) -> Result<(), DomainError> {
        match owner.and_then(|id| self.candidate.get(&id)) {
            Some(scene) if scene.blocks_runtime_mutation() => Err(scene_locked(scene, action)),
            _ => Ok(()),
        }
    }

    /// Whether a scene says what is about no one zone: the named layout, the
    /// activation brightness, unassigned outputs, unplaced screens. The scene
    /// that owns the primary zone does unless it covers lighting alone.
    #[must_use]
    pub fn speaks_for_the_rig(&self, scene_id: SceneId) -> bool {
        self.candidate.rig_owner() == Some(scene_id)
    }

    /// Take a zone out of the hands of any locked scene, so a request that
    /// replaces its content lands in the scene beneath and the saved scene
    /// stays as it is.
    pub fn open_zone(&mut self, zone_id: ZoneId) {
        self.restack(SceneChangeReason::UserDeactivate, |scenes| {
            scenes.open_zone(zone_id);
        });
    }

    /// Change the scene stack, and record the switch when another scene is
    /// the active one afterwards. The zones that changed hands are announced
    /// by the commit.
    fn restack<T>(
        &mut self,
        reason: SceneChangeReason,
        change: impl FnOnce(&mut SceneManager) -> T,
    ) -> T {
        let previous = self.candidate.active_scene_id().copied();
        let outcome = change(&mut self.candidate);
        if let Some(current) = self.candidate.active_scene()
            && previous != Some(current.id)
        {
            let event = active_scene_changed_event(previous, current, reason);
            self.events.push(event);
        }
        outcome
    }

    /// The rig's primary zone, when it has a zone.
    #[must_use]
    pub fn primary_zone_id(&self) -> Option<ZoneId> {
        primary_zone_id(&self.candidate)
    }

    /// The effect of one of the active scene's zones, by the rule every
    /// reader shares: the one an effect apply replaces and a status names.
    /// A scoped layer's effect is not it.
    #[must_use]
    pub fn zone_effect(&self, zone_id: ZoneId) -> Option<hypercolor_types::effect::EffectId> {
        self.candidate
            .active_scene()?
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)
            .and_then(|zone| zone.effect_layer()?.effect_id())
    }

    /// Load an effect into the active scene's primary zone, creating the
    /// zone when the scene has none.
    pub fn upsert_primary_zone(
        &mut self,
        metadata: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        preset_id: Option<PresetId>,
        layout: SpatialLayout,
        trigger: ChangeTrigger,
        previous: Option<EffectRef>,
    ) -> Result<Zone, DomainError> {
        let scene_id = self
            .candidate
            .active_scene_id()
            .copied()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
        let kind = if self.primary_zone_id().is_some() {
            ZoneChangeKind::Updated
        } else {
            ZoneChangeKind::Created
        };
        let zone = self
            .candidate
            .upsert_primary_zone(metadata, controls, preset_id, layout)
            .map_err(|error| {
                DomainError::Internal(anyhow::anyhow!(
                    "Failed to update active scene primary zone: {error}"
                ))
            })?
            .clone();
        self.persists_scene_content = true;
        self.record_effect_started(metadata, &zone, trigger, previous);
        self.record_zone_change(scene_id, &zone, kind);
        Ok(zone)
    }

    /// Load an effect into a named zone, which keeps its own layout.
    pub fn apply_effect_to_zone(
        &mut self,
        zone_id: ZoneId,
        metadata: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        preset_id: Option<PresetId>,
        trigger: ChangeTrigger,
        previous: Option<EffectRef>,
    ) -> Result<Zone, DomainError> {
        let scene_id = self
            .candidate
            .active_scene_id()
            .copied()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
        let zone = self
            .candidate
            .apply_effect_to_zone(zone_id, metadata, controls, preset_id)
            .map_err(|error| {
                DomainError::validation(format!("Failed to apply effect to zone: {error}"))
            })?
            .clone();
        self.persists_scene_content = true;
        self.record_effect_started(metadata, &zone, trigger, previous);
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        Ok(zone)
    }

    fn record_effect_started(
        &mut self,
        metadata: &EffectMetadata,
        zone: &Zone,
        trigger: ChangeTrigger,
        previous: Option<EffectRef>,
    ) {
        self.events.push(HypercolorEvent::EffectStarted {
            effect: EffectRef {
                id: metadata.id.to_string(),
                name: metadata.name.clone(),
                engine: "servo".to_owned(),
            },
            trigger,
            previous,
            transition: None,
            zone_id: Some(zone.id),
            zone_name: Some(zone.name.clone()),
        });
    }

    /// Activate a scene for every zone it covers.
    ///
    /// Activation moves the priority stack and the transition state,
    /// neither of which is persisted scene content, so this intent does
    /// not arm a scene-store write.
    pub fn activate(
        &mut self,
        scene_id: SceneId,
        transition: Option<TransitionSpec>,
        reason: SceneChangeReason,
    ) -> Result<(), DomainError> {
        self.restack(reason, |scenes| scenes.activate(&scene_id, transition))
            .map(|_| ())
            .map_err(|error| DomainError::conflict(format!("Failed to activate scene: {error}")))
    }

    /// Activate a scene for some of the zones it covers.
    pub fn activate_zones(
        &mut self,
        scene_id: SceneId,
        zones: &[ZoneId],
        transition: Option<TransitionSpec>,
        reason: SceneChangeReason,
    ) -> Result<(), DomainError> {
        self.restack(reason, |scenes| {
            scenes.activate_zones(&scene_id, zones, transition)
        })
        .map(|_| ())
        .map_err(|error| {
            DomainError::validation_field("zones", format!("Failed to activate scene: {error}"))
        })
    }

    /// Deactivate the active scene. Each zone it owned goes to the next
    /// scene that covers it.
    ///
    /// Like [`Self::activate`], this moves only the priority stack.
    pub fn deactivate_current(&mut self, reason: SceneChangeReason) {
        self.restack(reason, |scenes| {
            scenes.deactivate_current();
        });
    }

    /// Take some zones from the scenes that own them. Each goes to the next
    /// scene that covers it, and one the Default scene owns stays there.
    pub fn release_zones(&mut self, zones: &[ZoneId], reason: SceneChangeReason) {
        self.restack(reason, |scenes| {
            for zone_id in zones {
                if let Some(owner) = scenes.zone_owner(*zone_id) {
                    scenes.release_zones(&owner, &[*zone_id]);
                }
            }
        });
    }

    /// Take one scene off some zones, or off every zone and its screens,
    /// whether it owns them or is beneath another scene. A zone it is not on
    /// in stays as it is.
    pub fn take_off(
        &mut self,
        scene_id: SceneId,
        zones: Option<&[ZoneId]>,
        reason: SceneChangeReason,
    ) {
        self.restack(reason, |scenes| match zones {
            Some(zones) => scenes.release_zones(&scene_id, zones),
            None => scenes.deactivate(&scene_id),
        });
    }

    /// Replace the scene stack with a saved one, highest entry first.
    pub fn restore_stack(&mut self, entries: Vec<StackEntry>, reason: SceneChangeReason) {
        self.restack(reason, |scenes| {
            scenes.restore_stack(entries);
        });
    }

    /// Align the rig's zones with a newly authoritative layout: a primary
    /// zone that follows the active layout takes it whole, and any other
    /// zone takes its canvas.
    pub fn realign_primary_layout(&mut self, layout: &SpatialLayout) {
        self.candidate.sync_primary_zone_layout(layout);
    }

    /// Replace the rig's zones without scheduling a redundant store write.
    ///
    /// The restored zones are what the rig held before this write, so they
    /// are what the write is settled against: a realign later in the same
    /// mutation that takes a screen's output away finds the screen here.
    pub fn restore_partition(&mut self, records: Vec<ZoneRecord>) -> Result<(), DomainError> {
        self.candidate
            .restore_partition(records)
            .map_err(|error| DomainError::validation(format!("Invalid zones: {error}")))?;
        self.screens_before = self.candidate.screen_placements();
        Ok(())
    }

    /// Restore a persisted scene without scheduling a redundant store write.
    pub fn restore_scene(&mut self, scene: Scene) -> Result<(), DomainError> {
        self.candidate.update(scene).map_err(|error| {
            DomainError::Internal(anyhow::anyhow!("Failed to restore scene: {error}"))
        })
    }

    // ── Scene library ────────────────────────────────────────────────

    /// Add a scene to the library.
    pub fn create_scene(&mut self, scene: Scene) -> Result<(), DomainError> {
        let event = HypercolorEvent::SceneLibraryChanged {
            scene_id: scene.id,
            kind: SceneLibraryChangeKind::Created,
            name: Some(scene.name.clone()),
        };
        self.candidate
            .create(scene)
            .map_err(|error| DomainError::conflict(format!("Failed to create scene: {error}")))?;
        self.persists_scene_content = true;
        self.events.push(event);
        Ok(())
    }

    /// Replace a scene's stored definition.
    pub fn update_scene(&mut self, scene: Scene) -> Result<(), DomainError> {
        let event = HypercolorEvent::SceneLibraryChanged {
            scene_id: scene.id,
            kind: SceneLibraryChangeKind::Updated,
            name: Some(scene.name.clone()),
        };
        self.restack(SceneChangeReason::UserDeactivate, |scenes| {
            scenes.update(scene)
        })
        .map_err(|error| {
            DomainError::Internal(anyhow::anyhow!("Failed to update scene: {error}"))
        })?;
        self.persists_scene_content = true;
        self.events.push(event);
        Ok(())
    }

    /// Remove a scene from the library.
    pub fn delete_scene(&mut self, scene_id: &SceneId) -> Result<Scene, DomainError> {
        let scene = self
            .restack(SceneChangeReason::UserDeactivate, |scenes| {
                scenes.delete(scene_id)
            })
            .map_err(|error| DomainError::not_found(ResourceKind::Scene, error))?;
        self.persists_scene_content = true;
        self.events.push(HypercolorEvent::SceneLibraryChanged {
            scene_id: *scene_id,
            kind: SceneLibraryChangeKind::Deleted,
            name: None,
        });
        Ok(scene)
    }

    // ── Zones ────────────────────────────────────────────────────────

    /// Add a custom zone to a scene.
    pub fn create_zone(
        &mut self,
        scene_id: SceneId,
        name: String,
        color: Option<String>,
        fallback_canvas: (u32, u32),
    ) -> Result<ZoneId, ZoneMutationError> {
        let zone_id = self
            .candidate
            .create_zone(&scene_id, name, color, fallback_canvas)?;
        self.persists_scene_content = true;
        if let Some(zone) = self.zone_in(scene_id, zone_id) {
            self.events
                .push(zone_changed_event(scene_id, &zone, ZoneChangeKind::Created));
        }
        Ok(zone_id)
    }

    /// Patch a zone's presentation metadata.
    pub fn update_zone_meta(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        patch: ZoneMetaPatch,
    ) -> Result<Zone, ZoneMutationError> {
        let zone = self.candidate.update_zone_meta(&scene_id, zone_id, patch)?;
        self.persists_scene_content = true;
        if !self.events.iter().any(|event| {
            matches!(event,
                HypercolorEvent::ZoneChanged { scene_id: owner, zone_id: id, .. }
                if *owner == scene_id && *id == zone_id
            )
        }) {
            self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        }
        Ok(zone)
    }

    /// Remove a custom zone from a scene.
    pub fn delete_zone(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        absent: &ScreenSurfaces,
    ) -> Result<(), ZoneMutationError> {
        let removed = self.zone_in(scene_id, zone_id);
        self.restack(SceneChangeReason::UserDeactivate, |scenes| {
            scenes.delete_zone(&scene_id, zone_id, absent)
        })?;
        self.persists_scene_content = true;
        if let Some(zone) = removed {
            self.events
                .push(zone_changed_event(scene_id, &zone, ZoneChangeKind::Removed));
        }
        Ok(())
    }

    /// Move one output into a zone. See [`Self::assign_outputs`].
    pub fn assign_output(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        output: Output,
        placement: OutputPlacement,
    ) -> Result<Vec<LayerMove>, ZoneMutationError> {
        self.assign_outputs(scene_id, zone_id, vec![output], placement)
    }

    /// Move a set of outputs into a zone as one membership edit.
    ///
    /// Scoped layers follow outputs that leave another zone together, and
    /// the returned moves say which layers went where.
    pub fn assign_outputs(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        outputs: Vec<Output>,
        placement: OutputPlacement,
    ) -> Result<Vec<LayerMove>, ZoneMutationError> {
        let before = self.stacks_in(scene_id);
        let layer_moves = self
            .candidate
            .assign_outputs_to_zone(&scene_id, zone_id, outputs, placement)?;
        self.persists_scene_content = true;
        if let Some(zone) = self.zone_in(scene_id, zone_id) {
            self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        }
        self.record_stack_changes(scene_id, &before);
        Ok(layer_moves)
    }

    /// Move scoped layers between zones, or narrow them, as a planned or
    /// replayed membership edit names them. Call it after the edit's
    /// outputs have moved. Returns the moves that describe the stacks as they
    /// ended up.
    pub fn apply_layer_moves(
        &mut self,
        scene_id: SceneId,
        layer_moves: &[LayerMove],
    ) -> Result<Vec<LayerMove>, LayerMutationError> {
        let before = self.stacks_in(scene_id);
        let applied = self.candidate.apply_layer_moves(scene_id, layer_moves)?;
        self.persists_scene_content = true;
        self.record_stack_changes(scene_id, &before);
        Ok(applied)
    }

    /// What every lighting zone of a scene has in its stack.
    fn stacks_in(&self, scene_id: SceneId) -> HashMap<ZoneId, Vec<SceneLayer>> {
        self.candidate
            .addressed_scene(&scene_id)
            .into_iter()
            .flat_map(|scene| &scene.zones)
            .filter(|zone| zone.is_led_zone())
            .map(|zone| (zone.id, zone.layers.clone()))
            .collect()
    }

    /// Publish the stack change of every zone a membership edit left with
    /// other layers than it had `before`.
    fn record_stack_changes(
        &mut self,
        scene_id: SceneId,
        before: &HashMap<ZoneId, Vec<SceneLayer>>,
    ) {
        let after = self
            .candidate
            .addressed_scene(&scene_id)
            .map(|scene| scene.zones.clone())
            .unwrap_or_default();
        for zone in after {
            let Some(had) = before
                .get(&zone.id)
                .filter(|layers| **layers != zone.layers)
            else {
                continue;
            };
            let only = |some: &[SceneLayer], all: &[SceneLayer]| {
                some.iter()
                    .eq(all.iter().filter(|layer| some.contains(layer)))
            };
            // A zone that both gains and loses layers changed, plainly.
            let kind = if only(had, &zone.layers) {
                LayerStackChangeKind::Created
            } else if only(&zone.layers, had) {
                LayerStackChangeKind::Removed
            } else {
                LayerStackChangeKind::Updated
            };
            self.record_layer_change(scene_id, &zone, kind);
        }
    }

    /// Drop one output out of whatever zone holds it.
    pub fn unassign_output(
        &mut self,
        scene_id: SceneId,
        output_id: &str,
    ) -> Result<(), ZoneMutationError> {
        let zone_id = self
            .candidate
            .zone_records()
            .iter()
            .find(|zone| {
                zone.layout
                    .zones
                    .iter()
                    .any(|output| output.id == output_id)
            })
            .map(|zone| zone.id);
        self.candidate.unassign_output(&scene_id, output_id)?;
        self.persists_scene_content = true;
        if let Some(zone) = zone_id.and_then(|zone_id| self.zone_in(scene_id, zone_id)) {
            self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        }
        Ok(())
    }

    /// Reposition a zone's outputs without changing which it owns.
    pub fn set_zone_layout(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layout: SpatialLayout,
    ) -> Result<Zone, ZoneMutationError> {
        let zone = self
            .candidate
            .update_zone_layout(&scene_id, zone_id, layout)?;
        self.persists_scene_content = true;
        self.saved_zone_layouts.insert(zone_id);
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        Ok(zone)
    }

    /// Choose what a scene does with outputs no zone claims.
    pub fn set_unassigned_behavior(
        &mut self,
        scene_id: SceneId,
        behavior: UnassignedBehavior,
    ) -> Result<UnassignedBehavior, ZoneMutationError> {
        let behavior = self
            .candidate
            .set_unassigned_behavior(&scene_id, behavior)?;
        self.persists_scene_content = true;
        self.events.push(HypercolorEvent::SceneSettingsChanged {
            scene_id,
            revision: self.base_revision.saturating_add(1),
            kind: SceneSettingsChangeKind::UnassignedBehavior,
        });
        Ok(behavior)
    }

    // ── Effect slots and controls ────────────────────────────────────

    /// Unload whatever effect a zone runs.
    pub fn clear_zone_effect(
        &mut self,
        zone_id: ZoneId,
        stopped_effect: Option<EffectRef>,
        reason: EffectStopReason,
    ) -> Option<Zone> {
        let scene_id = self.candidate.active_scene_id().copied()?;
        let zone = self.candidate.clear_zone_effect(zone_id).cloned()?;
        self.persists_scene_content = true;
        if let Some(effect) = stopped_effect {
            self.events.push(HypercolorEvent::EffectStopped {
                effect,
                reason,
                zone_id: Some(zone.id),
                zone_name: Some(zone.name.clone()),
            });
        }
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        Some(zone)
    }

    /// Merge control overrides into a zone with no effect precondition.
    pub fn patch_zone_controls(
        &mut self,
        zone_id: ZoneId,
        updates: HashMap<String, ControlValue>,
    ) -> Option<Zone> {
        let scene_id = self.candidate.active_scene_id().copied()?;
        let zone = self
            .candidate
            .patch_zone_controls(zone_id, updates)?
            .clone();
        self.persists_scene_content = true;
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::ControlsPatched);
        Some(zone)
    }

    /// Force the active scene's resolved zones to be recomputed.
    ///
    /// The resolved zones are derived state, so this bumps the
    /// render-zone revision without touching persisted scene content.
    pub fn invalidate_active_zones(&mut self) {
        self.candidate.invalidate_resolved_zones();
    }

    // ── Layer stacks ─────────────────────────────────────────────────

    /// Insert a layer into a zone's stack.
    pub fn insert_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer: SceneLayer,
        index: Option<usize>,
        expected_version: Option<u64>,
    ) -> Result<Zone, LayerMutationError> {
        let (zone, _version) =
            self.candidate
                .insert_zone_layer(scene_id, zone_id, layer, index, expected_version)?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::Created);
        Ok(zone)
    }

    /// Replace the whole-zone layers of one exact live lighting zone in this
    /// candidate with a color, keeping its scoped layers as an effect apply
    /// does.
    ///
    /// # Errors
    ///
    /// Refuses stale revisions, a different active scene, missing zones and
    /// display-owned zones before changing the candidate. A locked scene that
    /// owns the zone lets go of it; see [`Self::open_zone`].
    pub fn set_runtime_zone_color(
        &mut self,
        target: super::runtime_zone::RuntimeZoneTarget,
        color: hypercolor_color::Rgb,
    ) -> Result<Zone, DomainError> {
        super::scene_tree::check_scene_fence(
            self,
            Some(&SceneFence::revision_only(target.revision)),
        )?;
        if self.live_scene_id()? != target.scene_id {
            return Err(DomainError::conflict(
                "the requested scene is no longer active",
            ));
        }
        super::scene_tree::ensure_live_zone_mutable(self, target.zone_id)?;
        self.open_zone(target.zone_id);
        let scene_id = self.live_scene_id()?;
        let layer = color_layer(color);
        let (zone, _) = self
            .candidate
            .replace_zone_base_layer(scene_id, target.zone_id, layer)
            .map_err(|error| DomainError::Internal(anyhow::anyhow!("{error:?}")))?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::Updated);
        Ok(zone)
    }

    /// Drop one layer out of a zone's stack.
    pub fn remove_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        expected_version: Option<u64>,
    ) -> Result<Zone, LayerMutationError> {
        let (zone, _version) =
            self.candidate
                .remove_zone_layer(scene_id, zone_id, layer_id, expected_version)?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::Removed);
        Ok(zone)
    }

    /// Replace one layer in place while publishing one coherent stack change.
    ///
    /// The replacement's scope is final: a caller that means to keep the
    /// replaced layer's scope copies it onto the replacement first.
    pub fn replace_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        layer: SceneLayer,
    ) -> Result<Zone, LayerMutationError> {
        let (zone, _version) = self
            .candidate
            .replace_zone_layer(scene_id, zone_id, layer_id, layer, None)?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::Updated);
        Ok(zone)
    }

    /// Rewrite a zone's layer order.
    pub fn reorder_layers(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_ids: Vec<SceneLayerId>,
        expected_version: Option<u64>,
    ) -> Result<Zone, LayerMutationError> {
        let (zone, _version) =
            self.candidate
                .reorder_zone_layers(scene_id, zone_id, layer_ids, expected_version)?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::Reordered);
        Ok(zone)
    }

    /// Merge control overrides into one effect layer.
    pub fn patch_layer_controls(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        updates: HashMap<String, ControlValue>,
        expected_version: Option<u64>,
    ) -> Result<Zone, LayerMutationError> {
        let (zone, _version) = self.candidate.patch_zone_layer_effect_controls(
            scene_id,
            zone_id,
            layer_id,
            updates,
            expected_version,
        )?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_layer_change(scene_id, &zone, LayerStackChangeKind::ControlsPatched);
        Ok(zone)
    }

    /// Merge control overrides and drop named input bindings in one
    /// mutation (Spec 78 §1.6).
    pub fn patch_layer_controls_and_bindings(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        updates: HashMap<String, ControlValue>,
        clear_bindings: &[String],
        expected_version: Option<u64>,
        trigger: ChangeTrigger,
        previous_values: &HashMap<String, ControlValue>,
    ) -> Result<Zone, LayerMutationError> {
        let effect_id = self.zone_in(scene_id, zone_id).and_then(|zone| {
            zone.layers
                .iter()
                .find(|layer| layer.id == layer_id)?
                .effect_id()
        });
        let changed_values = updates.clone();
        let (zone, _version) = self.candidate.patch_zone_layer_controls_and_bindings(
            scene_id,
            zone_id,
            layer_id,
            updates,
            clear_bindings,
            expected_version,
        )?;
        let zone = zone.clone();
        self.persists_scene_content = true;
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::ControlsPatched);
        if let Some(effect_id) = effect_id {
            for (control_id, new_value) in changed_values {
                let Some(old_value) = previous_values.get(&control_id) else {
                    continue;
                };
                if old_value == &new_value {
                    continue;
                }
                self.events.push(HypercolorEvent::EffectControlChanged {
                    effect_id: effect_id.to_string(),
                    control_id,
                    old_value: old_value.clone(),
                    new_value,
                    zone_id,
                    layer_id,
                    trigger: trigger.clone(),
                });
            }
        }
        self.record_layer_stack_event(scene_id, &zone, LayerStackChangeKind::ControlsPatched);
        Ok(zone)
    }

    // ── Screens ──────────────────────────────────────────────────────

    /// Replace the table of connected screens the scene manager lowers
    /// screen layers against, reporting whether it changed.
    ///
    /// The table is runtime state, so this arms no scene-store write. A
    /// screen that appears or leaves gains or loses its view, and the
    /// change is published the way a display zone's was.
    pub fn set_screen_surfaces(&mut self, surfaces: ScreenSurfaces) -> bool {
        let scene_id = self.candidate.active_scene_id().copied();
        let before = scene_id.map_or_else(Vec::new, |id| self.candidate.screen_views(&id));
        if !self.candidate.set_screen_surfaces(surfaces) {
            return false;
        }
        let Some(scene_id) = scene_id else {
            return true;
        };
        let after = self.candidate.screen_views(&scene_id);
        for view in &after {
            match before.iter().find(|held| held.zone.id == view.zone.id) {
                None => self.record_zone_change(scene_id, &view.zone, ZoneChangeKind::Created),
                Some(held) if held != view => {
                    self.record_zone_change(scene_id, &view.zone, ZoneChangeKind::Updated);
                }
                Some(_) => {}
            }
        }
        for view in &before {
            if !after.iter().any(|held| held.zone.id == view.zone.id) {
                self.record_zone_change(scene_id, &view.zone, ZoneChangeKind::Removed);
            }
        }
        true
    }

    /// The view of one connected screen in the active scene.
    #[must_use]
    pub fn screen_view(&self, device_id: DeviceId) -> Option<ScreenView> {
        let scene_id = self.candidate.active_scene_id()?;
        self.candidate.screen_view(scene_id, device_id)
    }

    /// Plan the scoped layers that follow a set of output moves. See
    /// [`SceneManager::plan_output_moves`].
    pub fn plan_output_moves(
        &mut self,
        scene_id: SceneId,
        moves: &[hypercolor_core::scene::OutputMove],
    ) -> Vec<LayerMove> {
        self.candidate.plan_output_moves(scene_id, moves)
    }

    /// The scene a zone of the live scene shows, as its resource names it.
    #[must_use]
    pub fn zone_scene(&self, zone: &Zone) -> Option<ZoneSceneRef> {
        super::scene_tree::zone_scene(&self.candidate, zone)
    }

    /// [`Self::settled_zone`] as the wire resource.
    pub fn settled_resource(&mut self, zone: Zone) -> ZoneResource {
        let (zone, owner) = self.settled_zone(zone);
        super::scene_tree::screen_zone_resource(&zone, owner.as_ref(), self.zone_scene(&zone))
    }

    /// Settle the scene and answer with a zone as the commit will leave
    /// it: the zone itself, or the view of its screen when the settle
    /// turned a stored display zone into screen layers. The second value
    /// is the zone and member that place that screen.
    pub fn settled_zone(&mut self, zone: Zone) -> (Zone, Option<(ZoneId, String)>) {
        self.settle_screens();
        let Some(scene) = self.candidate.active_scene() else {
            return (zone, None);
        };
        if let Some(held) = scene.zones.iter().find(|held| held.id == zone.id) {
            return (held.clone(), None);
        }
        let view = zone
            .display_target
            .as_ref()
            .and_then(|target| self.candidate.screen_view(&scene.id, target.device_id));
        match view {
            Some(view) => (view.zone, view.owner),
            None => (zone, None),
        }
    }

    /// Put every known screen's stack of the live scene where its
    /// placement says it belongs: screen layers in the zone that holds the
    /// screen's output, a stored display zone when no zone does.
    ///
    /// The commit runs this for every mutation. A service calls it first
    /// when it answers with the scene, so its answer is the scene as it
    /// will be committed. Running it again changes nothing.
    pub fn settle_screens(&mut self) -> screens::ScreenSettle {
        let report = self.candidate.settle_screens(&self.screens_before);
        if report.changed() {
            self.persists_scene_content = true;
            if let Some(scene) = self.candidate.active_scene() {
                let events = settled_layer_events(scene, &report);
                self.events.extend(events);
            }
        }
        report
    }

    /// The zone and output that place a screen, when the scene that says
    /// what the screen shows is also the one that zone shows.
    ///
    /// That scene keeps the screen's stack as layers of the zone. A scene
    /// that speaks for a screen from outside the zone keeps it in a stored
    /// display zone, and the zone's layers for it are another scene's.
    #[must_use]
    pub fn screen_placement(&self, device_id: DeviceId) -> Option<(ZoneId, String)> {
        let scene = self.candidate.active_scene()?;
        let (zone, output) =
            screens::screen_placement(scene, self.candidate.screen_surfaces(), device_id)?;
        (self.candidate.zone_owner(zone.id) == self.candidate.screen_owner(device_id))
            .then(|| (zone.id, output.id.clone()))
    }

    /// Make sure the scene stores a display zone for a screen no zone
    /// places, and return its id.
    pub fn ensure_display_zone(
        &mut self,
        scene_id: SceneId,
        device_id: DeviceId,
    ) -> Result<ZoneId, ZoneMutationError> {
        let existed = self
            .candidate
            .addressed_scene(&scene_id)
            .is_some_and(|scene| scene.display_zone_for(device_id).is_some());
        let zone_id = self.candidate.ensure_display_zone(&scene_id, device_id)?;
        if !existed {
            self.persists_scene_content = true;
            if let Some(zone) = self.zone_in(scene_id, zone_id) {
                self.record_zone_change(scene_id, &zone, ZoneChangeKind::Created);
            }
        }
        Ok(zone_id)
    }

    /// Make one face the whole stack of the stored display zone of a
    /// screen no zone places, creating the zone when there is none.
    pub fn write_display_zone_face(
        &mut self,
        scene_id: SceneId,
        device_id: DeviceId,
        effect: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        target: hypercolor_types::scene::DisplayFaceTarget,
    ) -> Result<Zone, ZoneMutationError> {
        let existed = self
            .candidate
            .addressed_scene(&scene_id)
            .is_some_and(|scene| scene.display_zone_for(device_id).is_some());
        let zone = self
            .candidate
            .write_display_zone_face(&scene_id, device_id, effect, controls, target)?
            .clone();
        self.persists_scene_content = true;
        let kind = if existed {
            ZoneChangeKind::Updated
        } else {
            ZoneChangeKind::Created
        };
        self.record_zone_change(scene_id, &zone, kind);
        Ok(zone)
    }

    /// Remove a scene's stored display zone for one device.
    pub fn remove_legacy_display_zone(
        &mut self,
        scene_id: SceneId,
        device_id: DeviceId,
    ) -> Option<Zone> {
        let removed = self
            .candidate
            .remove_legacy_display_zone(&scene_id, device_id)?;
        self.persists_scene_content = true;
        self.record_zone_change(scene_id, &removed, ZoneChangeKind::Removed);
        Some(removed)
    }

    /// Rewrite the stack of the zone that places a screen, on that
    /// screen's behalf, and publish the change for both the zone and the
    /// screen's view.
    pub fn edit_screen_layers<T>(
        &mut self,
        scene_id: SceneId,
        owner: ZoneId,
        device_id: DeviceId,
        kind: LayerStackChangeKind,
        edit: impl FnOnce(&mut Zone) -> Result<T, LayerMutationError>,
    ) -> Result<T, LayerMutationError> {
        let listed = |manager: &SceneManager| {
            manager
                .screen_views(&scene_id)
                .iter()
                .any(|view| view.device_id == device_id)
        };
        let was_listed = listed(&self.candidate);
        let value = self.candidate.edit_zone_layers(scene_id, owner, edit)?;
        self.persists_scene_content = true;
        if let Some(zone) = self.zone_in(scene_id, owner) {
            self.record_layer_change(scene_id, &zone, kind);
        }
        if let Some(view) = self.candidate.screen_view(&scene_id, device_id) {
            // A screen that is away is listed only while it has a stack,
            // so its first layer creates its view and its last removes it.
            let view_kind = match (was_listed, listed(&self.candidate)) {
                (false, true) => Some(ZoneChangeKind::Created),
                (true, false) => Some(ZoneChangeKind::Removed),
                (false, false) => None,
                (true, true) if kind == LayerStackChangeKind::ControlsPatched => {
                    Some(ZoneChangeKind::ControlsPatched)
                }
                (true, true) => Some(ZoneChangeKind::Updated),
            };
            if let Some(view_kind) = view_kind {
                self.record_zone_change(scene_id, &view.zone, view_kind);
            }
        }
        Ok(value)
    }

    fn zone_in(&self, scene_id: SceneId, zone_id: ZoneId) -> Option<Zone> {
        self.candidate
            .addressed_scene(&scene_id)
            .and_then(|scene| scene.zones.iter().find(|zone| zone.id == zone_id))
            .cloned()
    }

    /// Update how a display zone's face composes over the effect layer.
    pub fn patch_display_target(
        &mut self,
        zone_id: ZoneId,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    ) -> Option<Zone> {
        let scene_id = self.candidate.active_scene_id().copied()?;
        let zone = self
            .candidate
            .patch_display_zone_target(zone_id, blend_mode, opacity)?
            .clone();
        self.persists_scene_content = true;
        self.record_zone_change(scene_id, &zone, ZoneChangeKind::Updated);
        Some(zone)
    }

    /// Drop every scene's display zone for one device.
    pub fn remove_display_zones_for_device(&mut self, device_id: DeviceId) -> Vec<(SceneId, Zone)> {
        let removed = self.candidate.remove_display_zones_for_device(device_id);
        if !removed.is_empty() {
            self.persists_scene_content = true;
            for (scene_id, zone) in &removed {
                self.record_zone_change(*scene_id, zone, ZoneChangeKind::Removed);
            }
        }
        removed
    }

    /// Install the runtime overlay zone a display preference resolves to,
    /// reporting whether it moved anything.
    ///
    /// Default display zones are materialized from the preference store
    /// on every run, so they are runtime state rather than persisted
    /// scene content — and re-materializing the same preference is the
    /// common case, reached from device connects and from several read
    /// paths. Reporting `false` there lets the caller skip a commit that
    /// would mint a scene revision and invalidate every in-flight
    /// candidate for no change at all.
    ///
    /// The comparison normalizes runtime identities because a freshly
    /// built overlay mints them before it can discover the installed
    /// equivalent.
    pub fn set_default_display_zone(&mut self, zone: Zone) -> bool {
        let Some(device_id) = zone.display_target.as_ref().map(|target| target.device_id) else {
            return false;
        };
        let previous = self.candidate.default_display_zone_for(device_id).cloned();
        let unchanged = previous.as_ref().is_some_and(|installed| {
            let mut candidate = zone.clone();
            candidate.id = installed.id;
            if candidate.layers.len() == installed.layers.len() {
                for (candidate_layer, installed_layer) in
                    candidate.layers.iter_mut().zip(&installed.layers)
                {
                    candidate_layer.id = installed_layer.id;
                }
            }
            *installed == candidate
        });
        if unchanged {
            return false;
        }
        self.candidate.set_default_display_zone(zone);
        if let Some(installed) = self.candidate.default_display_zone_for(device_id).cloned() {
            let scene_id = self
                .candidate
                .active_scene_id()
                .copied()
                .unwrap_or(SceneId::DEFAULT);
            let kind = if previous.is_some() {
                ZoneChangeKind::Updated
            } else {
                ZoneChangeKind::Created
            };
            self.record_zone_change(scene_id, &installed, kind);
        }
        true
    }

    /// Remove a display's runtime default overlay zone.
    pub fn remove_default_display_zone(&mut self, device_id: DeviceId) -> Option<Zone> {
        let existing = self.candidate.default_display_zone_for(device_id).cloned();
        self.candidate.remove_default_display_zone(device_id);
        if let Some(zone) = existing.as_ref() {
            let scene_id = self
                .candidate
                .active_scene_id()
                .copied()
                .unwrap_or(SceneId::DEFAULT);
            self.record_zone_change(scene_id, zone, ZoneChangeKind::Removed);
        }
        existing
    }
}

// ── Commit ───────────────────────────────────────────────────────────────

/// Install a candidate, admit its snapshot, then persist and publish.
///
/// The compare-and-swap on the base revision refuses a candidate built
/// from a revision that no longer exists, rather than letting it
/// silently overwrite whatever landed in between. That swap is the
/// whole concurrency story: the revision advances in
/// [`SceneCommitSequencer::admit`](crate::domain::commit::SceneCommitSequencer),
/// which this function and the frame-boundary layout transaction call,
/// and every scene mutation the daemon serves joins that admission
/// order.
///
/// # Errors
///
/// Only pre-admission rejections: a stale base revision
/// ([`DomainError::Conflict`]) or a snapshot that will not
/// serialize ([`DomainError::Internal`]). Once the bytes are admitted
/// the mutation is committed, and where they ended up is reported by
/// [`SceneCommit::durability`].
pub async fn commit_scene(
    ctx: &SceneContext,
    mutation: SceneMutation,
) -> Result<SceneCommit, DomainError> {
    ctx.commit(mutation).await
}

/// How many times an idempotent reconciliation rebuilds its candidate
/// before giving up on the compare-and-swap.
pub const COMMIT_ATTEMPTS: usize = 4;

/// Build and commit an idempotent reconciliation, rebuilding the
/// candidate whenever a concurrent commit wins the swap.
///
/// Only reconciliations belong here. A request the user made should
/// surface the conflict so the caller can rebase against current state,
/// but a sweep that recomputes its whole intent from live state has
/// nothing to rebase and nobody to tell. `build` runs against a fresh
/// candidate on every attempt, so it must not carry state forward from a
/// previous one.
///
/// A `build` that returns `None` found nothing to do, and the
/// reconciliation ends there without a commit — which matters, because
/// a commit mints a scene revision and invalidates every in-flight
/// candidate whether or not it changed anything.
///
/// # Errors
///
/// Whatever `build` returns, or the last [`DomainError::Conflict`] when
/// every attempt loses.
pub async fn commit_retrying<T>(
    ctx: &SceneContext,
    build: impl FnMut(&mut SceneMutation) -> Result<Option<T>, DomainError>,
) -> Result<Option<(T, SceneCommit)>, DomainError> {
    ctx.commit_retrying(build).await
}

// ── Scene media admission ────────────────────────────────────────────────

pub(crate) const MEDIA_SOFT_PRODUCER_COST_US: u64 = 60_000;
const LOTTIE_PRODUCER_COST_US: u64 = 8_000;
const VIDEO_PRODUCER_COST_US: u64 = 20_000;
const LIVESTREAM_PRODUCER_COST_US: u64 = 25_000;

/// Structured producer-cap violation details shared by every adapter.
#[derive(Debug)]
pub struct MediaAdmissionViolationDetails {
    pub message: String,
    pub caps: MediaProducerCaps,
    pub counts: MediaProducerCounts,
    pub layers: MediaProducerLayers,
}

#[derive(Debug, Default)]
struct MediaAdmissionCounts {
    video_asset_ids: HashSet<AssetId>,
    livestream_asset_ids: HashSet<AssetId>,
    lottie_asset_ids: HashSet<AssetId>,
    estimated_cost_us: u64,
    video_layers: Vec<MediaLayerDetail>,
    livestream_layers: Vec<MediaLayerDetail>,
}

impl MediaAdmissionCounts {
    const fn estimated_cost_us(&self) -> u64 {
        self.estimated_cost_us
    }
}

/// Media-cap inputs resolved before a candidate transaction begins.
#[derive(Debug)]
pub struct MediaAdmissionContext {
    asset_mime_types: HashMap<AssetId, String>,
    media_config: MediaConfig,
}

impl MediaAdmissionContext {
    pub(crate) fn new(
        asset_mime_types: HashMap<AssetId, String>,
        media_config: MediaConfig,
    ) -> Self {
        Self {
            asset_mime_types,
            media_config,
        }
    }

    /// Hold a scene to the media producers the compositor can keep up with,
    /// and answer with what they cost a frame, in microseconds.
    ///
    /// # Errors
    ///
    /// [`DomainError::Validation`] with the canonical cap, count, and layer
    /// details when the scene exceeds a configured producer limit.
    pub fn admit(&self, scene: &Scene) -> Result<u64, DomainError> {
        let counts = scene_media_admission_counts(scene, &self.asset_mime_types);
        match scene_media_admission_violation_details(&counts, &self.media_config) {
            Some(violation) => Err(DomainError::validation_details(
                violation.message.clone(),
                DomainErrorDetails::MediaAdmission(Box::new(violation)),
            )),
            None => Ok(counts.estimated_cost_us()),
        }
    }
}

fn scene_media_admission_violation_details(
    counts: &MediaAdmissionCounts,
    media_config: &MediaConfig,
) -> Option<MediaAdmissionViolationDetails> {
    let video_cap = usize::from(media_config.max_video_producers.clamp(1, 4));
    let livestream_cap = usize::from(media_config.max_livestream_producers.clamp(0, 2));
    let video_count = counts.video_asset_ids.len();
    let livestream_count = counts.livestream_asset_ids.len();

    if video_count <= video_cap && livestream_count <= livestream_cap {
        return None;
    }

    let mut violations = Vec::new();
    if video_count > video_cap {
        violations.push(format!("video producers {video_count}/{video_cap}"));
    }
    if livestream_count > livestream_cap {
        violations.push(format!(
            "livestream producers {livestream_count}/{livestream_cap}"
        ));
    }

    Some(MediaAdmissionViolationDetails {
        message: format!(
            "Scene exceeds media producer caps: {}",
            violations.join(", ")
        ),
        caps: MediaProducerCaps {
            video: video_cap,
            livestream: livestream_cap,
        },
        counts: MediaProducerCounts {
            video: video_count,
            livestream: livestream_count,
        },
        layers: MediaProducerLayers {
            video: counts.video_layers.clone(),
            livestream: counts.livestream_layers.clone(),
        },
    })
}

fn scene_media_admission_counts(
    scene: &Scene,
    asset_mime_types: &HashMap<AssetId, String>,
) -> MediaAdmissionCounts {
    let mut counts = MediaAdmissionCounts::default();

    for zone in scene.zones.iter().filter(|zone| zone.enabled) {
        for layer in zone.layers.iter().filter(|layer| layer.enabled) {
            let LayerSource::Media { asset_id, .. } = &layer.source else {
                continue;
            };
            let Some(mime_type) = asset_mime_types.get(asset_id) else {
                continue;
            };

            match mime_type.as_str() {
                "video/mp4" | "video/webm" => {
                    if counts.video_asset_ids.insert(*asset_id) {
                        counts.estimated_cost_us = counts
                            .estimated_cost_us
                            .saturating_add(VIDEO_PRODUCER_COST_US);
                    }
                    counts.video_layers.push(media_admission_layer_detail(
                        zone, layer, *asset_id, mime_type,
                    ));
                }
                "application/vnd.hypercolor.stream-url" => {
                    if counts.livestream_asset_ids.insert(*asset_id) {
                        counts.estimated_cost_us = counts
                            .estimated_cost_us
                            .saturating_add(LIVESTREAM_PRODUCER_COST_US);
                    }
                    counts.livestream_layers.push(media_admission_layer_detail(
                        zone, layer, *asset_id, mime_type,
                    ));
                }
                "application/json" if counts.lottie_asset_ids.insert(*asset_id) => {
                    counts.estimated_cost_us = counts
                        .estimated_cost_us
                        .saturating_add(LOTTIE_PRODUCER_COST_US);
                }
                _ => {}
            }
        }
    }

    counts
}

fn media_admission_layer_detail(
    zone: &Zone,
    layer: &SceneLayer,
    asset_id: AssetId,
    mime_type: &str,
) -> MediaLayerDetail {
    MediaLayerDetail {
        zone_id: zone.id.to_string(),
        zone_name: zone.name.clone(),
        layer_id: layer.id.to_string(),
        layer_name: layer.name.clone(),
        asset_id: asset_id.to_string(),
        mime_type: mime_type.to_owned(),
    }
}

// ── activate_scene ───────────────────────────────────────────────────────

/// Put a scene on, over the scenes that are on already.
#[derive(Debug, Clone)]
pub struct ActivateScene {
    /// Which scene to activate. Adapters resolve names to ids.
    pub scene_id: SceneId,
    /// The zones to activate it for, out of those it covers. `None` claims
    /// them all.
    pub zones: Option<Vec<ZoneId>>,
    /// Overrides the scene's authored transition duration when present.
    pub transition_ms: Option<u64>,
}

/// The outcome of a scene activation.
#[derive(Debug)]
pub struct SceneActivated {
    /// The scene that is now current.
    pub scene_id: SceneId,
    /// Its name, resolved before activation.
    pub scene_name: String,
    /// Which scene was current before, when one was.
    pub previous_scene_id: Option<SceneId>,
    /// The estimated producer cost that drove soft admission.
    pub estimated_cost_us: u64,
    /// The post-commit named-layout outcome.
    pub layout: SceneLayoutActivationOutcome,
    /// The post-commit activation-brightness outcome.
    pub brightness: SideEffectOutcome,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// Activate a scene: put it on the stack, hold what the rig then shows to
/// the media producer caps, apply soft admission, reconcile connectivity,
/// then persist the converged runtime projection.
///
/// Its named layout and activation brightness are about the whole rig, so
/// they apply only when the activation takes all the scene covers and the
/// scene owns the primary zone afterwards.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown scene,
/// [`DomainError::Validation`] when the rig would exceed the hard media
/// producer caps or the scene does not cover a zone it is asked to take, and
/// [`DomainError::Conflict`] when it covers no zone at all or a concurrent
/// scene mutation lands first.
pub async fn activate_scene(
    ctx: &SceneLibraryContext,
    command: ActivateScene,
) -> Result<SceneActivated, DomainError> {
    activate_scene_fenced(ctx, command, None).await
}

pub(crate) async fn activate_scene_fenced(
    ctx: &SceneLibraryContext,
    command: ActivateScene,
    fence: Option<SceneFence>,
) -> Result<SceneActivated, DomainError> {
    let media_admission = ctx.scene.media_admission_context().await;
    let _activation_guard = ctx.layout.acquire_scene_activation_guard().await;
    let layout_guard = ctx.layout.acquire_update_guard().await;

    let mut mutation = ctx.scene.begin_mutation().await;
    super::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    // Read after the mutation begins. Its commit lands only if nothing
    // else committed since, so the table it installs was read later than
    // any table already installed and cannot take a newer one back.
    let screens = ctx
        .layout
        .known_screen_surfaces(ctx.scene.layout_runtime())
        .await;
    let previous_scene_id = mutation.scenes().active_scene_id().copied();

    let scene = mutation
        .scenes()
        .get(&command.scene_id)
        .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, command.scene_id))?;
    let scene_name = scene.name.clone();
    let mut layout_id = scene.layout_id.clone();
    let mut activation_brightness = scene.activation_brightness;
    let transition = command.transition_ms.map(|duration_ms| {
        let mut transition = scene.transition.clone();
        transition.duration_ms = duration_ms;
        transition
    });
    ensure_rig_zones(mutation.scenes(), command.zones.as_deref())?;
    if let Some(zones) = &command.zones
        && let Some(uncovered) = mutation
            .scenes()
            .zone_records()
            .iter()
            .filter(|zone| zones.contains(&zone.id))
            .find(|zone| !scene.zones.iter().any(|look| look.id == zone.id))
    {
        return Err(DomainError::validation_field(
            "zones",
            format!(
                "scene '{scene_name}' does not cover zone '{}'",
                uncovered.name
            ),
        ));
    }
    // Asked for some of its zones, a scene leaves the others alone, and its
    // layout and brightness would reach them.
    let whole_scene = scene
        .zones
        .iter()
        .filter(|look| look.is_led_zone())
        .all(|look| names_zone(command.zones.as_deref(), look.id));
    mutation.set_screen_surfaces(screens);

    let reason = SceneChangeReason::UserActivate;
    match &command.zones {
        Some(zones) => mutation.activate_zones(command.scene_id, zones, transition, reason)?,
        None => mutation.activate(command.scene_id, transition, reason)?,
    }
    let estimated_cost_us = media_admission.admit(mutation.live_scene()?)?;
    if !whole_scene || !mutation.speaks_for_the_rig(command.scene_id) {
        layout_id = None;
        activation_brightness = None;
    }
    // A scene that names its own layout has it published right after this
    // commit. The primary zone is aligned with that layout here, so where
    // each screen's stack lives is decided once, against the outputs the
    // zone will have, and not once for the current layout and again for
    // its own.
    let named_layout = match &layout_id {
        Some(layout_id) => ctx.layout.get(layout_id).await,
        None => None,
    };
    if let Some(layout) = &named_layout {
        ctx.layout
            .validate_layout_change(ctx.scene.layout_runtime(), layout)
            .await?;
        mutation.realign_primary_layout(layout);
    }

    let commit = ctx.scene.commit(mutation).await?;

    ctx.scene
        .apply_media_soft_admission(command.scene_id, &scene_name, estimated_cost_us)
        .await;
    let layout =
        apply_activation_layout(ctx, layout_guard, command.scene_id, layout_id, named_layout).await;
    let brightness = apply_activation_brightness(ctx, activation_brightness).await;

    // Which scene is active decides which devices are worth connecting.
    ctx.layout
        .sync_runtime_connectivity(ctx.scene.layout_runtime())
        .await;
    ctx.scene.save_runtime_session().await;

    Ok(SceneActivated {
        scene_id: command.scene_id,
        scene_name,
        previous_scene_id,
        estimated_cost_us,
        layout,
        brightness,
        commit,
    })
}

/// Put the rig back on the layout that is active, after a scene went on with
/// the rig already on a layout that was then not published.
///
/// Answers with the scene as that left it, or `None` when it could not be
/// committed. The caller's guard keeps the active layout the active one.
pub(super) async fn return_to_active_layout(
    ctx: &SceneLibraryContext,
    _guard: &LayoutUpdateGuard,
    scene_id: SceneId,
) -> Option<super::scene_activation::ObservedScene> {
    loop {
        let mut mutation = ctx.scene.begin_mutation().await;
        mutation.realign_primary_layout(&ctx.layout.current());
        mutation.settle_screens();
        let scene = mutation.scenes().get(&scene_id).cloned();
        match ctx.scene.commit(mutation).await {
            Ok(commit) => {
                let revision = commit.revision();
                return scene
                    .map(|scene| super::scene_activation::ObservedScene { scene, revision });
            }
            Err(error) if super::scene_tree::scene_commit_was_superseded(&error) => {}
            Err(error) => {
                tracing::warn!(%error, "the rig is not on the active layout");
                return None;
            }
        }
    }
}

/// Publish the layout a scene names. `layout` is the one the rig was aligned
/// with when the scene went on, `None` when there is none by that id.
async fn apply_activation_layout(
    ctx: &SceneLibraryContext,
    guard: LayoutUpdateGuard,
    scene_id: SceneId,
    layout_id: Option<hypercolor_types::identity::LayoutId>,
    layout: Option<SpatialLayout>,
) -> SceneLayoutActivationOutcome {
    let Some(layout_id) = layout_id else {
        return SceneLayoutActivationOutcome {
            layout_id: None,
            applied: false,
            message: None,
        };
    };
    let Some(layout) = layout else {
        let message = format!("scene layout '{layout_id}' is not available");
        ctx.event_bus.publish(HypercolorEvent::Error {
            code: "scene_layout_unavailable".to_owned(),
            message: message.clone(),
            severity: Severity::Warning,
        });
        return SceneLayoutActivationOutcome {
            layout_id: Some(layout_id),
            applied: false,
            message: Some(message),
        };
    };

    let result = ctx
        .layout
        .admit_persisted_update_under_guard(&guard, layout, ctx.scene.layout_runtime())
        .await;
    if result.is_err() {
        return_to_active_layout(ctx, &guard, scene_id).await;
    }
    drop(guard);
    match result {
        Ok(_) => SceneLayoutActivationOutcome {
            layout_id: Some(layout_id),
            applied: true,
            message: None,
        },
        Err(error) => SceneLayoutActivationOutcome {
            layout_id: Some(layout_id),
            applied: false,
            message: Some(format!(
                "layout did not apply: {error}; retry through the layout resource"
            )),
        },
    }
}

async fn apply_activation_brightness(
    ctx: &SceneLibraryContext,
    brightness: Option<f32>,
) -> SideEffectOutcome {
    let Some(brightness) = brightness else {
        return SideEffectOutcome {
            applied: false,
            message: None,
        };
    };

    match crate::domain::output::set_brightness(&ctx.output, brightness).await {
        Ok(_) => SideEffectOutcome::applied(),
        Err(error) => SideEffectOutcome::failed(format!(
            "brightness did not apply: {error}; patch /output to retry"
        )),
    }
}

// ── Scene library CRUD ───────────────────────────────────────────────────

/// Add a scene to the library.
#[derive(Debug, Clone)]
pub struct CreateScene {
    /// Human-readable name.
    pub name: String,
    /// What the scene does.
    pub description: Option<String>,
    /// Whether the scene is selectable. Defaults to enabled.
    pub enabled: Option<bool>,
    /// Whether runtime effect and face actions may rewrite the scene.
    pub mutation_mode: Option<SceneMutationMode>,
    /// The zones the scene covers, each with an empty look. `None` covers
    /// every zone of the rig.
    pub zones: Option<Vec<ZoneId>>,
    /// Free-form provenance the adapter wants recorded on the scene.
    pub metadata: HashMap<String, String>,
}

/// Save the active runtime scene as a snapshot-locked named scene.
#[derive(Debug, Clone)]
pub struct SnapshotScene {
    /// Human-readable name for the saved scene.
    pub name: String,
    /// Optional long-form description for the saved scene.
    pub description: Option<String>,
    /// The zones to capture. `None` captures the whole rig.
    pub zones: Option<Vec<ZoneId>>,
}

/// Replace one stored scene with the complete client-authored document.
#[derive(Debug, Clone)]
pub struct ReplaceScene {
    /// Scene resolved from the route path.
    pub scene_id: SceneId,
    /// Complete replacement document. Server-owned fields it echoes from
    /// a read are checked against the stored scene, never written.
    pub document: ReplaceSceneRequest,
    /// Optional scene fence from `If-Match`.
    pub fence: Option<SceneFence>,
}

/// The outcome of a scene library mutation.
#[derive(Debug)]
pub struct SceneWritten {
    /// The scene as it now stands.
    pub scene: Scene,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// The outcome of deleting a scene.
#[derive(Debug)]
pub struct SceneDeleted {
    /// The scene that was removed.
    pub scene: Scene,
    /// Which scene is current now, when the deletion changed it.
    pub current_scene: Option<Scene>,
    /// Which scene was current before.
    pub previous_scene_id: Option<SceneId>,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// The outcome of deactivating a scene, or of taking zones from scenes.
#[derive(Debug)]
pub struct SceneDeactivated {
    /// The scene that was current, when one was.
    pub previous_scene: Option<Scene>,
    /// The scene that is current now.
    pub current_scene: Option<Scene>,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// Whether a request that names `zones`, or every zone by naming none, means
/// this one.
fn names_zone(zones: Option<&[ZoneId]>, zone_id: ZoneId) -> bool {
    zones.is_none_or(|zones| zones.contains(&zone_id))
}

/// Refuse a request's zones unless each one is an LED zone of the rig and
/// there is at least one.
pub(crate) fn ensure_rig_zones(
    manager: &SceneManager,
    zones: Option<&[ZoneId]>,
) -> Result<(), DomainError> {
    let Some(zones) = zones else {
        return Ok(());
    };
    if zones.is_empty() {
        return Err(DomainError::validation_field(
            "zones",
            "name at least one zone, or leave zones out to mean every zone",
        ));
    }
    match zones
        .iter()
        .find(|id| !manager.zone_records().iter().any(|zone| zone.id == **id))
    {
        Some(zone_id) => Err(DomainError::validation_field(
            "zones",
            format!("{zone_id} is not a lighting zone of this rig"),
        )),
        None => Ok(()),
    }
}

/// Create a scene with an empty look for each zone it covers.
///
/// A scene with no look could not be built up: an edit under it would land
/// in the scene beneath.
///
/// # Errors
///
/// [`DomainError::Validation`] for a zone the rig does not have, and
/// [`DomainError::Conflict`] when the scene cannot be added or a concurrent
/// scene mutation lands first.
pub async fn create_scene(
    ctx: &SceneLibraryContext,
    command: CreateScene,
) -> Result<SceneWritten, DomainError> {
    let mut mutation = ctx.scene.begin_mutation().await;
    ensure_rig_zones(mutation.scenes(), command.zones.as_deref())?;
    let current = mutation.scenes().active_scene();
    let zones = mutation
        .scenes()
        .zone_records()
        .iter()
        .filter(|record| names_zone(command.zones.as_deref(), record.id))
        .map(|record| {
            let mut look = ZoneLook::default();
            if let Some(zone) = current.and_then(|s| s.zones.iter().find(|z| z.id == record.id)) {
                look.brightness = zone.brightness;
                look.enabled = zone.enabled;
            }
            record.with_look(look)
        })
        .collect();
    let scene = Scene {
        id: SceneId::new(),
        name: command.name,
        description: command.description,
        zones,
        zones_revision: 0,
        transition: TransitionSpec {
            duration_ms: 1000,
            easing: EasingFunction::Linear,
            color_interpolation: ColorInterpolation::Oklab,
        },
        priority: ScenePriority::USER,
        enabled: command.enabled.unwrap_or(true),
        metadata: command.metadata,
        unassigned_behavior: UnassignedBehavior::Off,
        layout_id: None,
        activation_brightness: None,
        kind: SceneKind::Named,
        mutation_mode: command.mutation_mode.unwrap_or(SceneMutationMode::Live),
    };

    mutation.create_scene(scene.clone())?;
    let commit = ctx.scene.commit(mutation).await?;

    Ok(SceneWritten { scene, commit })
}

/// Save what the rig shows, or what some of its zones show, as a
/// snapshot-locked named scene.
///
/// The layout guard and scene mutation lock produce one coherent view
/// of the live scene and active spatial layout. Layer ids remain stable so
/// clients may keep addressing the captured resources.
///
/// The screens no zone places, the named layout, and what unassigned outputs
/// do go with the primary zone, so a snapshot without it captures none of
/// them.
///
/// # Errors
///
/// [`DomainError::Validation`] for a zone the rig does not have, and
/// [`DomainError::Conflict`] when no scene is active, the snapshot cannot be
/// added, or a concurrent scene mutation lands first.
pub async fn snapshot_scene(
    ctx: &SceneLibraryContext,
    command: SnapshotScene,
) -> Result<SceneWritten, DomainError> {
    let _layout_guard = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    let scene = snapshot_candidate(ctx, &mutation, command, SnapshotScope::Scene)?;
    mutation.create_scene(scene.clone())?;
    let commit = ctx.scene.commit(mutation).await?;

    Ok(SceneWritten { scene, commit })
}

fn color_layer(color: hypercolor_color::Rgb) -> SceneLayer {
    let linear = color.to_linear();
    SceneLayer {
        id: SceneLayerId::new(),
        name: None,
        source: hypercolor_types::layer::LayerSource::ColorFill {
            rgba: [linear.r, linear.g, linear.b, linear.a],
        },
        blend: hypercolor_types::layer::BlendMode::Replace,
        opacity: 1.0,
        transform: hypercolor_types::layer::LayerTransform::default(),
        adjust: hypercolor_types::layer::LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    }
}

enum SnapshotScope {
    Scene,
    Lighting,
}

fn snapshot_candidate(
    ctx: &SceneLibraryContext,
    mutation: &SceneMutation,
    command: SnapshotScene,
    scope: SnapshotScope,
) -> Result<Scene, DomainError> {
    let mut active = mutation
        .scenes()
        .active_scene()
        .cloned()
        .ok_or_else(|| DomainError::conflict("no active scene to snapshot"))?;
    let zones = command.zones.as_deref();
    ensure_rig_zones(mutation.scenes(), zones)?;
    let key = hypercolor_core::scene::ZONE_ONLY;
    let whole_rig = match scope {
        SnapshotScope::Scene => {
            active.metadata.remove(key);
            mutation
                .primary_zone_id()
                .is_none_or(|primary| names_zone(zones, primary))
        }
        SnapshotScope::Lighting => {
            active.metadata = HashMap::from([(key.to_owned(), "true".to_owned())]);
            false
        }
    };
    let layout_id = if whole_rig {
        Some(ctx.layout.active_layout_id()?)
    } else {
        None
    };
    Ok(Scene {
        id: SceneId::new(),
        name: command.name,
        description: command.description,
        zones: active
            .zones
            .into_iter()
            .filter(|zone| {
                if zone.is_led_zone() {
                    names_zone(zones, zone.id)
                } else {
                    whole_rig
                }
            })
            .collect(),
        unassigned_behavior: if whole_rig {
            active.unassigned_behavior
        } else {
            UnassignedBehavior::default()
        },
        kind: SceneKind::Named,
        mutation_mode: SceneMutationMode::Snapshot,
        // Not what is on now: the Default scene has the lowest there is, and a
        // scene with that could not be put on over another.
        priority: ScenePriority::USER,
        layout_id,
        activation_brightness: None,
        ..active
    })
}

/// Replace every client-authored field of one stored scene.
///
/// The document says what the scene shows in each zone it names. What a zone
/// is belongs to the rig, so a zone's name, color, role, members, and layout
/// are read-only here and whatever the document says about them is ignored.
/// A zone is named by id, or by name when it has no id. One the document
/// leaves out is one the scene stops covering.
///
/// Supplied layer identities must already belong to the scene, and omitting
/// one mints a fresh one. The one scene commit generation fences the entire
/// replacement, whether it arrives as `If-Match` or as the `revision` the
/// document was read at.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown scene,
/// [`DomainError::Validation`] for a zone the rig does not have or that shows
/// another scene, invalid or foreign layer identities, or a changed
/// server-owned field,
/// [`DomainError::PreconditionFailed`] for a stale revision, and
/// [`DomainError::Conflict`] when a concurrent mutation lands first.
pub async fn replace_scene(
    ctx: &SceneLibraryContext,
    mut command: ReplaceScene,
) -> Result<SceneWritten, DomainError> {
    if command.document.id.is_some_and(|id| id != command.scene_id) {
        return Err(DomainError::validation_field(
            "id",
            "scene id must match the route path",
        ));
    }
    // The live document takes what is about no one zone from the scene that
    // owns the primary zone, and lists zones of every scene that is on, so
    // while it shows another scene there is no telling this one's part.
    if let Some((zone, shown)) = command.document.zones.iter().find_map(|zone| {
        let shown = zone.scene.as_ref()?;
        (shown.id != command.scene_id).then_some((zone, shown))
    }) {
        return Err(DomainError::validation_field(
            "zones",
            format!(
                "zone '{}' shows scene '{}': this is the live document, which shows \
                 several scenes; the stored one is at GET /api/v1/scenes/{}",
                zone.name, shown.name, command.scene_id
            ),
        ));
    }
    let _effect_admission = ctx
        .effects
        .admit_layer_sources(
            command
                .document
                .zones
                .iter_mut()
                .flat_map(|zone| zone.layers.iter_mut())
                .map(|layer| &mut layer.source),
        )
        .await?;

    let default_layout = ctx.layout.current();
    let mut mutation = ctx.scene.begin_mutation().await;
    // A document read from the live scene lists each screen's view. A view
    // is not stored content: the screen's layers arrive with the zone that
    // places it, so the view is dropped here and never becomes a zone. A
    // stored display zone written for an unplaced screen carries the
    // view's id too, and it is content: only an id the scene does not hold
    // is an echoed view. The scene is read from this mutation, so the
    // write is judged against the state it will be committed over.
    let scene_id = command.scene_id;
    let stored = mutation
        .scenes()
        .get(&scene_id)
        .map(|scene| {
            scene
                .zones
                .iter()
                .map(|zone| zone.id)
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    command.document.zones.retain(|zone| {
        zone.view_of.is_none()
            && !(zone.role == hypercolor_types::scene::ZoneRole::Display
                && zone.id.is_some_and(|id| {
                    !stored.contains(&id)
                        && zone
                            .display_target
                            .as_ref()
                            .is_some_and(|target| screens::screen_zone_id(target.device_id) == id)
                }))
    });
    // A read-back body echoes the fence it was read at, run included. That
    // echo is a precondition in its own right, so a request carrying both
    // it and `If-Match` lands only when each one is current, and a document
    // read in another daemon run is stale whatever its revision.
    let document = &command.document;
    let body_fence = document.revision.map(|revision| SceneFence {
        run_epoch: document.run_epoch.clone().filter(|epoch| !epoch.is_empty()),
        revision,
    });
    crate::domain::scene_tree::check_scene_fence(&mutation, command.fence.as_ref())?;
    crate::domain::scene_tree::check_scene_fence(&mutation, body_fence.as_ref())?;
    let existing = mutation
        .scenes()
        .get(&command.scene_id)
        .cloned()
        .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, command.scene_id))?;

    if command.document.kind != existing.kind {
        return Err(DomainError::validation_field(
            "kind",
            "scene kind cannot be changed",
        ));
    }
    if command
        .document
        .is_default
        .is_some_and(|is_default| is_default != existing.id.is_default())
    {
        return Err(DomainError::validation_field(
            "is_default",
            "is_default is server-owned and cannot be changed",
        ));
    }
    if command.scene_id.is_default() && command.document.name != existing.name {
        return Err(DomainError::validation_field(
            "name",
            "default scene cannot be renamed",
        ));
    }

    validate_replacement_layers(&existing, &command.document)?;
    let zones = replacement_zones(
        mutation.scenes().zone_records(),
        &existing,
        &default_layout,
        command.document.zones,
    )?;
    let updated = Scene {
        id: existing.id,
        name: command.document.name,
        description: command.document.description,
        zones,
        zones_revision: existing.zones_revision.saturating_add(1),
        transition: command.document.transition,
        priority: command.document.priority,
        enabled: command.document.enabled,
        metadata: command.document.metadata,
        unassigned_behavior: command.document.unassigned_behavior,
        layout_id: command.document.layout_id,
        activation_brightness: command.document.activation_brightness,
        kind: existing.kind,
        mutation_mode: command.document.mutation_mode,
    };

    if let Err(errors) = updated.validate() {
        return Err(DomainError::validation(errors.join("; ")));
    }
    mutation.update_scene(updated.clone())?;
    // The answer is the scene as the commit will leave it.
    mutation.settle_screens();
    let updated = mutation
        .scenes()
        .get(&updated.id)
        .cloned()
        .unwrap_or(updated);
    let media_admission = ctx.scene.media_admission_context().await;
    media_admission.admit(&updated)?;
    media_admission.admit(mutation.live_scene()?)?;
    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    ctx.layout
        .sync_runtime_connectivity(ctx.scene.layout_runtime())
        .await;

    Ok(SceneWritten {
        scene: updated,
        commit,
    })
}

fn validate_replacement_layers(
    existing: &Scene,
    document: &ReplaceSceneRequest,
) -> Result<(), DomainError> {
    let layer_ids = existing
        .zones
        .iter()
        .flat_map(|zone| zone.layers.iter())
        .map(|layer| layer.id)
        .collect::<HashSet<_>>();
    let mut requested = HashSet::new();
    for layer_id in document
        .zones
        .iter()
        .flat_map(|zone| zone.layers.iter())
        .filter_map(|layer| layer.id)
    {
        if !layer_ids.contains(&layer_id) {
            return Err(DomainError::validation_details(
                "supplied layer id does not belong to this scene",
                DomainErrorDetails::Layer { layer_id },
            ));
        }
        if !requested.insert(layer_id) {
            return Err(DomainError::validation_details(
                "layer ids must be unique",
                DomainErrorDetails::Layer { layer_id },
            ));
        }
    }
    Ok(())
}

/// The zone of the rig a document's zone means, or the display zone of the
/// screen it targets, as a zone with nothing in it yet.
fn replacement_target(
    rig: &[ZoneRecord],
    existing: &Scene,
    default_layout: &SpatialLayout,
    request: &ReplaceZoneRequest,
) -> Result<Zone, DomainError> {
    let name_key = |name: &str| name.trim().to_lowercase();
    let record = rig.iter().find(|record| match request.id {
        Some(id) => record.id == id,
        None => {
            request.display_target.is_none() && name_key(&record.name) == name_key(&request.name)
        }
    });
    if let Some(record) = record {
        return Ok(record.with_look(ZoneLook::default()));
    }
    let Some(target) = &request.display_target else {
        let message = format!(
            "zone '{}' is not a zone of this rig; create it with POST /api/v1/scene/zones, \
             then name it here",
            request.name
        );
        return Err(match request.id {
            Some(zone_id) => {
                DomainError::validation_details(message, DomainErrorDetails::Zone { zone_id })
            }
            None => DomainError::validation_field("zones", message),
        });
    };
    let layout = existing.display_zone_for(target.device_id).map_or_else(
        || SpatialLayout {
            zones: Vec::new(),
            ..default_layout.clone()
        },
        |stored| stored.layout.clone(),
    );
    Ok(Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: screens::screen_zone_id(target.device_id),
        name: request.name.clone(),
        description: request.description.clone(),
        layers: Vec::new(),
        layout,
        brightness: 1.0,
        enabled: true,
        color: request.color.clone(),
        display_target: Some(target.clone()),
        role: ZoneRole::Display,
        controls_version: 0,
        layers_version: 0,
    })
}

fn replacement_zones(
    rig: &[ZoneRecord],
    existing: &Scene,
    default_layout: &SpatialLayout,
    zones: Vec<ReplaceZoneRequest>,
) -> Result<Vec<Zone>, DomainError> {
    let mut named = HashSet::new();
    zones
        .into_iter()
        .map(|request| {
            let mut zone = replacement_target(rig, existing, default_layout, &request)?;
            if !named.insert(zone.id) {
                return Err(DomainError::validation_details(
                    "the document names one zone twice",
                    DomainErrorDetails::Zone { zone_id: zone.id },
                ));
            }
            let (layers, stored_scopes): (Vec<_>, Vec<_>) = request
                .layers
                .into_iter()
                .map(|layer| replacement_layer(existing, layer))
                .unzip();
            zone.layers = layers;
            zone.brightness = request.brightness;
            zone.enabled = request.enabled;
            if let Some(stored) = existing.zones.iter().find(|stored| stored.id == zone.id) {
                zone.controls_version = stored.controls_version.saturating_add(1);
                zone.layers_version = stored.layers_version.saturating_add(1);
            }
            for (layer, stored_scope) in zone.layers.iter().zip(&stored_scopes) {
                check_introduced_scope(&zone, layer, stored_scope.as_ref()).map_err(|error| {
                    crate::domain::scene_tree::layer_error(error, zone.id, Some(layer.id))
                })?;
            }
            Ok(zone)
        })
        .collect()
}

/// Build a stored layer from a replacement request, beside the scope of
/// the stored layer it names.
///
/// The request's `scope` is a tri-state. Missing, a layer the request
/// names by id keeps the scope the stored layer has, wherever in the scene
/// the request puts it, and a layer without an id applies to its whole
/// zone. `null` clears the scope and a value sets it. The stored scope
/// comes back so the caller can accept its ids without a membership
/// check.
fn replacement_layer(
    existing: &Scene,
    request: ReplaceSceneLayerRequest,
) -> (SceneLayer, Option<LayerScope>) {
    let stored_scope = request.id.and_then(|layer_id| {
        existing
            .zones
            .iter()
            .flat_map(|zone| zone.layers.iter())
            .find(|layer| layer.id == layer_id)
            .and_then(|layer| layer.scope.clone())
    });
    let scope = match request.scope {
        None => stored_scope.clone(),
        Some(None) => None,
        Some(Some(scope)) => Some(scope.normalized()),
    };
    let layer = SceneLayer {
        id: request.id.unwrap_or_default(),
        name: request.name,
        source: request.source,
        blend: request.blend,
        opacity: request.opacity,
        transform: request.transform,
        adjust: request.adjust,
        bindings: request.bindings,
        enabled: request.enabled,
        scope,
    };
    (layer, stored_scope)
}

/// Remove a scene from the library, deactivating it first when it is
/// the current one.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown scene,
/// [`DomainError::Conflict`] for the Default scene, and
/// [`DomainError::Conflict`] when a concurrent scene mutation
/// lands first.
pub async fn delete_scene(
    ctx: &SceneLibraryContext,
    scene_id: SceneId,
    fence: Option<SceneFence>,
) -> Result<SceneDeleted, DomainError> {
    if scene_id.is_default() {
        return Err(DomainError::conflict("Default scene cannot be deleted"));
    }

    let _activation_guard = ctx.layout.acquire_scene_activation_guard().await;

    let mut mutation = ctx.scene.begin_mutation().await;
    super::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    let previous_scene_id = mutation.scenes().active_scene_id().copied();
    let was_active = mutation.scenes().priority_stack().contains(&scene_id);
    let scene = mutation.delete_scene(&scene_id)?;
    let current_scene = mutation.scenes().active_scene().cloned();

    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    if was_active {
        ctx.layout
            .sync_runtime_connectivity(ctx.scene.layout_runtime())
            .await;
    }

    Ok(SceneDeleted {
        scene,
        current_scene,
        previous_scene_id,
        commit,
    })
}

/// Take a scene off.
#[derive(Debug, Clone, Default)]
pub struct DeactivateScene {
    /// Refuse a handback if a later edit changed the scene.
    pub fence: Option<SceneFence>,
    /// The scene to take off, on top or not. `None` takes the active one, or
    /// with `zones` whichever owns each of them.
    pub scene_id: Option<SceneId>,
    /// The zones to take it off. `None` takes it off everywhere.
    pub zones: Option<Vec<ZoneId>>,
}

/// Take a scene off, everywhere or in some zones.
///
/// Each zone goes to the next scene that covers it, down to the Default
/// scene. A scene that is not on where it is taken off changes nothing, and
/// neither does this with no scene active over the Default.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown scene,
/// [`DomainError::Validation`] for the Default scene and for a zone the rig
/// does not have, and [`DomainError::Conflict`] when a concurrent scene
/// mutation lands first.
pub async fn deactivate_scene(
    ctx: &SceneLibraryContext,
    command: DeactivateScene,
) -> Result<SceneDeactivated, DomainError> {
    let zones = command.zones.as_deref();
    let _activation_guard = ctx.layout.acquire_scene_activation_guard().await;

    let mut mutation = ctx.scene.begin_mutation().await;
    super::scene_tree::check_scene_fence(&mutation, command.fence.as_ref())?;
    // Read after the mutation begins. Its commit lands only if nothing
    // else committed since, so the table it installs was read later than
    // any table already installed and cannot take a newer one back.
    let screens = ctx
        .layout
        .known_screen_surfaces(ctx.scene.layout_runtime())
        .await;
    let previous_scene = mutation.scenes().active_scene().cloned();
    mutation.set_screen_surfaces(screens);
    if let Some(scene_id) = command.scene_id {
        if scene_id.is_default() {
            return Err(DomainError::validation_field(
                "scene",
                "the Default scene is beneath every other and cannot be taken off",
            ));
        }
        if mutation.scenes().get(&scene_id).is_none() {
            return Err(DomainError::not_found(ResourceKind::Scene, scene_id));
        }
    }
    ensure_rig_zones(mutation.scenes(), zones)?;
    let reason = SceneChangeReason::UserDeactivate;
    match (command.scene_id, zones) {
        (Some(scene_id), zones) => mutation.take_off(scene_id, zones, reason),
        (None, Some(zones)) => mutation.release_zones(zones, reason),
        (None, None) => mutation.deactivate_current(reason),
    }
    let current_scene = mutation.scenes().active_scene().cloned();

    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;

    // Which scene is active decides which devices are worth connecting.
    ctx.layout
        .sync_runtime_connectivity(ctx.scene.layout_runtime())
        .await;

    Ok(SceneDeactivated {
        previous_scene,
        current_scene,
        commit,
    })
}

/// The refusal of a live edit that would rewrite a locked scene.
pub(crate) fn scene_locked(scene: &Scene, action: &str) -> DomainError {
    DomainError::conflict(format!(
        "Scene '{}' is in snapshot mode; deactivate it, or release the zone from it, before \
         {action}",
        scene.name
    ))
}

/// The rig's primary zone, when it has a zone.
pub(crate) fn primary_zone_id(manager: &SceneManager) -> Option<ZoneId> {
    manager
        .zone_records()
        .iter()
        .find(|zone| zone.role == ZoneRole::Primary)
        .map(|zone| zone.id)
}

// ── Shared event helpers ─────────────────────────────────────────────────

/// The active-scene-changed event every activation path records.
#[must_use]
pub fn active_scene_changed_event(
    previous: Option<SceneId>,
    current: &Scene,
    reason: SceneChangeReason,
) -> HypercolorEvent {
    HypercolorEvent::ActiveSceneChanged {
        previous,
        current: current.id,
        current_name: current.name.clone(),
        current_kind: current.kind,
        current_mutation_mode: current.mutation_mode,
        current_snapshot_locked: current.blocks_runtime_mutation(),
        reason,
    }
}

/// The zone-changed event both effect-apply paths record.
#[must_use]
pub fn zone_changed_event(scene_id: SceneId, zone: &Zone, kind: ZoneChangeKind) -> HypercolorEvent {
    HypercolorEvent::ZoneChanged {
        scene_id,
        zone_id: zone.id,
        role: zone.role,
        kind,
    }
}

/// The `LayerStackChanged` events for the zones a settle pass moved
/// screen layers into or out of.
fn settled_layer_events(scene: &Scene, settled: &screens::ScreenSettle) -> Vec<HypercolorEvent> {
    let owners = settled
        .conversion
        .converted
        .iter()
        .map(|(_, owner)| *owner)
        .chain(settled.returned.iter().map(|(_, _, owner)| *owner))
        .chain(settled.rescoped.iter().copied())
        .collect::<HashSet<_>>();
    scene
        .zones
        .iter()
        .filter(|zone| owners.contains(&zone.id))
        .map(|zone| HypercolorEvent::LayerStackChanged {
            scene_id: scene.id,
            zone_id: zone.id,
            revision: zone.layers_version,
            kind: LayerStackChangeKind::Updated,
        })
        .collect()
}

/// The live scene and what it lists for its screens.
type ListedDisplayZones = (SceneId, Vec<(Zone, bool, Option<SceneId>)>);

/// What a client sees of the live scene's screens: each one's zone, whether
/// the stack in it draws, which a paused owner changes with the zone left as
/// it was, and the scene it shows, which can change between two that show the
/// same. The zone carries its owner's version counters,
/// which move on every write to the owner, so they are left out: a write
/// about another screen or about the lighting is not a change to this one.
fn listed_display_zones(manager: &SceneManager) -> Option<ListedDisplayZones> {
    let scene_id = manager.active_scene_id().copied()?;
    let stored = manager
        .active_scene()
        .into_iter()
        .flat_map(|scene| scene.zones.iter())
        .filter(|zone| zone.display_target.is_some())
        .cloned();
    let views = manager
        .screen_views(&scene_id)
        .into_iter()
        .map(|view| view.zone);
    let listed = stored
        .chain(views)
        .map(|mut zone| {
            zone.layers_version = 0;
            zone.controls_version = 0;
            let rendering = zone
                .display_target
                .as_ref()
                .and_then(|target| manager.active_screen_stack(target.device_id))
                .is_some_and(screens::ScreenStack::rendering);
            let owner = zone
                .display_target
                .as_ref()
                .and_then(|target| manager.screen_owner(target.device_id));
            (zone, rendering, owner)
        })
        .collect();
    Some((scene_id, listed))
}

/// Make `events` say what is true of the live scene's display zones.
///
/// A screen is listed as one `display` zone: its stored display zone, or
/// its view. Both are moved by writes that never address them. A view is
/// derived from the zone that places its screen, so a layer added through
/// that zone, the zone paused or deleted, or a layout that takes the
/// screen's output away all change it, and the settle pass turns a stored
/// zone into a view and back under one id. Comparing what the scene lists
/// before and after is the one place that sees all of it.
///
/// A zone that appears or goes is announced as that, replacing whatever a
/// writer recorded for its id: a stored zone removed while its screen
/// stays listed as an empty view was changed, not removed. A zone that
/// changed keeps the event a writer recorded, or gets `Updated`. A write
/// that switches the live scene announces the switch instead.
fn announce_display_zones(
    before: Option<ListedDisplayZones>,
    after: &SceneManager,
    events: &mut Vec<HypercolorEvent>,
) {
    let (Some((scene_id, before)), Some((now_id, after))) = (before, listed_display_zones(after))
    else {
        return;
    };
    if scene_id != now_id || before == after {
        return;
    }
    let mut announce = |zone: &Zone, kind: Option<ZoneChangeKind>| {
        let recorded = events.iter().position(|event| {
            matches!(
                event,
                HypercolorEvent::ZoneChanged {
                    scene_id: event_scene,
                    zone_id,
                    ..
                } if *event_scene == scene_id && *zone_id == zone.id
            )
        });
        match (recorded, kind) {
            // It appeared or went: say so, whatever was recorded.
            (Some(index), Some(kind)) => events[index] = zone_changed_event(scene_id, zone, kind),
            (None, Some(kind)) => events.push(zone_changed_event(scene_id, zone, kind)),
            // It is still listed, so a recorded creation or removal was of
            // one spelling of its stack, not of the zone a client sees.
            (Some(index), None) => {
                if matches!(
                    events[index],
                    HypercolorEvent::ZoneChanged {
                        kind: ZoneChangeKind::Created | ZoneChangeKind::Removed,
                        ..
                    }
                ) {
                    events[index] = zone_changed_event(scene_id, zone, ZoneChangeKind::Updated);
                }
            }
            (None, None) => {
                events.push(zone_changed_event(scene_id, zone, ZoneChangeKind::Updated));
            }
        }
    };
    for now in &after {
        match before.iter().find(|was| was.0.id == now.0.id) {
            None => announce(&now.0, Some(ZoneChangeKind::Created)),
            Some(was) if was != now => announce(&now.0, None),
            Some(_) => {}
        }
    }
    for was in &before {
        if !after.iter().any(|now| now.0.id == was.0.id) {
            announce(&was.0, Some(ZoneChangeKind::Removed));
        }
    }
}

/// Announce each lighting zone whose owner, power, or brightness a commit
/// changes, when nothing else in the commit is already said about it. The
/// zone is the same zone under another scene, or under the same one put on
/// again without the dials it was given, so to a client of the live scene it
/// was updated.
fn announce_live_changes(
    before: &SceneManager,
    after: &SceneManager,
    events: &mut Vec<HypercolorEvent>,
) {
    let Some(live) = after.active_scene() else {
        return;
    };
    let shown = |manager: &SceneManager, zone_id: ZoneId| {
        let zone = manager
            .active_scene()?
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)?;
        Some((manager.zone_owner(zone_id), zone.enabled, zone.brightness))
    };
    for zone in live.zones.iter().filter(|zone| zone.is_led_zone()) {
        let announced = || {
            events.iter().any(|event| {
                matches!(event, HypercolorEvent::ZoneChanged { zone_id, .. } if *zone_id == zone.id)
            })
        };
        if shown(before, zone.id) != shown(after, zone.id) && !announced() {
            events.push(zone_changed_event(live.id, zone, ZoneChangeKind::Updated));
        }
    }
}

/// The events a device binding migration owes observers, derived from the
/// state it replaces and the candidate it installs.
///
/// A zone is the rig's, so one the rewrite changed or collapsed gets one
/// `ZoneChanged`, against the live scene, whichever scenes have a look for
/// it. A runtime default face is announced against the live scene too, as
/// its overlay events are, and every saved scene the rewrite touched gets a
/// `SceneLibraryChanged`. Clients refetch on these hints, so a silent
/// migration would leave them writing to zones and targets that are gone.
fn device_binding_migration_events(
    before: &SceneManager,
    after: &SceneManager,
) -> Vec<HypercolorEvent> {
    let mut events = Vec::new();
    // A screen with a face in the live scene has the default one beneath it,
    // under the same zone id.
    let live_zones = |manager: &SceneManager| {
        let mut zones = manager
            .active_scene()
            .map(|scene| scene.zones.clone())
            .unwrap_or_default();
        for face in manager.default_display_zones() {
            if !zones.iter().any(|zone| zone.id == face.id) {
                zones.push(face.clone());
            }
        }
        zones
    };
    push_zone_diff_events(
        &mut events,
        after.active_scene_id().copied().unwrap_or(SceneId::DEFAULT),
        &live_zones(before),
        &live_zones(after),
    );
    let mut scenes = after.list();
    scenes.sort_by_key(|scene| scene.id.0);
    for scene in scenes {
        if scene.kind == SceneKind::Named
            && !scene.id.is_default()
            && before
                .get(&scene.id)
                .is_some_and(|previous| previous != scene)
        {
            events.push(HypercolorEvent::SceneLibraryChanged {
                scene_id: scene.id,
                kind: SceneLibraryChangeKind::Updated,
                name: Some(scene.name.clone()),
            });
        }
    }
    events
}

fn push_zone_diff_events(
    events: &mut Vec<HypercolorEvent>,
    scene_id: SceneId,
    before: &[Zone],
    after: &[Zone],
) {
    for zone in after {
        match before.iter().find(|previous| previous.id == zone.id) {
            None => events.push(zone_changed_event(scene_id, zone, ZoneChangeKind::Created)),
            Some(previous) if previous != zone => {
                events.push(zone_changed_event(scene_id, zone, ZoneChangeKind::Updated));
            }
            Some(_) => {}
        }
    }
    for zone in before {
        if !after.iter().any(|current| current.id == zone.id) {
            events.push(zone_changed_event(scene_id, zone, ZoneChangeKind::Removed));
        }
    }
}

#[cfg(test)]
mod device_rebind_event_tests {
    use hypercolor_types::spatial::{LedTopology, NormalizedPosition};

    use super::*;

    /// A zone is the rig's, so a rebind changes it once, however many scenes
    /// have a look for it, and tells whoever watches the live scene. The
    /// saved scenes it rewrote are announced as that.
    #[test]
    fn a_rebind_announces_each_zone_once_under_the_live_scene() {
        let mut before = SceneManager::with_default();
        let mut layout = before.zone_records()[0].layout.clone();
        layout.zones.push(Output {
            id: "desk".to_owned(),
            name: "Desk".to_owned(),
            device_id: "hub:old".to_owned(),
            zone_name: None,
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(0.2, 0.2),
            rotation: 0.0,
            scale: 1.0,
            display_order: 0,
            orientation: None,
            topology: LedTopology::Point,
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: None,
            edge_behavior: None,
            shape: None,
            shape_preset: None,
            attachment: None,
            brightness: None,
        });
        before.sync_primary_zone_layout(&layout);
        let desk = before.zone_records()[0].id;
        let theater = before
            .create_zone(&SceneId::DEFAULT, "Theater".to_owned(), None, (320, 200))
            .expect("a zone");
        let mut ids = Vec::new();
        for (name, zone_id) in [("Movie", theater), ("Studio", desk)] {
            let mut scene = hypercolor_core::scene::make_scene(name);
            scene.zones = crate::test_rig::blank_looks(before.zone_records());
            scene.zones.retain(|zone| zone.id == zone_id);
            ids.push(scene.id);
            before.create(scene).expect("a scene");
        }
        let (movie, studio) = (ids[0], ids[1]);
        before.activate(&movie, None).expect("the scene goes on");
        let mut after = before.clone();
        let rebound = HashMap::from([("hub:old".to_owned(), "hub:new".to_owned())]);
        assert!(after.remap_device_bindings(&rebound, &HashMap::new()) > 0);

        let events = device_binding_migration_events(&before, &after)
            .into_iter()
            .map(|event| match event {
                HypercolorEvent::ZoneChanged {
                    scene_id, zone_id, ..
                } => (scene_id, Some(zone_id)),
                HypercolorEvent::SceneLibraryChanged { scene_id, .. } => (scene_id, None),
                other => panic!("unexpected event: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(events, [(movie, Some(desk)), (studio, None)]);
    }
}

#[cfg(test)]
mod revision_pairing_tests {
    use super::*;

    /// The paired reads are atomic by construction: a commit installs its
    /// candidate and advances the revision under the write lock, and the
    /// projection runs under the read lock, so no commit can land between
    /// reading the contents and reading the revision.
    #[tokio::test]
    async fn paired_reads_hold_off_every_commit_while_they_project() {
        let service =
            SceneService::in_memory(SceneManager::with_default(), Arc::new(HypercolorBus::new()));
        let (_, before) = service.snapshot_with_revision().await;

        service
            .read_with_revision(|_, revision| {
                assert_eq!(revision, before);
                assert!(
                    service.scene_write_is_blocked_for_test(),
                    "a commit must not be able to land mid-projection"
                );
            })
            .await;

        let mutation = service.begin_mutation().await;
        let commit = service
            .commit_mutation(mutation)
            .await
            .expect("an unchallenged commit admits");
        let (_, after) = service.snapshot_with_revision().await;
        assert_eq!(after, commit.revision());
        assert_eq!(after, before + 1);
        assert!(!service.scene_write_is_blocked_for_test());
    }
}

#[cfg(test)]
mod screen_table_ordering_tests {
    use std::time::Duration;

    use hypercolor_types::device::{
        ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceInfo,
        DeviceOrigin, DeviceState, DeviceTopologyHint, DisplayFrameFormat, SegmentInfo,
    };

    use super::*;
    use crate::app_state::AppState;

    fn display(device_id: DeviceId) -> DeviceInfo {
        let mut info = DeviceInfo {
            id: device_id,
            name: "Panel".to_owned(),
            vendor: "test".to_owned(),
            family: DeviceFamily::new_static("test", "Test"),
            model: None,
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
            segments: vec![SegmentInfo {
                name: "Display".to_owned(),
                led_count: 0,
                topology: DeviceTopologyHint::Display {
                    width: 320,
                    height: 200,
                    circular: false,
                    format: DisplayFrameFormat::Jpeg,
                },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            }],
            firmware_version: None,
            capabilities: DeviceCapabilities::default(),
        };
        info.sync_display_capabilities();
        info
    }

    /// An activation waits on the layout guards before it begins its
    /// mutation. A display that connects while it waits is synced into the
    /// table of known screens, and the activation must not put back the
    /// table as it stood before the wait.
    #[tokio::test]
    async fn an_activation_that_waited_does_not_take_back_a_newer_table() {
        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let data_dir = tempdir.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("temp data dir should be created");
        let state = Arc::new(AppState::new_with_data_dir(data_dir));
        let mut scene = hypercolor_core::scene::make_scene("Desk");
        let scene_id = scene.id;
        let mut mutation = state.domains.scene.begin_mutation().await;
        scene.zones = crate::test_rig::blank_looks(mutation.scenes().zone_records());
        mutation
            .create_scene(scene)
            .expect("scene should be created");
        state
            .domains
            .scene
            .commit(mutation)
            .await
            .expect("the scene should commit");

        let guard = state.domains.layout.acquire_scene_activation_guard().await;
        let waiting = tokio::spawn({
            let state = Arc::clone(&state);
            async move {
                activate_scene(
                    &state.domains.scene_library,
                    ActivateScene {
                        zones: None,
                        scene_id,
                        transition_ms: None,
                    },
                )
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "the activation waits on the guard");

        let device_id = DeviceId::new();
        state.device_registry.add(display(device_id)).await;
        assert!(
            state
                .device_registry
                .set_state(&device_id, DeviceState::Connected)
                .await
        );
        state.domains.display.sync_connected_surfaces().await;
        let knows = |manager: &SceneManager| {
            manager
                .screen_surfaces()
                .values()
                .any(|surface| surface.device_id == device_id && surface.connected)
        };
        assert!(knows(&state.domains.scene.snapshot().await));

        drop(guard);
        waiting
            .await
            .expect("the activation task should join")
            .expect("the activation should commit");

        let manager = state.domains.scene.snapshot().await;
        assert_eq!(manager.active_scene_id(), Some(&scene_id));
        assert!(
            knows(&manager),
            "the screen that connected during the wait is still known"
        );
        assert_eq!(
            manager.screen_views(&scene_id).len(),
            1,
            "and it is listed in the scene that was activated"
        );
    }
}
