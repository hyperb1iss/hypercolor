//! Loading the rig: the scene store and the runtime session, read as one.
//!
//! The scene store says which zones the rig has and what the named scenes
//! show in them. The session says what the Default scene shows in them and
//! which scenes are active. Neither means much without the other, and files
//! from before the rig had zones of its own (scene store schema 3, session
//! schema 1) hold a copy of the zones in every scene, so [`open`] reads both
//! and has [`partition`] work out which copy the rig keeps.
//!
//! Nothing is written until everything that was read is in a scene manager,
//! and no file from before is replaced until there is a copy of it beside
//! it. The store is written first. An old session is written last of all, by
//! the start that used it: the active layout may have to take outputs the
//! zone on screen had, and only the old session says which zone that was. A
//! crash in between leaves the new store with the old session, which the
//! next start joins to the same result.
//!
//! [`partition`]: hypercolor_core::scene::partition

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Context;
use hypercolor_core::scene::partition::{
    AdoptionReport, adopt_old_scene, adopt_partition, adopt_session,
};
use hypercolor_core::scene::{SceneManager, StackEntry};
use hypercolor_types::scene::{
    Scene, SceneId, ScenePriority, Zone, ZoneId, ZoneLook, ZoneRecord, ZoneRole,
};
use hypercolor_types::spatial::SpatialLayout;
use tracing::{info, warn};

use crate::domain::effect::{EffectIdMigrations, remap_layers};
use crate::path_migration::MigrationOutcome;
use crate::persistence::write_atomic;
use crate::profile_import;
use crate::runtime_state::{
    self, RuntimeSessionError, RuntimeSessionSnapshot, StoredSession, ZonedSession,
};
use crate::scene_store::{self, SceneStore, SceneStoreSnapshot, StoredRig};

/// The suffix of the copy kept of a file from before the rig had zones.
pub const BACKUP_SUFFIX: &str = "pre-durable-zones";

/// The suffix of the copy kept of a session with looks for zones the scene
/// store does not have.
pub const ORPHANED_LOOKS_SUFFIX: &str = "orphaned-looks";

/// Where a rig is stored, and what its old documents refer to.
#[derive(Debug, Clone, Copy)]
pub struct RigSource<'a> {
    /// The scene store, `scenes.json`.
    pub scenes: &'a Path,
    /// The runtime session, `runtime-state.json`.
    pub session: &'a Path,
    /// Where releases without a state tier kept the session.
    pub legacy_session: &'a Path,
    /// The `profiles.json` of releases without named scenes.
    pub profiles: &'a Path,
    /// The saved layouts, which a legacy profile names by id.
    pub layouts: &'a HashMap<String, SpatialLayout>,
    /// The layout of the zone a new rig starts with.
    pub default_layout: &'a SpatialLayout,
    /// Effect ids that changed since the files were written.
    pub effect_ids: &'a EffectIdMigrations,
}

/// Whether [`open`] may bring the files up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Write what loading changed.
    Update,
    /// Leave the files to another owner, an interrupted setup restore for
    /// one. What loading changed is in memory only, and copies of old files
    /// are still made, because the other owner will replace them.
    ReadOnly,
}

/// A rig as loaded.
#[derive(Debug)]
pub struct OpenRig {
    /// The rig's zones and every named scene. The Default scene is empty and
    /// alone on the stack until the session is restored.
    pub manager: SceneManager,
    /// The session, when there is one that could be read.
    pub session: Option<RuntimeSessionSnapshot>,
    /// What adopting old files could not keep as it was.
    pub report: AdoptionReport,
    /// The zone an old scene had on screen, when it is now the rig's only
    /// one. From here on the zone follows the active layout, which can lack
    /// outputs it was lighting.
    pub shown_zone: Option<Zone>,
    /// Whether the session is from before the rig had zones and its file has
    /// yet to be replaced, once the layout has what [`Self::shown_zone`] had.
    pub replaces_old_session: bool,
    /// Whether no earlier run left anything behind.
    pub fresh: bool,
    pub(crate) store: SceneStore,
}

/// Read a rig, bring old documents to the rig's zones, and write what that
/// changed, except for an old session (see
/// [`OpenRig::replaces_old_session`]).
///
/// # Errors
///
/// Returns an error, with every file as it was, when the scene store cannot
/// be loaded whole, when either file is from a newer release, or when an old
/// file cannot be copied aside. A session that is damaged is not an error:
/// it costs one restore and never a start.
pub fn open(source: &RigSource<'_>, access: Access) -> anyhow::Result<OpenRig> {
    // A failed probe counts as present, so a first-run seed can never land
    // on an existing install.
    let store_exists = source.scenes.try_exists().unwrap_or(true);
    let stored = scene_store::load(source.scenes)
        .with_context(|| format!("failed to load scenes from {}", source.scenes.display()))?;
    let session = FoundSession::read(source)?;
    let profiles = match access {
        Access::Update => profile_import::import_profiles(
            source.profiles,
            stored.list(),
            source.layouts,
            source.default_layout,
        )
        .context("failed to import legacy profiles")?,
        Access::ReadOnly => None,
    };
    let imported = profiles.as_ref().map(Vec::len);
    let fresh = !store_exists && session.absent && imported.is_none();
    let store_is_old = stored.zones().is_none();
    let session_is_old = matches!(session.session, Some(StoredSession::Zoned(_)));
    let adopting = (store_is_old && !fresh) || session_is_old;
    let store_is_current = stored.is_current();
    let shown = match &session.session {
        Some(StoredSession::Zoned(session)) => zones_on_screen(&stored, session),
        Some(StoredSession::Current(_)) | None => Vec::new(),
    };

    let blank = SceneManager::with_default_layout(source.default_layout.clone());
    let mut joined = join(
        &blank,
        stored,
        session.session,
        profiles.unwrap_or_default(),
    );
    let (scene_ids, session_ids) = joined.remap_effect_ids(source.effect_ids);
    let orphaned = joined
        .session
        .as_mut()
        .map_or(0, |session| settle_looks(&joined.rig.zones, session));
    let manager = install(blank, &joined.rig)?;
    let mut store = SceneStore::holding(source.scenes, StoredRig::of(&manager))?;
    let shown_zone = manager
        .followed_primary_zone()
        .filter(|only| shown.contains(&only.id))
        .map(|only| only.with_look(ZoneLook::default()));

    if adopting {
        info!(
            zones = joined.rig.zones.len(),
            scenes = joined.rig.scenes.len(),
            "Gave the rig its own zones, which every scene now shares"
        );
        log_adoption(&joined.report);
        if store_is_old && store_exists {
            back_up(source.scenes, BACKUP_SUFFIX, &std::fs::read(source.scenes)?)?;
        }
        if let Some(bytes) = session.bytes.as_deref().filter(|_| !session.current) {
            back_up(source.session, BACKUP_SUFFIX, bytes)?;
        }
    }
    if let Some(bytes) = session.bytes.as_deref().filter(|_| orphaned > 0) {
        let backup = back_up(source.session, ORPHANED_LOOKS_SUFFIX, bytes)?;
        warn!(
            looks = orphaned,
            backup = %backup.display(),
            "The session has Default scene looks for zones the scene store does not have"
        );
    }
    if access == Access::Update {
        if adopting || imported.is_some() || scene_ids > 0 || !store_is_current {
            store.save()?;
            info!(
                path = %source.scenes.display(),
                adopting,
                effect_ids = scene_ids,
                "Brought the scene store up to date"
            );
        }
        if let Some(snapshot) = &joined.session
            && !session_is_old
            && (session_ids > 0 || orphaned > 0 || !session.current)
        {
            runtime_state::save(source.session, snapshot)?;
            info!(
                path = %source.session.display(),
                effect_ids = session_ids,
                "Brought the runtime session up to date"
            );
        }
        if let Some(profiles) = imported {
            let backup = profile_import::retire_profiles(source.profiles)?;
            info!(profiles, backup = %backup.display(), "Imported legacy profiles as scenes");
        }
    }
    Ok(OpenRig {
        manager,
        session: joined.session,
        report: joined.report,
        shown_zone,
        replaces_old_session: session_is_old && access == Access::Update,
        fresh,
        store,
    })
}

/// The session as it was found.
struct FoundSession {
    bytes: Option<Vec<u8>>,
    /// The session, unless there is none or it is damaged.
    session: Option<StoredSession>,
    /// Whether the bytes are what this build would write.
    current: bool,
    /// Whether no run ever wrote one.
    absent: bool,
}

impl FoundSession {
    fn read(source: &RigSource<'_>) -> anyhow::Result<Self> {
        let mut found = Self {
            bytes: None,
            session: None,
            current: false,
            absent: false,
        };
        let decoded = runtime_state::relocate(source.legacy_session, source.session).and_then(
            |(bytes, outcome)| {
                found.absent = bytes.is_none() && outcome == MigrationOutcome::FreshInstall;
                found.bytes = bytes;
                found
                    .bytes
                    .as_deref()
                    .map(|bytes| runtime_state::decode(source.session, bytes))
                    .transpose()
            },
        );
        match decoded {
            Ok(None) => {}
            Ok(Some(decoded)) => {
                found.current = decoded.current;
                found.session = Some(decoded.session);
            }
            // A session a newer release wrote is intact, and this daemon
            // would replace it with its own at the next save. Refusing to
            // start is the only way to leave it for the release that can
            // read it, the same answer a newer scene store gets.
            Err(error @ RuntimeSessionError::UnsupportedSchema { .. }) => {
                return Err(anyhow::Error::new(error).context(format!(
                    "failed to load the runtime session from {}",
                    source.session.display()
                )));
            }
            // A damaged session costs one restore and never a startup.
            Err(error) => warn!(
                path = %source.session.display(),
                %error,
                "Failed to load the runtime session; starting without it"
            ),
        }
        Ok(found)
    }
}

/// Both files, in the rig's terms.
struct Joined {
    rig: StoredRig,
    session: Option<RuntimeSessionSnapshot>,
    report: AdoptionReport,
}

impl Joined {
    /// Returns how many layers of the named scenes and of the session
    /// changed effect id.
    fn remap_effect_ids(&mut self, migrations: &EffectIdMigrations) -> (usize, usize) {
        let layers = self
            .rig
            .scenes
            .values_mut()
            .flat_map(|scene| &mut scene.zones)
            .flat_map(|zone| &mut zone.layers);
        (
            remap_layers(layers, migrations),
            self.session
                .as_mut()
                .map_or(0, |session| session.migrate_effect_ids(migrations)),
        )
    }
}

/// Bring the store and the session to one set of zones.
///
/// `blank` is a manager for a new rig. Its Default scene stands in for a
/// session that says nothing about one, and its zone is the rig's first when
/// no document has any.
fn join(
    blank: &SceneManager,
    stored: SceneStoreSnapshot,
    session: Option<StoredSession>,
    profiles: Vec<Scene>,
) -> Joined {
    let (zones, mut scenes) = stored.into_parts();
    let Some(zones) = zones else {
        let active = match &session {
            Some(StoredSession::Current(session)) => session.active_scene_id(),
            Some(StoredSession::Zoned(session)) => active_scene(session),
            None => None,
        };
        let default_scene = match &session {
            Some(StoredSession::Zoned(session)) => zoned_default_scene(blank, session),
            Some(StoredSession::Current(_)) | None => default_scene(blank),
        };
        // A scene saved from the Default one took its priority, the lowest
        // there is, and could not be put on over any other.
        for scene in scenes.values_mut() {
            if scene.priority == ScenePriority::AMBIENT {
                scene.priority = ScenePriority::USER;
            }
        }
        scenes.extend(profiles.into_iter().map(|scene| (scene.id, scene)));
        let adopted = adopt_partition(default_scene, active, scenes.into_values().collect());
        let session = session.map(|session| match session {
            // The looks it has are for the zones of an earlier adoption of
            // these scenes, which had the same ids.
            StoredSession::Current(session) => session,
            StoredSession::Zoned(session) => {
                adopted_session(session, &adopted.default_scene, adopted.stack)
            }
        });
        return Joined {
            rig: StoredRig {
                zones: adopted.records,
                scenes: adopted
                    .named_scenes
                    .into_iter()
                    .map(|scene| (scene.id, scene))
                    .collect(),
            },
            session,
            report: adopted.report,
        };
    };

    let mut report = AdoptionReport::default();
    for mut scene in profiles {
        adopt_old_scene(&zones, &mut scene, &mut report);
        scenes.insert(scene.id, scene);
    }
    let session = session.map(|session| match session {
        StoredSession::Current(session) => session,
        StoredSession::Zoned(session) => {
            let named = scenes.values().cloned().collect::<Vec<_>>();
            let adopted = adopt_session(
                &zones,
                zoned_default_scene(blank, &session),
                active_scene(&session),
                &named,
                &mut report,
            );
            adopted_session(session, &adopted.default_scene, adopted.stack)
        }
    });
    Joined {
        rig: StoredRig { zones, scenes },
        session,
        report,
    }
}

fn default_scene(manager: &SceneManager) -> Scene {
    manager
        .get(&SceneId::DEFAULT)
        .cloned()
        .expect("a manager for a new rig has the Default scene")
}

/// The Default scene as an old session has it, with a new rig's zone if it
/// has none, so that there is one whatever the other scenes have.
fn zoned_default_scene(blank: &SceneManager, session: &ZonedSession) -> Scene {
    let mut scene = default_scene(blank);
    if let Some(settings) = &session.default_scene_settings {
        settings.apply(&mut scene);
    }
    let blank_zones = std::mem::replace(&mut scene.zones, session.default_scene_zones.clone());
    if !scene.zones.iter().any(Zone::is_led_zone) {
        scene.zones.extend(blank_zones);
    }
    scene
}

/// Leave a session only looks for zones the rig has, and return how many
/// others had anything in them.
///
/// The scene store can be older than the session, when somebody put an
/// earlier one back, and then its zones are others. Which look was whose
/// cannot be told, except that one on its own is the primary zone's when the
/// session has none for that. A look that is there is what the zone shows,
/// off or empty as it may be.
fn settle_looks(zones: &[ZoneRecord], session: &mut RuntimeSessionSnapshot) -> usize {
    let empty = |look: &ZoneLook| {
        let blank = ZoneLook {
            controls_version: look.controls_version,
            layers_version: look.layers_version,
            ..ZoneLook::default()
        };
        *look == blank
    };
    let (held, orphaned): (BTreeMap<_, _>, BTreeMap<_, _>) =
        std::mem::take(&mut session.default_looks)
            .into_iter()
            .partition(|(id, _)| zones.iter().any(|zone| zone.id == *id));
    session.default_looks = held;
    let count = orphaned.values().filter(|look| !empty(look)).count();
    let mut lit = orphaned
        .into_values()
        .filter(|look| !look.layers.is_empty());
    if let (Some(look), None) = (lit.next(), lit.next())
        && let Some(primary) = zones.iter().find(|zone| zone.role == ZoneRole::Primary)
    {
        session.default_looks.entry(primary.id).or_insert(look);
    }
    count
}

fn active_scene(session: &ZonedSession) -> Option<SceneId> {
    let id = session.active_scene_id.as_deref()?;
    id.parse().map(SceneId).ok()
}

/// The zones of the scene an old session has on screen.
fn zones_on_screen(stored: &SceneStoreSnapshot, session: &ZonedSession) -> Vec<ZoneId> {
    active_scene(session)
        .and_then(|id| stored.list().find(|scene| scene.id == id))
        .map_or(&session.default_scene_zones, |scene| &scene.zones)
        .iter()
        .map(|zone| zone.id)
        .collect()
}

/// An old session with its Default scene and its stack over the rig's zones.
fn adopted_session(
    session: ZonedSession,
    default_scene: &Scene,
    stack: Vec<StackEntry>,
) -> RuntimeSessionSnapshot {
    let mut adopted = RuntimeSessionSnapshot {
        stack,
        active_layout_id: session.active_layout_id,
        manual_paused: session.manual_paused,
        output_stopped: session.output_stopped,
        ..RuntimeSessionSnapshot::default()
    };
    adopted.set_default_scene(default_scene);
    adopted
}

/// Put the rig in a scene manager, which checks all of it.
///
/// A scene that did not go in would be missing from the next save, so one
/// refusal refuses the rig.
fn install(mut manager: SceneManager, rig: &StoredRig) -> anyhow::Result<SceneManager> {
    if !rig.zones.is_empty() {
        manager
            .restore_partition(rig.zones.clone())
            .context("the stored zones are invalid; the scene store was not modified")?;
    }
    for scene in rig.scenes.values() {
        manager
            .create(scene.clone())
            .context("a stored scene does not fit the rig; the scene store was not modified")?;
    }
    Ok(manager)
}

/// Log each thing an adoption could not keep as it was.
pub(crate) fn log_adoption(report: &AdoptionReport) {
    for zone in &report.dropped {
        warn!(
            scene = %zone.scene_name,
            zone = %zone.zone_name,
            scene_id = %zone.scene_id,
            zone_id = %zone.zone_id,
            layers = zone.layers,
            layers_kept = zone.layers_kept,
            members = zone.members,
            reason = ?zone.reason,
            "A scene's zone matches none of the rig's and was dropped"
        );
    }
    for zone in &report.renamed {
        warn!(
            zone_id = %zone.zone_id,
            from = %zone.from,
            to = %zone.to,
            "Renamed a zone, because another has its name"
        );
    }
    for scene_id in &report.fallbacks_cleared {
        warn!(
            %scene_id,
            "Unassigned outputs turn off under a scene whose fallback zone was dropped"
        );
    }
    if let Some(scene_id) = report.missing_active_scene {
        warn!(%scene_id, "The active scene is not in the scene store; starting on the Default scene");
    }
}

/// Copy a file's original bytes to `<file>.<suffix>.bak`.
///
/// An existing copy is from an earlier start and may be the only one of an
/// older state, so it is never replaced: the new one is numbered, unless one
/// with these bytes is already there.
fn back_up(path: &Path, suffix: &str, original: &[u8]) -> anyhow::Result<PathBuf> {
    let mut name = path
        .file_name()
        .with_context(|| format!("{} has no file name", path.display()))?
        .to_owned();
    name.push(format!(".{suffix}"));
    for attempt in 1_u32.. {
        let mut name = name.clone();
        if attempt > 1 {
            name.push(format!(".{attempt}"));
        }
        name.push(".bak");
        let backup = path.with_file_name(name);
        match std::fs::read(&backup) {
            Ok(existing) if existing == original => return Ok(backup),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                write_atomic(&backup, original).with_context(|| {
                    format!(
                        "failed to copy {} to {} before changing it; nothing was changed",
                        path.display(),
                        backup.display()
                    )
                })?;
                info!(
                    path = %path.display(),
                    backup = %backup.display(),
                    "Kept a copy of a file that is about to change"
                );
                return Ok(backup);
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "failed to look for an earlier copy at {}; nothing was changed",
                        backup.display()
                    )
                });
            }
        }
    }
    unreachable!("an unused number always exists")
}
