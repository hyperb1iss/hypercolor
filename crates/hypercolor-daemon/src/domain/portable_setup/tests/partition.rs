//! Setups and the rig's zones: one setup on two machines, a setup from
//! before the rig had zones, and a restore such a release left unfinished.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::scene::screens::screen_zone_id;
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceId, DeviceInfo,
    DeviceOrigin, DeviceTopologyHint, DisplayFrameFormat, SegmentInfo,
};
use hypercolor_types::effect::EffectId;
use hypercolor_types::event::{HypercolorEvent, SceneChangeReason};
use hypercolor_types::layer::{BlendMode, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::portable_setup::{
    PortableDevice, PortableScene, PortableSetupV1, SetupBindings,
};
use hypercolor_types::scene::{
    DisplayFaceTarget, Scene, SceneId, SceneKind, SceneMutationMode, UnassignedBehavior, Zone,
    ZoneId, ZoneRole,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Fixture, SetupIdentity, options};
use crate::app_state::AppState;
use crate::domain::DomainError;
use crate::domain::portable_setup::journal::RestoreJournal;
use crate::domain::portable_setup::{PortableSetupService, PortableSetupSnapshot};
use crate::runtime_state::{self, StoredSession, ZonedSession};

/// A machine with one screen, which goes by `portable` in the shared setup.
struct Machine {
    fixture: Fixture,
    identity: SetupIdentity,
    bindings: SetupBindings,
    screen: DeviceId,
}

impl Machine {
    async fn new(setup_id: Uuid, portable: Uuid) -> Self {
        let fixture = Fixture::new("local");
        let screen = DeviceId::new();
        fixture
            .state
            .device_registry
            .add(DeviceInfo {
                id: screen,
                name: "Pump LCD".into(),
                vendor: "test".into(),
                family: DeviceFamily::new_static("test", "Test"),
                model: None,
                connection_type: ConnectionType::Usb,
                origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
                segments: vec![SegmentInfo {
                    name: "Display".into(),
                    led_count: 0,
                    topology: DeviceTopologyHint::Display {
                        width: 480,
                        height: 480,
                        circular: true,
                        format: DisplayFrameFormat::Jpeg,
                    },
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                }],
                firmware_version: None,
                capabilities: DeviceCapabilities::default(),
            })
            .await;
        Self {
            fixture,
            identity: SetupIdentity {
                setup_id,
                name: "Both machines".into(),
            },
            bindings: SetupBindings {
                devices: HashMap::from([(screen, portable)]),
                outputs: HashMap::new(),
            },
            screen,
        }
    }

    async fn export(&self) -> PortableSetupSnapshot {
        self.fixture
            .service
            .export(self.identity.clone(), &self.bindings)
            .await
            .expect("the setup exports")
    }

    /// Take a setup the way a sync does, and return what the machine exports
    /// afterwards.
    async fn take(&self, incoming: &PortableSetupSnapshot) -> PortableSetupSnapshot {
        let current = self.export().await;
        self.fixture
            .drive(self.fixture.service.restore(
                &incoming.manifest,
                &self.bindings,
                options(current.revision),
            ))
            .await
            .expect("the setup restores");
        self.export().await
    }

    async fn scene(&self, id: SceneId) -> Scene {
        self.fixture
            .state
            .scene_manager
            .snapshot()
            .await
            .get(&id)
            .cloned()
            .expect("the scene")
    }
}

fn face(device_id: DeviceId, name: &str) -> Zone {
    let mut zone = hypercolor_core::scene::default_primary_zone(
        hypercolor_core::scene::screens::screen_face_layout(device_id, name, 480, 480),
    );
    zone.id = ZoneId::new();
    zone.name = name.into();
    zone.role = ZoneRole::Display;
    zone.layers = vec![SceneLayer {
        source: LayerSource::ColorFill {
            rgba: [0.0, 1.0, 1.0, 1.0],
        },
        ..SceneLayer::from_effect(
            SceneLayerId::new(),
            EffectId::new(Uuid::nil()),
            HashMap::new(),
            HashMap::new(),
            None,
        )
    }];
    zone.display_target = Some(DisplayFaceTarget {
        device_id,
        blend_mode: BlendMode::Alpha,
        opacity: 1.0,
    });
    zone
}

/// A locked scene over the rig's zone with a face of its own for the screen,
/// on screen, over a Default scene that stores another.
async fn author(machine: &Machine) -> SceneId {
    let scenes = &machine.fixture.state.scene_manager;
    let mut mutation = scenes.begin_mutation().await;
    let mut default = mutation
        .scenes()
        .get(&SceneId::DEFAULT)
        .cloned()
        .expect("the Default scene");
    let mut film = hypercolor_core::scene::make_scene("Film");
    film.zones = default.zones.clone();
    film.zones[0].brightness = 0.5;
    film.zones.push(face(machine.screen, "Film face"));
    film.unassigned_behavior = UnassignedBehavior::Fallback(film.zones.last().expect("a face").id);
    film.mutation_mode = SceneMutationMode::Snapshot;
    let film_id = film.id;
    default.zones.push(face(machine.screen, "Default face"));
    mutation
        .update_scene(default)
        .expect("the Default scene takes a face");
    mutation.create_scene(film).expect("the scene is valid");
    mutation
        .activate(film_id, None, SceneChangeReason::UserActivate)
        .expect("the scene activates");
    scenes.commit_mutation(mutation).await.expect("commits");
    film_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setup_with_stored_screens_settles_between_two_machines() {
    let (setup_id, portable) = (Uuid::now_v7(), Uuid::now_v7());
    let first = Machine::new(setup_id, portable).await;
    let second = Machine::new(setup_id, portable).await;
    assert_ne!(first.screen, second.screen);
    let film = author(&first).await;
    let sent = first.export().await;

    let received = second.take(&sent).await;

    assert_eq!(
        received.manifest, sent.manifest,
        "both machines write the same document"
    );
    for (machine, what) in [(&first, "first"), (&second, "second")] {
        for id in [SceneId::DEFAULT, film] {
            let scene = machine.scene(id).await;
            let screens = scene
                .zones
                .iter()
                .filter(|zone| !zone.is_led_zone())
                .map(|zone| zone.id)
                .collect::<Vec<_>>();
            assert_eq!(
                screens,
                [screen_zone_id(machine.screen)],
                "{what}: at home the zone goes by the local device"
            );
        }
        assert_eq!(
            machine.scene(film).await.unassigned_behavior,
            UnassignedBehavior::Fallback(screen_zone_id(machine.screen)),
            "{what}"
        );
    }

    // The document goes round with nothing left to change on either side.
    let mut events = first.fixture.state.event_bus.subscribe_all();
    for machine in [&first, &second, &first, &second] {
        assert_eq!(machine.take(&received).await.manifest, sent.manifest);
    }
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event.event, HypercolorEvent::SceneLibraryChanged { .. }),
            "nothing changed: {:?}",
            event.event
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn taking_a_setup_that_changes_nothing_leaves_the_stack_alone() {
    let machine = Machine::new(Uuid::now_v7(), Uuid::now_v7()).await;
    let film = author(&machine).await;
    let scenes = &machine.fixture.state.scene_manager;
    let mut mutation = scenes.begin_mutation().await;
    mutation
        .create_zone(film, "Theater".to_owned(), None, (320, 200))
        .expect("a second zone");
    let mut beneath = hypercolor_core::scene::make_scene("Beneath");
    beneath.zones = mutation
        .scenes()
        .zone_records()
        .iter()
        .map(|zone| zone.with_look(hypercolor_types::scene::ZoneLook::default()))
        .collect();
    let beneath_id = beneath.id;
    mutation.create_scene(beneath).expect("the scene is valid");
    for id in [beneath_id, film] {
        mutation
            .activate(id, None, SceneChangeReason::UserActivate)
            .expect("the scene activates");
    }
    // In one zone the scene beneath comes back to the front, and is beneath
    // still in the others.
    let front = mutation.scenes().zone_records()[0].id;
    mutation
        .activate_zones(beneath_id, &[front], None, SceneChangeReason::UserActivate)
        .expect("one zone activates");
    scenes.commit_mutation(mutation).await.expect("commits");
    let stack = || async { scenes.snapshot().await.priority_stack().entries().to_vec() };
    let before = stack().await;
    assert_eq!(before.len(), 4);

    let setup = machine.export().await;
    machine.take(&setup).await;

    assert_eq!(stack().await, before);
}

/// Scenes as v0.10.0 stored them, each with its own zones, as a setup.
/// Frozen: never edit it to make a test pass.
const OLD_SCENES: &str = include_str!("../../../../tests/fixtures/storage_v0_10_0/scenes.json");
const OLD_SESSION: &str =
    include_str!("../../../../tests/fixtures/storage_v0_10_0/runtime-state.json");

/// The captured rig as the setup document v0.10.0 exported for it: scenes
/// whole, every id as it was.
fn old_setup(base: &PortableSetupSnapshot) -> PortableSetupV1 {
    let store: Value = serde_json::from_str(OLD_SCENES).expect("valid JSON");
    let mut scenes: BTreeMap<Uuid, Scene> =
        serde_json::from_value(store["scenes"].clone()).expect("captured scenes");
    let session: ZonedSession = {
        let mut session: Value = serde_json::from_str(OLD_SESSION).expect("valid JSON");
        session
            .as_object_mut()
            .expect("an object")
            .remove("schema_version");
        serde_json::from_value(session).expect("captured session")
    };
    let mut default = hypercolor_core::scene::SceneManager::with_default()
        .get(&SceneId::DEFAULT)
        .cloned()
        .expect("a Default scene");
    default.zones = session.default_scene_zones;
    scenes.insert(SceneId::DEFAULT.0, default);

    for zone in scenes.values_mut().flat_map(|scene| &mut scene.zones) {
        // The components are catalogued apart from the scenes.
        for output in &mut zone.layout.zones {
            output.attachment = None;
        }
    }

    let mut setup = base.manifest.clone();
    let mut bindings = SetupBindings::default();
    let describe = |name: &str, setup: &mut PortableSetupV1| {
        let id = Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes());
        setup.devices.insert(
            id,
            PortableDevice {
                name: name.into(),
                portable_key: None,
                driver_id: "test".into(),
                vendor_id: None,
                product_id: None,
                model: None,
                led_count: 16,
                binding_hint: None,
            },
        );
        id
    };
    for zone in scenes.values().flat_map(|scene| &scene.zones) {
        for output in &zone.layout.zones {
            let id = describe(&output.device_id, &mut setup);
            bindings.outputs.insert(output.device_id.clone(), id);
        }
        if let Some(target) = &zone.display_target {
            let id = describe(&target.device_id.to_string(), &mut setup);
            bindings.devices.insert(target.device_id, id);
        }
    }
    setup.scenes = scenes
        .iter()
        .map(|(id, scene)| {
            let mut portable = PortableScene::project(scene, &bindings).expect("bound");
            for (portable, zone) in portable.zones.iter_mut().zip(&scene.zones) {
                portable.id = zone.id;
            }
            portable.unassigned_behavior = scene.unassigned_behavior.clone();
            (*id, portable)
        })
        .collect();
    setup.selection.active_scene_id = session
        .active_scene_id
        .map(|id| SceneId(id.parse().expect("an id")));
    setup
}

fn named<'a>(manager: &'a hypercolor_core::scene::SceneManager, name: &str) -> &'a Scene {
    manager
        .list()
        .into_iter()
        .find(|scene| scene.name == name)
        .expect("a scene by this name")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setup_from_before_the_rig_had_zones_brings_its_partition() {
    let fixture = Fixture::new("local");
    let empty = fixture.empty(Uuid::now_v7()).await;
    // A scene only this machine has, on the zone it has now.
    let local = {
        let mut mutation = fixture.state.scene_manager.begin_mutation().await;
        let mut scene = hypercolor_core::scene::make_scene("Only here");
        scene.zones = mutation
            .scenes()
            .get(&SceneId::DEFAULT)
            .expect("the Default scene")
            .zones
            .clone();
        scene.zones[0].brightness = 0.25;
        mutation.create_scene(scene).expect("the scene is valid");
        fixture
            .state
            .scene_manager
            .commit_mutation(mutation)
            .await
            .expect("commits");
        fixture.empty(empty.manifest.setup_id).await
    };
    let setup = old_setup(&empty);

    let report = fixture
        .drive(
            fixture
                .service
                .restore(&setup, &SetupBindings::default(), options(local.revision)),
        )
        .await
        .expect("an old setup restores");

    let manager = fixture.state.scene_manager.snapshot().await;
    assert_eq!(
        manager
            .zone_records()
            .iter()
            .map(|zone| (zone.name.as_str(), zone.layout.zones.len()))
            .collect::<Vec<_>>(),
        [("Desk", 5), ("Lounge", 3)]
    );
    assert_eq!(named(&manager, "Workday").zones.len(), 2);
    assert_eq!(named(&manager, "First Build").zones.len(), 1);
    assert_eq!(
        manager.active_scene_id(),
        Some(&named(&manager, "Workday").id)
    );
    let only_here = named(&manager, "Only here");
    assert_eq!(only_here.zones[0].name, "Desk");
    assert!((only_here.zones[0].brightness - 0.25).abs() < f32::EPSILON);
    drop(manager);

    let exported = fixture.empty(empty.manifest.setup_id).await;
    assert_eq!(
        exported.manifest.scenes, report.applied.manifest.scenes,
        "what was applied is what the machine has"
    );
    let again = fixture
        .drive(fixture.service.restore(
            &setup,
            &SetupBindings::default(),
            options(exported.revision),
        ))
        .await
        .expect("the same setup restores again");
    assert_eq!(again.applied.manifest.scenes, exported.manifest.scenes);
}

/// A scene with no LED zone took the whole rig and left it dark.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blackout_in_an_old_setup_still_leaves_the_rig_dark() {
    let (setup_id, portable) = (Uuid::now_v7(), Uuid::now_v7());
    for screens in 0..2 {
        let machine = Machine::new(setup_id, portable).await;
        let base = machine.export().await;
        let mut setup = old_setup(&base);
        let mut blackout = setup.scenes[&SceneId::DEFAULT.0].clone();
        blackout.kind = SceneKind::Named;
        blackout.name = "Blackout".into();
        blackout
            .zones
            .retain(|zone| zone.display_target.is_some() && screens > 0);
        assert_eq!(blackout.zones.len(), screens);
        for zone in &mut blackout.zones {
            zone.display_target.as_mut().expect("a screen").device = portable;
        }
        let blackout_id = SceneId::new();
        setup.scenes.insert(blackout_id.0, blackout);
        setup.selection.active_scene_id = Some(blackout_id);

        machine
            .fixture
            .drive(machine.fixture.service.restore(
                &setup,
                &machine.bindings,
                options(base.revision),
            ))
            .await
            .expect("an old setup restores");

        let manager = machine.fixture.state.scene_manager.snapshot().await;
        assert_eq!(manager.active_scene_id(), Some(&blackout_id));
        assert_eq!(manager.zone_records().len(), 2);
        let scene = manager.get(&blackout_id).expect("the scene");
        assert_eq!(scene.zones.len(), 2 + screens);
        for record in manager.zone_records() {
            assert_eq!(manager.zone_owner(record.id), Some(blackout_id));
            let look = scene.zones.iter().find(|zone| zone.id == record.id);
            assert!(look.expect("a look").layers.is_empty());
        }
    }
}

/// A scene of this release can have a look for a screen and for no zone.
async fn author_screen_scene(machine: &Machine) -> SceneId {
    let scenes = &machine.fixture.state.scene_manager;
    let mut mutation = scenes.begin_mutation().await;
    let mut scene = hypercolor_core::scene::make_scene("Screen only");
    scene.zones = vec![face(machine.screen, "Screen face")];
    let id = scene.id;
    mutation.create_scene(scene).expect("the scene is valid");
    mutation
        .activate(id, None, SceneChangeReason::UserActivate)
        .expect("the scene activates");
    scenes.commit_mutation(mutation).await.expect("commits");
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scene_for_a_screen_alone_is_not_taken_for_a_blackout() {
    let (setup_id, portable) = (Uuid::now_v7(), Uuid::now_v7());
    let first = Machine::new(setup_id, portable).await;
    let second = Machine::new(setup_id, portable).await;
    let id = author_screen_scene(&first).await;
    let sent = first.export().await;

    let received = second.take(&sent).await;

    assert_eq!(received.manifest, sent.manifest);
    assert_eq!(second.scene(id).await.zones.len(), 1);
    let manager = second.fixture.state.scene_manager.snapshot().await;
    assert_eq!(manager.active_scene_id(), Some(&id));
    let primary = manager.zone_records()[0].id;
    assert_eq!(manager.zone_owner(primary), Some(SceneId::DEFAULT));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setup_whose_active_scene_needs_a_missing_screen_restores_the_rest() {
    let (setup_id, portable) = (Uuid::now_v7(), Uuid::now_v7());
    let source = Machine::new(setup_id, portable).await;
    author(&source).await;
    let id = author_screen_scene(&source).await;
    let sent = source.export().await;
    assert_eq!(sent.manifest.selection.active_scene_id, Some(id));
    let target = Fixture::new("local");
    let identity = SetupIdentity {
        setup_id,
        name: sent.manifest.name.clone(),
    };
    let before = target
        .service
        .export(identity.clone(), &SetupBindings::default())
        .await
        .expect("the setup exports");

    let report = target
        .drive(target.service.restore(
            &sent.manifest,
            &SetupBindings::default(),
            options(before.revision),
        ))
        .await
        .expect("a missing screen does not stop a restore");

    assert_eq!(report.unresolved_bindings, [portable]);
    assert_eq!(
        report.applied.manifest.selection.active_scene_id,
        Some(SceneId::DEFAULT),
        "the report says what is on"
    );
    let manager = target.state.scene_manager.snapshot().await;
    assert_eq!(manager.active_scene_id(), Some(&SceneId::DEFAULT));
    assert!(manager.get(&id).is_some(), "the scene waits for its screen");
    assert_eq!(named(&manager, "Film").zones.len(), 1);
    drop(manager);
    let exported = target
        .service
        .export(identity, &SetupBindings::default())
        .await
        .expect("the setup exports");
    assert_eq!(
        exported.manifest.scenes, sent.manifest.scenes,
        "and is in the next backup, screen included"
    );
}

/// A setup restore that v0.10.0 began and did not finish: its journal and
/// its files, with the scenes replaced or not.
struct Unfinished {
    fixture: Fixture,
    setup_id: Uuid,
    store: String,
}

impl Unfinished {
    async fn new(scenes_were_written: bool) -> Self {
        let fixture = Fixture::new("local");
        let empty = fixture.empty(Uuid::now_v7()).await;
        let setup_id = empty.manifest.setup_id;
        // A scene both setups have, which the restore brightens. Its zone has
        // the Default scene's outputs under an id of its own, so the rig does
        // not take the zone as it is.
        let mut candidate = old_setup(&empty);
        let mut reading = candidate.scenes[&SceneId::DEFAULT.0].clone();
        reading.kind = SceneKind::Named;
        reading.name = "Reading".into();
        reading.zones.retain(|zone| zone.display_target.is_none());
        reading.zones[0].id = ZoneId::new();
        reading.zones[0].brightness = 0.125;
        let reading_id = Uuid::now_v7();
        let mut before = candidate.clone();
        before
            .scenes
            .retain(|_, scene| scene.kind != SceneKind::Named);
        before.scenes.insert(reading_id, reading.clone());
        reading.zones[0].brightness = 0.875;
        candidate.scenes.insert(reading_id, reading);
        before.selection.active_scene_id = Some(SceneId::DEFAULT);

        // The files, with every device as a machine that knows none of them
        // has it.
        let local = |setup: &PortableSetupV1| {
            setup
                .scenes
                .iter()
                .map(|(id, scene)| {
                    let scene =
                        scene.materialize(SceneId(*id), &SetupBindings::default(), (640, 480));
                    (*id, scene)
                })
                .collect::<BTreeMap<_, _>>()
        };
        let mut on_disk = local(if scenes_were_written {
            &candidate
        } else {
            &before
        });
        on_disk.remove(&SceneId::DEFAULT.0);
        let store = json!({ "schema_version": 3, "scenes": on_disk });
        let session = |setup: &PortableSetupV1| {
            json!({
                "schema_version": 1,
                "active_scene_id": setup.selection.active_scene_id,
                "default_scene_zones": local(setup)[&SceneId::DEFAULT.0].zones,
                "active_layout_id": null,
                "manual_paused": false,
            })
        };
        let mut desired = session(&candidate);
        desired
            .as_object_mut()
            .expect("an object")
            .remove("schema_version");

        let unfinished = Self {
            fixture,
            setup_id,
            store: store.to_string(),
        };
        std::fs::write(unfinished.scenes(), &unfinished.store).expect("scenes write");
        std::fs::write(unfinished.session(), session(&before).to_string()).expect("session writes");
        let Some(session @ StoredSession::Zoned(_)) =
            runtime_state::read(&unfinished.session()).expect("session reads")
        else {
            panic!("an old session");
        };
        let journal = json!({
            "phase": "pending",
            "schema_version": 1,
            "before": before,
            "candidate": candidate,
            "requested_revision": "requested",
            "bindings": SetupBindings::default(),
            "options": options("expected".into()),
            "runtime": { "before": session, "candidate": desired },
            "ancillary": null,
        });
        let state_dir = &unfinished.fixture.state.state_dir;
        std::fs::create_dir_all(state_dir.join("portable-setups")).expect("journal directory");
        std::fs::write(
            state_dir.join(format!("portable-setups/{setup_id}.transaction.json")),
            journal.to_string(),
        )
        .expect("journal writes");
        assert!(
            super::super::pending_restore_exists(state_dir).expect("the journal decodes"),
            "startup sees that a restore owns the files"
        );
        unfinished
    }

    fn scenes(&self) -> PathBuf {
        self.fixture.state.data_dir.join("scenes.json")
    }

    fn session(&self) -> PathBuf {
        self.fixture.state.state_dir.join("runtime-state.json")
    }

    /// A daemon on the files as they are now.
    fn start(&self) -> (Arc<AppState>, PortableSetupService) {
        let state = Arc::new(
            crate::app_state::AppStateBuilder::new(self.fixture.state.data_dir.clone())
                .with_state_dir(self.fixture.state.state_dir.clone())
                .with_config_manager(Arc::clone(&self.fixture.config))
                .build(),
        );
        let service = PortableSetupService::new(Arc::clone(&state)).expect("service");
        (state, service)
    }

    async fn assert_finished(&self, state: &AppState, service: &PortableSetupService) {
        let manager = state.scene_manager.snapshot().await;
        assert_eq!(manager.scene_count(), 6);
        assert_eq!(manager.zone_records().len(), 2);
        assert_eq!(
            manager.active_scene_id(),
            Some(&named(&manager, "Workday").id)
        );
        assert!(
            named(&manager, "Reading").zones[0].brightness > 0.5,
            "the scene both setups have is the restored one"
        );
        assert!(matches!(
            service
                .read_journal(self.setup_id)
                .expect("the journal reads"),
            Some(RestoreJournal::Committed {
                finalized: true,
                ..
            })
        ));
        let store = crate::scene_store::load(&self.scenes()).expect("store loads");
        assert_eq!(store.zones(), Some(manager.zone_records()));
        let saved = runtime_state::load(&self.session())
            .expect("the session is this release's")
            .expect("a session");
        assert_eq!(saved.active_scene_id(), manager.active_scene_id().copied());
        let copy = self
            .fixture
            .state
            .data_dir
            .join("scenes.json.pre-durable-zones.bak");
        assert_eq!(
            std::fs::read_to_string(copy).expect("a copy of the old store"),
            self.store
        );
    }
}

/// Recover as startup does, with the renderer's part of it.
async fn recover(state: &AppState, service: &PortableSetupService) -> Result<(), DomainError> {
    let recovery = async {
        let future = service.recover();
        tokio::pin!(future);
        loop {
            tokio::select! {
                result = &mut future => break result,
                () = tokio::task::yield_now() => {
                    state
                        .layout_publication_test_executor()
                        .execute_next_layout_publication()
                        .await
                        .expect("the layout publishes");
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), recovery)
        .await
        .expect("recovery ends")
}

/// The next start after the crash is this release's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_an_older_release_left_unfinished_is_finished() {
    for scenes_were_written in [false, true] {
        let unfinished = Unfinished::new(scenes_were_written).await;
        let (state, service) = unfinished.start();

        recover(&state, &service).await.expect("recovery succeeds");

        unfinished.assert_finished(&state, &service).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_while_finishing_an_older_releases_restore_is_recovered_too() {
    for scenes_were_written in [false, true] {
        let unfinished = Unfinished::new(scenes_were_written).await;
        for stuck in [unfinished.scenes(), unfinished.session()] {
            // The daemon dies with the journal rewritten and this file not.
            let as_it_was = std::fs::read(&stuck).expect("the file reads");
            let (state, service) = unfinished.start();
            let writer = crate::persistence::AtomicFileWriter::new(&stuck).expect("a writer");
            writer.set_injected_commit_failures(usize::MAX);
            let recovery = {
                let service = service.clone();
                tokio::spawn(async move { service.recover().await })
            };
            tokio::time::timeout(Duration::from_secs(15), async {
                while writer.pending_failure().is_none() {
                    assert!(!recovery.is_finished(), "recovery stopped before the write");
                    state
                        .layout_publication_test_executor()
                        .execute_next_layout_publication()
                        .await
                        .expect("the layout publishes");
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("recovery never wrote {}", stuck.display()));
            state.layout_publication_test_executor().close_renderer();
            service
                .shutdown_when_writers_closed()
                .await
                .expect("the daemon stops");
            recovery
                .await
                .expect("recovery returns")
                .expect_err("recovery is left for the next start");
            writer.set_injected_commit_failures(0);
            writer
                .flush(Duration::from_secs(3))
                .expect("the writer is free");
            std::fs::write(&stuck, as_it_was).expect("the file goes back");
            writer.forget_durable_bytes();
        }

        let (state, service) = unfinished.start();
        recover(&state, &service).await.expect("recovery succeeds");

        unfinished.assert_finished(&state, &service).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scenes_changed_since_an_older_releases_crash_are_not_replaced() {
    let unfinished = Unfinished::new(false).await;
    let changed = unfinished.store.replace("Reading", "Changed since");
    assert_ne!(changed, unfinished.store);
    std::fs::write(unfinished.scenes(), &changed).expect("scenes write");
    let (state, service) = unfinished.start();

    let error = recover(&state, &service)
        .await
        .expect_err("somebody's edit is in the way");

    assert!(matches!(&error, DomainError::Conflict { .. }), "{error:?}");
    assert_eq!(
        std::fs::read_to_string(unfinished.scenes()).expect("scenes read"),
        changed
    );
}
