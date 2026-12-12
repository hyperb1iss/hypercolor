//! Loading the scene store and the runtime session as one rig: files from
//! before the rig had zones of its own, a crash at every step of replacing
//! them, and files that must not be touched at all.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use hypercolor_core::scene::StackEntry;
use hypercolor_core::scene::partition::{AdoptionReport, DropReason};
use hypercolor_daemon::layout_auto_exclusions::{self, LayoutAutoExclusionKey};
use hypercolor_daemon::runtime_state::{self, RuntimeSessionSnapshot};
use hypercolor_daemon::scene_store;
use hypercolor_daemon::stored_rig::{Access, OpenRig, RigSource, open};
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::SceneLayer;
use hypercolor_types::scene::{
    Scene, SceneId, ScenePriority, UnassignedBehavior, Zone, ZoneId, ZoneLook, ZoneRecord,
};
use hypercolor_types::spatial::{EdgeBehavior, SamplingMode, SpatialLayout};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

/// `scenes.json` at schema 3: "Workday" divides eight outputs between two
/// zones, "Workday, Evening" is a snapshot of it from before its second zone
/// was renamed and took another output, "Film Night" is locked with one zone
/// and a stored screen, and "First Build" has three zones, one of them
/// empty, under ids and an output id nothing else shares.
///
/// Captured by editing scenes through the scene manager and saving them with
/// `SceneStore` as v0.10.0 had it. Frozen: never edit it to make a test pass.
const SCENES: &str = include_str!("fixtures/storage_v0_10_0/scenes.json");

/// `runtime-state.json` at schema 1, from the same run as [`SCENES`]:
/// "Workday" is active over a Default scene with one zone, which knows five
/// of the outputs, and a stored screen. Frozen: never edit it to make a test
/// pass.
const SESSION: &str = include_str!("fixtures/storage_v0_10_0/runtime-state.json");

/// The files the real v0.9.0 daemon wrote, at scene store schema 2 and with
/// no session version. Frozen: never edit them to make a test pass.
const V0_9_0_SCENES: &str = include_str!("fixtures/storage_v0_9_0/scenes.json");
const V0_9_0_SESSION: &str = include_str!("fixtures/storage_v0_9_0/runtime-state.json");

/// A data directory and a state directory.
struct Home {
    root: TempDir,
    effect_ids: HashMap<EffectId, EffectId>,
}

impl Home {
    fn empty() -> Self {
        let root = TempDir::new().expect("tempdir");
        std::fs::create_dir(root.path().join("data")).expect("data directory");
        std::fs::create_dir(root.path().join("state")).expect("state directory");
        Self {
            root,
            effect_ids: HashMap::new(),
        }
    }

    fn with(scenes: &str, session: &str) -> Self {
        let home = Self::empty();
        std::fs::write(home.scenes(), scenes).expect("scenes should write");
        std::fs::write(home.session(), session).expect("session should write");
        home
    }

    /// The captured rig with another scene on screen.
    fn showing(active: Option<SceneId>) -> Self {
        let mut session = parse(SESSION);
        session["active_scene_id"] = json!(active);
        Self::with(SCENES, &session.to_string())
    }

    fn scenes(&self) -> PathBuf {
        self.root.path().join("data/scenes.json")
    }

    fn session(&self) -> PathBuf {
        self.root.path().join("state/runtime-state.json")
    }

    fn open_as(&self, access: Access) -> anyhow::Result<OpenRig> {
        let data = self.root.path().join("data");
        open(
            &RigSource {
                scenes: &self.scenes(),
                session: &self.session(),
                legacy_session: &data.join("runtime-state.json"),
                profiles: &data.join("profiles.json"),
                layouts: &HashMap::new(),
                default_layout: &SpatialLayout {
                    id: "default".to_owned(),
                    name: "Default Layout".to_owned(),
                    description: None,
                    canvas_width: 640,
                    canvas_height: 480,
                    zones: Vec::new(),
                    default_sampling_mode: SamplingMode::Bilinear,
                    default_edge_behavior: EdgeBehavior::Clamp,
                    version: 1,
                },
                effect_ids: &self.effect_ids,
            },
            access,
        )
    }

    /// What a start does: open the rig, and replace an old session when
    /// everything in it was used.
    fn open(&self) -> OpenRig {
        let rig = self.open_as(Access::Update).expect("the rig opens");
        if rig.replaces_old_session {
            runtime_state::save(&self.session(), session_of(&rig)).expect("the session saves");
        }
        rig
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.root.path().join(name), content).expect("file should write");
    }

    /// Every file, by its path under the home, with its content.
    fn files(&self) -> Vec<(String, String)> {
        let mut files = ["data", "state"]
            .into_iter()
            .flat_map(|tier| {
                std::fs::read_dir(self.root.path().join(tier))
                    .expect("directory should read")
                    .map(move |entry| (tier, entry.expect("entry").path()))
            })
            .filter(|(_, path)| path.is_file())
            .map(|(tier, path)| {
                let name = path.file_name().expect("a name").to_string_lossy();
                (format!("{tier}/{name}"), read(&path))
            })
            // The write lock the persistence layer keeps beside a store.
            .filter(|(name, _)| !name.contains("/."))
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    fn names(&self) -> Vec<String> {
        self.files().into_iter().map(|(name, _)| name).collect()
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("file should read")
}

fn parse(document: &str) -> Value {
    serde_json::from_str(document).expect("valid JSON")
}

/// The named scenes of a store file from before schema 4.
fn captured(scenes: &str) -> Vec<Scene> {
    let scenes: HashMap<Uuid, Scene> =
        serde_json::from_value(parse(scenes)["scenes"].clone()).expect("captured scenes decode");
    scenes.into_values().collect()
}

fn named<'a>(scenes: impl IntoIterator<Item = &'a Scene>, name: &str) -> &'a Scene {
    scenes
        .into_iter()
        .find(|scene| scene.name == name)
        .expect("a scene by this name")
}

fn looks(scene: &Scene) -> Vec<ZoneLook> {
    scene
        .zones
        .iter()
        .filter(|zone| zone.is_led_zone())
        .map(Zone::look)
        .collect()
}

fn session_of(rig: &OpenRig) -> &RuntimeSessionSnapshot {
    rig.session.as_ref().expect("a session")
}

/// Each entry's scene and coverage, highest first.
fn coverage(stack: &[StackEntry]) -> Vec<(SceneId, Vec<ZoneId>)> {
    stack
        .iter()
        .map(|entry| (entry.scene_id, entry.coverage.iter().copied().collect()))
        .collect()
}

fn ids(records: &[ZoneRecord]) -> Vec<ZoneId> {
    records
        .iter()
        .map(|record| record.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Each layer's name, with the outputs it is scoped to.
fn layers(layers: &[SceneLayer]) -> Vec<String> {
    layers
        .iter()
        .map(|layer| {
            let name = layer.name.as_deref().unwrap_or_default();
            match &layer.scope {
                Some(scope) => format!("{name} on {}", scope.outputs.join(", ")),
                None => name.to_owned(),
            }
        })
        .collect()
}

// ── A rig from 0.10 ─────────────────────────────────────────────────────

#[test]
fn a_rig_from_0_10_gets_the_active_scenes_zones() {
    let home = Home::with(SCENES, SESSION);
    let before = captured(SCENES);
    let workday = named(&before, "Workday");

    let rig = home.open();

    let manager = &rig.manager;
    let [desk, lounge] = manager.zone_records() else {
        panic!("two zones: {:?}", manager.zone_records());
    };
    assert_eq!((desk.name.as_str(), desk.layout.zones.len()), ("Desk", 5));
    assert_eq!(
        (lounge.name.as_str(), lounge.layout.zones.len()),
        ("Lounge", 3)
    );
    assert_eq!(manager.get(&workday.id), Some(workday));

    let evening = named(manager.list(), "Workday, Evening");
    assert_eq!(looks(evening), looks(named(&before, "Workday, Evening")));
    assert_eq!(evening.zones[1].name, "Lounge", "the rig's name for it");
    let film = named(manager.list(), "Film Night");
    assert_eq!(film.zones.len(), 2, "the desk and a screen");
    assert_eq!(
        film.unassigned_behavior,
        UnassignedBehavior::Fallback(desk.id)
    );

    let session = session_of(&rig);
    let both = ids(manager.zone_records());
    assert_eq!(
        coverage(&session.stack),
        [(workday.id, both.clone()), (SceneId::DEFAULT, both.clone())]
    );
    assert_eq!(
        session.default_looks.keys().copied().collect::<Vec<_>>(),
        both
    );
    assert_eq!(session.default_looks[&desk.id].layers.len(), 1);
    assert_eq!(session.default_looks[&lounge.id], ZoneLook::default());
    assert_eq!(
        session.default_screens[0].id, film.zones[1].id,
        "a screen has one id in every scene"
    );
    assert_eq!(session.active_layout_id.as_deref(), Some("layout-demo"));
    assert!(!rig.fresh);
}

#[test]
fn a_rig_from_0_10_loses_only_what_the_report_says() {
    let home = Home::with(SCENES, SESSION);

    let rig = home.open();

    let desk = rig.manager.zone_records()[0].id;
    let first = named(rig.manager.list(), "First Build");
    assert_eq!(first.zones.len(), 1);
    assert_eq!(first.zones[0].id, desk);
    assert_eq!(
        layers(&first.zones[0].layers),
        [
            "Embers",
            "Ripple on output-demo-shelf-1",
            "Ripple on auto-demo-keyboard-keys",
        ],
        "the keyboard's own layer left the dropped zone for the desk"
    );
    assert_eq!(first.unassigned_behavior, UnassignedBehavior::Off);
    assert_eq!(rig.report.fallbacks_cleared, [first.id]);
    assert_eq!(
        rig.report
            .dropped
            .iter()
            .map(|zone| (
                zone.zone_name.as_str(),
                zone.members,
                zone.layers,
                zone.layers_kept,
                zone.reason,
            ))
            .collect::<Vec<_>>(),
        [
            ("Instruments", 1, 2, 1, DropReason::RecordTaken(desk)),
            ("Accents", 0, 1, 0, DropReason::NoRecord),
        ]
    );
    assert!(rig.report.renamed.is_empty());
}

#[test]
fn the_rigs_zones_do_not_depend_on_what_was_on_screen() {
    let expected = Home::with(SCENES, SESSION)
        .open()
        .manager
        .zone_records()
        .to_vec();
    let film = named(&captured(SCENES), "Film Night").id;

    for active in [None, Some(SceneId::DEFAULT), Some(film)] {
        let rig = Home::showing(active).open();
        assert_eq!(rig.manager.zone_records(), expected, "active: {active:?}");
    }
}

#[test]
fn a_rig_from_0_9_loads() {
    let home = Home::with(V0_9_0_SCENES, V0_9_0_SESSION);
    let before = captured(V0_9_0_SCENES);

    let rig = home.open();

    assert_eq!(rig.manager.zone_records().len(), 2);
    let scene = rig.manager.get(&before[0].id).expect("the captured scene");
    assert_eq!(looks(scene), looks(&before[0]));
    assert_eq!(scene.zones.len(), before[0].zones.len());
    assert!(rig.report.is_empty(), "{:?}", rig.report);
    assert_eq!(session_of(&rig).active_scene_id(), Some(before[0].id));
    assert_eq!(session_of(&rig).default_screens.len(), 2);
    assert_eq!(parse(&read(&home.scenes()))["schema_version"], 4);
    assert_eq!(parse(&read(&home.session()))["schema_version"], 2);
}

/// v0.10.0 accepted a scene with no zones and let it take the whole rig.
#[test]
fn a_blackout_from_0_10_keeps_the_whole_rig_dark() {
    let blackout = hypercolor_core::scene::make_scene("Blackout");
    let mut scenes = parse(SCENES);
    scenes["scenes"][blackout.id.to_string()] = json!(blackout);
    let mut session = parse(SESSION);
    session["active_scene_id"] = json!(blackout.id);
    // Both zones are lit under it.
    session["default_scene_zones"] = json!(named(&captured(SCENES), "Workday").zones);
    let home = Home::with(&scenes.to_string(), &session.to_string());

    let rig = home.open();

    let zones = ids(rig.manager.zone_records());
    assert_eq!(zones.len(), 2);
    let scene = rig.manager.get(&blackout.id).expect("the scene");
    assert_eq!(looks(scene), [ZoneLook::default(), ZoneLook::default()]);
    assert_eq!(
        coverage(&session_of(&rig).stack),
        [(blackout.id, zones.clone()), (SceneId::DEFAULT, zones)]
    );
}

/// v0.10.0 gave a scene saved from the Default one that scene's priority,
/// and it could not be put on over any that was created.
#[test]
fn a_scene_saved_from_default_in_0_10_gets_the_priority_of_the_others() {
    let saved = named(&captured(SCENES), "Film Night").id;
    let quiet = named(&captured(SCENES), "First Build").id;
    let mut scenes = parse(SCENES);
    scenes["scenes"][saved.to_string()]["priority"] = json!(ScenePriority::AMBIENT);
    scenes["scenes"][quiet.to_string()]["priority"] = json!(25);
    let mut session = parse(SESSION);
    session["active_scene_id"] = json!(saved);
    let home = Home::with(&scenes.to_string(), &session.to_string());

    for rig in [home.open(), home.open()] {
        let priority = |id| rig.manager.get(&id).map(|scene| scene.priority);
        assert_eq!(priority(saved), Some(ScenePriority::USER));
        assert_eq!(priority(quiet), Some(ScenePriority(25)));
        assert_eq!(priority(SceneId::DEFAULT), Some(ScenePriority::AMBIENT));
        assert_eq!(
            session_of(&rig)
                .stack
                .iter()
                .map(|entry| (entry.scene_id, entry.priority))
                .collect::<Vec<_>>(),
            [
                (saved, ScenePriority::USER),
                (SceneId::DEFAULT, ScenePriority::AMBIENT)
            ]
        );
    }
}

// ── What is written ─────────────────────────────────────────────────────

#[test]
fn the_store_holds_each_zone_once_and_a_look_per_scene() {
    let home = Home::with(SCENES, SESSION);
    let rig = home.open();
    let workday = named(rig.manager.list(), "Workday").id;
    let film = named(rig.manager.list(), "Film Night").id;
    let keys = |value: &Value| {
        value
            .as_object()
            .expect("an object")
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();

    let store = parse(&read(&home.scenes()));
    assert_eq!(keys(&store), set(&["schema_version", "scenes", "zones"]));
    assert_eq!(store["schema_version"], 4);
    let desk = &store["zones"][0];
    assert_eq!(
        keys(desk),
        set(&["id", "name", "description", "role", "layout"]),
        "a zone has no look of its own"
    );
    assert_eq!(desk["layout"]["zones"].as_array().map(Vec::len), Some(5));
    let scene = &store["scenes"][workday.to_string()];
    let look = &scene["looks"][desk["id"].as_str().expect("an id")];
    assert_eq!(
        keys(look),
        set(&[
            "layers",
            "brightness",
            "enabled",
            "controls_version",
            "layers_version",
        ])
    );
    assert!(scene.get("zones").is_none());
    assert!(scene.get("screens").is_none(), "no empty list of screens");
    assert_eq!(
        store["scenes"][film.to_string()]["screens"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    let session = parse(&read(&home.session()));
    assert_eq!(
        keys(&session),
        set(&[
            "schema_version",
            "default_looks",
            "default_screens",
            "default_scene_settings",
            "stack",
            "active_layout_id",
            "manual_paused",
        ])
    );
    assert_eq!(session["schema_version"], 2);
    assert_eq!(session["stack"][0]["scene_id"], json!(workday));
    assert_eq!(
        keys(&session["stack"][0]),
        set(&["scene_id", "priority", "coverage", "screens"])
    );
}

#[test]
fn what_was_written_is_what_was_loaded() {
    let home = Home::with(SCENES, SESSION);
    let rig = home.open();

    let store = scene_store::load(&home.scenes()).expect("the store reloads");
    assert_eq!(store.zones(), Some(rig.manager.zone_records()));
    assert_eq!(store.len(), 4);
    for scene in store.list() {
        assert_eq!(rig.manager.get(&scene.id), Some(scene));
    }
    assert_eq!(
        runtime_state::load(&home.session()).expect("the session reloads"),
        rig.session
    );
}

#[test]
fn opening_again_writes_nothing() {
    let home = Home::with(SCENES, SESSION);
    let first = home.open();
    let files = home.files();

    let again = home.open();

    assert_eq!(home.files(), files);
    assert_eq!(again.session, first.session);
    assert_eq!(again.manager.zone_records(), first.manager.zone_records());
    assert!(again.report.is_empty(), "{:?}", again.report);
}

#[test]
fn a_new_rig_writes_nothing_until_something_is_saved() {
    let home = Home::empty();

    let rig = home.open();

    assert!(rig.fresh);
    assert!(rig.session.is_none());
    assert_eq!(rig.manager.zone_records().len(), 1);
    assert_eq!(rig.report, AdoptionReport::default());
    assert!(home.names().is_empty(), "{:?}", home.names());
}

#[test]
fn a_session_with_no_store_gives_the_rig_its_zones() {
    let home = Home::empty();
    std::fs::write(home.session(), SESSION).expect("session should write");

    let rig = home.open();

    let [main] = rig.manager.zone_records() else {
        panic!("one zone: {:?}", rig.manager.zone_records());
    };
    assert_eq!((main.name.as_str(), main.layout.zones.len()), ("Main", 5));
    assert_eq!(
        rig.report.missing_active_scene,
        Some(named(&captured(SCENES), "Workday").id)
    );
    assert_eq!(
        scene_store::load(&home.scenes())
            .expect("the store exists now")
            .zones(),
        Some(rig.manager.zone_records())
    );
}

#[test]
fn renamed_effects_are_followed_in_every_scene_and_screen() {
    let mut home = Home::with(SCENES, SESSION);
    let mut effects = captured(SCENES)
        .iter()
        .flat_map(|scene| &scene.zones)
        .flat_map(Zone::effect_ids)
        .collect::<HashSet<_>>();
    let session: Vec<Zone> =
        serde_json::from_value(parse(SESSION)["default_scene_zones"].clone()).expect("zones");
    effects.extend(session.iter().flat_map(Zone::effect_ids));
    home.effect_ids = effects
        .iter()
        .map(|id| (*id, EffectId::new(Uuid::now_v7())))
        .collect();

    home.open();

    for path in [home.scenes(), home.session()] {
        let content = read(&path);
        for (old, new) in &home.effect_ids {
            assert!(!content.contains(&old.to_string()), "{}", path.display());
            assert!(
                read(&home.scenes()).contains(&new.to_string())
                    || read(&home.session()).contains(&new.to_string())
            );
        }
    }

    // The same on files that need nothing else.
    let renamed = home
        .effect_ids
        .values()
        .map(|id| (*id, EffectId::new(Uuid::now_v7())))
        .collect();
    home.effect_ids = renamed;
    home.open();
    for old in home.effect_ids.keys() {
        assert!(!read(&home.scenes()).contains(&old.to_string()));
        assert!(!read(&home.session()).contains(&old.to_string()));
    }
}

/// v0.10.0 kept the devices a user took out of a zone under the scene and the
/// zone. The zone has the same id in the rig.
#[test]
fn devices_taken_out_of_a_zone_stay_out() {
    let home = Home::with(SCENES, SESSION);
    let path = home.root.path().join("data/layout-auto-exclusions.json");
    let scenes = captured(SCENES);
    let entries = ["Workday", "First Build"].map(|name| {
        let scene = named(&scenes, name);
        json!({
            "scope": "zone",
            "scene_id": scene.id,
            "zone_id": scene.zones[0].id,
            "excluded_device_ids": [format!("usb:taken-out-of-{name}")],
        })
    });
    std::fs::write(&path, json!(entries).to_string()).expect("exclusions should write");

    let rig = home.open();

    let exclusions = layout_auto_exclusions::load(&path).expect("exclusions load");
    let kept_out = rig
        .manager
        .zone_records()
        .iter()
        .filter_map(|zone| exclusions.get(&LayoutAutoExclusionKey::zone(zone.id)))
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(kept_out, ["usb:taken-out-of-Workday"]);
}

// ── Copies of the old files ─────────────────────────────────────────────

const SCENES_COPY: &str = "data/scenes.json.pre-durable-zones.bak";
const SESSION_COPY: &str = "state/runtime-state.json.pre-durable-zones.bak";

impl Home {
    fn copy(&self, name: &str) -> String {
        read(&self.root.path().join(name))
    }
}

#[test]
fn old_files_are_copied_byte_for_byte_before_they_are_replaced() {
    // Spacing no serializer here writes, so a copy that went through one
    // would differ.
    let scenes = format!("{SCENES}\n\n");
    let session = format!("\n{SESSION}");
    let home = Home::with(&scenes, &session);

    home.open();

    assert_eq!(home.copy(SCENES_COPY), scenes);
    assert_eq!(home.copy(SESSION_COPY), session);
}

#[test]
fn a_copy_from_an_earlier_upgrade_is_never_replaced() {
    let home = Home::with(SCENES, SESSION);
    home.write(SCENES_COPY, "the only copy of an older state");
    home.write(SESSION_COPY, SESSION);

    home.open();

    assert_eq!(home.copy(SCENES_COPY), "the only copy of an older state");
    assert_eq!(
        home.copy("data/scenes.json.pre-durable-zones.2.bak"),
        SCENES
    );
    assert_eq!(home.copy(SESSION_COPY), SESSION);
    assert_eq!(
        home.names()
            .iter()
            .filter(|name| name.starts_with("state/runtime-state.json.pre-"))
            .count(),
        1,
        "the same bytes are not kept twice"
    );
}

#[test]
fn a_file_that_cannot_be_copied_is_not_replaced() {
    for (blocked, what) in [(SCENES_COPY, "scenes"), (SESSION_COPY, "the session")] {
        let home = Home::with(SCENES, SESSION);
        std::fs::create_dir(home.root.path().join(blocked)).expect("something in the way");

        let error = home
            .open_as(Access::Update)
            .expect_err("starting would leave no copy");

        assert!(
            format!("{error:#}").contains("nothing was changed"),
            "{what}: {error:#}"
        );
        assert_eq!(read(&home.scenes()), SCENES, "{what}");
        assert_eq!(read(&home.session()), SESSION, "{what}");
    }
}

#[test]
fn files_of_this_release_are_not_copied() {
    let home = Home::with(SCENES, SESSION);
    home.open();
    let (scenes, session) = (read(&home.scenes()), read(&home.session()));
    let current = Home::with(&scenes, &session);

    current.open();

    assert_eq!(
        current.names(),
        ["data/scenes.json", "state/runtime-state.json"]
    );
}

#[test]
fn files_another_owner_will_replace_are_copied_and_left_alone() {
    let home = Home::with(SCENES, SESSION);

    let rig = home
        .open_as(Access::ReadOnly)
        .expect("the rig opens in memory");

    assert_eq!(rig.manager.zone_records().len(), 2);
    assert_eq!(read(&home.scenes()), SCENES);
    assert_eq!(read(&home.session()), SESSION);
    assert_eq!(home.copy(SCENES_COPY), SCENES);
    assert_eq!(home.copy(SESSION_COPY), SESSION);
}

#[test]
fn a_damaged_session_costs_a_restore_and_is_kept() {
    let home = Home::with(SCENES, "{ not a session");

    let rig = home.open();

    assert!(rig.session.is_none());
    assert!(!rig.fresh);
    assert_eq!(rig.manager.zone_records().len(), 2);
    assert_eq!(rig.manager.scene_count(), 5, "every scene and the Default");
    assert_eq!(home.copy(SESSION_COPY), "{ not a session");
}

// ── Files of two releases ───────────────────────────────────────────────

/// Every scene that can be on screen when the upgrade happens, and what the
/// upgrade makes of the files.
fn upgrades() -> Vec<(Home, Vec<(String, String)>)> {
    let scenes = captured(SCENES);
    scenes
        .iter()
        .map(|scene| Some(scene.id))
        .chain([None, Some(SceneId::DEFAULT), Some(SceneId::new())])
        .map(|active| {
            let home = Home::showing(active);
            let done = Home::showing(active);
            done.open();
            (home, done.files())
        })
        .collect()
}

fn content<'a>(files: &'a [(String, String)], name: &str) -> &'a str {
    files
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, content)| content.as_str())
        .expect("the file exists")
}

/// The files as JSON, since equal documents can order a map differently.
fn documents(files: &[(String, String)]) -> Vec<(&str, Value)> {
    files
        .iter()
        .map(|(name, content)| (name.as_str(), parse(content)))
        .collect()
}

#[test]
fn a_crash_before_the_first_write_changes_nothing_about_the_upgrade() {
    for (home, done) in upgrades() {
        home.open_as(Access::ReadOnly)
            .expect("the copies are made and nothing is written");

        home.open();

        assert_eq!(documents(&home.files()), documents(&done));
    }
}

#[test]
fn a_crash_after_the_store_is_written_changes_nothing_about_the_upgrade() {
    for (home, done) in upgrades() {
        home.write("data/scenes.json", content(&done, "data/scenes.json"));
        home.write(SCENES_COPY, content(&done, SCENES_COPY));
        home.write(SESSION_COPY, content(&done, SESSION_COPY));

        home.open();

        assert_eq!(documents(&home.files()), documents(&done));
    }
}

#[test]
fn a_crash_after_both_are_written_leaves_the_upgrade_done() {
    for (home, done) in upgrades() {
        for (name, content) in &done {
            home.write(name, content);
        }

        home.open();

        assert_eq!(home.files(), done);
    }
}

#[test]
fn an_old_store_put_back_under_a_new_session_keeps_what_the_session_shows() {
    for (home, done) in upgrades() {
        let session = content(&done, "state/runtime-state.json");
        home.write("state/runtime-state.json", session);

        let rig = home.open();

        let expected: RuntimeSessionSnapshot = {
            let mut session = parse(session);
            session
                .as_object_mut()
                .expect("an object")
                .remove("schema_version");
            serde_json::from_value(session).expect("a session")
        };
        let (zones, gone) = expected.default_zones(rig.manager.zone_records());
        assert_eq!(zones.len(), expected.default_looks.len() + 1);
        assert!(gone.is_empty(), "every look finds its zone again");
        assert_eq!(rig.session.as_ref(), Some(&expected));
        assert_eq!(
            parse(&read(&home.session())),
            parse(session),
            "the session is this release's already"
        );
        assert_eq!(
            parse(&read(&home.scenes())),
            parse(content(&done, "data/scenes.json"))
        );
    }
}

const NO_NAMED_SCENES: &str = r#"{"schema_version":3,"scenes":{}}"#;
const LOOKS_COPY: &str = "state/runtime-state.json.orphaned-looks.bak";

/// The captured rig on this release, with a look for each of its two zones,
/// and then the store of a time before it had named scenes put back. Nothing
/// there says which zones the looks are for.
fn looks_without_zones(edit: impl FnOnce(&mut Value)) -> (Home, String) {
    let home = Home::with(SCENES, SESSION);
    home.open();
    let mut session = parse(&read(&home.session()));
    edit(&mut session["default_looks"]);
    let session = session.to_string();
    home.write("state/runtime-state.json", &session);
    home.write("data/scenes.json", NO_NAMED_SCENES);
    (home, session)
}

#[test]
fn looks_the_rig_has_no_zone_for_are_copied_before_they_are_dropped() {
    let (home, session) = looks_without_zones(|looks| {
        let looks = looks.as_object_mut().expect("looks");
        let lit = looks
            .values()
            .find(|look| look["layers"] != json!([]))
            .cloned()
            .expect("the Default scene shows something");
        for look in looks.values_mut() {
            *look = lit.clone();
        }
    });

    let rig = home.open();

    assert_eq!(home.copy(LOOKS_COPY), session);
    let [zone] = rig.manager.zone_records() else {
        panic!("a new rig's zone: {:?}", rig.manager.zone_records());
    };
    let looks = &session_of(&rig).default_looks;
    assert!(
        looks
            .iter()
            .all(|(id, look)| *id == zone.id && look.layers.is_empty()),
        "either look could be the zone's: {looks:?}"
    );

    home.open();
    assert_eq!(
        home.names()
            .iter()
            .filter(|name| name.contains("orphaned"))
            .count(),
        1,
        "there is nothing left to drop"
    );
}

#[test]
fn the_only_look_the_rig_has_no_zone_for_goes_to_the_primary_zone() {
    let mut lit = Value::Null;
    let (home, session) = looks_without_zones(|looks| {
        let looks = looks.as_object_mut().expect("looks");
        let mut shown = looks
            .values_mut()
            .filter(|look| look["layers"] != json!([]))
            .collect::<Vec<_>>();
        lit = shown.remove(0).clone();
        for look in shown {
            look["layers"] = json!([]);
        }
    });

    let rig = home.open();

    let primary = rig.manager.zone_records()[0].id;
    assert_eq!(
        serde_json::to_value(&session_of(&rig).default_looks[&primary]).expect("a look"),
        lit
    );
    assert_eq!(home.copy(LOOKS_COPY), session);
}

/// A zone that is off, with nothing in it, was left so.
#[test]
fn a_look_the_rig_has_no_zone_for_does_not_replace_one_it_has() {
    let home = Home::with(SCENES, SESSION);
    home.open();
    let mut store = parse(&read(&home.scenes()));
    let zones = store["zones"].as_array_mut().expect("zones");
    let gone = zones.pop().expect("a second zone")["id"].clone();
    let kept = zones[0]["id"].clone();
    store["scenes"] = json!({});
    let mut session = parse(&read(&home.session()));
    let lit = session["default_looks"]
        .as_object()
        .expect("looks")
        .values()
        .find(|look| look["layers"] != json!([]))
        .cloned()
        .expect("the Default scene shows something");
    let id = |id: &Value| id.as_str().expect("an id").to_owned();
    session["default_looks"][id(&gone)] = lit;
    session["default_looks"][id(&kept)]["layers"] = json!([]);
    session["default_looks"][id(&kept)]["enabled"] = json!(false);
    let session = session.to_string();
    home.write("data/scenes.json", &store.to_string());
    home.write("state/runtime-state.json", &session);

    let rig = home.open();

    let [(_, look)] = session_of(&rig).default_looks.iter().collect::<Vec<_>>()[..] else {
        panic!("one look for the one zone");
    };
    assert!(!look.enabled && look.layers.is_empty(), "{look:?}");
    assert_eq!(home.copy(LOOKS_COPY), session);
}

// ── Files that are not for this release, or not whole ───────────────────

#[test]
fn a_file_from_a_newer_release_stops_the_start_and_nothing_is_touched() {
    let newer_session = json!({"schema_version": 3, "from_the_future": true}).to_string();
    let newer_store = json!({"schema_version": 5, "from_the_future": true}).to_string();
    for (scenes, session, named) in [
        (SCENES, newer_session.as_str(), "schema 3"),
        (newer_store.as_str(), SESSION, "schema version 5"),
    ] {
        let home = Home::with(scenes, session);

        let error = home
            .open_as(Access::Update)
            .expect_err("a newer file must be refused");

        let message = format!("{error:#}");
        assert!(message.contains(named), "{message}");
        assert!(message.contains("newer Hypercolor"), "{message}");
        assert_eq!(
            home.names(),
            ["data/scenes.json", "state/runtime-state.json"]
        );
        assert_eq!(read(&home.scenes()), scenes);
        assert_eq!(read(&home.session()), session);
    }
}

/// The session used to be in the data directory, and a copy can be there
/// still.
#[test]
fn a_damaged_copy_in_the_old_place_costs_nothing() {
    const OLD_PLACE: &str = "data/runtime-state.json";
    let newer = json!({"schema_version": 3, "from_the_future": true}).to_string();
    let home = Home::with(SCENES, &newer);
    home.write(OLD_PLACE, "{ not a session");
    let before = home.files();

    let error = home
        .open_as(Access::Update)
        .expect_err("a newer session must be refused");

    assert!(format!("{error:#}").contains("schema 3"), "{error:#}");
    assert_eq!(home.files(), before);

    let home = Home::with(SCENES, SESSION);
    home.write(OLD_PLACE, "{ not a session");
    assert_eq!(
        session_of(&home.open()).active_scene_id(),
        Some(named(&captured(SCENES), "Workday").id)
    );
}

/// A scene that was skipped at load would be gone from the file at the next
/// save.
#[test]
fn a_store_is_loaded_whole_or_not_at_all() {
    let home = Home::with(SCENES, SESSION);
    home.open();
    let good = parse(&read(&home.scenes()));
    let scene = named(&captured(SCENES), "Film Night").id.to_string();
    let zone = good["zones"][0]["id"].as_str().expect("an id").to_owned();
    let broken = |edit: &dyn Fn(&mut Value)| {
        let mut store = good.clone();
        edit(&mut store);
        store.to_string()
    };

    for (what, store) in [
        (
            "a look for a zone that is not there",
            broken(&|store| {
                let looks = store["scenes"][&scene]["looks"]
                    .as_object_mut()
                    .expect("looks");
                let look = looks.remove(&zone).expect("a look");
                looks.insert(Uuid::now_v7().to_string(), look);
            }),
        ),
        (
            "two zones with one name",
            broken(&|store| store["zones"][1]["name"] = store["zones"][0]["name"].clone()),
        ),
        (
            "no primary zone",
            broken(&|store| store["zones"][0]["role"] = json!("custom")),
        ),
        (
            "an output in two zones",
            broken(&|store| {
                let output = store["zones"][0]["layout"]["zones"][0].clone();
                store["zones"][1]["layout"]["zones"]
                    .as_array_mut()
                    .expect("outputs")
                    .push(output);
            }),
        ),
        (
            "a field this release does not know",
            broken(&|store| store["scenes"][&scene]["surprise"] = json!(true)),
        ),
    ] {
        home.write("data/scenes.json", &store);
        let before = home.files();

        home.open_as(Access::Update)
            .expect_err("a partial load must not start");

        assert_eq!(home.files(), before, "{what}");
    }
}
