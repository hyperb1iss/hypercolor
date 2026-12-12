//! The scene store: the rig's LED zones and the named scenes over them.
//!
//! Both live in one file, because an edit that moves an output between zones
//! changes the zones and what scenes show in them, and the two have to land
//! together.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use anyhow::{Context, bail};
use hypercolor_core::scene::SceneManager;
use hypercolor_types::identity::LayoutId;
use hypercolor_types::scene::{
    Scene, SceneId, SceneKind, SceneMutationMode, ScenePriority, TransitionSpec,
    UnassignedBehavior, Zone, ZoneId, ZoneLook, ZoneRecord,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::persistence::{
    AdmittedAtomicWrite, AtomicFileWriter, AtomicWriteCommitResult, AtomicWriteOutcome,
    AtomicWriteReservation, PersistenceError, serialize_json_pretty,
};

/// The scene store schema this build writes: the rig's LED zones once, and
/// for each scene a look per zone it covers.
pub(crate) const SCENE_STORE_SCHEMA_VERSION: u32 = 4;
/// The oldest scene store schema this build reads. Through schema 3 every
/// scene held whole zones of its own, and [`crate::stored_rig`] works out
/// which of them the rig's are. Schemas 2 and 3 have one shape: the number
/// moved when scene layers gained an output scope, so that a build without
/// scopes refuses the store instead of dropping them.
pub(crate) const OLDEST_SCENE_STORE_SCHEMA_VERSION: u32 = 2;
const SCENE_STORE_SHAPE: &str = r#"{"schema_version":4,"zones":[...],"scenes":{...}}"#;

/// What the store holds, joined: each scene's zones are the rig's, with the
/// scene's looks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredRig {
    /// The rig's LED zones, in rig order.
    pub zones: Vec<ZoneRecord>,
    /// The named scenes.
    pub scenes: HashMap<SceneId, Scene>,
}

impl StoredRig {
    /// The part of a manager's state the store keeps. The Default scene and
    /// the stack are the session's.
    #[must_use]
    pub fn of(manager: &SceneManager) -> Self {
        Self {
            zones: manager.zone_records().to_vec(),
            scenes: manager
                .list()
                .into_iter()
                .filter(|scene| scene.kind == SceneKind::Named && !scene.id.is_default())
                .map(|scene| (scene.id, scene.clone()))
                .collect(),
        }
    }
}

/// The store's file at schema 4. Maps are ordered by id, so the same rig
/// gives the same bytes and the persistence layer can see that nothing
/// changed.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneStoreDocument {
    schema_version: u32,
    zones: Vec<ZoneRecord>,
    scenes: BTreeMap<Uuid, StoredScene>,
}

/// A scene as the store keeps it: [`Scene`] with its LED zones reduced to
/// looks by zone id.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredScene {
    id: SceneId,
    name: String,
    description: Option<String>,
    looks: BTreeMap<ZoneId, ZoneLook>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    screens: Vec<Zone>,
    zones_revision: u64,
    transition: TransitionSpec,
    priority: ScenePriority,
    enabled: bool,
    metadata: HashMap<String, String>,
    unassigned_behavior: UnassignedBehavior,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout_id: Option<LayoutId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activation_brightness: Option<f32>,
    kind: SceneKind,
    mutation_mode: SceneMutationMode,
}

/// The file as it was before schema 4.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ZonedScenesDocument {
    #[serde(rename = "schema_version")]
    _schema_version: u32,
    scenes: HashMap<SceneId, Scene>,
}

/// A scene's LED zones as looks by zone id, and the display zones it stores.
pub(crate) fn split_zones(zones: &[Zone]) -> (BTreeMap<ZoneId, ZoneLook>, Vec<Zone>) {
    let (led, screens): (Vec<_>, Vec<_>) = zones.iter().partition(|zone| zone.is_led_zone());
    (
        led.into_iter().map(|zone| (zone.id, zone.look())).collect(),
        screens.into_iter().cloned().collect(),
    )
}

/// The zones of a scene with these looks and display zones, in rig order. A
/// look for a zone the rig does not have stays behind in `looks`.
pub(crate) fn joined_zones(
    rig: &[ZoneRecord],
    looks: &mut BTreeMap<ZoneId, ZoneLook>,
    screens: Vec<Zone>,
) -> Vec<Zone> {
    rig.iter()
        .filter_map(|record| Some(record.with_look(looks.remove(&record.id)?)))
        .chain(screens)
        .collect()
}

impl From<Scene> for StoredScene {
    fn from(scene: Scene) -> Self {
        let (looks, screens) = split_zones(&scene.zones);
        Self {
            id: scene.id,
            name: scene.name,
            description: scene.description,
            looks,
            screens,
            zones_revision: scene.zones_revision,
            transition: scene.transition,
            priority: scene.priority,
            enabled: scene.enabled,
            metadata: scene.metadata,
            unassigned_behavior: scene.unassigned_behavior,
            layout_id: scene.layout_id,
            activation_brightness: scene.activation_brightness,
            kind: scene.kind,
            mutation_mode: scene.mutation_mode,
        }
    }
}

impl StoredScene {
    fn join(mut self, rig: &[ZoneRecord]) -> anyhow::Result<Scene> {
        let zones = joined_zones(rig, &mut self.looks, self.screens);
        if let Some(zone_id) = self.looks.keys().next() {
            bail!(
                "scene '{}' has a look for zone {zone_id}, which the store does not have",
                self.name
            );
        }
        Ok(Scene {
            id: self.id,
            name: self.name,
            description: self.description,
            zones,
            zones_revision: self.zones_revision,
            transition: self.transition,
            priority: self.priority,
            enabled: self.enabled,
            metadata: self.metadata,
            unassigned_behavior: self.unassigned_behavior,
            layout_id: self.layout_id,
            activation_brightness: self.activation_brightness,
            kind: self.kind,
            mutation_mode: self.mutation_mode,
        })
    }
}

impl From<StoredRig> for SceneStoreDocument {
    fn from(rig: StoredRig) -> Self {
        Self {
            schema_version: SCENE_STORE_SCHEMA_VERSION,
            zones: rig.zones,
            scenes: rig
                .scenes
                .into_iter()
                .map(|(id, scene)| (id.0, scene.into()))
                .collect(),
        }
    }
}

/// A rig serialized but not yet ordered against other saves.
///
/// Serialization needs only the rig, so callers prepare it before taking
/// the lock whose order the reservation records.
#[derive(Debug)]
pub(crate) struct PreparedSceneStoreSave {
    rig: StoredRig,
    payload: Vec<u8>,
}

/// A rig reserved at its owning scene-manager boundary.
#[derive(Debug)]
pub(crate) struct SceneStoreSave {
    rig: StoredRig,
    write: AtomicWriteReservation,
    payload: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct AdmittedSceneStoreSave {
    rig: StoredRig,
    write: AdmittedAtomicWrite,
}

/// The store's file as it was found, read without write authority.
#[derive(Debug)]
pub struct SceneStoreSnapshot {
    zones: Option<Vec<ZoneRecord>>,
    scenes: HashMap<SceneId, Scene>,
    current: bool,
}

/// JSON-backed scene store owned by startup and then `SceneService`.
#[derive(Debug)]
pub(crate) struct SceneStore {
    writer: AtomicFileWriter,
    rig: StoredRig,
}

impl SceneStore {
    pub(crate) fn temporary() -> anyhow::Result<(Self, tempfile::TempDir)> {
        let root = tempfile::tempdir()?;
        let store = Self::holding(&root.path().join("scenes.json"), StoredRig::default())?;
        Ok((store, root))
    }

    /// A store over the file at `path` that holds `rig`. Nothing is written
    /// until the next save.
    pub(crate) fn holding(path: &Path, rig: StoredRig) -> Result<Self, PersistenceError> {
        Ok(Self {
            writer: AtomicFileWriter::new(path)?,
            rig,
        })
    }

    /// Write the rig this store holds.
    pub(crate) fn save(&mut self) -> anyhow::Result<()> {
        let pending = self.reserve_save(self.rig.clone())?;
        match self.save_reserved(pending)? {
            AtomicWriteOutcome::Written => Ok(()),
            AtomicWriteOutcome::Superseded => bail!("a newer write of the scene store won"),
        }
    }

    /// Reserve a rig before releasing its source lock.
    pub(crate) fn reserve_save(&self, rig: StoredRig) -> Result<SceneStoreSave, PersistenceError> {
        Ok(PreparedSceneStoreSave::new(rig)?.with_reservation(self.writer.reserve()))
    }

    /// The coordinator for this store's file, so an owner can reserve
    /// generations under its own lock without taking this store's.
    pub(crate) fn file_writer(&self) -> AtomicFileWriter {
        self.writer.clone()
    }

    /// Commit a previously reserved rig and retain it when it wins.
    pub(crate) fn save_reserved(
        &mut self,
        pending: SceneStoreSave,
    ) -> anyhow::Result<AtomicWriteOutcome> {
        self.commit_admitted(pending.admit())
    }

    /// Commit an already admitted rig and retain it when it wins.
    ///
    /// Admitting first lets a caller hand the blocking commit to another
    /// thread: if that commit never runs, the admitted payload's drop still
    /// leaves it with the retry supervisor.
    pub(crate) fn commit_admitted(
        &mut self,
        admitted: AdmittedSceneStoreSave,
    ) -> anyhow::Result<AtomicWriteOutcome> {
        let AdmittedSceneStoreSave { rig, write } = admitted;
        let previous = std::mem::replace(&mut self.rig, rig);
        match write.commit_stage_aware() {
            AtomicWriteCommitResult::Superseded => {
                self.rig = previous;
                Ok(AtomicWriteOutcome::Superseded)
            }
            AtomicWriteCommitResult::DurableWritten => Ok(AtomicWriteOutcome::Written),
            AtomicWriteCommitResult::FailedBeforeReplacement(error)
            | AtomicWriteCommitResult::ReplacementVisibleButNotDurable(error) => {
                Err(error).context("failed to persist scenes")
            }
        }
    }

    /// Wake a pending retry after a semantic no-op.
    #[cfg(all(test, feature = "persistence-test-hooks"))]
    fn kick_persistence(&self) {
        self.writer.kick();
    }

    /// Take over a rig whose save another owner of the file's writer made.
    pub(crate) fn replace_rig(&mut self, rig: StoredRig) {
        self.rig = rig;
    }
}

impl SceneStoreSnapshot {
    /// The rig's LED zones, or `None` for a store from before schema 4,
    /// where each scene holds zones of its own.
    #[must_use]
    pub fn zones(&self) -> Option<&[ZoneRecord]> {
        self.zones.as_deref()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.scenes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.scenes.is_empty()
    }

    pub fn list(&self) -> impl Iterator<Item = &Scene> {
        self.scenes.values()
    }

    /// Whether the file already holds exactly this, as this build writes it.
    #[must_use]
    pub(crate) fn is_current(&self) -> bool {
        self.current
    }

    pub(crate) fn into_parts(self) -> (Option<Vec<ZoneRecord>>, HashMap<SceneId, Scene>) {
        (self.zones, self.scenes)
    }
}

/// Read a scene store without acquiring write authority.
///
/// # Errors
///
/// Refuses a file it cannot read whole: one that does not parse, one a newer
/// release wrote, and one with a scene that is invalid or shows a zone the
/// store does not have. A scene left out here would be gone from the file at
/// the next save, so no part of a store is ever loaded without the rest.
pub fn load(path: &Path) -> anyhow::Result<SceneStoreSnapshot> {
    let nothing = |current| SceneStoreSnapshot {
        zones: None,
        scenes: HashMap::new(),
        current,
    };
    if !path.exists() {
        return Ok(nothing(true));
    }

    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read scenes at {}", path.display()))?;
    let original = serde_json::from_str::<serde_json::Value>(&raw)
        .with_context(|| format!("failed to parse scenes at {}", path.display()))?;
    if original.as_object().is_some_and(serde_json::Map::is_empty) {
        return Ok(nothing(false));
    }
    let schema_version = declared_schema(&original)?;
    let parse = || format!("failed to parse scenes at {}", path.display());
    let validate = || format!("failed to validate scenes at {}", path.display());
    if schema_version < u64::from(SCENE_STORE_SCHEMA_VERSION) {
        let mut scenes = serde_json::from_value::<ZonedScenesDocument>(original)
            .with_context(parse)?
            .scenes;
        normalize_scenes(&mut scenes).with_context(validate)?;
        return Ok(SceneStoreSnapshot {
            zones: None,
            scenes,
            current: false,
        });
    }

    let document =
        serde_json::from_value::<SceneStoreDocument>(original.clone()).with_context(parse)?;
    let zones = document.zones;
    let mut scenes = document
        .scenes
        .into_iter()
        .map(|(id, scene)| Ok((SceneId(id), scene.join(&zones)?)))
        .collect::<anyhow::Result<HashMap<_, _>>>()
        .with_context(validate)?;
    normalize_scenes(&mut scenes).with_context(validate)?;
    let normalized = serde_json::to_value(SceneStoreDocument::from(StoredRig {
        zones: zones.clone(),
        scenes: scenes.clone(),
    }))
    .context("failed to serialize normalized scene store")?;
    Ok(SceneStoreSnapshot {
        zones: Some(zones),
        scenes,
        current: normalized == original,
    })
}

fn declared_schema(document: &serde_json::Value) -> anyhow::Result<u64> {
    let Some(schema_version) = document
        .as_object()
        .and_then(|document| document.get("schema_version"))
        .and_then(serde_json::Value::as_u64)
    else {
        bail!(
            "scene store uses the retired unversioned schema; this release accepts the \
             envelope {SCENE_STORE_SHAPE}. Restore the file with a pre-v2 Hypercolor release, \
             export or rewrite its scenes into the zones/layers schema, then restart. The \
             original file was not modified"
        );
    };
    if schema_version > u64::from(SCENE_STORE_SCHEMA_VERSION) {
        bail!(
            "scene store schema version {schema_version} was written by a newer Hypercolor; \
             this release reads schemas {OLDEST_SCENE_STORE_SCHEMA_VERSION} through \
             {SCENE_STORE_SCHEMA_VERSION}. Upgrade Hypercolor, or restore the data directory \
             from before the newer release ran. The original file was not modified"
        );
    }
    if schema_version < u64::from(OLDEST_SCENE_STORE_SCHEMA_VERSION) {
        bail!(
            "unsupported scene store schema version {schema_version}; this release reads \
             schemas {OLDEST_SCENE_STORE_SCHEMA_VERSION} through {SCENE_STORE_SCHEMA_VERSION} \
             of the envelope {SCENE_STORE_SHAPE}. Export or rewrite the store into the \
             zones/layers schema before restarting. The original file was not modified"
        );
    }
    Ok(schema_version)
}

fn normalize_scenes(scenes: &mut HashMap<SceneId, Scene>) -> anyhow::Result<()> {
    for (id, scene) in scenes {
        scene.name = scene.name.trim().to_owned();
        scene.description = scene
            .description
            .take()
            .map(|description| description.trim().to_owned())
            .filter(|description| !description.is_empty());

        if id.is_default() {
            bail!("persisted scene store contains the reserved default scene");
        }
        if scene.id != *id {
            bail!(
                "persisted scene key {id} does not match scene id {}",
                scene.id
            );
        }
        if scene.kind != SceneKind::Named {
            bail!("persisted scene {id} is not a named scene");
        }
        if let Err(errors) = scene.validate() {
            bail!("persisted scene {id} is invalid: {}", errors.join("; "));
        }
    }
    Ok(())
}

impl PreparedSceneStoreSave {
    pub(crate) fn new(rig: StoredRig) -> Result<Self, PersistenceError> {
        let payload =
            serialize_json_pretty(&SceneStoreDocument::from(rig.clone())).map_err(|source| {
                PersistenceError::SerializeSnapshot {
                    subject: "scenes",
                    source,
                }
            })?;
        Ok(Self { rig, payload })
    }

    /// Bind this rig to the generation that orders it against every other
    /// save of the store's file.
    pub(crate) fn with_reservation(self, write: AtomicWriteReservation) -> SceneStoreSave {
        SceneStoreSave {
            rig: self.rig,
            write,
            payload: self.payload,
        }
    }
}

impl SceneStoreSave {
    pub(crate) fn admit(self) -> AdmittedSceneStoreSave {
        AdmittedSceneStoreSave {
            rig: self.rig,
            write: self.write.admit(self.payload),
        }
    }
}

impl AdmittedSceneStoreSave {
    pub(crate) fn commit_and_wait_durable_or_shutdown(
        self,
        shutdown: &crate::persistence::PersistenceShutdown,
    ) -> (StoredRig, crate::persistence::AtomicWriteWaitOutcome) {
        (
            self.rig,
            self.write.commit_and_wait_durable_or_shutdown(shutdown),
        )
    }

    pub(crate) fn commit_stage_aware(self) -> (StoredRig, AtomicWriteCommitResult) {
        (self.rig, self.write.commit_stage_aware())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    #[cfg(feature = "persistence-test-hooks")]
    use std::time::Duration;

    use hypercolor_core::scene::make_scene;
    use hypercolor_types::scene::Scene;
    use tempfile::TempDir;

    use crate::persistence::AtomicWriteOutcome;

    use super::{SceneStore, StoredRig, load};

    fn holding(scene: Scene) -> StoredRig {
        StoredRig {
            zones: Vec::new(),
            scenes: HashMap::from([(scene.id, scene)]),
        }
    }

    fn names(path: &Path) -> Vec<String> {
        load(path)
            .expect("scene store should load")
            .list()
            .map(|scene| scene.name.clone())
            .collect()
    }

    #[test]
    fn an_overtaken_save_loses_and_is_not_retained() {
        let tempdir = TempDir::new().expect("tempdir");
        let path = tempdir.path().join("scenes.json");
        let mut store = SceneStore::holding(&path, StoredRig::default()).expect("scene store");
        let older = store
            .reserve_save(holding(make_scene("Older")))
            .expect("reserve older rig");
        let newer = holding(make_scene("Newer"));
        let newer_save = store
            .reserve_save(newer.clone())
            .expect("reserve newer rig");

        assert_eq!(
            store.save_reserved(newer_save).expect("save newer rig"),
            AtomicWriteOutcome::Written
        );
        assert_eq!(
            store.save_reserved(older).expect("reject older rig"),
            AtomicWriteOutcome::Superseded
        );

        assert_eq!(names(&path), ["Newer"]);
        assert_eq!(store.rig, newer);
    }

    #[cfg(feature = "persistence-test-hooks")]
    #[test]
    fn a_failed_delete_keeps_live_state_and_does_not_resurrect() {
        use crate::persistence::AtomicFileWriter;

        let tempdir = TempDir::new().expect("tempdir");
        let path = tempdir.path().join("scenes.json");
        let mut store =
            SceneStore::holding(&path, holding(make_scene("Ephemeral"))).expect("scene store");
        store.save().expect("seed scene store");
        let writer = AtomicFileWriter::new(&path).expect("atomic writer");
        writer.set_injected_replace_failures(usize::MAX);
        let pending = store
            .reserve_save(StoredRig::default())
            .expect("reserve scene deletion");

        assert!(store.save_reserved(pending).is_err());
        assert!(
            store.rig.scenes.is_empty(),
            "live scene state remains authoritative"
        );

        writer.set_injected_replace_failures(0);
        store.kick_persistence();
        writer
            .flush(Duration::from_secs(5))
            .expect("scene deletion should converge");
        assert!(names(&path).is_empty());
    }
}
