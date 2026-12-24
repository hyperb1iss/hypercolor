//! Durable zones: one partition for the whole rig, scenes that may speak for
//! part of it, and a stack that decides zone by zone which scene shows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hypercolor_core::scene::screens::{
    ScreenSurface, ScreenSurfaces, screen_zone_id, stored_display_zone,
};
use hypercolor_core::scene::{
    LayerMutationError, OutputMove, OutputPlacement, OwnerChange, SceneManager, StackEntry,
    TransitionPlan, TransitionScope, ZoneMetaPatch, ZoneMutationError, make_scene,
};
use hypercolor_core::spatial::DISPLAY_ZONE_NAME;
use hypercolor_types::api::scene::{LayerMove, LayerSlot};
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::identity::LayoutId;
use hypercolor_types::layer::{LayerScope, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{
    DisplayFaceTarget, Scene, SceneId, SceneMutationMode, ScenePriority, UnassignedBehavior, Zone,
    ZoneId, ZoneLook, ZoneRecord, ZoneRole,
};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use uuid::Uuid;

const KEYS: &str = "keyboard-keys";
const LOGO: &str = "keyboard-logo";
const STRIP: &str = "hub-strip";
const TV: &str = "wled-tv";
const SHELF: &str = "wled-shelf";
const PUMP: &str = "pump-screen";
/// A panel of another device, for layers two screens share.
const FAN: &str = "fan-screen";
/// A second output a layout can hold for the pump's panel.
const PUMP_AGAIN: &str = "pump-screen-again";
const OUTPUTS: [&str; 6] = [KEYS, LOGO, STRIP, TV, SHELF, PUMP];
const CANVAS: (u32, u32) = (320, 200);

// ── Fixture ──────────────────────────────────────────────────────────────

fn output(id: &str) -> Output {
    let (device, segment) = match id {
        KEYS => ("usb:keyboard", "Keys"),
        LOGO => ("usb:keyboard", "Logo"),
        PUMP | PUMP_AGAIN => ("usb:pump", DISPLAY_ZONE_NAME),
        FAN => ("usb:fan", DISPLAY_ZONE_NAME),
        STRIP => ("usb:hub", "Channel 1"),
        _ => (id, "Strip"),
    };
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: device.to_owned(),
        zone_name: Some(segment.to_owned()),
        position: NormalizedPosition::new(0.4, 0.6),
        size: NormalizedPosition::new(0.2, 0.1),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Strip {
            count: 8,
            direction: StripDirection::LeftToRight,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        attachment: None,
        brightness: None,
    }
}

fn layout(outputs: &[&str]) -> SpatialLayout {
    SpatialLayout {
        id: "rig".to_owned(),
        name: "Rig".to_owned(),
        description: None,
        canvas_width: CANVAS.0,
        canvas_height: CANVAS.1,
        zones: outputs.iter().map(|id| output(id)).collect(),
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn record(name: &str, role: ZoneRole, outputs: &[&str]) -> ZoneRecord {
    ZoneRecord {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: name.to_owned(),
        description: None,
        color: None,
        role,
        layout: layout(outputs),
    }
}

fn effect(name: &str) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "test".to_owned(),
        version: "0.1.0".to_owned(),
        description: name.to_owned(),
        category: EffectCategory::Ambient,
        tags: Vec::new(),
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Native {
            path: format!("builtin/{name}").into(),
        },
        license: None,
    }
}

fn layer(scope: &[&str]) -> SceneLayer {
    let mut layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        EffectId::new(Uuid::now_v7()),
        HashMap::new(),
        HashMap::new(),
        None,
    );
    layer.scope = (!scope.is_empty()).then(|| scoped_to(scope));
    layer
}

fn scoped_to(outputs: &[&str]) -> LayerScope {
    LayerScope {
        outputs: outputs.iter().map(|id| (*id).to_owned()).collect(),
    }
    .normalized()
}

fn look(layers: Vec<SceneLayer>) -> ZoneLook {
    ZoneLook {
        layers,
        ..ZoneLook::default()
    }
}

/// A desk that is the primary zone and a theater, under two saved scenes:
/// Studio Session speaks for both zones and Movie Night for the theater.
struct Rig {
    manager: SceneManager,
    desk: ZoneId,
    theater: ZoneId,
    studio: SceneId,
    movie: SceneId,
    pump: DeviceId,
}

fn rig() -> Rig {
    let desk = record("Desk", ZoneRole::Primary, &[KEYS, LOGO, STRIP, PUMP]);
    let theater = record("Theater", ZoneRole::Custom, &[TV, SHELF]);
    let mut manager = SceneManager::with_default();
    manager
        .restore_partition(vec![desk.clone(), theater.clone()])
        .expect("the partition is valid");

    let mut studio = make_scene("Studio Session");
    studio.zones = vec![
        desk.with_look(look(vec![layer(&[])])),
        theater.with_look(look(vec![layer(&[])])),
    ];
    let mut movie = make_scene("Movie Night");
    movie.zones = vec![theater.with_look(look(vec![layer(&[])]))];

    let pump = DeviceId::new();
    let rig = Rig {
        desk: desk.id,
        theater: theater.id,
        studio: studio.id,
        movie: movie.id,
        pump,
        manager: {
            manager.create(studio).expect("studio");
            manager.create(movie).expect("movie");
            manager
        },
    };
    check(&rig.manager);
    rig
}

impl Rig {
    /// The rig with Studio Session on and Movie Night over it.
    fn watching() -> Self {
        let mut rig = rig();
        rig.activate(rig.studio);
        rig.activate(rig.movie);
        rig
    }

    fn activate(&mut self, id: SceneId) -> OwnerChange {
        let change = self.manager.activate(&id, None).expect("activate");
        check(&self.manager);
        change
    }

    fn know_the_pump(&mut self) {
        self.manager.set_screen_surfaces(pump_surfaces(self.pump));
        check(&self.manager);
    }

    fn lock(&mut self, id: SceneId) {
        let mut scene = self.stored(id).clone();
        scene.mutation_mode = SceneMutationMode::Snapshot;
        self.manager.update(scene).expect("lock");
        check(&self.manager);
    }

    fn stored(&self, id: SceneId) -> &Scene {
        self.manager.get(&id).expect("stored scene")
    }

    fn stored_zone(&self, id: SceneId, zone_id: ZoneId) -> &Zone {
        zone(self.stored(id), zone_id).expect("the scene covers the zone")
    }

    fn live_zone(&self, zone_id: ZoneId) -> &Zone {
        zone(self.manager.active_scene().expect("live scene"), zone_id).expect("live zone")
    }

    fn add_layer(&mut self, scene_id: SceneId, zone_id: ZoneId, scope: &[&str]) -> SceneLayerId {
        let layer = layer(scope);
        let id = layer.id;
        self.manager
            .insert_zone_layer(scene_id, zone_id, layer, None, None)
            .expect("layer");
        check(&self.manager);
        id
    }

    fn assign(&mut self, zone_id: ZoneId, outputs: &[&str]) -> Vec<LayerMove> {
        let active = *self.manager.active_scene_id().expect("active");
        let moves = self
            .manager
            .assign_outputs_to_zone(
                &active,
                zone_id,
                outputs.iter().map(|id| output(id)).collect(),
                OutputPlacement::Preserve,
            )
            .expect("assign");
        check(&self.manager);
        moves
    }

    fn resolved(&self, zone_id: ZoneId) -> Zone {
        self.manager
            .resolved_zones()
            .iter()
            .find(|zone| zone.id == zone_id)
            .expect("resolved zone")
            .clone()
    }
}

fn pump_surfaces(pump: DeviceId) -> ScreenSurfaces {
    ScreenSurfaces::from([(
        "usb:pump".to_owned(),
        ScreenSurface {
            device_id: pump,
            connected: true,
            name: "Pump".to_owned(),
            width: 480,
            height: 480,
        },
    )])
}

fn zone(scene: &Scene, zone_id: ZoneId) -> Option<&Zone> {
    scene.zones.iter().find(|zone| zone.id == zone_id)
}

fn layer_ids(zone: &Zone) -> Vec<SceneLayerId> {
    zone.layers.iter().map(|layer| layer.id).collect()
}

fn members(layout: &SpatialLayout) -> Vec<&str> {
    layout
        .zones
        .iter()
        .map(|output| output.id.as_str())
        .collect()
}

fn covered(scene: &Scene) -> BTreeSet<ZoneId> {
    scene
        .zones
        .iter()
        .filter(|zone| zone.is_led_zone())
        .map(|zone| zone.id)
        .collect()
}

// ── What is always true ──────────────────────────────────────────────────

/// Assert everything that holds between the rig, the scenes, the stack, and
/// the live scene, whatever was done to them.
fn check(manager: &SceneManager) {
    let rig = manager.zone_records();
    check_partition(rig);
    for scene in manager.list() {
        check_scene(rig, scene);
    }
    check_stack(manager);
    check_live(manager);
}

fn check_partition(rig: &[ZoneRecord]) {
    let primaries = rig
        .iter()
        .filter(|record| record.role == ZoneRole::Primary)
        .count();
    assert_eq!(primaries, usize::from(!rig.is_empty()), "one primary zone");
    let mut held = HashSet::new();
    let mut names = HashSet::new();
    for record in rig {
        assert_ne!(record.role, ZoneRole::Display, "records are LED zones");
        assert!(
            names.insert(record.name.trim().to_lowercase()),
            "two zones are called '{}'",
            record.name
        );
        for output in &record.layout.zones {
            assert!(
                held.insert(&output.id),
                "output {} is in two zones",
                output.id
            );
        }
    }
}

fn check_scene(rig: &[ZoneRecord], scene: &Scene) {
    assert_eq!(scene.validate(), Ok(()), "'{}' is valid", scene.name);
    let leds = scene.zones.iter().take_while(|zone| zone.is_led_zone());
    let covered = covered(scene);
    assert_eq!(
        leds.map(Zone::record).collect::<Vec<_>>(),
        rig.iter()
            .filter(|record| covered.contains(&record.id))
            .cloned()
            .collect::<Vec<_>>(),
        "'{}' repeats the rig's records in the rig's order, then its screens",
        scene.name
    );
    if scene.id.is_default() {
        assert_eq!(covered.len(), rig.len(), "the Default covers every zone");
    }
    for zone in scene.zones.iter().filter(|zone| !zone.is_led_zone()) {
        let target = zone.display_target.as_ref().expect("a display target");
        assert_eq!(zone.id, screen_zone_id(target.device_id));
    }
}

fn check_stack(manager: &SceneManager) {
    let entries = manager.priority_stack().entries();
    let mut claimed = HashSet::new();
    let mut dialed = HashSet::new();
    let mut screens = HashSet::new();
    for entry in entries {
        for zone_id in &entry.coverage {
            assert!(
                claimed.insert((entry.scene_id, *zone_id)),
                "a zone is in one entry of a scene"
            );
        }
        for zone_id in entry.dials.keys() {
            assert!(
                dialed.insert((entry.scene_id, *zone_id)),
                "a scene has one set of dials for a zone"
            );
        }
        assert!(
            !entry.screens || screens.insert(entry.scene_id),
            "one entry of a scene brings its screens"
        );
    }
    for pair in entries.windows(2) {
        assert!(
            (pair[0].scene_id, pair[0].priority) != (pair[1].scene_id, pair[1].priority),
            "two entries with nothing between them are one"
        );
    }
    let (bottom, above) = entries.split_last().expect("the Default never leaves");
    assert!(bottom.scene_id.is_default(), "the Default is at the bottom");
    assert_eq!(bottom.coverage.len(), manager.zone_records().len());
    for pair in above.windows(2) {
        assert!(pair[0].priority >= pair[1].priority, "highest first");
    }
    for entry in above {
        assert!(!entry.scene_id.is_default(), "the Default is on once");
        let scene = manager.get(&entry.scene_id).expect("a stored scene");
        assert!(
            entry.coverage.is_subset(&covered(scene)),
            "'{}' claims a zone it has no look for",
            scene.name
        );
        assert!(
            !entry.coverage.is_empty()
                || (entry.screens && scene.zones.iter().any(|zone| !zone.is_led_zone())),
            "'{}' is in the stack with nothing to show",
            scene.name
        );
        assert!(
            entry.dials.is_empty() || scene.blocks_runtime_mutation(),
            "'{}' is not locked, so its looks say it all",
            scene.name
        );
        for zone_id in entry.dials.keys() {
            assert!(
                entry.coverage.contains(zone_id)
                    || zone(scene, *zone_id).is_some_and(|zone| !zone.is_led_zone()),
                "'{}' has a dial for a zone it does not show",
                scene.name
            );
        }
    }
}

fn check_live(manager: &SceneManager) {
    let live = manager.active_scene().expect("a live scene");
    let entries = manager.priority_stack().entries();
    let top = manager.get(&entries[0].scene_id).expect("the active scene");
    assert_eq!(manager.active_scene_id(), Some(&live.id));
    assert_eq!((live.id, &live.name), (top.id, &top.name));
    check_scene_covers_the_rig(manager.zone_records(), live);
    for record in manager.zone_records() {
        let owner = entries
            .iter()
            .find(|entry| entry.coverage.contains(&record.id))
            .map(|entry| entry.scene_id);
        assert_eq!(manager.zone_owner(record.id), owner);
        let entry = entries
            .iter()
            .find(|entry| entry.coverage.contains(&record.id))
            .expect("every zone has an owner");
        let mut shown = manager
            .get(&entry.scene_id)
            .and_then(|scene| zone(scene, record.id))
            .expect("the owner has a look")
            .clone();
        if let Some(dials) = entry.dials.get(&record.id) {
            shown.brightness = dials.brightness.unwrap_or(shown.brightness);
            shown.enabled = dials.enabled.unwrap_or(shown.enabled);
        }
        assert_eq!(
            zone(live, record.id),
            Some(&shown),
            "'{}' shows its owner's look under its owner's dials",
            record.name
        );
    }
    if entries[0].coverage.len() == manager.zone_records().len() && entries[0].dials.is_empty() {
        assert_eq!(live, top, "a scene that owns the rig is the live scene");
    }
    let resolved = manager.resolved_zones();
    assert_eq!(
        resolved
            .iter()
            .filter(|zone| zone.is_led_zone())
            .map(Zone::record)
            .collect::<Vec<_>>(),
        manager.zone_records(),
        "the renderer gets every zone of the rig"
    );
}

fn check_scene_covers_the_rig(rig: &[ZoneRecord], live: &Scene) {
    assert_eq!(covered(live).len(), rig.len(), "the live scene is the rig");
    check_scene(rig, live);
}

// ── One identity ─────────────────────────────────────────────────────────

#[test]
fn a_zone_keeps_its_id_in_every_scene_and_across_every_switch() {
    let mut rig = rig();
    let ids = rig
        .manager
        .zone_records()
        .iter()
        .map(|record| record.id)
        .collect::<Vec<_>>();

    for scene in [rig.studio, rig.movie, SceneId::DEFAULT, rig.studio] {
        rig.activate(scene);
        assert_eq!(
            rig.manager
                .active_scene()
                .expect("live scene")
                .zones
                .iter()
                .map(|zone| zone.id)
                .collect::<Vec<_>>(),
            ids
        );
    }
    rig.manager.deactivate_current();
    check(&rig.manager);
    assert_eq!(rig.live_zone(rig.theater).name, "Theater");
}

#[test]
fn a_document_contributes_its_looks_and_the_rig_keeps_its_records() {
    let mut rig = rig();
    let mut document = rig.stored(rig.studio).clone();
    document.zones.reverse();
    for zone in &mut document.zones {
        zone.name = "Rewritten".to_owned();
        zone.color = Some("#ff0000".to_owned());
        zone.role = ZoneRole::Custom;
        zone.layout = layout(&[KEYS]);
        zone.brightness = 0.25;
    }
    let records = rig.manager.zone_records().to_vec();

    rig.manager.update(document).expect("the looks land");
    check(&rig.manager);

    assert_eq!(rig.manager.zone_records(), records);
    let desk = rig.stored_zone(rig.studio, rig.desk);
    assert_eq!(desk.name, "Desk");
    assert!((desk.brightness - 0.25).abs() < f32::EPSILON);
}

#[test]
fn a_scene_that_names_a_zone_the_rig_does_not_have_is_refused_by_name() {
    let mut rig = rig();
    let stranger = record("Hallway", ZoneRole::Custom, &[]).with_look(ZoneLook::default());
    let mut created = make_scene("Imported");
    created.zones = vec![stranger.clone()];
    let created_id = created.id;
    let refusal = rig
        .manager
        .create(created)
        .expect_err("the rig has no hallway")
        .to_string();
    assert!(
        refusal.contains("Hallway") && refusal.contains(&stranger.id.to_string()),
        "{refusal}"
    );
    assert!(rig.manager.get(&created_id).is_none());

    let before = rig.stored(rig.studio).clone();
    let mut updated = before.clone();
    updated.zones.push(stranger);
    assert!(rig.manager.update(updated).is_err());
    assert_eq!(rig.stored(rig.studio), &before);
    check(&rig.manager);
}

#[test]
fn a_document_that_gives_one_zone_two_looks_is_refused() {
    let mut rig = rig();
    let mut document = rig.stored(rig.movie).clone();
    document.zones.push(document.zones[0].clone());
    assert!(rig.manager.update(document).is_err());
}

#[test]
fn a_partition_that_is_not_one_is_refused_whole() {
    let mut rig = rig();
    let before = rig.manager.zone_records().to_vec();
    let main = record("Main", ZoneRole::Primary, &[KEYS]);
    let side = record("Side", ZoneRole::Custom, &[TV]);
    let mut twin_id = side.clone();
    twin_id.id = main.id;
    for (why, partition) in [
        ("no primary", vec![side.clone()]),
        (
            "two primaries",
            vec![main.clone(), record("Other", ZoneRole::Primary, &[])],
        ),
        (
            "one output twice",
            vec![main.clone(), record("Other", ZoneRole::Custom, &[KEYS])],
        ),
        (
            "one name twice",
            vec![main.clone(), record(" MAIN ", ZoneRole::Custom, &[])],
        ),
        (
            "a screen",
            vec![main.clone(), record("Lcd", ZoneRole::Display, &[])],
        ),
        ("one id twice", vec![main.clone(), twin_id]),
    ] {
        assert!(rig.manager.restore_partition(partition).is_err(), "{why}");
        assert_eq!(rig.manager.zone_records(), before);
    }
    rig.manager
        .restore_partition(vec![main, side])
        .expect("a partition");
    check(&rig.manager);
}

#[test]
fn a_new_partition_takes_the_looks_of_the_zones_it_drops() {
    let mut rig = Rig::watching();
    let desk = rig.manager.zone_records()[0].clone();
    let hallway = record("Hallway", ZoneRole::Custom, &[SHELF]);
    let hallway_id = hallway.id;

    rig.manager
        .restore_partition(vec![hallway, desk])
        .expect("a partition without the theater");
    check(&rig.manager);

    assert!(rig.stored(rig.movie).zones.is_empty());
    assert_eq!(
        covered(rig.stored(rig.studio)),
        BTreeSet::from([rig.desk]),
        "a saved scene gains no look for a zone it never heard of"
    );
    assert_eq!(
        rig.manager.active_scene_id(),
        Some(&rig.studio),
        "Movie Night has nothing left to show"
    );
    assert_eq!(rig.manager.zone_owner(hallway_id), Some(SceneId::DEFAULT));
}

// ── The stack resolves per zone ──────────────────────────────────────────

#[test]
fn a_scene_for_one_zone_leaves_every_other_zone_exactly_as_it_was() {
    let mut rig = rig();
    rig.activate(rig.studio);
    let desk = rig.resolved(rig.desk);
    let theater = rig.resolved(rig.theater);

    let change = rig.activate(rig.movie);

    assert_eq!(
        change,
        OwnerChange {
            zones: vec![rig.theater],
            primary: false,
        }
    );
    assert_eq!(rig.resolved(rig.desk), desk);
    assert_eq!(
        rig.resolved(rig.theater).layers,
        rig.stored_zone(rig.movie, rig.theater).layers
    );
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.movie));
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.studio));
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.movie));

    let change = rig.manager.deactivate_current();
    check(&rig.manager);

    assert_eq!(change.zones, vec![rig.theater]);
    assert_eq!(rig.resolved(rig.desk), desk);
    assert_eq!(rig.resolved(rig.theater), theater);
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
}

#[test]
fn activating_over_the_primary_zone_says_so() {
    let mut rig = rig();
    assert_eq!(
        rig.activate(rig.studio),
        OwnerChange {
            zones: vec![rig.desk, rig.theater],
            primary: true,
        }
    );
    let fade = rig.manager.transition_plan().map(TransitionPlan::identity);
    assert!(fade.is_some());
    assert_eq!(
        rig.activate(rig.studio),
        OwnerChange::default(),
        "a scene that gains no zone takes none from anybody"
    );
    assert_eq!(
        rig.manager.transition_plan().map(TransitionPlan::identity),
        fade,
        "and the fade in progress goes on"
    );
}

/// A fade moves the zones that change hands. What belongs to no zone goes
/// with the primary one.
#[test]
fn a_fade_moves_the_zones_that_change_hands() {
    let mut rig = rig();
    let scope = |rig: &Rig| {
        let plan = rig.manager.transition_plan().expect("a fade");
        (plan.to_scene, plan.scope())
    };

    rig.activate(rig.studio);
    let whole = TransitionScope::zones([rig.desk, rig.theater], true);
    assert_eq!(scope(&rig), (rig.studio, whole));

    rig.activate(rig.movie);
    let theater = TransitionScope::zones([rig.theater], false);
    assert_eq!(scope(&rig), (rig.movie, theater));

    rig.activate(rig.studio);
    let theater = TransitionScope::zones([rig.theater], false);
    assert_eq!(scope(&rig), (rig.studio, theater));
}

/// A change without a fade shows its zones at once. It ends a fade that was
/// moving one of them and leaves a fade elsewhere on the rig alone.
#[test]
fn a_cut_ends_only_a_fade_of_its_own_zones() {
    let fade = |rig: &Rig| rig.manager.transition_plan().map(TransitionPlan::identity);
    for (zone_name, goes_on) in [("Desk", true), ("Theater", false)] {
        let mut rig = rig();
        let zone_id = rig
            .manager
            .zone_records()
            .iter()
            .find(|record| record.name == zone_name)
            .expect("a zone of the rig")
            .id;
        rig.activate(rig.movie);
        let started = fade(&rig);
        assert!(started.is_some());

        let mut cut = rig.stored(rig.studio).transition.clone();
        cut.duration_ms = 0;
        let change = rig
            .manager
            .activate_zones(&rig.studio, &[zone_id], Some(cut))
            .expect("activate");
        check(&rig.manager);
        assert_eq!(change.zones, vec![zone_id]);
        let left = started.filter(|_| goes_on);
        assert_eq!(fade(&rig), left, "cut {zone_name}");

        rig.manager.deactivate_current();
        check(&rig.manager);
        assert_eq!(fade(&rig), left, "cut {zone_name} back");
    }
}

/// A zone that changes hands without a fade leaves the fade it was in. The
/// rest of the fade goes on under the same plan, and what belongs to no zone
/// leaves with the primary one.
#[test]
fn a_cut_takes_its_zone_out_of_the_fade() {
    for cuts_desk in [false, true] {
        let mut rig = rig();
        rig.activate(rig.studio);
        let fade = rig.manager.transition_plan().map(TransitionPlan::identity);
        let (cut, stays) = if cuts_desk {
            (rig.desk, rig.theater)
        } else {
            (rig.theater, rig.desk)
        };
        rig.manager.release_zones(&rig.studio, &[cut]);
        check(&rig.manager);
        let plan = rig.manager.transition_plan().expect("the rest of the fade");
        assert_eq!(Some(plan.identity()), fade, "cuts the desk: {cuts_desk}");
        assert_eq!(plan.scope(), TransitionScope::zones([stays], !cuts_desk));

        rig.manager.release_zones(&rig.studio, &[stays]);
        check(&rig.manager);
        assert!(
            rig.manager.transition_plan().is_none(),
            "nothing is left to fade"
        );
    }
}

/// A scene that took one zone from a fade is taken off again. The zone is
/// cut, and the zones the first fade had are still on their way.
#[test]
fn taking_a_scene_off_leaves_an_earlier_fade_going() {
    let mut rig = rig();
    rig.activate(rig.studio);
    rig.activate(rig.movie);
    rig.manager.deactivate_current();
    check(&rig.manager);
    let plan = rig
        .manager
        .transition_plan()
        .expect("the desk is still on its way to Studio Session");
    assert!(plan.scope().is_empty(), "nothing of Movie Night fades");
    let fading = plan.fades.iter().map(|fade| fade.zone).collect::<Vec<_>>();
    assert_eq!(fading, [rig.desk]);
    rig.manager.delete(&rig.studio).expect("delete");
    check(&rig.manager);
    assert!(
        rig.manager.transition_plan().is_none(),
        "the scene the desk was fading to is gone"
    );
}

#[test]
fn a_zone_shows_the_highest_priority_then_the_most_recent_scene_that_covers_it() {
    let mut rig = rig();
    let mut alert = make_scene("Doorbell");
    alert.priority = ScenePriority::ALERT;
    alert.zones = vec![rig.stored_zone(rig.movie, rig.theater).clone()];
    let alert_id = alert.id;
    rig.manager.create(alert).expect("alert");

    rig.activate(alert_id);
    rig.activate(rig.movie);
    rig.activate(rig.studio);
    assert_eq!(rig.manager.active_scene_id(), Some(&alert_id));
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(alert_id));
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.studio));

    // The doorbell stops, and the scene activated last has the theater.
    rig.manager.deactivate_current();
    check(&rig.manager);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.studio));

    // Activating a scene that is already active moves it up.
    rig.activate(rig.movie);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.movie));
    let order = |manager: &SceneManager| {
        manager
            .priority_stack()
            .entries()
            .iter()
            .map(|entry| entry.scene_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(&rig.manager),
        vec![rig.movie, rig.studio, SceneId::DEFAULT]
    );
    for _ in 0..5 {
        rig.activate(rig.studio);
        rig.activate(rig.movie);
    }
    assert_eq!(
        order(&rig.manager).len(),
        3,
        "the stack is no longer than the library"
    );
}

#[test]
fn an_activation_may_claim_some_of_the_zones_a_scene_covers() {
    let mut rig = rig();
    let desk = rig.resolved(rig.desk);

    let change = rig
        .manager
        .activate_zones(&rig.studio, &[rig.theater], None)
        .expect("this zone only");
    check(&rig.manager);

    assert_eq!(change.zones, vec![rig.theater]);
    assert!(!change.primary);
    assert_eq!(rig.resolved(rig.desk), desk);
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(SceneId::DEFAULT));

    // Activating the whole scene replaces what it claimed.
    assert_eq!(rig.activate(rig.studio).zones, vec![rig.desk]);

    // A screen is not a zone to claim.
    rig.know_the_pump();
    rig.manager
        .ensure_display_zone(&rig.movie, rig.pump)
        .expect("a stored screen");
    for zones in [vec![rig.desk], vec![screen_zone_id(rig.pump)], vec![]] {
        let before = rig.manager.priority_stack().entries().to_vec();
        assert!(
            rig.manager
                .activate_zones(&rig.movie, &zones, None)
                .is_err(),
            "Movie Night has no look for {zones:?}"
        );
        assert_eq!(rig.manager.priority_stack().entries(), before);
    }
}

/// The scenes whose entries cover a zone, highest first.
fn over(manager: &SceneManager, zone_id: ZoneId) -> Vec<SceneId> {
    manager
        .priority_stack()
        .entries()
        .iter()
        .filter(|entry| entry.coverage.contains(&zone_id))
        .map(|entry| entry.scene_id)
        .collect()
}

#[test]
fn activating_a_scene_for_one_zone_leaves_it_where_it_is_in_the_others() {
    let mut rig = rig();
    rig.lock(rig.studio);
    let mut work = make_scene("Work");
    work.zones = vec![rig.stored_zone(rig.studio, rig.desk).clone()];
    let work_id = work.id;
    rig.manager.create(work).expect("work");
    rig.activate(rig.studio);
    for (zone_id, brightness) in [(rig.desk, 0.25), (rig.theater, 0.5)] {
        rig.manager
            .update_zone_meta(&rig.studio, zone_id, dials(Some(brightness), None))
            .expect("dim");
    }
    rig.activate(rig.movie);
    let claim = |rig: &mut Rig| {
        let change = rig
            .manager
            .activate_zones(&rig.studio, &[rig.theater], None)
            .expect("the theater");
        check(&rig.manager);
        change
    };

    assert_eq!(claim(&mut rig).zones, vec![rig.theater]);
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.studio));
    assert!(
        (rig.live_zone(rig.desk).brightness - 0.25).abs() < f32::EPSILON,
        "nobody touched the desk"
    );
    assert!(
        (rig.live_zone(rig.theater).brightness - 1.0).abs() < f32::EPSILON,
        "the theater is as it was saved"
    );

    // Beneath another scene it stays beneath, and the theater comes to the
    // front alone.
    rig.activate(work_id);
    claim(&mut rig);
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
    assert_eq!(
        over(&rig.manager, rig.desk),
        vec![work_id, rig.studio, SceneId::DEFAULT]
    );
    assert_eq!(
        over(&rig.manager, rig.theater),
        vec![rig.studio, rig.movie, SceneId::DEFAULT]
    );

    // Without zones it is one scene again, over everything.
    rig.activate(rig.studio);
    for zone_id in [rig.desk, rig.theater] {
        assert_eq!(rig.manager.zone_owner(zone_id), Some(rig.studio));
    }
    let entries = rig.manager.priority_stack().entries();
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.scene_id == rig.studio)
            .count(),
        1
    );

    // Taken off, it is off in every zone, whatever is between its entries.
    rig.activate(work_id);
    claim(&mut rig);
    let change = rig.manager.deactivate_current();
    check(&rig.manager);
    assert_eq!(change.zones, vec![rig.theater], "Work has the desk");
    for zone_id in [rig.desk, rig.theater] {
        assert!(!over(&rig.manager, zone_id).contains(&rig.studio));
    }
}

#[test]
fn a_scene_with_nothing_to_show_is_refused_and_not_left_on_top() {
    let mut rig = rig();
    rig.activate(rig.studio);
    let empty = make_scene("Empty");
    let empty_id = empty.id;
    rig.manager.create(empty).expect("an empty scene is stored");

    assert!(rig.manager.activate(&empty_id, None).is_err());
    check(&rig.manager);
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
}

#[test]
fn a_released_zone_falls_to_the_scene_beneath_and_the_saved_scene_keeps_its_look() {
    let mut rig = Rig::watching();
    let saved = rig.stored(rig.studio).clone();

    let change = rig.manager.release_zones(&rig.studio, &[rig.desk]);
    check(&rig.manager);
    assert_eq!(
        change,
        OwnerChange {
            zones: vec![rig.desk],
            primary: true,
        }
    );
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(SceneId::DEFAULT));
    assert_eq!(rig.stored(rig.studio), &saved);

    // Movie Night has one zone. Without it the scene leaves the stack, and
    // Studio Session still covers the theater.
    rig.manager.release_zones(&rig.movie, &[rig.theater]);
    check(&rig.manager);
    assert!(!rig.manager.priority_stack().contains(&rig.movie));
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.studio));

    let change = rig
        .manager
        .release_zones(&SceneId::DEFAULT, &[rig.desk, rig.theater]);
    check(&rig.manager);
    assert_eq!(
        change,
        OwnerChange::default(),
        "the Default releases nothing"
    );
}

#[test]
fn the_default_scene_is_never_deactivated_and_buries_nothing() {
    let mut rig = rig();
    let mut ambient = make_scene("Lava");
    ambient.priority = ScenePriority::AMBIENT;
    ambient.zones = vec![rig.stored_zone(rig.movie, rig.theater).clone()];
    let ambient_id = ambient.id;
    rig.manager.create(ambient).expect("ambient scene");

    rig.activate(ambient_id);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(ambient_id));
    rig.activate(SceneId::DEFAULT);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(SceneId::DEFAULT));
    assert_eq!(rig.manager.priority_stack().len(), 1);

    assert_eq!(rig.manager.deactivate_current(), OwnerChange::default());
    check(&rig.manager);
}

#[test]
fn putting_the_default_scene_on_takes_the_zones_back_from_every_user_scene() {
    let mut rig = Rig::watching();
    let change = rig.activate(SceneId::DEFAULT);
    assert_eq!(change.zones, vec![rig.desk, rig.theater]);
    assert_eq!(rig.manager.active_scene_id(), Some(&SceneId::DEFAULT));
    assert_eq!(rig.manager.priority_stack().len(), 1);

    // For one zone, the scenes over it keep the rest of the rig.
    let mut rig = Rig::watching();
    rig.manager
        .activate_zones(&SceneId::DEFAULT, &[rig.theater], None)
        .expect("the Default covers every zone");
    check(&rig.manager);
    assert_eq!(
        rig.manager.zone_owner(rig.theater),
        Some(SceneId::DEFAULT),
        "neither Movie Night nor Studio Session beneath it has the theater"
    );
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.studio));
    let default = rig
        .manager
        .priority_stack()
        .of(&SceneId::DEFAULT)
        .next()
        .expect("the Default is always on");
    assert!(default.screens, "the Default still speaks for its screens");
    assert_eq!(default.coverage.len(), 2);
}

#[test]
fn a_scene_that_outranks_a_user_keeps_its_zone_from_the_default() {
    let mut rig = Rig::watching();
    let mut alert = make_scene("Doorbell");
    alert.priority = ScenePriority::ALERT;
    alert.zones = vec![rig.stored_zone(rig.movie, rig.theater).clone()];
    let alert_id = alert.id;
    rig.manager.create(alert).expect("alert");
    rig.activate(alert_id);

    rig.activate(SceneId::DEFAULT);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(alert_id));
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(SceneId::DEFAULT));
    rig.manager.deactivate_current();
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(SceneId::DEFAULT));
}

#[test]
fn a_session_restores_the_stack_it_saved_with_its_coverage() {
    let mut rig = Rig::watching();
    rig.manager.release_zones(&rig.studio, &[rig.theater]);
    let saved = serde_json::to_string(rig.manager.priority_stack().entries()).expect("a session");
    let shown = rig.manager.resolved_zones();

    rig.manager.restore_stack(Vec::new());
    check(&rig.manager);
    assert_eq!(rig.manager.active_scene_id(), Some(&SceneId::DEFAULT));

    let entries: Vec<StackEntry> = serde_json::from_str(&saved).expect("the session reads back");
    rig.manager.restore_stack(entries.clone());
    check(&rig.manager);
    assert_eq!(rig.manager.priority_stack().entries(), entries);
    assert_eq!(rig.manager.resolved_zones(), shown);
    assert!(rig.manager.transition_plan().is_none());

    // A scene deleted since the session was saved is left out.
    rig.manager.delete(&rig.movie).expect("delete");
    rig.manager.restore_stack(entries);
    check(&rig.manager);
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
}

#[test]
fn deleting_an_active_scene_hands_its_zones_on() {
    let mut rig = Rig::watching();
    let deleted = rig.manager.delete(&rig.movie).expect("delete");
    check(&rig.manager);
    assert_eq!(deleted.name, "Movie Night");
    assert_eq!(rig.manager.active_scene_id(), Some(&rig.studio));
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.studio));
}

#[test]
fn an_active_scene_shows_a_zone_its_document_gains_and_stops_for_one_it_loses() {
    let mut rig = Rig::watching();
    let mut document = rig.stored(rig.movie).clone();
    document
        .zones
        .push(rig.stored_zone(rig.studio, rig.desk).clone());
    document.zones[1].brightness = 0.1;
    rig.manager.update(document).expect("cover the desk too");
    check(&rig.manager);
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.movie));

    let mut document = rig.stored(rig.movie).clone();
    document.zones.retain(|zone| zone.id == rig.desk);
    rig.manager.update(document).expect("drop the theater");
    check(&rig.manager);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.studio));

    // A scene activated for one zone claims no other because its document
    // grew.
    rig.manager
        .activate_zones(&rig.studio, &[rig.theater], None)
        .expect("one zone");
    let mut document = rig.stored(rig.studio).clone();
    document.description = Some("Edited".to_owned());
    rig.manager.update(document).expect("update");
    check(&rig.manager);
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.movie));
}

// ── The scene that owns the primary zone speaks for the rig ──────────────

#[test]
fn what_is_about_no_zone_comes_from_the_scene_that_owns_the_primary_zone() {
    let mut rig = rig();
    let layout_id = |id: &str| Some(LayoutId::new(id).expect("layout id"));
    for (scene_id, behavior, layout, brightness) in [
        (
            rig.studio,
            UnassignedBehavior::Hold,
            layout_id("studio"),
            0.8,
        ),
        (
            rig.movie,
            UnassignedBehavior::Fallback(rig.theater),
            layout_id("movie"),
            0.2,
        ),
    ] {
        let mut scene = rig.stored(scene_id).clone();
        scene.unassigned_behavior = behavior;
        scene.layout_id = layout;
        scene.activation_brightness = Some(brightness);
        rig.manager.update(scene).expect("settings");
    }
    rig.activate(rig.studio);
    rig.activate(rig.movie);

    let live = rig.manager.active_scene().expect("live scene");
    assert_eq!(live.name, "Movie Night");
    assert_eq!(live.unassigned_behavior, UnassignedBehavior::Hold);
    assert_eq!(live.layout_id, layout_id("studio"));
    assert_eq!(live.activation_brightness, Some(0.8));
    assert_eq!(
        rig.manager.plan_snapshot(1).unassigned_behavior,
        UnassignedBehavior::Hold
    );

    // So that is where a live edit of them lands.
    rig.manager
        .set_unassigned_behavior(&rig.movie, UnassignedBehavior::Off)
        .expect("live edit");
    check(&rig.manager);
    assert_eq!(
        rig.stored(rig.studio).unassigned_behavior,
        UnassignedBehavior::Off
    );
    assert_eq!(
        rig.stored(rig.movie).unassigned_behavior,
        UnassignedBehavior::Fallback(rig.theater)
    );
}

#[test]
fn unlocking_a_zone_recipe_keeps_rig_settings_and_screens_with_the_scene_beneath() {
    let mut rig = rig();
    rig.know_the_pump();
    let owner = rig.manager.rig_owner().expect("default owns the rig");
    let mut recipe = rig.stored(rig.studio).clone();
    recipe.metadata.insert(
        hypercolor_core::scene::ZONE_ONLY.to_owned(),
        "true".to_owned(),
    );
    recipe.mutation_mode = SceneMutationMode::Snapshot;
    rig.manager.update(recipe.clone()).expect("save recipe");
    rig.activate(rig.studio);
    recipe.mutation_mode = SceneMutationMode::Live;
    rig.manager.update(recipe).expect("unlock recipe");
    assert_eq!(rig.manager.zone_owner(rig.desk), Some(rig.studio));
    assert_eq!(rig.manager.rig_owner(), Some(owner));
    assert_eq!(rig.manager.screen_owner(rig.pump), Some(owner));
}

#[test]
fn an_unplaced_screen_shows_the_first_scene_that_stores_it_or_owns_the_primary_zone() {
    let mut rig = rig();
    rig.know_the_pump();
    rig.manager
        .unassign_output(&SceneId::DEFAULT, PUMP)
        .expect("unplace the screen");
    let face = |manager: &mut SceneManager, scene_id: SceneId, name: &str| {
        let written = manager
            .write_display_zone_face(
                &scene_id,
                rig.pump,
                &effect(name),
                HashMap::new(),
                DisplayFaceTarget::new(rig.pump),
            )
            .expect("a face")
            .clone();
        check(manager);
        written
    };
    let shown = |manager: &SceneManager| {
        zone(
            manager.active_scene().expect("live"),
            screen_zone_id(rig.pump),
        )
        .cloned()
    };

    let default_face = face(&mut rig.manager, SceneId::DEFAULT, "clock");
    assert_eq!(default_face.id, screen_zone_id(rig.pump));
    assert_eq!(shown(&rig.manager), Some(default_face));

    // Studio Session owns the desk and stores nothing for the screen, so the
    // Default's face does not show through it.
    rig.manager.activate(&rig.studio, None).expect("studio");
    check(&rig.manager);
    assert_eq!(shown(&rig.manager), None);
    assert_eq!(rig.manager.screen_owner(rig.pump), Some(rig.studio));

    // Movie Night says nothing about the screen either, and a live edit of
    // it goes to the scene that speaks for it.
    rig.manager.activate(&rig.movie, None).expect("movie");
    let studio_face = face(&mut rig.manager, rig.movie, "weather");
    assert_eq!(shown(&rig.manager), Some(studio_face));
    assert!(rig.stored(rig.studio).display_zone_for(rig.pump).is_some());
    assert!(rig.stored(rig.movie).display_zone_for(rig.pump).is_none());

    // Once Movie Night stores a face of its own, that is the one that shows.
    rig.manager.deactivate_current();
    let movie_face = face(&mut rig.manager, rig.movie, "poster");
    rig.manager.activate(&rig.movie, None).expect("movie");
    check(&rig.manager);
    assert_eq!(shown(&rig.manager), Some(movie_face));
    assert_eq!(
        rig.manager.zone_owner(screen_zone_id(rig.pump)),
        Some(rig.movie)
    );
}

#[test]
fn an_activation_for_some_zones_brings_stored_screens_only_with_the_primary_zone() {
    let mut rig = rig();
    rig.know_the_pump();
    rig.manager
        .unassign_output(&SceneId::DEFAULT, PUMP)
        .expect("unplace the screen");
    for scene in [rig.studio, rig.movie] {
        rig.manager
            .write_display_zone_face(
                &scene,
                rig.pump,
                &effect("clock"),
                HashMap::new(),
                DisplayFaceTarget::new(rig.pump),
            )
            .expect("a face");
    }
    let mut claim = |zones: &[ZoneId]| {
        rig.manager
            .activate_zones(&rig.studio, zones, None)
            .expect("activate");
        check(&rig.manager);
        // A session keeps what the activation brought.
        let saved = serde_json::to_string(rig.manager.priority_stack().entries()).expect("saved");
        rig.manager
            .restore_stack(serde_json::from_str(&saved).expect("restored"));
        check(&rig.manager);
        rig.manager.screen_owner(rig.pump)
    };

    assert_eq!(
        claim(&[rig.theater]),
        Some(SceneId::DEFAULT),
        "the theater alone leaves the screen to the scene that owns the desk"
    );
    assert_eq!(claim(&[rig.desk]), Some(rig.studio));
    assert_eq!(claim(&[rig.desk, rig.theater]), Some(rig.studio));
    rig.manager.deactivate_current();

    // Every zone of a scene is the whole scene, named one by one or not.
    rig.manager
        .activate_zones(&rig.movie, &[rig.theater], None)
        .expect("movie");
    check(&rig.manager);
    assert_eq!(rig.manager.screen_owner(rig.pump), Some(rig.movie));

    // One zone of a scene that stored a screen has nothing left without it.
    rig.manager
        .activate_zones(&rig.studio, &[rig.theater], None)
        .expect("studio");
    rig.manager.release_zones(&rig.studio, &[rig.theater]);
    check(&rig.manager);
    assert!(!rig.manager.priority_stack().contains(&rig.studio));
}

/// The screens of a scene that was put on whole stay with that activation
/// when the scene is put on again for another zone, and start over with the
/// activation that brings them or takes the zone that speaks for them.
#[test]
fn stored_screens_stay_with_the_activation_that_brought_them() {
    let mut rig = rig();
    rig.know_the_pump();
    rig.manager
        .unassign_output(&SceneId::DEFAULT, PUMP)
        .expect("unplace the screen");
    for scene in [rig.studio, rig.movie] {
        rig.manager
            .write_display_zone_face(
                &scene,
                rig.pump,
                &effect("clock"),
                HashMap::new(),
                DisplayFaceTarget::new(rig.pump),
            )
            .expect("a face");
        rig.lock(scene);
    }
    let screen = screen_zone_id(rig.pump);
    let (desk, theater) = (rig.desk, rig.theater);
    let dim = |rig: &mut Rig| {
        let top = *rig.manager.active_scene_id().expect("active");
        rig.manager
            .update_zone_meta(&top, screen, dials(Some(0.5), None))
            .expect("a screen dims");
        check(&rig.manager);
    };
    let shown = |rig: &Rig| {
        check(&rig.manager);
        let owner = rig.manager.screen_owner(rig.pump).expect("an owner");
        (owner, rig.live_zone(screen).brightness < 0.75)
    };
    let claim = |rig: &mut Rig, zone_id| {
        rig.manager
            .activate_zones(&rig.studio, &[zone_id], None)
            .expect("one zone");
    };

    rig.activate(rig.studio);
    dim(&mut rig);
    rig.activate(rig.movie);
    claim(&mut rig, theater);
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(rig.studio));
    assert_eq!(
        shown(&rig),
        (rig.movie, false),
        "Studio Session brought the theater to the front and not its screens"
    );
    rig.manager.deactivate(&rig.movie);
    assert_eq!(
        shown(&rig),
        (rig.studio, true),
        "they were beneath, as they were left"
    );

    claim(&mut rig, desk);
    assert_eq!(shown(&rig), (rig.studio, false), "the desk brings them");

    // Placed in the theater, the screen goes with the theater.
    rig.assign(rig.theater, &[PUMP]);
    dim(&mut rig);
    assert_eq!(shown(&rig), (rig.studio, true));
    claim(&mut rig, theater);
    assert_eq!(shown(&rig), (rig.studio, false));
}

#[test]
fn a_new_zone_goes_to_the_entry_that_speaks_for_the_rig() {
    let mut rig = Rig::watching();
    rig.manager
        .activate_zones(&rig.studio, &[rig.theater], None)
        .expect("over Movie Night");
    let order = |rig: &Rig| {
        rig.manager
            .priority_stack()
            .entries()
            .iter()
            .map(|entry| (entry.scene_id, entry.coverage.len()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(&rig),
        [
            (rig.studio, 1),
            (rig.movie, 1),
            (rig.studio, 1),
            (SceneId::DEFAULT, 2)
        ]
    );

    let attic = rig
        .manager
        .create_zone(&rig.studio, "Attic".to_owned(), None, CANVAS)
        .expect("a zone");
    check(&rig.manager);
    assert_eq!(over(&rig.manager, attic), [rig.studio, SceneId::DEFAULT]);
    assert_eq!(
        order(&rig),
        [
            (rig.studio, 1),
            (rig.movie, 1),
            (rig.studio, 2),
            (SceneId::DEFAULT, 3)
        ],
        "beside the desk"
    );
}

#[test]
fn a_placed_screen_follows_the_scene_that_owns_the_zone_that_places_it() {
    let mut rig = rig();
    rig.know_the_pump();
    // Studio Session is locked and stores the pump's face as a display zone,
    // which stays stored when the theater comes to hold the screen.
    rig.manager
        .unassign_output(&SceneId::DEFAULT, PUMP)
        .expect("unplace");
    rig.manager
        .write_display_zone_face(
            &rig.studio,
            rig.pump,
            &effect("clock"),
            HashMap::new(),
            DisplayFaceTarget::new(rig.pump),
        )
        .expect("a face");
    rig.lock(rig.studio);
    rig.assign(rig.theater, &[PUMP]);
    rig.activate(rig.studio);
    assert_eq!(rig.manager.screen_owner(rig.pump), Some(rig.studio));

    let poster = rig.add_layer(rig.movie, rig.theater, &[PUMP]);
    rig.activate(rig.movie);

    assert_eq!(rig.manager.screen_owner(rig.pump), Some(rig.movie));
    let panels = rig
        .manager
        .resolved_zones()
        .iter()
        .filter(|zone| !zone.is_led_zone())
        .map(layer_ids)
        .collect::<Vec<_>>();
    assert_eq!(
        panels,
        vec![vec![poster]],
        "the theater's scene has the screen, over a face stored beneath it"
    );
}

// ── Live edits land on the owner ─────────────────────────────────────────

#[test]
fn a_live_edit_lands_in_the_scene_that_owns_the_zone() {
    let mut rig = Rig::watching();
    let movie = rig.stored(rig.movie).clone();
    let aurora = effect("aurora");

    let applied = rig
        .manager
        .apply_effect_to_zone(rig.desk, &aurora, HashMap::new(), None)
        .expect("apply to the desk")
        .clone();
    check(&rig.manager);
    assert_eq!(&applied, rig.stored_zone(rig.studio, rig.desk));
    assert_eq!(applied.effect_ids().collect::<Vec<_>>(), vec![aurora.id]);

    // The same through the primary zone's own door, and through every method
    // that names the active scene.
    rig.manager
        .upsert_primary_zone(&effect("plasma"), HashMap::new(), None, layout(&[KEYS]))
        .expect("apply to the primary zone");
    check(&rig.manager);
    let overlay = rig.add_layer(rig.movie, rig.desk, &[KEYS]);
    assert_eq!(
        layer_ids(rig.stored_zone(rig.studio, rig.desk)).last(),
        Some(&overlay)
    );
    rig.manager
        .patch_zone_layer_effect_controls(
            rig.movie,
            rig.desk,
            overlay,
            HashMap::from([("speed".to_owned(), ControlValue::Float(0.5))]),
            None,
        )
        .expect("patch controls");
    let dimmed = rig
        .manager
        .update_zone_meta(
            &rig.movie,
            rig.desk,
            ZoneMetaPatch {
                brightness: Some(0.3),
                enabled: Some(false),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("dim the desk");
    check(&rig.manager);
    assert_eq!(&dimmed, rig.stored_zone(rig.studio, rig.desk));
    assert!(!dimmed.enabled);

    rig.manager.clear_zone_effect(rig.desk).expect("clear");
    check(&rig.manager);
    assert!(rig.stored_zone(rig.studio, rig.desk).layers.is_empty());

    assert_eq!(
        rig.stored(rig.movie),
        &movie,
        "Movie Night was never touched"
    );
    assert_eq!(
        rig.stored_zone(SceneId::DEFAULT, rig.desk).look(),
        ZoneLook::default()
    );
}

#[test]
fn an_edit_that_names_a_saved_scene_stays_in_it() {
    let mut rig = rig();
    rig.activate(rig.studio);
    let live = rig.manager.active_scene().expect("live").clone();
    let revision = rig.manager.resolved_zones_revision();

    let added = rig.add_layer(rig.movie, rig.theater, &[TV]);
    rig.manager
        .update_zone_meta(
            &rig.movie,
            rig.theater,
            ZoneMetaPatch {
                brightness: Some(0.2),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("dim the saved look");
    check(&rig.manager);

    let saved = rig.stored_zone(rig.movie, rig.theater);
    assert_eq!(layer_ids(saved).last(), Some(&added));
    assert!((saved.brightness - 0.2).abs() < f32::EPSILON);
    assert_eq!(rig.manager.active_scene(), Some(&live));
    assert_eq!(rig.manager.resolved_zones_revision(), revision);
}

fn dials(brightness: Option<f32>, enabled: Option<bool>) -> ZoneMetaPatch {
    ZoneMetaPatch {
        brightness,
        enabled,
        ..ZoneMetaPatch::default()
    }
}

#[test]
fn power_and_brightness_turn_in_a_locked_scene_without_rewriting_it() {
    let mut rig = Rig::watching();
    rig.lock(rig.movie);
    let saved = rig.stored(rig.movie).clone();
    let turn = |rig: &mut Rig, patch: ZoneMetaPatch| {
        let zone = rig
            .manager
            .update_zone_meta(&rig.movie, rig.theater, patch)
            .expect("a light switch works whatever is on");
        check(&rig.manager);
        assert_eq!(&zone, rig.live_zone(rig.theater));
        assert_eq!(rig.resolved(rig.theater), zone, "the rig shows it");
        assert_eq!(rig.stored(rig.movie), &saved, "the scene does not say it");
        (zone.brightness, zone.enabled)
    };
    assert_eq!(turn(&mut rig, dials(Some(0.25), None)), (0.25, true));
    assert_eq!(turn(&mut rig, dials(None, Some(false))), (0.25, false));
    assert_eq!(turn(&mut rig, dials(Some(7.0), None)), (1.0, false));
    assert_eq!(turn(&mut rig, dials(Some(0.25), Some(true))), (0.25, true));

    // The session keeps them with the stack.
    let stack = serde_json::to_string(rig.manager.priority_stack().entries()).expect("a session");
    rig.manager.restore_stack(Vec::new());
    rig.manager
        .restore_stack(serde_json::from_str(&stack).expect("the session reads back"));
    check(&rig.manager);
    assert!((rig.live_zone(rig.theater).brightness - 0.25).abs() < f32::EPSILON);

    // A scene saved from the rig is what the rig shows.
    let mut copy = rig.manager.active_scene().expect("live").clone();
    copy.id = SceneId::new();
    let copy_id = copy.id;
    rig.manager.create(copy).expect("a snapshot");
    assert!((rig.stored_zone(copy_id, rig.theater).brightness - 0.25).abs() < f32::EPSILON);

    // Activating the scene again is how to get the scene back.
    rig.activate(rig.movie);
    assert_eq!(
        rig.live_zone(rig.theater),
        zone(&saved, rig.theater).expect("theater")
    );
}

#[test]
fn opening_a_zone_releases_it_from_every_locked_scene_down_to_one_that_is_not() {
    let mut rig = Rig::watching();
    assert_eq!(
        rig.manager.open_zone(rig.theater),
        OwnerChange::default(),
        "an open zone stays where it is"
    );

    rig.lock(rig.movie);
    rig.lock(rig.studio);
    let dimmed = ZoneMetaPatch {
        brightness: Some(0.25),
        ..ZoneMetaPatch::default()
    };
    rig.manager
        .update_zone_meta(&rig.movie, rig.theater, dimmed)
        .expect("a locked scene's zone dims");
    let saved = (
        rig.stored(rig.movie).clone(),
        rig.stored(rig.studio).clone(),
    );
    let change = rig.manager.open_zone(rig.theater);
    check(&rig.manager);
    assert!(
        (rig.live_zone(rig.theater).brightness - 0.25).abs() < f32::EPSILON,
        "new content does not change how bright the zone is"
    );
    assert_eq!(
        change,
        OwnerChange {
            zones: vec![rig.theater],
            primary: false,
        }
    );
    assert_eq!(rig.manager.zone_owner(rig.theater), Some(SceneId::DEFAULT));
    assert_eq!(
        rig.manager.active_scene_id(),
        Some(&rig.studio),
        "Movie Night had only that zone, and Studio Session still has the desk"
    );
    assert_eq!(
        (rig.stored(rig.movie), rig.stored(rig.studio)),
        (&saved.0, &saved.1)
    );

    assert!(rig.manager.open_zone(rig.desk).primary);
    check(&rig.manager);
    assert_eq!(rig.manager.open_zone(ZoneId::new()), OwnerChange::default());
}

#[test]
fn a_dial_goes_with_the_zone_or_the_lock_it_was_kept_for() {
    let mut rig = rig();
    rig.lock(rig.studio);
    rig.activate(rig.studio);
    let dim = |rig: &mut Rig| {
        for zone_id in [rig.desk, rig.theater] {
            rig.manager
                .update_zone_meta(&rig.studio, zone_id, dials(Some(0.5), None))
                .expect("dim");
        }
        check(&rig.manager);
    };
    let dialed = |rig: &Rig| {
        rig.manager
            .priority_stack()
            .of(&rig.studio)
            .next()
            .map(|entry| entry.dials.keys().copied().collect::<Vec<_>>())
    };

    dim(&mut rig);
    rig.manager.release_zones(&rig.studio, &[rig.theater]);
    check(&rig.manager);
    assert_eq!(dialed(&rig), Some(vec![rig.desk]));

    // Taken over by a scene above, the zone keeps its dial for when that
    // scene goes.
    rig.activate(rig.studio);
    dim(&mut rig);
    rig.activate(rig.movie);
    assert!((rig.live_zone(rig.theater).brightness - 1.0).abs() < f32::EPSILON);
    rig.manager.deactivate_current();
    assert!((rig.live_zone(rig.theater).brightness - 0.5).abs() < f32::EPSILON);

    // Unlocked, the scene holds its own brightness again.
    let mut open = rig.stored(rig.studio).clone();
    open.mutation_mode = SceneMutationMode::Live;
    rig.manager.update(open).expect("unlock");
    check(&rig.manager);
    assert_eq!(dialed(&rig), Some(Vec::new()));
    dim(&mut rig);
    assert!((rig.stored_zone(rig.studio, rig.desk).brightness - 0.5).abs() < f32::EPSILON);
}

#[test]
fn a_locked_scene_refuses_an_edit_of_its_own_look_and_no_record_edit() {
    let mut rig = Rig::watching();
    rig.lock(rig.studio);

    // Named while it is not the active scene, a locked scene is a document
    // and not a light switch.
    for patch in [
        dials(Some(0.5), None),
        ZoneMetaPatch {
            name: Some("Bureau".to_owned()),
            ..dials(None, Some(false))
        },
    ] {
        assert_eq!(
            rig.manager.update_zone_meta(&rig.studio, rig.desk, patch),
            Err(ZoneMutationError::SnapshotLocked)
        );
    }
    assert_eq!(rig.live_zone(rig.desk).name, "Desk", "refused whole");

    let meta = |patch: ZoneMetaPatch, manager: &mut SceneManager, zone_id: ZoneId| {
        let result = manager.update_zone_meta(&rig.movie, zone_id, patch);
        check(manager);
        result
    };
    meta(
        ZoneMetaPatch {
            name: Some("Bureau".to_owned()),
            color: Some(Some("#80ffea".to_owned())),
            index: Some(1),
            ..ZoneMetaPatch::default()
        },
        &mut rig.manager,
        rig.desk,
    )
    .expect("what a zone is belongs to the rig");
    rig.assign(rig.theater, &[STRIP]);
    rig.manager
        .unassign_output(&rig.movie, STRIP)
        .expect("unassign");
    let mut placed = rig.live_zone(rig.desk).layout.clone();
    placed.zones[0].position = NormalizedPosition::new(0.9, 0.9);
    rig.manager
        .update_zone_layout(&rig.movie, rig.desk, placed)
        .expect("reposition");
    rig.manager
        .create_zone(&rig.movie, "Hallway".to_owned(), None, CANVAS)
        .expect("create");
    check(&rig.manager);

    let saved = rig.stored_zone(rig.studio, rig.desk);
    assert_eq!(saved.name, "Bureau");
    assert_eq!(saved.layout.zones[0].position.x, 0.9);
    assert_eq!(rig.stored(rig.studio).zones[1].id, rig.desk);
}

// ── Record edits are true everywhere ─────────────────────────────────────

#[test]
fn moving_an_output_shows_in_a_saved_inactive_locked_scene() {
    let mut rig = rig();
    rig.lock(rig.studio);
    let keyboard = rig.add_layer(rig.studio, rig.desk, &[KEYS, LOGO]);
    let mixed = rig.add_layer(rig.studio, rig.desk, &[LOGO, STRIP]);
    let base = rig.stored_zone(rig.studio, rig.theater).layers[0].id;
    assert_eq!(rig.manager.active_scene_id(), Some(&SceneId::DEFAULT));

    let moves = rig.assign(rig.theater, &[KEYS, LOGO]);

    assert!(moves.is_empty(), "the live scene has no scoped layer");
    let desk = rig.stored_zone(rig.studio, rig.desk);
    let theater = rig.stored_zone(rig.studio, rig.theater);
    assert_eq!(members(&desk.layout), vec![STRIP, PUMP]);
    assert_eq!(members(&theater.layout), vec![TV, SHELF, KEYS, LOGO]);
    assert_eq!(
        layer_ids(theater),
        vec![base, keyboard],
        "the keyboard's layer went with it"
    );
    assert_eq!(
        desk.layers
            .iter()
            .find(|layer| layer.id == mixed)
            .and_then(|layer| layer.scope.clone()),
        Some(scoped_to(&[LOGO, STRIP])),
        "a layer that lost some of its outputs waits for them"
    );
}

/// What every scene shows in every zone of the rig, without the counters
/// that only ever go up.
fn every_look(manager: &SceneManager) -> Vec<(SceneId, ZoneId, Vec<SceneLayer>)> {
    let mut looks = manager
        .list()
        .into_iter()
        .flat_map(|scene| {
            scene
                .zones
                .iter()
                .map(|zone| (scene.id, zone.id, zone.layers.clone()))
        })
        .collect::<Vec<_>>();
    looks.sort_by_key(|(scene, zone, _)| (scene.0, zone.0));
    looks
}

/// Putting outputs back puts every scene back, in whatever order and however
/// many at a time: the layers two outputs share, their place in the stack,
/// the face two screens share, and a layer that was waiting for an output
/// before it passed through. Nobody was looking at any of it, and a receipt
/// names only what was on show.
#[test]
fn moving_outputs_and_back_restores_every_saved_scene() {
    type Edit = (&'static [&'static str], bool);
    const AWAY: bool = true;
    const BACK: bool = false;
    let rounds: [&[Edit]; 5] = [
        &[(&[KEYS], AWAY), (&[KEYS], BACK)],
        &[
            (&[KEYS], AWAY),
            (&[LOGO], AWAY),
            (&[LOGO], BACK),
            (&[KEYS], BACK),
        ],
        &[
            (&[KEYS], AWAY),
            (&[LOGO], AWAY),
            (&[KEYS], BACK),
            (&[LOGO], BACK),
        ],
        &[(&[KEYS], AWAY), (&[LOGO], AWAY), (&[KEYS, LOGO], BACK)],
        &[
            (&[PUMP], AWAY),
            (&[FAN, KEYS], AWAY),
            (&[PUMP, KEYS], BACK),
            (&[FAN], BACK),
        ],
    ];
    for locked in [false, true] {
        for on in [None, Some(false), Some(true)] {
            for round in rounds {
                let mut rig = rig();
                let mut surfaces = pump_surfaces(rig.pump);
                surfaces.insert(
                    "usb:fan".to_owned(),
                    ScreenSurface {
                        device_id: DeviceId::new(),
                        connected: true,
                        name: "Fan".to_owned(),
                        width: 240,
                        height: 240,
                    },
                );
                rig.manager.set_screen_surfaces(surfaces);
                rig.assign(rig.desk, &[FAN]);
                // A layer that waits in the theater for an output the desk has.
                rig.assign(rig.theater, &[KEYS]);
                rig.add_layer(rig.studio, rig.theater, &[KEYS, TV]);
                rig.add_layer(rig.movie, rig.theater, &[KEYS]);
                rig.manager
                    .unassign_output(&SceneId::DEFAULT, KEYS)
                    .expect("lift the keys");
                rig.assign(rig.desk, &[KEYS]);
                for scope in [
                    &[KEYS, LOGO][..],
                    &[KEYS],
                    &[PUMP, FAN],
                    &[LOGO, STRIP],
                    &[],
                ] {
                    rig.add_layer(rig.studio, rig.desk, scope);
                }
                if locked {
                    rig.lock(rig.studio);
                }
                if let Some(watching) = on {
                    rig.activate(rig.studio);
                    if watching {
                        rig.activate(rig.movie);
                    }
                }
                let before = every_look(&rig.manager);

                for (outputs, away) in round {
                    let (from, to) = if *away {
                        (rig.desk, rig.theater)
                    } else {
                        (rig.theater, rig.desk)
                    };
                    let edit = outputs.iter().map(|id| (*id, from, to)).collect::<Vec<_>>();
                    edit_members(&mut rig.manager, &edit, None).expect("the edit fits");
                }

                // A live-mode scene on show in all its zones is edited by
                // what it is given, and a receipt is what reverses that.
                let edited = |id: SceneId| on == Some(false) && !locked && id == rig.studio;
                let saved = |mut looks: Vec<(SceneId, ZoneId, Vec<SceneLayer>)>| {
                    looks.retain(|(scene, _, _)| !edited(*scene));
                    looks
                };
                assert_eq!(
                    saved(every_look(&rig.manager)),
                    saved(before),
                    "locked: {locked}, on: {on:?}, {round:?}"
                );
            }
        }
    }
}

/// Only what nobody has touched goes back. An edit made in between is kept,
/// and the layers follow their outputs by the rule.
#[test]
fn a_scene_edited_between_two_moves_keeps_the_edit() {
    let mut rig = rig();
    let shared = rig.add_layer(rig.studio, rig.desk, &[KEYS, LOGO]);
    rig.assign(rig.theater, &[KEYS]);
    assert_eq!(
        rig.stored_zone(rig.studio, rig.desk)
            .layers
            .last()
            .and_then(|layer| layer.scope.clone()),
        Some(scoped_to(&[KEYS, LOGO])),
        "the keys are asleep in a scope nobody is looking at"
    );
    let added = rig.add_layer(rig.studio, rig.desk, &[STRIP]);

    rig.assign(rig.desk, &[KEYS]);

    let desk = rig.stored_zone(rig.studio, rig.desk);
    assert_eq!(layer_ids(desk)[1..], [shared, added]);
    assert_eq!(
        desk.layers[1].scope,
        Some(scoped_to(&[KEYS, LOGO])),
        "and wake when they come back"
    );
}

#[test]
fn every_scene_carries_its_own_layers_and_the_receipt_is_the_live_scenes() {
    let mut rig = rig();
    let saved = rig.add_layer(rig.studio, rig.desk, &[KEYS]);
    let live = rig.add_layer(SceneId::DEFAULT, rig.desk, &[KEYS]);

    let moves = rig.assign(rig.theater, &[KEYS]);

    assert_eq!(
        moves.iter().map(|moved| moved.layer_id).collect::<Vec<_>>(),
        vec![live]
    );
    assert_eq!(
        layer_ids(rig.stored_zone(SceneId::DEFAULT, rig.theater)),
        vec![live]
    );
    assert_eq!(
        layer_ids(rig.stored_zone(rig.studio, rig.theater)).last(),
        Some(&saved)
    );
}

#[test]
fn a_scene_that_does_not_cover_the_destination_keeps_the_layer_dormant_until_the_output_returns() {
    let mut rig = rig();
    let hallway = rig
        .manager
        .create_zone(&SceneId::DEFAULT, "Hallway".to_owned(), None, CANVAS)
        .expect("hallway");
    let sole = rig.add_layer(rig.movie, rig.theater, &[TV]);
    let shared = rig.add_layer(rig.movie, rig.theater, &[SHELF, TV]);
    let before = rig.stored_zone(rig.movie, rig.theater).layers.clone();

    rig.assign(hallway, &[TV]);

    let theater = rig.stored_zone(rig.movie, rig.theater);
    assert_eq!(theater.layers, before, "nothing moved and nothing narrowed");
    let dormant = |zone: &Zone, id: SceneLayerId| {
        let layer = zone
            .layers
            .iter()
            .find(|layer| layer.id == id)
            .expect("layer");
        zone.layer_is_dormant(layer)
    };
    assert!(dormant(theater, sole));
    assert!(!dormant(theater, shared));

    rig.assign(rig.theater, &[TV]);
    let theater = rig.stored_zone(rig.movie, rig.theater);
    assert_eq!(theater.layers, before);
    assert!(
        !dormant(theater, sole),
        "it wakes when the output comes back"
    );
}

#[test]
fn a_layer_never_crosses_from_one_scene_into_another() {
    // The desk is Studio Session's and the theater Movie Night's, so a layer
    // that follows the strip lands in Studio Session's own theater look,
    // which is not on screen.
    let mut rig = Rig::watching();
    let strip = rig.add_layer(rig.studio, rig.desk, &[STRIP]);
    let keys = rig.add_layer(rig.studio, rig.desk, &[KEYS]);
    let movie = rig.stored_zone(rig.movie, rig.theater).layers.clone();

    let moves = rig.assign(rig.theater, &[STRIP]);

    assert!(
        moves.is_empty(),
        "no layer of the live scene moved to a slot"
    );
    assert!(!layer_ids(rig.live_zone(rig.desk)).contains(&strip));
    assert_eq!(rig.live_zone(rig.theater).layers, movie);
    assert_eq!(
        layer_ids(rig.stored_zone(rig.studio, rig.theater)).last(),
        Some(&strip)
    );

    rig.assign(rig.desk, &[STRIP]);
    assert_eq!(
        layer_ids(rig.live_zone(rig.desk))[1..],
        [strip, keys],
        "and it follows the strip back to where it was"
    );
}

#[test]
fn a_planned_edit_carries_the_saved_scenes_too() {
    let mut rig = Rig::watching();
    let hallway = rig
        .manager
        .create_zone(&rig.movie, "Hallway".to_owned(), None, CANVAS)
        .expect("hallway");
    let shelf = rig.add_layer(rig.studio, rig.theater, &[SHELF]);
    let strip = rig.add_layer(rig.studio, rig.desk, &[STRIP]);
    let keys = rig.add_layer(rig.studio, rig.desk, &[KEYS]);
    let movie_shelf = rig.add_layer(rig.movie, rig.theater, &[SHELF]);
    let edit = [
        (STRIP, rig.desk, rig.theater),
        (KEYS, rig.desk, hallway),
        (SHELF, rig.theater, hallway),
    ];

    let plan = edit_members(&mut rig.manager, &edit, None).expect("the plan fits");

    // The hallway was made while Studio Session owned the primary zone, so
    // it is Studio Session's, as the desk is: the keys' layer moved between
    // two zones of the live scene.
    assert_eq!(
        plan.iter().map(|moved| moved.layer_id).collect::<Vec<_>>(),
        vec![keys]
    );
    assert!(layer_ids(rig.live_zone(hallway)).contains(&keys));
    assert!(layer_ids(rig.stored_zone(rig.studio, hallway)).contains(&shelf));
    assert_eq!(
        layer_ids(rig.stored_zone(rig.studio, rig.theater)).last(),
        Some(&strip)
    );
    let theater = rig.stored_zone(rig.movie, rig.theater);
    assert_eq!(
        layer_ids(theater).last(),
        Some(&movie_shelf),
        "Movie Night has no hallway"
    );
    assert!(theater.layer_is_dormant(theater.layers.last().expect("shelf layer")));

    // Undone from its receipt, every layer is back with its output.
    let undo = edit.map(|(id, from, to)| (id, to, from));
    let receipt = plan.iter().map(LayerMove::reversed).collect::<Vec<_>>();
    edit_members(&mut rig.manager, &undo, Some(&receipt)).expect("the receipt fits");
    let desk = layer_ids(rig.live_zone(rig.desk));
    assert!(desk.contains(&strip) && desk.contains(&keys));
    assert!(layer_ids(rig.stored_zone(rig.studio, rig.theater)).contains(&shelf));
    assert!(rig.live_zone(hallway).layers.is_empty());
}

/// Edit memberships as the daemon's member edit does: plan, lift every
/// output, put each one down, then run the plan, or the receipt it replays.
fn edit_members(
    manager: &mut SceneManager,
    edit: &[(&str, ZoneId, ZoneId)],
    receipt: Option<&[LayerMove]>,
) -> Result<Vec<LayerMove>, LayerMutationError> {
    let active = *manager.active_scene_id().expect("active");
    let moves = edit
        .iter()
        .map(|(id, from, to)| OutputMove {
            output_id: (*id).to_owned(),
            from: *from,
            to: *to,
        })
        .collect::<Vec<_>>();
    let plan = manager.plan_output_moves(active, &moves);
    check(manager);
    for (id, _, _) in edit {
        manager.unassign_output(&active, id).expect("lift");
    }
    for (id, _, to) in edit {
        manager
            .assign_output_to_zone(&active, *to, output(id), OutputPlacement::Preserve)
            .expect("put down");
    }
    let applied = manager.apply_layer_moves(active, receipt.unwrap_or(&plan))?;
    check(manager);
    Ok(applied)
}

/// A receipt reverses what its outputs did to the layers. It is no way to
/// rewrite a look the scene's lock protects: not a scope, not a zone, and not
/// the order of a stack.
#[test]
fn a_replayed_move_is_about_the_outputs_the_edit_moves() {
    let mut rig = rig();
    rig.lock(rig.studio);
    let base = rig.stored_zone(rig.studio, rig.desk).layers[0].id;
    let keys = rig.add_layer(rig.studio, rig.desk, &[KEYS]);
    let pair = rig.add_layer(rig.studio, rig.desk, &[LOGO, STRIP]);
    rig.activate(rig.studio);
    let saved = rig.stored(rig.studio).clone();
    let moved = |id, from, to, before: &[&str], after: &[&str]| LayerMove {
        layer_id: id,
        from,
        to,
        scope_before: scoped_to(before),
        scope_after: scoped_to(after),
    };
    let (desk, theater) = (rig.desk, rig.theater);
    let at = |zone_id, index| LayerSlot { zone_id, index };
    let nothing: &[(&str, ZoneId, ZoneId)] = &[];
    let strip_leaves: &[(&str, ZoneId, ZoneId)] = &[(STRIP, desk, theater)];
    let narrowed = moved(pair, at(desk, 2), at(desk, 2), &[LOGO, STRIP], &[LOGO]);

    for (what, edit, replayed) in [
        (
            "a scope, with no output on the move",
            nothing,
            vec![moved(keys, at(desk, 1), at(desk, 1), &[KEYS], &[LOGO])],
        ),
        (
            "a zone, with no output on the move",
            nothing,
            vec![moved(keys, at(desk, 1), at(theater, 0), &[KEYS], &[KEYS])],
        ),
        (
            "another layer than the one the strip is in",
            strip_leaves,
            vec![
                narrowed.clone(),
                moved(keys, at(desk, 1), at(desk, 1), &[KEYS], &[LOGO]),
            ],
        ),
        (
            "an id the edit leaves where it is",
            strip_leaves,
            vec![moved(
                pair,
                at(desk, 2),
                at(desk, 2),
                &[LOGO, STRIP],
                &[STRIP],
            )],
        ),
        (
            "a zone and a scope that grows, with the strip left behind",
            &[(LOGO, desk, theater), (KEYS, desk, theater)],
            vec![moved(
                pair,
                at(desk, 2),
                at(theater, 0),
                &[LOGO, STRIP],
                &[KEYS, LOGO, STRIP],
            )],
        ),
        (
            "a zone and a scope that shrinks",
            &[(LOGO, desk, theater), (STRIP, desk, theater)],
            vec![moved(
                pair,
                at(desk, 2),
                at(theater, 0),
                &[LOGO, STRIP],
                &[STRIP],
            )],
        ),
        (
            "the place of a layer among those that stay",
            strip_leaves,
            vec![LayerMove {
                to: at(desk, 0),
                ..narrowed.clone()
            }],
        ),
    ] {
        let mut manager = rig.manager.clone();
        let refused = edit_members(&mut manager, edit, Some(&replayed));
        assert!(
            matches!(refused, Err(LayerMutationError::LayerMoveUnrelated { .. })),
            "{what}: {refused:?}"
        );
    }

    let receipt = edit_members(
        &mut rig.manager,
        strip_leaves,
        Some(std::slice::from_ref(&narrowed)),
    )
    .expect("the strip's own receipt fits");
    assert_eq!(receipt, std::slice::from_ref(&narrowed));
    edit_members(
        &mut rig.manager,
        &[(STRIP, theater, desk)],
        Some(&[narrowed.reversed()]),
    )
    .expect("and reverses");
    assert_eq!(
        layer_ids(rig.stored_zone(rig.studio, desk)),
        [base, keys, pair]
    );
    for (now, was) in rig.stored(rig.studio).zones.iter().zip(&saved.zones) {
        assert_eq!(now.layers, was.layers, "{}", was.name);
    }
}

#[test]
fn deleting_a_zone_removes_its_look_from_every_scene() {
    let mut rig = Rig::watching();

    rig.manager
        .delete_zone(&rig.movie, rig.theater, &ScreenSurfaces::new())
        .expect("delete the theater");
    check(&rig.manager);

    for scene in rig.manager.list() {
        assert!(zone(scene, rig.theater).is_none(), "'{}'", scene.name);
    }
    assert!(rig.stored(rig.movie).zones.is_empty());
    assert_eq!(
        rig.manager.active_scene_id(),
        Some(&rig.studio),
        "a scene with nothing left to show is no longer active"
    );
    assert!(rig.manager.activate(&rig.movie, None).is_err());
    assert_eq!(rig.manager.zone_owner(rig.theater), None);
}

#[test]
fn deleting_a_zone_stores_the_faces_of_its_screens_in_every_scene_that_had_one() {
    let mut rig = rig();
    rig.know_the_pump();
    rig.assign(rig.theater, &[PUMP]);
    let studio_face = rig.add_layer(rig.studio, rig.theater, &[PUMP]);
    let movie_face = rig.add_layer(rig.movie, rig.theater, &[PUMP]);

    rig.manager
        .delete_zone(&SceneId::DEFAULT, rig.theater, &ScreenSurfaces::new())
        .expect("delete the theater");
    check(&rig.manager);

    for (scene, face) in [(rig.studio, studio_face), (rig.movie, movie_face)] {
        let stored = rig
            .stored(scene)
            .display_zone_for(rig.pump)
            .expect("the face is kept for its screen");
        assert_eq!(layer_ids(stored), vec![face]);
    }
    assert!(
        rig.stored(SceneId::DEFAULT)
            .display_zone_for(rig.pump)
            .is_none()
    );
    rig.activate(rig.movie);
    assert_eq!(
        rig.manager.screen_owner(rig.pump),
        Some(rig.movie),
        "a scene that stores a screen still has something to show"
    );
}

/// A panel that is unplugged when its zone is deleted still belongs to its
/// device, and every scene's face for it is there when it is plugged in.
#[test]
fn deleting_a_zone_keeps_the_faces_of_a_panel_that_is_not_there() {
    let mut rig = rig();
    rig.assign(rig.theater, &[PUMP]);
    let studio_face = rig.add_layer(rig.studio, rig.theater, &[PUMP]);
    let movie_face = rig.add_layer(rig.movie, rig.theater, &[PUMP]);
    rig.lock(rig.movie);
    let held = rig.manager.screen_placements();

    let mut unplugged = pump_surfaces(rig.pump);
    unplugged.get_mut("usb:pump").expect("the pump").connected = false;
    rig.manager
        .delete_zone(&SceneId::DEFAULT, rig.theater, &unplugged)
        .expect("delete the theater");
    rig.manager.settle_screens(&held);
    check(&rig.manager);

    rig.know_the_pump();
    rig.manager.settle_screens(&rig.manager.screen_placements());
    for (scene, face) in [(rig.studio, studio_face), (rig.movie, movie_face)] {
        let stored = rig
            .stored(scene)
            .display_zone_for(rig.pump)
            .expect("the face waited for its panel");
        assert_eq!(layer_ids(stored), vec![face]);
    }
}

#[test]
fn a_screen_that_moves_is_settled_in_every_scene() {
    let mut rig = rig();
    rig.know_the_pump();
    let studio_face = rig.add_layer(rig.studio, rig.desk, &[PUMP]);
    rig.lock(rig.studio);

    // The screen leaves every zone: a saved, locked scene keeps its face for
    // the screen, as the active one would.
    let held = rig.manager.screen_placements();
    rig.manager
        .unassign_output(&SceneId::DEFAULT, PUMP)
        .expect("unplace");
    let report = rig.manager.settle_screens(&held);
    check(&rig.manager);
    assert!(report.changed(), "a scene has to be stored");
    assert!(report.returned.is_empty(), "nothing on screen changed");
    let stored = rig
        .stored(rig.studio)
        .display_zone_for(rig.pump)
        .expect("stored face");
    assert_eq!(layer_ids(stored), vec![studio_face]);
    assert!(
        !rig.manager
            .settle_screens(&rig.manager.screen_placements())
            .changed()
    );
}

#[test]
fn a_screen_placed_in_a_zone_a_scene_does_not_cover_leaves_the_face_dormant() {
    let mut rig = rig();
    rig.know_the_pump();
    rig.assign(rig.theater, &[PUMP]);
    let poster = rig.add_layer(rig.movie, rig.theater, &[PUMP]);

    let held = rig.manager.screen_placements();
    rig.assign(rig.desk, &[PUMP]);
    rig.manager.settle_screens(&held);
    check(&rig.manager);

    assert!(
        rig.stored(rig.movie).display_zone_for(rig.pump).is_none(),
        "the desk places the screen, so it has not left the rig"
    );
    let theater = rig.stored_zone(rig.movie, rig.theater);
    let layer = theater.layers.last().expect("poster");
    assert_eq!(layer.id, poster);
    assert!(theater.layer_is_dormant(layer));
}

#[test]
fn a_screen_the_rig_still_places_under_another_output_keeps_no_stored_face() {
    // The theater loses the panel's output while the desk holds another one
    // for the same panel: the screen has not left the rig, whether the scene
    // covers the desk or not.
    for delete in [false, true] {
        let mut rig = rig();
        rig.know_the_pump();
        rig.assign(rig.theater, &[PUMP]);
        rig.assign(rig.desk, &[PUMP_AGAIN]);
        rig.add_layer(rig.movie, rig.theater, &[PUMP]);

        let held = rig.manager.screen_placements();
        if delete {
            rig.manager
                .delete_zone(&SceneId::DEFAULT, rig.theater, &ScreenSurfaces::new())
                .expect("delete the theater");
        } else {
            rig.manager
                .unassign_output(&SceneId::DEFAULT, PUMP)
                .expect("unassign");
        }
        rig.manager.settle_screens(&held);
        check(&rig.manager);

        assert!(rig.stored(rig.movie).display_zone_for(rig.pump).is_none());
    }
}

#[test]
fn a_layout_the_primary_zone_follows_reaches_every_scenes_scopes() {
    let mut manager = SceneManager::with_default_layout(layout(&[KEYS, STRIP]));
    let mut saved = manager.active_scene().expect("default").clone();
    saved.id = SceneId::new();
    saved.kind = hypercolor_types::scene::SceneKind::Named;
    saved.zones[0].layers = vec![layer(&[KEYS])];
    let saved_id = saved.id;
    manager.create(saved).expect("saved scene");

    let mut renamed = layout(&[KEYS, STRIP]);
    renamed.zones[0].id = "other-layouts-keys".to_owned();
    let (prepared, revision) = manager.resolved_zones_for_primary_layout(&renamed);
    assert!(manager.sync_primary_zone_layout(&renamed));
    check(&manager);

    assert_eq!(manager.resolved_zones(), prepared);
    assert_eq!(manager.resolved_zones_revision(), revision);
    let zone = &manager.get(&saved_id).expect("saved").zones[0];
    assert_eq!(
        zone.layers[0].scope,
        Some(scoped_to(&["other-layouts-keys"])),
        "a saved scene's layer follows the segment it names"
    );
}

// ── New zones and the Default scene ──────────────────────────────────────

#[test]
fn a_new_zone_is_built_in_the_scene_that_owns_the_primary_zone() {
    let mut rig = Rig::watching();
    let hallway = rig
        .manager
        .create_zone(&rig.movie, "Hallway".to_owned(), None, CANVAS)
        .expect("hallway");
    check(&rig.manager);

    assert_eq!(rig.manager.zone_owner(hallway), Some(rig.studio));
    assert_eq!(
        rig.stored_zone(rig.studio, hallway).look(),
        ZoneLook::default()
    );
    assert!(zone(rig.stored(rig.movie), hallway).is_none());

    // A locked scene gains nothing, and the zone is the Default's.
    rig.lock(rig.studio);
    let locked = rig.stored(rig.studio).clone();
    let attic = rig
        .manager
        .create_zone(&rig.movie, "Attic".to_owned(), None, CANVAS)
        .expect("attic");
    check(&rig.manager);
    assert_eq!(rig.manager.zone_owner(attic), Some(SceneId::DEFAULT));
    assert_eq!(rig.stored(rig.studio), &locked);
    assert!(rig.live_zone(attic).enabled);
}

#[test]
fn the_default_scene_covers_every_zone_whatever_its_document_says() {
    let mut rig = rig();
    let mut document = rig.stored(SceneId::DEFAULT).clone();
    document.zones.clear();
    rig.manager.update(document).expect("update the Default");
    check(&rig.manager);
    for zone_id in [rig.desk, rig.theater] {
        assert_eq!(rig.manager.zone_owner(zone_id), Some(SceneId::DEFAULT));
        assert_eq!(
            rig.stored_zone(SceneId::DEFAULT, zone_id).look(),
            ZoneLook::default()
        );
    }
}

#[test]
fn the_first_zone_of_an_empty_rig_is_its_primary_zone() {
    let mut manager = SceneManager::with_default();
    manager
        .restore_partition(Vec::new())
        .expect("an empty partition");
    check(&manager);
    let zone_id = manager
        .create_zone(&SceneId::DEFAULT, "Desk".to_owned(), None, (640, 360))
        .expect("the first zone");
    check(&manager);
    let record = &manager.zone_records()[0];
    assert_eq!((record.id, record.role), (zone_id, ZoneRole::Primary));
    assert_eq!(
        (record.layout.canvas_width, record.layout.canvas_height),
        (640, 360)
    );

    manager.restore_partition(Vec::new()).expect("empty again");
    let applied = manager
        .upsert_primary_zone(&effect("aurora"), HashMap::new(), None, layout(&[KEYS]))
        .expect("an apply makes the zone it needs")
        .clone();
    check(&manager);
    assert_eq!(applied.role, ZoneRole::Primary);
    assert_eq!(members(&applied.layout), vec![KEYS]);
}

/// An effect is a look, and a look never says which outputs a zone has. The
/// layout an apply brings is for the zone it may have to make.
#[test]
fn an_effect_leaves_the_outputs_of_the_zone_it_lands_in_alone() {
    let mut manager = SceneManager::with_default();
    manager
        .upsert_primary_zone(&effect("aurora"), HashMap::new(), None, layout(&[KEYS]))
        .expect("an apply makes the zone it needs");
    manager.sync_primary_zone_layout(&layout(&[KEYS, STRIP]));
    let followed = manager.zone_records()[0].clone();

    let applied = manager
        .upsert_primary_zone(&effect("plasma"), HashMap::new(), None, layout(&[KEYS]))
        .expect("apply to the primary zone")
        .clone();
    check(&manager);
    assert_eq!(manager.zone_records(), [followed]);
    assert_eq!(members(&applied.layout), vec![KEYS, STRIP]);
}

// ── Following the active layout ──────────────────────────────────────────

/// On 2026-12-06 the owner's rig lost 25 outputs this way: a fold deleted the
/// last custom zones, and the next scene switch rebuilt the primary zone from
/// a named layout that only knew the PC.
#[test]
fn deleting_the_last_custom_zone_unassigns_its_outputs_and_moves_no_other() {
    let mut rig = rig();
    let stale = layout(&[KEYS]);
    rig.activate(rig.studio);
    assert!(rig.manager.followed_primary_zone().is_none());
    assert!(
        !rig.manager.sync_primary_zone_layout(&stale),
        "a split rig keeps its own members"
    );
    let mut placed = rig.live_zone(rig.desk).layout.clone();
    placed.zones[2].position = NormalizedPosition::new(0.05, 0.95);
    rig.manager
        .update_zone_layout(&rig.studio, rig.desk, placed)
        .expect("place the strip");
    let desk = rig.resolved(rig.desk);

    rig.manager
        .delete_zone(&rig.studio, rig.theater, &ScreenSurfaces::new())
        .expect("delete the last custom zone");
    check(&rig.manager);

    // The commit that deletes the zone writes this into the active layout.
    let active = rig
        .manager
        .followed_primary_zone()
        .expect("the primary zone follows the active layout now")
        .layout
        .clone();
    assert!(!rig.manager.sync_primary_zone_layout(&active));
    for scene in [rig.movie, SceneId::DEFAULT, rig.studio] {
        let _ = rig.manager.activate(&scene, None);
        rig.manager.sync_primary_zone_layout(&active);
        check(&rig.manager);
    }

    assert_eq!(rig.resolved(rig.desk), desk, "no other output changed");
    let held = members(&rig.manager.zone_records()[0].layout);
    assert!(!held.contains(&TV) && !held.contains(&SHELF));
}

#[test]
fn whether_the_primary_zone_follows_the_layout_does_not_depend_on_the_scene() {
    let mut rig = rig();
    rig.activate(rig.studio);
    rig.manager
        .delete_zone(&rig.studio, rig.theater, &ScreenSurfaces::new())
        .expect("one zone left");
    assert!(rig.manager.followed_primary_zone().is_some());
    let attic = rig
        .manager
        .create_zone(&rig.studio, "Attic".to_owned(), None, CANVAS)
        .expect("a custom zone");
    for scene in [SceneId::DEFAULT, rig.studio] {
        rig.activate(scene);
        assert!(rig.manager.followed_primary_zone().is_none());
    }
    rig.manager
        .delete_zone(&rig.studio, attic, &ScreenSurfaces::new())
        .expect("delete it");
    assert!(rig.manager.followed_primary_zone().is_some());
}

// ── Any sequence of operations ───────────────────────────────────────────

/// A small repeatable generator.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("31 bits") % sides
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.roll(items.len())].clone())
    }

    fn some<T: Clone>(&mut self, items: &[T]) -> Vec<T> {
        items
            .iter()
            .filter(|_| self.roll(2) == 0)
            .cloned()
            .collect()
    }
}

/// Everything a refused operation has to leave alone.
fn state(manager: &SceneManager) -> (Vec<ZoneRecord>, Vec<Scene>, Vec<StackEntry>) {
    let mut scenes = manager.list().into_iter().cloned().collect::<Vec<_>>();
    scenes.sort_by_key(|scene| scene.id.0);
    (
        manager.zone_records().to_vec(),
        scenes,
        manager.priority_stack().entries().to_vec(),
    )
}

/// Run one random public operation. Returns what it was and whether it was
/// accepted.
fn step(manager: &mut SceneManager, dice: &mut Dice, pump: DeviceId) -> (&'static str, bool) {
    let mut scenes = manager
        .list()
        .iter()
        .map(|scene| scene.id)
        .collect::<Vec<_>>();
    scenes.sort_by_key(|id| id.0);
    let active = *manager.active_scene_id().expect("active");
    let scene_id = if dice.roll(2) == 0 {
        active
    } else {
        dice.pick(&scenes).expect("a scene")
    };
    let zones = manager
        .zone_records()
        .iter()
        .map(|record| record.id)
        .collect::<Vec<_>>();
    let zone_id = dice.pick(&zones).expect("a zone");
    let names = ["Desk", "Theater", "Hallway", "Attic", " attic"];
    match dice.roll(24) {
        0 | 1 => (
            "create_zone",
            manager
                .create_zone(
                    &scene_id,
                    dice.pick(&names).expect("a name").to_owned(),
                    None,
                    CANVAS,
                )
                .is_ok(),
        ),
        2 => (
            "delete_zone",
            manager
                .delete_zone(&scene_id, zone_id, &ScreenSurfaces::new())
                .is_ok(),
        ),
        3 => (
            "update_zone_meta",
            manager
                .update_zone_meta(
                    &scene_id,
                    zone_id,
                    ZoneMetaPatch {
                        name: dice.pick(&names).map(str::to_owned),
                        make_primary: Some(dice.roll(2) == 0),
                        index: Some(dice.roll(5)),
                        brightness: (dice.roll(2) == 0).then_some(0.5),
                        ..ZoneMetaPatch::default()
                    },
                )
                .is_ok(),
        ),
        4 => (
            "toggle",
            manager
                .update_zone_meta(
                    &scene_id,
                    zone_id,
                    ZoneMetaPatch {
                        enabled: Some(dice.roll(2) == 0),
                        ..ZoneMetaPatch::default()
                    },
                )
                .is_ok(),
        ),
        5..=7 => {
            let outputs = dice
                .some(&OUTPUTS)
                .into_iter()
                .map(output)
                .collect::<Vec<_>>();
            let placement = if dice.roll(2) == 0 {
                OutputPlacement::AutoGrid
            } else {
                OutputPlacement::Preserve
            };
            (
                "assign_outputs",
                manager
                    .assign_outputs_to_zone(&scene_id, zone_id, outputs, placement)
                    .is_ok(),
            )
        }
        8 => (
            "unassign_output",
            manager
                .unassign_output(&scene_id, dice.pick(&OUTPUTS).expect("an output"))
                .is_ok(),
        ),
        9 => {
            let mut next = layout(&dice.some(&OUTPUTS));
            next.canvas_width += u32::try_from(dice.roll(3)).expect("small");
            let (prepared, _) = manager.resolved_zones_for_primary_layout(&next);
            manager.sync_primary_zone_layout(&next);
            let leds = |zones: &[Zone]| {
                zones
                    .iter()
                    .filter(|zone| zone.is_led_zone())
                    .map(Zone::record)
                    .collect::<Vec<_>>()
            };
            assert_eq!(leds(&manager.resolved_zones()), leds(&prepared));
            ("sync_layout", true)
        }
        10 => {
            let record = manager
                .zone_records()
                .iter()
                .find(|record| record.id == zone_id)
                .expect("record");
            let mut next = record.layout.clone();
            next.zones.reverse();
            (
                "update_zone_layout",
                manager.update_zone_layout(&scene_id, zone_id, next).is_ok(),
            )
        }
        11 | 12 => ("activate", manager.activate(&scene_id, None).is_ok()),
        13 => {
            let subset = dice.some(&zones);
            (
                "activate_zones",
                manager.activate_zones(&scene_id, &subset, None).is_ok(),
            )
        }
        14 => {
            let before = owners(manager);
            let change = if dice.roll(2) == 0 {
                manager.deactivate_current()
            } else {
                manager.deactivate(&scene_id)
            };
            assert_eq!(change.zones, changed(&before, manager));
            ("deactivate", true)
        }
        15 => {
            let before = owners(manager);
            let change = manager.release_zones(&scene_id, &dice.some(&zones));
            assert_eq!(change.zones, changed(&before, manager));
            ("release_zones", true)
        }
        16 | 17 => {
            let held = manager
                .zone_records()
                .iter()
                .find(|record| record.id == zone_id)
                .map(|record| members(&record.layout))
                .unwrap_or_default();
            let layer = layer(&dice.some(&held));
            (
                "insert_layer",
                manager
                    .insert_zone_layer(scene_id, zone_id, layer, None, None)
                    .is_ok(),
            )
        }
        18 => (
            "apply_effect",
            manager
                .apply_effect_to_zone(zone_id, &effect("aurora"), HashMap::new(), None)
                .is_ok(),
        ),
        19 => {
            let mut scene = manager.active_scene().expect("live").clone();
            scene.id = SceneId::new();
            scene.kind = hypercolor_types::scene::SceneKind::Named;
            scene.zones.retain(|_| dice.roll(3) != 0);
            if dice.roll(3) == 0 {
                scene.mutation_mode = SceneMutationMode::Snapshot;
            }
            scene.priority = dice
                .pick(&[
                    ScenePriority::AMBIENT,
                    ScenePriority::USER,
                    ScenePriority::ALERT,
                ])
                .expect("a priority");
            ("snapshot", manager.create(scene).is_ok())
        }
        20 => {
            let mut scene = manager.get(&scene_id).expect("stored").clone();
            let fresh = manager
                .zone_records()
                .iter()
                .filter(|record| zone(&scene, record.id).is_none())
                .map(|record| record.with_look(ZoneLook::default()))
                .collect::<Vec<_>>();
            scene.zones.retain(|_| dice.roll(3) != 0);
            scene.zones.extend(dice.some(&fresh));
            ("update", manager.update(scene).is_ok())
        }
        21 | 22 => {
            let held = manager
                .zone_records()
                .iter()
                .flat_map(|record| record.layout.zones.iter().map(|output| (output, record.id)))
                .filter_map(|(held, from)| {
                    let id = OUTPUTS.into_iter().find(|id| *id == held.id)?;
                    Some((id, from))
                })
                .collect::<Vec<_>>();
            let edit = dice
                .some(&held)
                .into_iter()
                .map(|(id, from)| (id, from, dice.pick(&zones).expect("a zone")))
                .collect::<Vec<_>>();
            let plan = edit_members(manager, &edit, None).expect("a fresh plan fits");
            let undo = edit
                .iter()
                .map(|(id, from, to)| (*id, *to, *from))
                .collect::<Vec<_>>();
            let receipt = plan.iter().map(LayerMove::reversed).collect::<Vec<_>>();
            let mut replayed = manager.clone();
            let replay = edit_members(&mut replayed, &undo, Some(&receipt))
                .and_then(|_| edit_members(&mut replayed, &edit, Some(&plan)));
            // With two owners an undo can also carry a layer that had been
            // dormant in the destination all along. A slot beside it is then
            // not the one the receipt names, and the replay is refused.
            let owners = owners(manager)
                .into_iter()
                .map(|(_, owner)| owner)
                .collect::<HashSet<_>>();
            assert!(owners.len() > 1 || replay.is_ok(), "{replay:?}");
            ("edit_members", true)
        }
        _ => {
            if scenes.len() > 6 {
                return ("delete", manager.delete(&scene_id).is_ok());
            }
            (
                "write_face",
                manager
                    .write_display_zone_face(
                        &scene_id,
                        pump,
                        &effect("clock"),
                        HashMap::new(),
                        DisplayFaceTarget::new(pump),
                    )
                    .is_ok(),
            )
        }
    }
}

fn owners(manager: &SceneManager) -> Vec<(ZoneId, Option<SceneId>)> {
    manager
        .zone_records()
        .iter()
        .map(|record| (record.id, manager.zone_owner(record.id)))
        .collect()
}

fn changed(before: &[(ZoneId, Option<SceneId>)], manager: &SceneManager) -> Vec<ZoneId> {
    before
        .iter()
        .filter(|(zone_id, owner)| manager.zone_owner(*zone_id) != *owner)
        .map(|(zone_id, _)| *zone_id)
        .collect()
}

#[test]
fn no_sequence_of_operations_makes_two_scenes_disagree_about_the_rig() {
    let mut accepted = HashMap::<&str, usize>::new();
    for seed in 0..60 {
        let Rig {
            mut manager, pump, ..
        } = rig();
        let mut dice = Dice(seed);
        if seed % 3 != 0 {
            manager.set_screen_surfaces(pump_surfaces(pump));
        }
        for _ in 0..250 {
            let before = state(&manager);
            let held = manager.screen_placements();
            let (operation, landed) = step(&mut manager, &mut dice, pump);
            check(&manager);
            if landed {
                *accepted.entry(operation).or_default() += 1;
            } else {
                assert_eq!(
                    state(&manager),
                    before,
                    "a refused {operation} changes nothing (seed {seed})"
                );
            }

            manager.settle_screens(&held);
            check(&manager);
            assert!(
                !manager
                    .settle_screens(&manager.screen_placements())
                    .changed(),
                "settling twice changes nothing after {operation} (seed {seed})"
            );

            let stack = manager.priority_stack().entries().to_vec();
            let shown = manager.resolved_zones();
            manager.restore_stack(stack.clone());
            assert_eq!(manager.priority_stack().entries(), stack);
            assert_eq!(manager.resolved_zones(), shown);
        }
    }
    assert_eq!(
        accepted.len(),
        19,
        "every operation ran at least once: {accepted:?}"
    );
}

// ── The stack, zone by zone ──────────────────────────────────────────────

/// One scene in one zone's stack, and what was turned there since.
#[derive(Debug, Clone, PartialEq)]
struct Claim {
    scene: SceneId,
    /// The priority it was put on with, then when.
    rank: (ScenePriority, u64),
    brightness: Option<f32>,
    enabled: Option<bool>,
}

/// What the scene stack means: every zone has a stack of scenes of its own,
/// highest first, and what happens in one zone is not seen in another. The
/// screens no zone places are one more such zone, and the Default scene is
/// beneath every stack.
#[derive(Debug, Clone, Default)]
struct Stacks {
    zones: BTreeMap<ZoneId, Vec<Claim>>,
    screens: Vec<Claim>,
    clock: u64,
}

impl Stacks {
    fn all(&mut self) -> impl Iterator<Item = &mut Vec<Claim>> {
        self.zones.values_mut().chain([&mut self.screens])
    }

    /// Put a scene on in some zones. It goes to the top of its priority
    /// there, as it was saved, and stays as it is in every other.
    fn put_on(&mut self, scene: &Scene, zones: &[ZoneId], screens: bool) {
        self.clock += 1;
        let claim = Claim {
            scene: scene.id,
            rank: (scene.priority, self.clock),
            brightness: None,
            enabled: None,
        };
        for zone_id in zones {
            Self::place(self.zones.entry(*zone_id).or_default(), claim.clone());
        }
        if screens {
            Self::place(&mut self.screens, claim);
        }
    }

    fn place(stack: &mut Vec<Claim>, claim: Claim) {
        stack.retain(|held| held.scene != claim.scene);
        stack.push(claim);
        stack.sort_by_key(|claim| std::cmp::Reverse(claim.rank));
    }

    /// Take the zones back from every scene a user put on.
    fn put_default_on(&mut self, zones: &[ZoneId], screens: bool) {
        let outranks = |claim: &Claim| claim.rank.0 > ScenePriority::USER;
        for zone_id in zones {
            self.zones.entry(*zone_id).or_default().retain(outranks);
        }
        if screens {
            self.screens.retain(outranks);
        }
    }

    fn release(&mut self, scene: SceneId, zones: &[ZoneId]) {
        for zone_id in zones {
            let stack = self.zones.entry(*zone_id).or_default();
            stack.retain(|claim| claim.scene != scene);
        }
    }

    fn take_off(&mut self, scene: SceneId) {
        for stack in self.all() {
            stack.retain(|claim| claim.scene != scene);
        }
    }

    /// Give a scene the zones its document now has. One that was on in all
    /// it had is on in the new ones too, where it was first put on.
    fn edit(&mut self, scene: SceneId, had: &BTreeSet<ZoneId>, has: &BTreeSet<ZoneId>) {
        let on_in = |stack: &Vec<Claim>| stack.iter().any(|claim| claim.scene == scene);
        let whole = had.iter().all(|id| self.zones.get(id).is_some_and(on_in));
        let first = self
            .all()
            .flat_map(|stack| stack.iter())
            .filter(|claim| claim.scene == scene)
            .min_by_key(|claim| claim.rank)
            .cloned();
        let lost = had.difference(has).copied().collect::<Vec<_>>();
        self.release(scene, &lost);
        if let Some(first) = first.filter(|_| whole) {
            for zone_id in has.difference(had) {
                let claim = Claim {
                    brightness: None,
                    enabled: None,
                    ..first.clone()
                };
                Self::place(self.zones.entry(*zone_id).or_default(), claim);
            }
        }
    }

    /// The scene that was put on last, of those with the highest priority.
    fn top(&mut self) -> SceneId {
        self.all()
            .filter_map(|stack| stack.first())
            .max_by_key(|claim| claim.rank)
            .map_or(SceneId::DEFAULT, |claim| claim.scene)
    }
}

/// A rig of four zones and one screen no zone places, and the stacks its
/// manager should amount to.
struct Modeled {
    manager: SceneManager,
    stacks: Stacks,
    primary: ZoneId,
    pump: DeviceId,
}

impl Modeled {
    fn new(dice: &mut Dice) -> Self {
        let records = ["Desk", "Theater", "Hallway", "Attic"]
            .into_iter()
            .zip([KEYS, TV, SHELF, STRIP])
            .enumerate()
            .map(|(index, (name, output))| {
                let role = if index == 0 {
                    ZoneRole::Primary
                } else {
                    ZoneRole::Custom
                };
                record(name, role, &[output])
            })
            .collect::<Vec<_>>();
        let primary = records[0].id;
        let mut manager = SceneManager::with_default();
        manager.restore_partition(records).expect("four zones");
        let pump = DeviceId::new();
        manager.set_screen_surfaces(pump_surfaces(pump));
        let mut modeled = Self {
            manager,
            stacks: Stacks::default(),
            primary,
            pump,
        };
        for _ in 0..5 {
            modeled.create(dice);
        }
        modeled
    }

    fn zones(&self) -> Vec<ZoneId> {
        let records = self.manager.zone_records();
        records.iter().map(|record| record.id).collect()
    }

    /// Every scene but the Default, in the order they were made.
    fn named(&self) -> Vec<SceneId> {
        let mut ids = self
            .manager
            .list()
            .iter()
            .map(|scene| scene.id)
            .filter(|id| !id.is_default())
            .collect::<Vec<_>>();
        ids.sort_by_key(|id| id.0);
        ids
    }

    fn looks(&self, dice: &mut Dice) -> Vec<Zone> {
        dice.some(self.manager.zone_records())
            .iter()
            .map(|record| record.with_look(look(vec![layer(&[])])))
            .collect()
    }

    fn priority(dice: &mut Dice) -> ScenePriority {
        dice.pick(&[
            ScenePriority::AMBIENT,
            ScenePriority::USER,
            ScenePriority::USER,
            ScenePriority::ALERT,
        ])
        .expect("a priority")
    }

    fn create(&mut self, dice: &mut Dice) {
        let mut scene = make_scene("Scene");
        scene.zones = self.looks(dice);
        scene.priority = Self::priority(dice);
        if dice.roll(2) == 0 {
            scene
                .zones
                .push(stored_display_zone(&pump_surfaces(self.pump)["usb:pump"]));
        }
        if dice.roll(3) != 0 {
            scene.mutation_mode = SceneMutationMode::Snapshot;
        }
        self.manager.create(scene).expect("a scene");
    }

    fn stored(&self, id: SceneId) -> Scene {
        self.manager.get(&id).expect("a stored scene").clone()
    }

    fn has_face(&self, id: SceneId) -> bool {
        self.stored(id).display_zone_for(self.pump).is_some()
    }

    /// Put a scene on, in all of its zones or in some.
    fn activate(&mut self, dice: &mut Dice, some: bool) {
        let ids = [self.named(), vec![SceneId::DEFAULT]].concat();
        let scene = self.stored(dice.pick(&ids).expect("a scene"));
        let held = covered(&scene).into_iter().collect::<Vec<_>>();
        let zones = if some { dice.some(&held) } else { held.clone() };
        let screens = zones == held || zones.contains(&self.primary);
        let accepted = if some {
            self.manager.activate_zones(&scene.id, &zones, None).is_ok()
        } else {
            self.manager.activate(&scene.id, None).is_ok()
        };
        let face = self.has_face(scene.id);
        assert_eq!(accepted, !zones.is_empty() || (!some && face));
        if accepted && scene.id.is_default() {
            self.stacks.put_default_on(&zones, screens);
        } else if accepted {
            self.stacks.put_on(&scene, &zones, screens && face);
        }
    }

    /// Turn a zone, or the screen, the way a light switch does.
    fn turn(&mut self, dice: &mut Dice) {
        let screen = screen_zone_id(self.pump);
        let zone_id = dice
            .pick(&[self.zones(), vec![screen]].concat())
            .expect("a zone");
        let (brightness, enabled) = match dice.roll(3) {
            0 => (Some(0.25), None),
            1 => (None, Some(dice.roll(2) == 0)),
            _ => (Some(0.75), Some(true)),
        };
        let owner = self.manager.zone_owner(zone_id);
        let top = *self.manager.active_scene_id().expect("active");
        let turned = self
            .manager
            .update_zone_meta(&top, zone_id, dials(brightness, enabled));
        if turned.is_err() {
            assert_eq!((zone_id, owner), (screen, None), "no face is showing");
            return;
        }
        let owner = owner.expect("an owner");
        let scene = self.stored(owner);
        if !scene.blocks_runtime_mutation() {
            let look = zone(&scene, zone_id).expect("the owner's look");
            assert!(brightness.is_none_or(|value| (look.brightness - value).abs() < f32::EPSILON));
            assert!(enabled.is_none_or(|value| look.enabled == value));
            return;
        }
        let stack = if zone_id == screen {
            &mut self.stacks.screens
        } else {
            self.stacks.zones.get_mut(&zone_id).expect("a stack")
        };
        let claim = stack
            .iter_mut()
            .find(|claim| claim.scene == owner)
            .expect("the owner is on");
        claim.brightness = brightness.or(claim.brightness);
        claim.enabled = enabled.or(claim.enabled);
    }

    fn step(&mut self, dice: &mut Dice) -> &'static str {
        match dice.roll(17) {
            0..=2 => {
                self.activate(dice, false);
                "activate"
            }
            3..=7 => {
                self.activate(dice, true);
                "activate for zones"
            }
            8 | 9 => {
                let scene = dice.pick(&self.named()).expect("a scene");
                let zones = dice.some(&self.zones());
                self.manager.release_zones(&scene, &zones);
                self.stacks.release(scene, &zones);
                "release"
            }
            10 => {
                self.manager.deactivate_current();
                let top = self.stacks.top();
                self.stacks.take_off(top);
                "deactivate"
            }
            11 => {
                let scene = dice.pick(&self.named()).expect("a scene");
                self.manager.delete(&scene).expect("delete");
                self.stacks.take_off(scene);
                self.create(dice);
                "delete"
            }
            12 | 13 => {
                self.turn(dice);
                "turn"
            }
            14 => {
                let scene = dice.pick(&self.named()).expect("a scene");
                self.manager.deactivate(&scene);
                self.stacks.take_off(scene);
                "take off"
            }
            15 => {
                let mut scene = self.stored(dice.pick(&self.named()).expect("a scene"));
                let had = covered(&scene);
                let kept = dice.some(&scene.zones);
                let gained = self.looks(dice);
                let faces = scene.zones.iter().filter(|zone| !zone.is_led_zone());
                let faces = faces.cloned().collect::<Vec<_>>();
                let fresh = gained.into_iter().filter(|zone| !had.contains(&zone.id));
                scene.zones = kept.into_iter().filter(Zone::is_led_zone).collect();
                scene.zones.extend(fresh);
                scene.zones.extend(faces);
                scene.priority = Self::priority(dice);
                let has = covered(&scene);
                self.stacks.edit(scene.id, &had, &has);
                self.manager.update(scene).expect("an edit");
                "edit"
            }
            _ => {
                let saved =
                    serde_json::to_string(self.manager.priority_stack().entries()).expect("saved");
                self.manager.restore_stack(Vec::new());
                self.manager
                    .restore_stack(serde_json::from_str(&saved).expect("restored"));
                "save and restore"
            }
        }
    }

    /// Compare the manager with the stacks, zone by zone.
    fn compare(&mut self) {
        let manager = &self.manager;
        assert_eq!(manager.active_scene_id(), Some(&self.stacks.top()));
        let live = manager.active_scene().expect("a live scene");
        for zone_id in self.zones() {
            let stack = self.stacks.zones.get(&zone_id).cloned().unwrap_or_default();
            let mut scenes = stack.iter().map(|claim| claim.scene).collect::<Vec<_>>();
            scenes.push(SceneId::DEFAULT);
            assert_eq!(over(manager, zone_id), scenes);
            assert_eq!(manager.zone_owner(zone_id), Some(scenes[0]));
            self.compare_zone(live, zone_id, scenes[0], stack.first());
        }

        // The screen is the primary zone's, unless a scene over that one
        // brought a face.
        let speaks = self
            .stacks
            .zones
            .get(&self.primary)
            .and_then(|stack| stack.first());
        let shown = [speaks, self.stacks.screens.first()]
            .into_iter()
            .flatten()
            .max_by_key(|claim| claim.rank);
        let owner = shown.map_or(SceneId::DEFAULT, |claim| claim.scene);
        assert_eq!(manager.screen_owner(self.pump), Some(owner));
        let screen = screen_zone_id(self.pump);
        assert_eq!(zone(live, screen).is_some(), self.has_face(owner));
        if self.has_face(owner) {
            let claims = &self.stacks.screens;
            let claim = claims.iter().find(|claim| claim.scene == owner);
            self.compare_zone(live, screen, owner, claim);
        }
    }

    fn compare_zone(&self, live: &Scene, zone_id: ZoneId, owner: SceneId, claim: Option<&Claim>) {
        let mut expected = zone(&self.stored(owner), zone_id).expect("a look").clone();
        if let Some(claim) = claim {
            expected.brightness = claim.brightness.unwrap_or(expected.brightness);
            expected.enabled = claim.enabled.unwrap_or(expected.enabled);
        }
        assert_eq!(zone(live, zone_id), Some(&expected));
    }
}

/// The stack is one list for the whole rig, and it has to say the same as a
/// list for each zone would.
#[test]
fn the_stack_is_a_stack_of_scenes_for_every_zone() {
    let mut ran = BTreeMap::<&str, usize>::new();
    let mut split = 0;
    for seed in 0..200 {
        let mut dice = Dice(seed);
        let mut modeled = Modeled::new(&mut dice);
        let mut done = Vec::new();
        for _ in 0..120 {
            let step = modeled.step(&mut dice);
            *ran.entry(step).or_default() += 1;
            done.push(step);
            let compared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                check(&modeled.manager);
                modeled.compare();
            }));
            assert!(compared.is_ok(), "seed {seed}: {done:?}");
            let stack = modeled.manager.priority_stack();
            let places = |scene: &SceneId| stack.of(scene).count();
            split += usize::from(modeled.named().iter().any(|id| places(id) > 1));
        }
    }
    assert_eq!(ran.len(), 9, "every operation ran: {ran:?}");
    assert!(split > 1_000, "scenes were in several places: {split}");
}

#[test]
fn zone_audio_survives_scene_switches_and_partition_restore() {
    use hypercolor_types::scene::ZoneAudio;
    let mut rig = rig();
    rig.activate(rig.studio);
    let before = rig.manager.resolved_zones_revision();
    rig.manager
        .update_zone_meta(
            &rig.studio,
            rig.theater,
            hypercolor_core::scene::ZoneMetaPatch {
                audio: Some(ZoneAudio::None),
                ..Default::default()
            },
        )
        .expect("mute theater");
    assert!(rig.manager.resolved_zones_revision() > before);
    for scene in [rig.movie, SceneId::DEFAULT, rig.studio] {
        rig.activate(scene);
        assert_eq!(rig.resolved(rig.theater).audio, ZoneAudio::None);
        assert!(rig.resolved(rig.desk).audio.is_rig());
    }
    let json = serde_json::to_string(rig.manager.zone_records()).expect("save");
    assert_eq!(json.matches("\"audio\"").count(), 1);
    let records = serde_json::from_str(&json).expect("restore missing audio as rig");
    let mut restored = SceneManager::with_default();
    restored
        .restore_partition(records)
        .expect("restore partition");
    assert_eq!(restored.zone_records(), rig.manager.zone_records());
}
