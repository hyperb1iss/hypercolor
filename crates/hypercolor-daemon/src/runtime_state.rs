//! Persisted runtime session state for startup restoration.
//!
//! The session is what the rig was doing: what the Default scene shows in
//! each zone, which scenes are active over it, and the layout and power
//! state. The zones themselves are in the scene store, so startup reads the
//! two files together; see [`crate::stored_rig`].

mod default_scene;
pub use default_scene::RuntimeDefaultSceneSettings;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hypercolor_core::scene::{SceneManager, StackEntry};
use hypercolor_types::scene::{Scene, SceneId, Zone, ZoneId, ZoneLook, ZoneRecord};
use serde::{Deserialize, Serialize};

use crate::domain::effect::{EffectIdMigrations, remap_layers};
use crate::path_migration::{
    MigratedStore, MigrationOutcome, PathMigrationEntry, PathMigrationError, VersionedDocument,
    migrate,
};
use crate::persistence::{
    AdmittedAtomicWrite, AtomicFileWriter, AtomicWriteCommitResult, AtomicWriteOutcome,
    AtomicWriteReservation, PersistenceError, WriteBehind, serialize_json_pretty,
};
use crate::scene_store::{joined_zones, split_zones};

/// The runtime session schema this build writes, in the file's top-level
/// `schema_version`.
///
/// Schema 2 holds the Default scene's looks by zone id and the whole scene
/// stack. Before it, the session held the Default scene's zones whole and
/// the id of one active scene; see [`ZonedSession`]. Schema 0 is that shape
/// with no version field and schema 1 is the same with one.
pub(crate) const RUNTIME_SESSION_SCHEMA_VERSION: u32 = 2;
const STORE_SUBJECT: &str = "runtime session state";
const SCHEMA_FIELD: &str = "schema_version";

/// The snapshot as the file holds it: its schema, then its fields.
#[derive(Serialize)]
struct VersionedSnapshot<'a> {
    schema_version: u32,
    #[serde(flatten)]
    snapshot: &'a RuntimeSessionSnapshot,
}

impl<'a> VersionedSnapshot<'a> {
    const fn current(snapshot: &'a RuntimeSessionSnapshot) -> Self {
        Self {
            schema_version: RUNTIME_SESSION_SCHEMA_VERSION,
            snapshot,
        }
    }
}

/// Runtime session snapshot persisted to disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(default)]
pub struct RuntimeSessionSnapshot {
    /// What the Default scene shows, by zone.
    pub default_looks: BTreeMap<ZoneId, ZoneLook>,

    /// The display zones the Default scene stores.
    pub default_screens: Vec<Zone>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_scene_settings: Option<RuntimeDefaultSceneSettings>,

    /// The active scenes and the zones each one claims, highest first. A scene
    /// that is in front in one zone and behind in another is listed for each.
    pub stack: Vec<StackEntry>,

    /// Active layout ID, if one was applied to the spatial engine.
    pub active_layout_id: Option<String>,

    /// Explicit user pause state. Transient OS sleep is never persisted.
    pub manual_paused: bool,

    /// Explicitly stopped output, independent from transient OS sleep.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_stopped: bool,
}

impl RuntimeSessionSnapshot {
    /// The scene at the top of the stack.
    #[must_use]
    pub fn active_scene_id(&self) -> Option<SceneId> {
        self.stack.first().map(|entry| entry.scene_id)
    }

    /// Record what the Default scene shows and its settings.
    pub(crate) fn set_default_scene(&mut self, scene: &Scene) {
        (self.default_looks, self.default_screens) = split_zones(&scene.zones);
        self.default_scene_settings = Some(scene.into());
    }

    /// The Default scene's zones over the rig's, with the ids of any looks
    /// whose zone the rig no longer has.
    #[must_use]
    pub fn default_zones(&self, rig: &[ZoneRecord]) -> (Vec<Zone>, Vec<ZoneId>) {
        let mut looks = self.default_looks.clone();
        let zones = joined_zones(rig, &mut looks, self.default_screens.clone());
        (zones, looks.into_keys().collect())
    }

    /// Rewrite path-derived effect IDs in the persisted default scene.
    pub fn migrate_effect_ids(&mut self, migrations: &EffectIdMigrations) -> usize {
        let looks = self.default_looks.values_mut().map(|look| &mut look.layers);
        let screens = self.default_screens.iter_mut().map(|zone| &mut zone.layers);
        remap_layers(looks.chain(screens).flatten(), migrations)
    }
}

/// A session from before schema 2, when the Default scene had zones of its
/// own and one scene was active.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(default)]
pub struct ZonedSession {
    pub active_scene_id: Option<String>,
    pub default_scene_zones: Vec<Zone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_scene_settings: Option<RuntimeDefaultSceneSettings>,
    pub active_layout_id: Option<String>,
    pub manual_paused: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub output_stopped: bool,
}

/// A session as it was found.
///
/// A restore journal holds sessions without their schema version. Every
/// field the two shapes do not share is always written and refused by the
/// other, so the shape alone tells them apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StoredSession {
    Current(RuntimeSessionSnapshot),
    Zoned(ZonedSession),
}

/// A runtime snapshot write ordered at the owning mutation boundary.
#[derive(Debug)]
pub struct RuntimeSnapshotSave {
    path: PathBuf,
    write: AtomicWriteReservation,
}

#[derive(Debug)]
pub(crate) struct PreparedRuntimeSnapshotSave {
    write: AtomicWriteReservation,
    payload: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct AdmittedRuntimeSnapshotSave {
    write: AdmittedAtomicWrite,
}

/// Errors produced while loading/saving runtime snapshots.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeSessionError {
    #[error(transparent)]
    Migration(#[from] PathMigrationError),
    #[error("failed to read runtime snapshot at {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse runtime snapshot at {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    /// The file declares a schema a newer release wrote. It is a valid
    /// session this build cannot read, not a damaged one, so a caller that
    /// would go on to save a session of its own must stop instead.
    #[error(
        "runtime snapshot at {path} declares schema {found}, which a newer Hypercolor wrote; \
         this release reads schemas 0 through {newest}. Upgrade Hypercolor, or restore the \
         state directory from before the newer release ran. The file was not modified"
    )]
    UnsupportedSchema {
        path: PathBuf,
        found: u64,
        newest: u32,
    },
    /// The file is from before schema 2, and only startup, which reads it
    /// together with the scene store, can say which of the rig's zones its
    /// own are.
    #[error("runtime snapshot at {path} is from before the rig's zones and was not adopted")]
    NotAdopted { path: PathBuf },
    #[error("failed to serialize runtime snapshot: {0}")]
    Serialize(#[source] serde_json::Error),
    #[error("failed to persist runtime snapshot {path}: {source}")]
    Persist {
        path: PathBuf,
        #[source]
        source: PersistenceError,
    },
    /// The admitted write's task stopped with the runtime before it
    /// finished; the retry supervisor still holds the admitted payload.
    #[error("runtime snapshot write for {path} stopped before it finished: {detail}")]
    WriteTask { path: PathBuf, detail: String },
}

/// The scene half of a session: what the Default scene shows, and the stack.
#[must_use]
pub fn snapshot_from_scene_manager(manager: &SceneManager) -> RuntimeSessionSnapshot {
    let mut snapshot = RuntimeSessionSnapshot {
        stack: manager.priority_stack().entries().to_vec(),
        ..RuntimeSessionSnapshot::default()
    };
    if let Some(scene) = manager.get(&SceneId::DEFAULT) {
        snapshot.set_default_scene(scene);
    }
    snapshot
}

/// Load a runtime snapshot from `path`, without writing anything.
///
/// Returns `Ok(None)` if no snapshot exists yet.
///
/// # Errors
///
/// As [`read`], and [`RuntimeSessionError::NotAdopted`] for a session from
/// before schema 2.
pub fn load(path: &Path) -> Result<Option<RuntimeSessionSnapshot>, RuntimeSessionError> {
    match read(path)? {
        None => Ok(None),
        Some(StoredSession::Current(snapshot)) => Ok(Some(snapshot)),
        Some(StoredSession::Zoned(_)) => Err(RuntimeSessionError::NotAdopted {
            path: path.to_path_buf(),
        }),
    }
}

/// Read a session of any schema this build knows, without writing anything.
///
/// Returns `Ok(None)` if there is none yet.
///
/// # Errors
///
/// Refuses a file that cannot be read or decoded, and one that a newer
/// release wrote.
pub fn read(path: &Path) -> Result<Option<StoredSession>, RuntimeSessionError> {
    if !path.exists() {
        return Ok(None);
    }
    decode(path, &read_bytes(path)?).map(|decoded| Some(decoded.session))
}

/// Move a session from its old home in the data tier to the state tier, byte
/// for byte, and return its bytes.
///
/// # Errors
///
/// Returns an error when either file cannot be read or is from a newer
/// release, the old one is all there is and is damaged, the destination
/// cannot be prepared, or the old file cannot be retired.
pub fn relocate(
    legacy_path: &Path,
    canonical_path: &Path,
) -> Result<(Option<Vec<u8>>, MigrationOutcome), RuntimeSessionError> {
    let writer =
        AtomicFileWriter::new(canonical_path).map_err(|source| RuntimeSessionError::Persist {
            path: canonical_path.to_path_buf(),
            source,
        })?;
    let entry = PathMigrationEntry::new(
        STORE_SUBJECT,
        legacy_path.to_path_buf(),
        canonical_path.to_path_buf(),
    );
    let relocation = SessionRelocation {
        moved: canonical_path.exists(),
    };
    let migrated = migrate(&relocation, &entry, &writer)?;
    Ok((migrated.document, migrated.outcome))
}

/// Carries a session's bytes across the move as they are.
struct SessionRelocation {
    /// Whether there is a session in the new place.
    moved: bool,
}

impl MigratedStore for SessionRelocation {
    type Document = Vec<u8>;
    type Error = RuntimeSessionError;

    fn decode_current(
        &self,
        path: &Path,
    ) -> Result<VersionedDocument<Self::Document>, Self::Error> {
        let raw = read_bytes(path)?;
        let schema = match decode(path, &raw) {
            Ok(found) => found.schema,
            Err(error @ RuntimeSessionError::UnsupportedSchema { .. }) => return Err(error),
            // A damaged session in the right place is for the reader to
            // report, and nothing in the old place outranks it.
            Err(_) => RUNTIME_SESSION_SCHEMA_VERSION,
        };
        Ok(VersionedDocument::new(schema, raw))
    }

    fn decode_legacy(
        &self,
        path: &Path,
    ) -> Result<Option<VersionedDocument<Self::Document>>, Self::Error> {
        let raw = read_bytes(path)?;
        match decode(path, &raw) {
            Ok(found) => Ok(Some(VersionedDocument::new(found.schema, raw))),
            // Damage here must not cost the session that has moved already.
            Err(RuntimeSessionError::Parse { source, .. }) if self.moved => {
                tracing::warn!(
                    path = %path.display(),
                    error = %source,
                    "Ignored a damaged runtime session in the place an older release used"
                );
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn encode(&self, document: &Self::Document) -> Result<Vec<u8>, Self::Error> {
        Ok(document.clone())
    }
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, RuntimeSessionError> {
    std::fs::read(path).map_err(|source| RuntimeSessionError::Read {
        path: path.to_path_buf(),
        source,
    })
}

/// A session decoded from a file's bytes.
pub(crate) struct DecodedSession {
    pub(crate) session: StoredSession,
    schema: u32,
    /// Whether the bytes already hold it as this build writes it.
    pub(crate) current: bool,
}

/// Decode the bytes of the file at `path`.
pub(crate) fn decode(path: &Path, raw: &[u8]) -> Result<DecodedSession, RuntimeSessionError> {
    let parse = |source| RuntimeSessionError::Parse {
        path: path.to_path_buf(),
        source,
    };
    let original: serde_json::Value = serde_json::from_slice(raw).map_err(parse)?;
    let mut fields = original.clone();
    let mut schema = 0;
    if let Some(object) = fields.as_object_mut()
        && let Some(declared) = object.remove(SCHEMA_FIELD)
    {
        // A version that is not a count is damage, the same as any
        // other field of the wrong type. A count past this build's is
        // a newer release's file.
        let found = declared.as_u64().ok_or_else(|| {
            parse(serde::de::Error::custom(format!(
                "schema_version must be a non-negative integer, found {declared}"
            )))
        })?;
        schema = u32::try_from(found)
            .ok()
            .filter(|schema| *schema <= RUNTIME_SESSION_SCHEMA_VERSION)
            .ok_or_else(|| RuntimeSessionError::UnsupportedSchema {
                path: path.to_path_buf(),
                found,
                newest: RUNTIME_SESSION_SCHEMA_VERSION,
            })?;
    }
    if schema < RUNTIME_SESSION_SCHEMA_VERSION {
        if let Some(object) = fields.as_object_mut() {
            object.remove("global_brightness");
        }
        return Ok(DecodedSession {
            session: StoredSession::Zoned(serde_json::from_value(fields).map_err(parse)?),
            schema,
            current: false,
        });
    }
    let snapshot: RuntimeSessionSnapshot = serde_json::from_value(fields).map_err(parse)?;
    let normalized = serde_json::to_value(VersionedSnapshot::current(&snapshot))
        .map_err(RuntimeSessionError::Serialize)?;
    Ok(DecodedSession {
        session: StoredSession::Current(snapshot),
        schema,
        current: normalized == original,
    })
}

/// Persist a runtime snapshot to `path` using atomic replace semantics.
pub fn save(path: &Path, snapshot: &RuntimeSessionSnapshot) -> Result<(), RuntimeSessionError> {
    let pending = reserve_save(path)?;
    save_reserved(pending, snapshot).map(|_| ())
}

/// Reserve a runtime snapshot generation before asynchronous assembly begins.
pub fn reserve_save(path: &Path) -> Result<RuntimeSnapshotSave, RuntimeSessionError> {
    let writer = AtomicFileWriter::new(path).map_err(|source| RuntimeSessionError::Persist {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(RuntimeSnapshotSave {
        path: path.to_path_buf(),
        write: writer.reserve(),
    })
}

/// Serialize and commit a previously reserved runtime snapshot generation.
pub fn save_reserved(
    pending: RuntimeSnapshotSave,
    snapshot: &RuntimeSessionSnapshot,
) -> Result<AtomicWriteOutcome, RuntimeSessionError> {
    admit_reserved(pending, snapshot)?.commit()
}

/// A serialized runtime snapshot admitted as the newest durable intent,
/// whose replacement can run on whichever thread the caller picks.
#[derive(Debug)]
pub(crate) struct AdmittedRuntimeSnapshotWrite {
    path: PathBuf,
    write: AdmittedAtomicWrite,
}

/// Serialize and admit a reserved runtime snapshot without writing it.
pub(crate) fn admit_reserved(
    pending: RuntimeSnapshotSave,
    snapshot: &RuntimeSessionSnapshot,
) -> Result<AdmittedRuntimeSnapshotWrite, RuntimeSessionError> {
    let path = pending.path.clone();
    let prepared = prepare_reserved(pending, snapshot)?;
    Ok(AdmittedRuntimeSnapshotWrite {
        path,
        write: prepared.admit().write,
    })
}

impl AdmittedRuntimeSnapshotWrite {
    /// The destination this write replaces.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Attempt the admitted replacement. This blocks on file I/O.
    pub(crate) fn commit(self) -> Result<AtomicWriteOutcome, RuntimeSessionError> {
        let Self { path, write } = self;
        write
            .commit()
            .map_err(|source| RuntimeSessionError::Persist { path, source })
    }
}

/// A serialized runtime snapshot admitted to be written behind its caller
/// (see [`crate::persistence::WriteBehind`]).
#[derive(Debug)]
pub(crate) struct RuntimeSnapshotWriteBehind {
    path: PathBuf,
    write: WriteBehind,
}

/// Serialize and admit a reserved runtime snapshot for a write the caller
/// does not wait on.
pub(crate) fn admit_reserved_write_behind(
    pending: RuntimeSnapshotSave,
    snapshot: &RuntimeSessionSnapshot,
) -> Result<RuntimeSnapshotWriteBehind, RuntimeSessionError> {
    let path = pending.path.clone();
    let prepared = prepare_reserved(pending, snapshot)?;
    Ok(RuntimeSnapshotWriteBehind {
        path,
        write: prepared.write.admit_write_behind(prepared.payload),
    })
}

impl RuntimeSnapshotWriteBehind {
    /// Attempt the replacement unless a newer admission stood it down.
    /// This blocks on file I/O.
    pub(crate) fn commit(self) -> Result<AtomicWriteOutcome, RuntimeSessionError> {
        let Self { path, write } = self;
        write
            .commit()
            .map_err(|source| RuntimeSessionError::Persist { path, source })
    }
}

pub(crate) fn prepare_reserved(
    pending: RuntimeSnapshotSave,
    snapshot: &RuntimeSessionSnapshot,
) -> Result<PreparedRuntimeSnapshotSave, RuntimeSessionError> {
    let payload = serialize_json_pretty(&VersionedSnapshot::current(snapshot))
        .map_err(RuntimeSessionError::Serialize)?;
    Ok(PreparedRuntimeSnapshotSave {
        write: pending.write,
        payload,
    })
}

impl PreparedRuntimeSnapshotSave {
    pub(crate) fn admit(self) -> AdmittedRuntimeSnapshotSave {
        AdmittedRuntimeSnapshotSave {
            write: self.write.admit(self.payload),
        }
    }
}

impl AdmittedRuntimeSnapshotSave {
    pub(crate) fn commit_and_wait_durable_or_shutdown(
        self,
        shutdown: &crate::persistence::PersistenceShutdown,
    ) -> crate::persistence::AtomicWriteWaitOutcome {
        self.write.commit_and_wait_durable_or_shutdown(shutdown)
    }

    pub(crate) fn commit_stage_aware(self) -> AtomicWriteCommitResult {
        self.write.commit_stage_aware()
    }
}
