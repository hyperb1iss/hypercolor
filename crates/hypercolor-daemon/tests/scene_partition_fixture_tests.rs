//! A stored rig whose scenes drifted apart, as a build that gave every scene
//! its own zones wrote it, and the one partition it comes to.

use hypercolor_core::scene::SceneManager;
use hypercolor_core::scene::partition::{AdoptedRig, DropReason, StackedScene, adopt_partition};
use hypercolor_daemon::{runtime_state, scene_store};
use hypercolor_types::device::DeviceId;
use hypercolor_types::scene::{Scene, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneLook};
use tempfile::TempDir;
use uuid::Uuid;

/// `scenes.json` at schema 3: "Workday" divides eight outputs between two
/// zones, "Workday, Evening" is a snapshot of it from before its second zone
/// was renamed and took another output, "Film Night" is locked with one zone
/// and a stored screen, and "First Build" has three zones, one of them
/// empty, under ids and an output id nothing else shares.
///
/// Captured by editing scenes through the scene manager and saving them with
/// `SceneStore`, whose source has not changed since v0.10.0. Frozen: never
/// edit it to make a test pass.
const SCENES: &str = include_str!("fixtures/storage_v0_10_0/scenes.json");

/// `runtime-state.json` at schema 1, from the same run as [`SCENES`] and
/// saved with `runtime_state::save`: "Workday" is active over a Default scene
/// with one zone, which knows five of the outputs, and a stored screen.
/// Frozen: never edit it to make a test pass.
const SESSION: &str = include_str!("fixtures/storage_v0_10_0/runtime-state.json");

struct Stored {
    default: Scene,
    active: Option<SceneId>,
    named: Vec<Scene>,
}

impl Stored {
    fn load() -> Self {
        let tempdir = TempDir::new().expect("tempdir");
        let scenes_path = tempdir.path().join("scenes.json");
        let session_path = tempdir.path().join("runtime-state.json");
        std::fs::write(&scenes_path, SCENES).expect("captured store should write");
        std::fs::write(&session_path, SESSION).expect("captured session should write");

        let store = scene_store::load(&scenes_path).expect("the captured store loads");
        let mut named = store.list().cloned().collect::<Vec<_>>();
        named.sort_by(|left, right| left.name.cmp(&right.name));
        let session = runtime_state::load(&session_path)
            .expect("the captured session loads")
            .expect("the captured session exists");
        let mut default = SceneManager::with_default()
            .get(&SceneId::DEFAULT)
            .cloned()
            .expect("default scene should exist");
        default.zones = session.default_scene_zones;
        Self {
            default,
            active: session
                .active_scene_id
                .map(|id| SceneId(id.parse().expect("active scene id"))),
            named,
        }
    }

    fn adopt(&self) -> AdoptedRig {
        adopt_partition(
            self.default.clone(),
            self.active,
            self.named.clone(),
            screen_id,
        )
    }
}

fn screen_id(device_id: DeviceId) -> ZoneId {
    ZoneId(Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        device_id.as_uuid().as_bytes(),
    ))
}

fn named<'a>(scenes: &'a [Scene], name: &str) -> &'a Scene {
    scenes
        .iter()
        .find(|scene| scene.name == name)
        .expect("a scene by this name")
}

/// Each layer's name, with the outputs it is scoped to.
fn layers(zone: &Zone) -> Vec<String> {
    zone.layers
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

#[test]
fn the_captured_files_load_with_their_content_unchanged() {
    let scenes: serde_json::Value = serde_json::from_str(SCENES).expect("valid JSON");
    let session: serde_json::Value = serde_json::from_str(SESSION).expect("valid JSON");
    assert_eq!(scenes["schema_version"], 3);
    assert_eq!(session["schema_version"], 1);

    let stored = Stored::load();

    assert_eq!(stored.named.len(), 4);
    for scene in &stored.named {
        let expected: Scene =
            serde_json::from_value(scenes["scenes"][scene.id.to_string()].clone())
                .expect("a captured scene decodes on its own");
        assert_eq!(scene, &expected);
    }
    let expected: Vec<Zone> = serde_json::from_value(session["default_scene_zones"].clone())
        .expect("the captured zones decode on their own");
    assert_eq!(stored.default.zones, expected);
}

#[test]
fn no_two_captured_scenes_agree_on_the_partition() {
    let stored = Stored::load();
    let partitions = std::iter::once(&stored.default)
        .chain(&stored.named)
        .map(|scene| {
            scene
                .zones
                .iter()
                .filter(|zone| zone.is_led_zone())
                .map(Zone::record)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    for (index, partition) in partitions.iter().enumerate() {
        assert!(!partitions[index + 1..].contains(partition));
    }
}

#[test]
fn the_captured_rig_comes_to_the_active_scenes_partition() {
    let stored = Stored::load();
    let workday = named(&stored.named, "Workday");
    assert_eq!(stored.active, Some(workday.id));

    let rig = stored.adopt();

    let [desk, lounge] = rig.records.as_slice() else {
        panic!("two zones: {:?}", rig.records);
    };
    assert_eq!((desk.name.as_str(), desk.layout.zones.len()), ("Desk", 5));
    assert_eq!(
        (lounge.name.as_str(), lounge.layout.zones.len()),
        ("Lounge", 3)
    );
    assert_eq!(named(&rig.named_scenes, "Workday"), workday);
    let both = vec![desk.id, lounge.id];
    assert_eq!(
        rig.stack,
        [
            StackedScene {
                scene_id: SceneId::DEFAULT,
                coverage: both.clone(),
            },
            StackedScene {
                scene_id: workday.id,
                coverage: both.clone(),
            },
        ]
    );

    let evening = named(&rig.named_scenes, "Workday, Evening");
    assert_eq!(
        evening.zones.iter().map(|zone| zone.id).collect::<Vec<_>>(),
        both
    );
    assert!(!evening.zones[0].enabled, "the snapshot's desk stays off");
    assert_eq!(evening.zones[1].name, "Lounge");
    assert_eq!(
        evening.zones.iter().map(Zone::look).collect::<Vec<_>>(),
        named(&stored.named, "Workday, Evening")
            .zones
            .iter()
            .map(Zone::look)
            .collect::<Vec<_>>()
    );

    let film = named(&rig.named_scenes, "Film Night");
    assert_eq!(film.zones.len(), 2, "the desk and a screen");
    assert_eq!(film.zones[0].id, desk.id);
    assert_eq!(
        film.unassigned_behavior,
        UnassignedBehavior::Fallback(desk.id)
    );
    assert_eq!(
        film.zones[1].id, rig.default_scene.zones[2].id,
        "a screen has one id in every scene"
    );
    assert_eq!(rig.default_scene.zones[1].look(), ZoneLook::default());
}

#[test]
fn the_captured_rig_loses_only_what_the_report_says() {
    let stored = Stored::load();

    let rig = stored.adopt();

    let first = named(&rig.named_scenes, "First Build");
    assert_eq!(first.zones.len(), 1);
    assert_eq!(first.zones[0].id, rig.records[0].id);
    assert_eq!(
        layers(&first.zones[0]),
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
                zone.scene_name.as_str(),
                zone.zone_name.as_str(),
                zone.members,
                zone.layers,
                zone.layers_kept,
                zone.reason,
            ))
            .collect::<Vec<_>>(),
        [
            (
                "First Build",
                "Instruments",
                1,
                2,
                1,
                DropReason::RecordTaken(rig.records[0].id),
            ),
            ("First Build", "Accents", 0, 1, 0, DropReason::NoRecord),
        ]
    );
    assert!(rig.report.renamed.is_empty());
    assert_eq!(rig.report.missing_active_scene, None);
}

#[test]
fn the_captured_partition_does_not_depend_on_what_was_on_screen() {
    let mut stored = Stored::load();
    let expected = stored.adopt().records;
    let undivided = [
        None,
        Some(SceneId::DEFAULT),
        Some(named(&stored.named, "Film Night").id),
    ];

    for active in undivided {
        stored.active = active;
        assert_eq!(stored.adopt().records, expected, "active: {active:?}");
    }
}
