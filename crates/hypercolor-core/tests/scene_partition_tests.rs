//! How scenes that each carry their own zones come to share one partition:
//! which record a zone is, whose zones become the records, and what every
//! scene keeps.

use std::collections::{BTreeMap, HashMap, HashSet};

use hypercolor_core::scene::partition::{
    AdoptedRig, AdoptedSession, AdoptionReport, DropReason, DroppedZone, RenamedZone,
    adopt_partition, adopt_session, match_zones,
};
use hypercolor_core::scene::screens::screen_zone_id;
use hypercolor_core::scene::{SceneManager, StackEntry, make_scene};
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::{LayerScope, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{
    DisplayFaceTarget, Scene, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneLook, ZoneRecord,
    ZoneRole,
};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, OutputComponent, SamplingMode,
    SpatialLayout, StripDirection,
};
use uuid::Uuid;

// ── Building scenes ─────────────────────────────────────────────────────

const DESK: ZoneId = zone_id(0xd1);
const THEATER: ZoneId = zone_id(0xd2);

const fn zone_id(value: u128) -> ZoneId {
    ZoneId(Uuid::from_u128(value))
}

/// An output that is the only one of its device segment.
fn output(id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: format!("usb:{id}"),
        zone_name: Some("Main".to_owned()),
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.2, 0.2),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Strip {
            count: 4,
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

/// The same LEDs as `output(id)`, as another layout names them.
fn minted(id: &str, as_id: &str) -> Output {
    Output {
        id: as_id.to_owned(),
        ..output(id)
    }
}

/// One of several components on a shared channel.
fn component(id: &str, led_start: u32) -> Output {
    run(id, led_start, 16)
}

/// All of a shared channel, however long it is, from this many samples.
fn whole(id: &str, samples: u32) -> Output {
    Output {
        attachment: None,
        ..run(id, 0, samples)
    }
}

/// `led_count` LEDs of a shared channel.
fn run(id: &str, led_start: u32, led_count: u32) -> Output {
    Output {
        id: id.to_owned(),
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        attachment: Some(OutputComponent {
            template_id: "fan".to_owned(),
            slot_id: "channel-1".to_owned(),
            instance: 0,
            led_start: Some(led_start),
            led_count: Some(led_count),
            led_mapping: None,
        }),
        ..output("hub")
    }
}

fn zone(id: ZoneId, name: &str, role: ZoneRole, outputs: Vec<Output>) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id,
        name: name.to_owned(),
        description: None,
        layers: Vec::new(),
        layout: SpatialLayout {
            id: format!("layout-{id}"),
            name: name.to_owned(),
            description: None,
            canvas_width: 640,
            canvas_height: 480,
            zones: outputs,
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        },
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role,
        controls_version: 0,
        layers_version: 0,
    }
}

fn primary(id: ZoneId, name: &str, outputs: &[&str]) -> Zone {
    let outputs = outputs.iter().map(|id| output(id)).collect();
    zone(id, name, ZoneRole::Primary, outputs)
}

fn custom(id: ZoneId, name: &str, outputs: &[&str]) -> Zone {
    let outputs = outputs.iter().map(|id| output(id)).collect();
    zone(id, name, ZoneRole::Custom, outputs)
}

fn screen(id: ZoneId, device_id: DeviceId) -> Zone {
    Zone {
        display_target: Some(DisplayFaceTarget::new(device_id)),
        ..zone(id, "Pump Face", ZoneRole::Display, Vec::new())
    }
}

fn layer(id: u128) -> SceneLayer {
    SceneLayer::from_effect(
        SceneLayerId::from_uuid(Uuid::from_u128(id)),
        EffectId::new(Uuid::from_u128(id << 32)),
        HashMap::from([("tag".to_owned(), ControlValue::Text(id.to_string()))]),
        HashMap::new(),
        None,
    )
}

fn scoped(id: u128, outputs: &[&str]) -> SceneLayer {
    SceneLayer {
        scope: Some(
            LayerScope {
                outputs: outputs.iter().map(|id| (*id).to_owned()).collect(),
            }
            .normalized(),
        ),
        ..layer(id)
    }
}

fn with_layers(zone: Zone, layers: Vec<SceneLayer>) -> Zone {
    Zone { layers, ..zone }
}

fn scene(id: u128, name: &str, zones: Vec<Zone>) -> Scene {
    Scene {
        id: SceneId(Uuid::from_u128(id)),
        zones,
        ..make_scene(name)
    }
}

fn default_scene(zones: Vec<Zone>) -> Scene {
    Scene {
        id: SceneId::DEFAULT,
        zones,
        ..make_scene("Default")
    }
}

fn adopt(default: &Scene, active: Option<SceneId>, named: &[Scene]) -> AdoptedRig {
    adopt_partition(default.clone(), active, named.to_vec())
}

/// The stack entry of a scene that was activated whole.
fn entry(scene: &Scene, coverage: &[ZoneId]) -> StackEntry {
    StackEntry {
        scene_id: scene.id,
        priority: scene.priority,
        coverage: coverage.iter().copied().collect(),
        screens: true,
        dials: BTreeMap::new(),
    }
}

fn records(zones: &[Zone]) -> Vec<ZoneRecord> {
    zones.iter().map(Zone::record).collect()
}

/// Each record's id, name and member ids.
fn partition(records: &[ZoneRecord]) -> Vec<(ZoneId, &str, Vec<&str>)> {
    records
        .iter()
        .map(|record| (record.id, record.name.as_str(), members(&record.layout)))
        .collect()
}

fn members(layout: &SpatialLayout) -> Vec<&str> {
    layout
        .zones
        .iter()
        .map(|output| output.id.as_str())
        .collect()
}

fn layer_ids(zone: &Zone) -> Vec<u128> {
    zone.layers
        .iter()
        .map(|layer| layer.id.as_uuid().as_u128())
        .collect()
}

fn zone_ids(scene: &Scene) -> Vec<ZoneId> {
    scene.zones.iter().map(|zone| zone.id).collect()
}

/// A scene that divides the rig between a desk and a theater.
fn studio() -> Scene {
    scene(
        0x10,
        "Studio",
        vec![
            with_layers(
                primary(DESK, "Desk", &["keys", "mouse", "strip"]),
                vec![layer(1), scoped(2, &["keys"])],
            ),
            with_layers(
                custom(THEATER, "Theater", &["sofa", "shelf"]),
                vec![layer(3)],
            ),
        ],
    )
}

// ── Which record a zone is ──────────────────────────────────────────────

#[test]
fn an_id_outranks_role_name_and_outputs() {
    let rig = records(&[
        primary(DESK, "Desk", &["keys", "mouse"]),
        custom(THEATER, "Theater", &["sofa"]),
    ]);
    let zones = [
        primary(THEATER, "Desk", &["keys", "mouse"]),
        custom(zone_id(9), "Theater", &["sofa"]),
    ];

    assert_eq!(
        match_zones(&rig, &zones),
        [Some(1), None],
        "the theater is taken by id, so the zone that only shares its name gets nothing"
    );
}

#[test]
fn a_primary_zone_is_the_primary_record_before_names_are_compared() {
    let rig = records(&[
        primary(DESK, "Desk", &["keys"]),
        custom(THEATER, "Theater", &["sofa"]),
    ]);
    let zones = [
        custom(zone_id(8), "Desk", &["sofa"]),
        primary(zone_id(9), "Theater", &["sofa"]),
    ];

    assert_eq!(match_zones(&rig, &zones), [Some(1), Some(0)]);
}

#[test]
fn names_are_compared_without_case_or_surrounding_spaces() {
    let rig = records(&[
        primary(DESK, "Desk", &["keys"]),
        custom(THEATER, "Theater", &["sofa"]),
    ]);

    assert_eq!(
        match_zones(&rig, &[custom(zone_id(9), " THEATER ", &["keys"])]),
        [Some(1)]
    );
}

#[test]
fn half_of_a_zones_outputs_are_enough_and_less_is_not() {
    let rig = records(&[
        primary(DESK, "Desk", &["keys"]),
        custom(THEATER, "Theater", &["sofa", "shelf"]),
    ]);
    let zones = |outputs: &[&str]| [custom(zone_id(9), "Cinema", outputs)];

    assert_eq!(
        match_zones(&rig, &zones(&["sofa", "shelf", "lamp", "tv"])),
        [Some(1)]
    );
    assert_eq!(match_zones(&rig, &zones(&["sofa", "lamp", "tv"])), [None]);
    assert_eq!(match_zones(&rig, &zones(&[])), [None]);
}

#[test]
fn the_zone_that_shares_more_outputs_takes_the_record_in_any_order() {
    let rig = records(&[primary(DESK, "Desk", &["keys", "mouse", "strip"])]);
    let small = custom(zone_id(1), "Small", &["keys"]);
    let large = custom(zone_id(2), "Large", &["mouse", "strip"]);

    assert_eq!(
        match_zones(&rig, &[small.clone(), large.clone()]),
        [None, Some(0)]
    );
    assert_eq!(match_zones(&rig, &[large, small]), [Some(0), None]);
}

#[test]
fn outputs_are_the_same_lights_under_another_layouts_ids() {
    let rig = records(&[
        primary(DESK, "Desk", &["keys"]),
        custom(THEATER, "Theater", &["sofa", "shelf"]),
    ]);
    let renamed = zone(
        zone_id(9),
        "Cinema",
        ZoneRole::Custom,
        vec![minted("sofa", "out-1"), minted("shelf", "out-2")],
    );

    assert_eq!(match_zones(&rig, &[renamed]), [Some(1)]);
}

#[test]
fn components_on_one_channel_are_the_same_lights_only_where_they_overlap() {
    let rig = records(&[zone(
        DESK,
        "Front",
        ZoneRole::Primary,
        vec![component("front-fan", 0)],
    )]);
    let matched = |output| {
        match_zones(
            &rig,
            &[zone(THEATER, "Fans", ZoneRole::Custom, vec![output])],
        )
    };

    assert_eq!(matched(component("back-fan", 16)), [None]);
    assert_eq!(matched(component("wider-fan", 8)), [Some(0)]);
    assert_eq!(
        matched(minted("hub", "whole-channel")),
        [Some(0)],
        "an output that is no component has the whole channel"
    );
}

#[test]
fn a_display_zone_is_no_record() {
    let rig = records(&[primary(DESK, "Pump Face", &["keys"])]);

    assert_eq!(
        match_zones(&rig, &[screen(DESK, DeviceId::new())]),
        [None],
        "not even by id or name"
    );
}

// ── Whose zones become the records ──────────────────────────────────────

#[test]
fn the_active_scenes_zones_become_the_rigs_and_the_others_keep_their_looks() {
    let case = Zone {
        brightness: 0.4,
        enabled: false,
        ..with_layers(
            primary(zone_id(1), "Case", &["keys", "gone"]),
            vec![layer(5), scoped(6, &["gone"])],
        )
    };
    let inverted = scene(
        0x11,
        "Inverted",
        vec![
            case.clone(),
            with_layers(custom(zone_id(2), "Accents", &[]), vec![layer(7)]),
        ],
    );
    let movie = scene(
        0x12,
        "Movie",
        vec![primary(zone_id(3), "Main", &["keys", "mouse"])],
    );
    let default = default_scene(vec![primary(zone_id(4), "Main", &["keys", "mouse"])]);
    let studio = studio();

    let rig = adopt(
        &default,
        Some(studio.id),
        &[inverted.clone(), studio.clone(), movie.clone()],
    );

    assert_eq!(rig.records, records(&studio.zones));
    assert_eq!(rig.source, Some(studio.id));
    assert_eq!(
        rig.named_scenes[1], studio,
        "the active scene is whole, ids included"
    );
    assert_eq!(
        rig.named_scenes[0].zones,
        [studio.zones[0].record().with_look(case.look())],
        "the layer scoped to an output the desk lacks stays, dormant"
    );
    assert_eq!(zone_ids(&rig.named_scenes[2]), [DESK]);
    assert_eq!(zone_ids(&rig.default_scene), [DESK, THEATER]);
    assert_eq!(
        rig.default_scene.zones[1].look(),
        ZoneLook::default(),
        "the Default scene says something about every zone"
    );
    assert_eq!(
        rig.stack,
        [
            entry(&studio, &[DESK, THEATER]),
            entry(&default, &[DESK, THEATER])
        ],
        "highest first"
    );
    assert_eq!(
        rig.report,
        AdoptionReport {
            dropped: vec![DroppedZone {
                scene_id: inverted.id,
                scene_name: "Inverted".to_owned(),
                zone_id: zone_id(2),
                zone_name: "Accents".to_owned(),
                layers: 1,
                layers_kept: 0,
                members: 0,
                reason: DropReason::NoRecord,
            }],
            ..AdoptionReport::default()
        }
    );
}

#[test]
fn a_divided_scene_keeps_its_zones_whichever_scene_is_on_screen() {
    let studio = studio();
    let movie = scene(
        0x12,
        "Movie",
        vec![
            primary(zone_id(3), "Main", &["keys", "mouse"]),
            with_layers(custom(zone_id(5), "Accents", &[]), vec![layer(9)]),
        ],
    );
    let default = default_scene(vec![primary(zone_id(4), "Main", &["keys"])]);
    let missing = SceneId(Uuid::from_u128(0xff));

    for active in [
        Some(studio.id),
        Some(movie.id),
        Some(SceneId::DEFAULT),
        Some(missing),
        None,
    ] {
        let rig = adopt(&default, active, &[movie.clone(), studio.clone()]);

        assert_eq!(rig.records, records(&studio.zones), "active: {active:?}");
        assert_eq!(rig.named_scenes[1], studio, "active: {active:?}");
    }
}

#[test]
fn the_scene_on_screen_keeps_showing_what_it_shows_on_another_scenes_zones() {
    let shown = Zone {
        brightness: 0.5,
        ..with_layers(
            primary(
                zone_id(3),
                "Main",
                &["keys", "mouse", "strip", "sofa", "shelf", "lamp"],
            ),
            vec![
                layer(20),
                scoped(21, &["keys"]),
                scoped(22, &["shelf", "strip"]),
            ],
        )
    };
    let default = Scene {
        unassigned_behavior: UnassignedBehavior::Fallback(shown.id),
        ..default_scene(vec![shown])
    };

    let rig = adopt(&default, None, &[studio()]);

    assert_eq!(
        partition(&rig.records),
        [
            (DESK, "Desk", vec!["keys", "mouse", "strip", "lamp"]),
            (THEATER, "Theater", vec!["sofa", "shelf"]),
        ],
        "the lamp only the Default scene lit stays in a zone"
    );
    let [desk, theater] = rig.default_scene.zones.as_slice() else {
        panic!("two zones: {:?}", zone_ids(&rig.default_scene));
    };
    assert_eq!(layer_ids(desk), [20, 21, 22]);
    assert!((theater.brightness - 0.5).abs() < f32::EPSILON);
    assert_eq!(
        theater
            .layers
            .iter()
            .map(SceneLayer::effect_id)
            .collect::<Vec<_>>(),
        [layer(20).effect_id(), layer(22).effect_id()],
        "the keyboard's layer is not the theater's"
    );
    assert!(
        theater
            .layers
            .iter()
            .all(|copy| desk.layers.iter().all(|original| original.id != copy.id)),
        "a copied layer is a layer of its own"
    );
    assert_eq!(
        rig.default_scene.unassigned_behavior,
        UnassignedBehavior::Fallback(DESK)
    );
    assert!(rig.report.is_empty(), "{:?}", rig.report);
}

/// A scene that gives one zone a run of the hub's LEDs and the other a lamp.
fn hub_and_lamp(hub: Vec<Output>) -> Scene {
    scene(
        0x10,
        "Divided",
        vec![
            zone(DESK, "Desk", ZoneRole::Primary, hub),
            custom(THEATER, "Theater", &["lamp"]),
        ],
    )
}

#[test]
fn zones_that_hold_only_some_leds_of_an_output_do_not_become_the_rigs() {
    for (shown, what) in [
        (run("strip", 0, 32), "a longer run"),
        (run("strip", 8, 16), "a run that starts further on"),
        (whole("strip", 32), "the whole channel"),
        (
            whole("strip", 16),
            "the whole channel, which the few samples are stretched over",
        ),
    ] {
        let default = default_scene(vec![with_layers(
            zone(zone_id(3), "Main", ZoneRole::Primary, vec![shown]),
            vec![layer(20)],
        )]);

        let rig = adopt(&default, None, &[hub_and_lamp(vec![component("fan", 0)])]);

        assert_eq!(
            partition(&rig.records),
            [(zone_id(3), "Main", vec!["strip"])],
            "{what}: every LED that was lit has a place"
        );
        assert_eq!(rig.default_scene, default, "{what}");
    }
}

#[test]
fn an_output_is_held_when_several_others_have_its_leds_between_them() {
    let default = default_scene(vec![with_layers(
        zone(
            zone_id(3),
            "Main",
            ZoneRole::Primary,
            vec![run("strip", 0, 32)],
        ),
        vec![layer(20)],
    )]);

    let rig = adopt(
        &default,
        None,
        &[hub_and_lamp(vec![
            component("back-fan", 16),
            component("front-fan", 0),
        ])],
    );

    assert_eq!(
        partition(&rig.records),
        [
            (DESK, "Desk", vec!["back-fan", "front-fan"]),
            (THEATER, "Theater", vec!["lamp"])
        ]
    );
    assert_eq!(layer_ids(&rig.default_scene.zones[0]), [20]);
}

/// An output keeps its id when its component is resized, in the layout that
/// is being edited and in no other.
#[test]
fn an_output_has_the_leds_it_has_on_screen() {
    let default = default_scene(vec![with_layers(
        zone(
            zone_id(3),
            "Main",
            ZoneRole::Primary,
            vec![run("front-fan", 0, 24), run("back-fan", 24, 24)],
        ),
        vec![layer(20)],
    )]);

    let rig = adopt(
        &default,
        None,
        &[hub_and_lamp(vec![
            component("front-fan", 0),
            component("back-fan", 16),
        ])],
    );

    assert_eq!(
        partition(&rig.records),
        [
            (DESK, "Desk", vec!["front-fan", "back-fan"]),
            (THEATER, "Theater", vec!["lamp"])
        ]
    );
    assert_eq!(rig.records[0].layout.zones, default.zones[0].layout.zones);

    // A component the scene on screen does not know is in the way.
    let rig = adopt(
        &default,
        None,
        &[hub_and_lamp(vec![
            component("front-fan", 0),
            component("pump", 32),
        ])],
    );
    assert_eq!(
        partition(&rig.records),
        [(zone_id(3), "Main", vec!["front-fan", "back-fan"])]
    );
}

#[test]
fn a_scoped_layer_tells_components_on_one_channel_apart_by_their_leds() {
    let default = default_scene(vec![with_layers(
        zone(
            zone_id(3),
            "Main",
            ZoneRole::Primary,
            vec![component("out-1", 0), component("out-2", 16)],
        ),
        vec![layer(20), scoped(21, &["out-2"])],
    )]);
    let divided = scene(
        0x10,
        "Divided",
        vec![
            zone(
                DESK,
                "Front",
                ZoneRole::Primary,
                vec![component("front-fan", 0)],
            ),
            zone(
                THEATER,
                "Back",
                ZoneRole::Custom,
                vec![component("back-fan", 16)],
            ),
        ],
    );

    let rig = adopt(&default, None, std::slice::from_ref(&divided));

    assert_eq!(rig.records, records(&divided.zones));
    let back = &rig.default_scene.zones[1];
    assert_eq!(
        back.layers
            .iter()
            .map(|layer| (layer.effect_id(), layer.scope.clone()))
            .collect::<Vec<_>>(),
        [
            (layer(20).effect_id(), None),
            (layer(21).effect_id(), scoped(21, &["back-fan"]).scope),
        ]
    );
}

/// A layer on two components is a layer on the one they make together.
#[test]
fn components_that_are_one_in_another_scene_do_not_cost_it_its_zones() {
    let default = default_scene(vec![with_layers(
        zone(
            zone_id(3),
            "Main",
            ZoneRole::Primary,
            vec![component("left", 0), component("right", 16)],
        ),
        vec![scoped(21, &["left", "right"])],
    )]);
    let mut divided = hub_and_lamp(vec![run("ring", 0, 32)]);
    divided.zones[1].layers = vec![layer(30)];

    let rig = adopt(&default, None, std::slice::from_ref(&divided));

    assert_eq!(rig.records, records(&divided.zones));
    assert_eq!(rig.named_scenes, [divided.clone()]);
    for led in 0..32 {
        assert_eq!(
            shown_on(&rig.default_scene, "usb:hub", led),
            shown_on(&default, "usb:hub", led)
        );
    }

    // On one of the two it cannot be a layer on the ring.
    let mut default = default;
    default.zones[0].layers = vec![scoped(21, &["left"])];
    let rig = adopt(&default, None, &[divided]);
    assert_eq!(rig.default_scene, default);
}

#[test]
fn an_active_scene_nobody_has_leaves_the_default_scene_on_screen() {
    let default = default_scene(vec![primary(DESK, "Desk", &["keys"])]);
    let missing = SceneId(Uuid::from_u128(0xff));

    let rig = adopt(&default, Some(missing), &[]);

    assert_eq!(rig.default_scene, default);
    assert_eq!(rig.stack, [entry(&default, &[DESK])]);
    assert_eq!(rig.report.missing_active_scene, Some(missing));
}

#[test]
fn a_session_that_was_lost_does_not_cost_the_saved_scenes_their_outputs() {
    let fresh = default_scene(vec![primary(zone_id(4), "Main", &[])]);
    let older = scene(
        0x12,
        "Older",
        vec![primary(zone_id(3), "Main", &["keys", "mouse"])],
    );
    let fuller = scene(
        0x13,
        "Fuller",
        vec![primary(zone_id(5), "All", &["keys", "mouse", "strip"])],
    );

    let rig = adopt(&fresh, None, &[older, fuller.clone()]);

    assert_eq!(rig.records, records(&fuller.zones));
    assert_eq!(zone_ids(&rig.default_scene), [zone_id(5)]);
}

#[test]
fn a_scene_that_covers_part_of_the_rig_does_not_shrink_it() {
    let hall = custom(zone_id(0xd3), "Hall", &["lamp"]);
    let mut zones = studio().zones;
    zones.push(hall);
    let default = default_scene(zones);
    let mut evening = scene(0x20, "Evening", default.zones[..2].to_vec());
    evening.zones[1].layers = vec![layer(30)];
    let theater_only = scene(0x21, "Film", default.zones[1..2].to_vec());
    let named = [evening, theater_only];

    for active in [None, Some(named[0].id), Some(named[1].id)] {
        let rig = adopt(&default, active, &named);

        assert_eq!(rig.records, records(&default.zones), "active: {active:?}");
        assert_eq!(rig.default_scene, default);
        assert_eq!(rig.named_scenes, named);
        assert!(rig.report.is_empty(), "{:?}", rig.report);
    }
}

#[test]
fn scenes_without_an_led_zone_make_no_records() {
    let device = DeviceId::new();
    let faces = scene(0x20, "Faces", vec![screen(zone_id(1), device)]);
    let blank = scene(0x21, "Blank", Vec::new());

    let rig = adopt(
        &default_scene(Vec::new()),
        Some(faces.id),
        &[faces.clone(), blank.clone()],
    );
    assert!(rig.records.is_empty());
    assert_eq!(rig.source, None);
    assert_eq!(
        rig.stack
            .iter()
            .map(|entry| entry.scene_id)
            .collect::<Vec<_>>(),
        [faces.id, SceneId::DEFAULT],
        "a scene that stores a screen still shows it"
    );

    let rig = adopt(&default_scene(Vec::new()), Some(blank.id), &[blank]);
    assert_eq!(
        rig.stack.len(),
        1,
        "a scene with nothing in it shows nothing"
    );
}

/// v0.10.0 let a scene with no LED zone take the whole rig, which left it
/// dark.
#[test]
fn a_scene_without_an_led_zone_keeps_every_zone_dark() {
    let device = DeviceId::new();
    let face = with_layers(screen(zone_id(1), device), vec![layer(40)]);
    let default = default_scene(studio().zones);

    for zones in [Vec::new(), vec![face]] {
        let screens = zones.len();
        let blackout = scene(0x21, "Blackout", zones);

        let rig = adopt(&default, Some(blackout.id), std::slice::from_ref(&blackout));

        assert_eq!(rig.default_scene, default);
        let dark = &rig.named_scenes[0];
        assert_eq!(dark.zones.len(), 2 + screens);
        assert_eq!(
            led_zones(dark)
                .iter()
                .map(|zone| (zone.id, zone.look()))
                .collect::<Vec<_>>(),
            [(DESK, ZoneLook::default()), (THEATER, ZoneLook::default())]
        );
        assert_eq!(
            rig.stack,
            [
                entry(&blackout, &[DESK, THEATER]),
                entry(&default, &[DESK, THEATER])
            ]
        );
    }
}

// ── A session over zones that are settled ───────────────────────────────

#[test]
fn a_session_zone_keeps_its_look_when_the_zone_has_other_outputs_now() {
    let default = default_scene(vec![Zone {
        brightness: 0.5,
        ..with_layers(
            primary(DESK, "Desk", &["keys"]),
            vec![layer(20), scoped(21, &["keys"])],
        )
    }]);
    let moved = [
        primary(DESK, "Desk", &["lamp"]),
        custom(THEATER, "Theater", &["keys"]),
    ];

    for rig in [&moved[..1], &moved[..]] {
        let mut report = AdoptionReport::default();
        let adopted = adopt_session(&records(rig), default.clone(), None, &[], &mut report);

        assert_eq!(
            adopted.default_scene.zones[0].look(),
            default.zones[0].look(),
            "the zone goes by its id"
        );
        if let Some(theater) = adopted.default_scene.zones.get(1) {
            assert_eq!(
                shown_on(&adopted.default_scene, "usb:keys", 0),
                shown_on(&default, "usb:keys", 0),
                "and the keyboard still shows what it showed: {theater:?}"
            );
        }
        assert!(report.is_empty(), "{report:?}");
    }
}

// ── Making a scene's zones records ──────────────────────────────────────

#[test]
fn a_name_two_zones_share_is_numbered_past_the_names_in_use() {
    let active = scene(
        0x10,
        "Studio",
        vec![
            with_layers(primary(zone_id(1), "Shelf", &["a"]), vec![layer(1)]),
            with_layers(custom(zone_id(2), " shelf ", &["b"]), vec![layer(2)]),
            with_layers(custom(zone_id(3), "Shelf 2", &["c"]), vec![layer(3)]),
            with_layers(custom(zone_id(4), "SHELF", &["d"]), vec![layer(4)]),
        ],
    );
    let default = default_scene(vec![primary(zone_id(9), "Main", &["a"])]);

    let rig = adopt(&default, Some(active.id), std::slice::from_ref(&active));

    assert_eq!(
        partition(&rig.records),
        [
            (zone_id(1), "Shelf", vec!["a"]),
            (zone_id(2), "shelf 3", vec!["b"]),
            (zone_id(3), "Shelf 2", vec!["c"]),
            (zone_id(4), "SHELF 4", vec!["d"]),
        ]
    );
    assert_eq!(
        rig.report.renamed,
        [
            RenamedZone {
                zone_id: zone_id(2),
                from: " shelf ".to_owned(),
                to: "shelf 3".to_owned(),
            },
            RenamedZone {
                zone_id: zone_id(4),
                from: "SHELF".to_owned(),
                to: "SHELF 4".to_owned(),
            },
        ]
    );
    assert!(rig.report.dropped.is_empty());
    assert_eq!(
        rig.named_scenes[0]
            .zones
            .iter()
            .map(Zone::look)
            .collect::<Vec<_>>(),
        active.zones.iter().map(Zone::look).collect::<Vec<_>>()
    );

    let again = adopt(&rig.default_scene, Some(active.id), &rig.named_scenes);
    assert_eq!(again.records, rig.records);
    assert!(again.report.is_empty(), "{:?}", again.report);
}

#[test]
fn the_zone_with_the_most_outputs_is_primary_when_none_was() {
    let active = scene(
        0x10,
        "Studio",
        vec![
            custom(zone_id(1), "Small", &["a"]),
            custom(zone_id(2), "Large", &["b", "c"]),
            custom(zone_id(3), "Also large", &["d", "e"]),
        ],
    );

    let rig = adopt(&default_scene(Vec::new()), Some(active.id), &[active]);

    assert_eq!(
        rig.records
            .iter()
            .map(|record| record.role)
            .collect::<Vec<_>>(),
        [ZoneRole::Custom, ZoneRole::Primary, ZoneRole::Custom]
    );
}

#[test]
fn an_output_two_zones_hold_stays_with_the_custom_one() {
    let active = scene(
        0x10,
        "Studio",
        vec![
            primary(zone_id(1), "Main", &["a", "b", "c"]),
            custom(zone_id(2), "First", &["b", "d"]),
            custom(zone_id(3), "Second", &["d", "e"]),
        ],
    );

    let rig = adopt(&default_scene(Vec::new()), Some(active.id), &[active]);

    assert_eq!(
        partition(&rig.records),
        [
            (zone_id(1), "Main", vec!["a", "c"]),
            (zone_id(2), "First", vec!["b", "d"]),
            (zone_id(3), "Second", vec!["e"]),
        ]
    );
}

// ── What a scene keeps ──────────────────────────────────────────────────

#[test]
fn a_scoped_layer_follows_its_lights_to_the_records_output_id() {
    let mut party = scene(
        0x11,
        "Party",
        vec![zone(
            zone_id(1),
            "Main",
            ZoneRole::Primary,
            vec![minted("keys", "out-1"), minted("mouse", "out-2")],
        )],
    );
    party.zones[0].layers = vec![scoped(5, &["out-1"])];
    let studio = studio();

    let rig = adopt(
        &default_scene(Vec::new()),
        Some(studio.id),
        &[studio, party],
    );

    assert_eq!(
        rig.named_scenes[1].zones[0].layers,
        [scoped(5, &["keys"])],
        "the keyboard is in the desk, under the id the desk has for it"
    );
}

#[test]
fn the_scoped_layers_of_a_dropped_zone_follow_their_outputs() {
    let studio = studio();
    let keyboard = |enabled, layers| {
        scene(
            0x11,
            "Keyboard",
            vec![
                with_layers(
                    primary(zone_id(1), "Main", &["mouse", "strip"]),
                    vec![layer(5)],
                ),
                Zone {
                    enabled,
                    ..with_layers(custom(zone_id(2), "Keys", &["keys", "sofa"]), layers)
                },
            ],
        )
    };
    let layers = vec![
        layer(6),
        scoped(7, &["keys"]),
        scoped(8, &["sofa"]),
        scoped(9, &["keys", "sofa"]),
        scoped(10, &["mouse"]),
        scoped(5, &["keys"]),
    ];

    let rig = adopt(
        &default_scene(Vec::new()),
        Some(studio.id),
        &[studio.clone(), keyboard(true, layers.clone())],
    );
    // Half of "Keys" is in the desk and half in the theater, which nothing
    // else claims, so the zone is the theater and nothing is lost.
    assert!(rig.report.dropped.is_empty());
    assert_eq!(rig.named_scenes[1].zones[1].layers, layers);

    let mut smaller = studio.clone();
    smaller.zones[1] = custom(THEATER, "Theater", &["shelf"]);
    smaller.zones[0] = primary(DESK, "Desk", &["keys", "mouse", "strip"]);
    let rig = adopt(
        &default_scene(Vec::new()),
        Some(studio.id),
        &[smaller.clone(), keyboard(true, layers.clone())],
    );
    assert_eq!(
        rig.report.dropped,
        [DroppedZone {
            scene_id: SceneId(Uuid::from_u128(0x11)),
            scene_name: "Keyboard".to_owned(),
            zone_id: zone_id(2),
            zone_name: "Keys".to_owned(),
            layers: 6,
            layers_kept: 2,
            members: 2,
            reason: DropReason::RecordTaken(DESK),
        }]
    );
    assert_eq!(
        rig.named_scenes[1].zones[0].layers,
        [layer(5), scoped(7, &["keys"]), scoped(9, &["keys", "sofa"])],
        "a layer for the whole zone, for an output the rig lacks, that was \
         dormant, or whose id is taken goes with the zone"
    );

    let rig = adopt(
        &default_scene(Vec::new()),
        Some(studio.id),
        &[smaller, keyboard(false, layers)],
    );
    assert_eq!(
        rig.named_scenes[1].zones[0]
            .layers
            .iter()
            .map(|layer| layer.enabled)
            .collect::<Vec<_>>(),
        [true, false, false],
        "a layer of a zone that was off does not light up"
    );
}

#[test]
fn layers_of_two_dropped_zones_land_in_one_order() {
    let studio = studio();
    let keys = with_layers(
        custom(zone_id(2), "Keys", &["keys"]),
        vec![scoped(7, &["keys"])],
    );
    let mouse = with_layers(
        custom(zone_id(3), "Mouse", &["mouse"]),
        vec![scoped(8, &["mouse"])],
    );
    let stack = |dropped: [&Zone; 2]| {
        let mut zones = vec![with_layers(
            primary(zone_id(1), "Main", &["strip"]),
            vec![layer(5)],
        )];
        zones.extend(dropped.into_iter().cloned());
        let rig = adopt(
            &default_scene(Vec::new()),
            Some(studio.id),
            &[studio.clone(), scene(0x11, "Split", zones)],
        );
        layer_ids(&rig.named_scenes[1].zones[0])
    };

    assert_eq!(stack([&keys, &mouse]), [5, 7, 8]);
    assert_eq!(stack([&mouse, &keys]), [5, 7, 8]);
}

#[test]
fn a_fallback_follows_its_zone_or_turns_off() {
    let studio = studio();
    let party = |fallback| Scene {
        unassigned_behavior: UnassignedBehavior::Fallback(fallback),
        ..scene(
            0x11,
            "Party",
            vec![
                primary(zone_id(1), "Main", &["keys"]),
                custom(zone_id(2), "Accents", &[]),
            ],
        )
    };
    let adopted = |fallback| {
        let rig = adopt(
            &default_scene(Vec::new()),
            Some(studio.id),
            &[studio.clone(), party(fallback)],
        );
        (
            rig.named_scenes[1].unassigned_behavior.clone(),
            rig.report.fallbacks_cleared,
        )
    };
    let party_id = SceneId(Uuid::from_u128(0x11));

    assert_eq!(
        adopted(zone_id(1)),
        (UnassignedBehavior::Fallback(DESK), Vec::new())
    );
    assert_eq!(
        adopted(THEATER),
        (UnassignedBehavior::Fallback(THEATER), Vec::new()),
        "a zone of the rig need not be one the scene covers"
    );
    assert_eq!(
        adopted(zone_id(2)),
        (UnassignedBehavior::Off, vec![party_id]),
        "the zone was dropped"
    );
    assert_eq!(
        adopted(zone_id(0xee)),
        (UnassignedBehavior::Off, vec![party_id]),
        "there never was such a zone"
    );
}

#[test]
fn the_default_scenes_fallback_follows_its_zone_too() {
    let default = Scene {
        unassigned_behavior: UnassignedBehavior::Fallback(zone_id(4)),
        ..default_scene(vec![primary(zone_id(4), "Main", &["keys"])])
    };
    let studio = studio();

    let rig = adopt(&default, Some(studio.id), &[studio]);

    assert_eq!(
        rig.default_scene.unassigned_behavior,
        UnassignedBehavior::Fallback(DESK)
    );
}

#[test]
fn a_stored_screen_takes_the_devices_id_in_every_scene() {
    let device = DeviceId::new();
    let face = |id, number| with_layers(screen(zone_id(id), device), vec![layer(number)]);
    let mut studio = studio();
    studio.zones.insert(0, face(0xa1, 41));
    let mut party = scene(0x11, "Party", vec![face(0xa2, 42), face(0xa3, 43)]);
    party.zones.push(primary(zone_id(1), "Main", &["keys"]));

    let rig = adopt(
        &default_scene(vec![face(0xa4, 44)]),
        Some(studio.id),
        &[studio.clone(), party],
    );

    assert_eq!(
        rig.named_scenes[0].zones[2],
        Zone {
            id: screen_zone_id(device),
            ..studio.zones[0].clone()
        },
        "only the id changes, and screens follow the LED zones"
    );
    assert_eq!(
        zone_ids(&rig.named_scenes[1]),
        [DESK, screen_zone_id(device)]
    );
    assert_eq!(layer_ids(&rig.named_scenes[1].zones[1]), [42]);
    assert_eq!(
        rig.report
            .dropped
            .iter()
            .map(|zone| (zone.zone_id, zone.reason))
            .collect::<Vec<_>>(),
        [(zone_id(0xa3), DropReason::ScreenTaken)]
    );
    assert_eq!(
        zone_ids(&rig.default_scene),
        [DESK, THEATER, screen_zone_id(device)]
    );
}

// ── Any set of scenes ───────────────────────────────────────────────────

/// SplitMix64: enough spread for test data, and a failing case is one seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).expect("bound fits");
        usize::try_from(self.next() % bound).expect("below a usize")
    }

    /// True once in `times`.
    fn one_in(&mut self, times: usize) -> bool {
        self.below(times) == 0
    }

    fn uuid(&mut self) -> Uuid {
        Uuid::from_u64_pair(self.next(), self.next())
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            items.swap(index, self.below(index + 1));
        }
    }
}

const LIGHTS: usize = 12;
const CHANNELS: usize = 4;
const CHANNEL_LEDS: u32 = 32;
const ZONE_NAMES: [&str; 6] = ["Main", " main", "Desk", "Theater", "Shelf", "Shelf 2"];

/// What a generated set may contain.
#[derive(Clone, Copy, PartialEq)]
enum Wildness {
    /// Scenes that validate, whose layouts share output ids.
    Valid,
    /// Scenes that validate, each layout naming its outputs itself.
    MintedIds,
    /// Scenes that validate, each layout cutting shared channels into
    /// components as it likes.
    Runs,
    /// Scenes no build writes: outputs in two zones, any number of primary
    /// zones, two zones with one id, two display zones for a screen.
    Broken,
}

struct Case {
    default: Scene,
    active: Option<SceneId>,
    named: Vec<Scene>,
}

impl Case {
    fn adopt(&self) -> AdoptedRig {
        adopt(&self.default, self.active, &self.named)
    }

    fn scenes(&self) -> impl Iterator<Item = &Scene> {
        std::iter::once(&self.default).chain(&self.named)
    }

    fn on_screen(&self) -> &Scene {
        self.active
            .and_then(|active| self.named.iter().find(|scene| scene.id == active))
            .unwrap_or(&self.default)
    }
}

fn random_layers(random: &mut Random, output_id: &dyn Fn(usize) -> String) -> Vec<SceneLayer> {
    (0..random.below(4))
        .map(|_| {
            let mut layer = layer(u128::from(random.next() >> 1));
            layer.enabled = !random.one_in(4);
            if random.one_in(2) {
                let outputs = (0..=random.below(3))
                    .map(|_| output_id(random.below(LIGHTS)))
                    .collect();
                layer.scope = Some(LayerScope { outputs }.normalized());
            }
            layer
        })
        .collect()
}

/// Every channel, whole or in up to three runs. An id is the place of a run
/// on its channel, so in two layouts it can be other LEDs.
fn cut_channels(random: &mut Random, output_id: &dyn Fn(usize) -> String) -> Vec<Output> {
    const CUTS: [&[u32]; 6] = [&[], &[32], &[16, 16], &[8, 24], &[8, 8, 16], &[16, 8, 8]];
    let mut outputs = Vec::new();
    for channel in 0..CHANNELS {
        let device_id = format!("usb:channel-{channel}");
        let cut = random.pick(&CUTS);
        if cut.is_empty() {
            outputs.push(Output {
                device_id,
                ..whole(&output_id(channel * 3), *random.pick(&[8, CHANNEL_LEDS]))
            });
            continue;
        }
        let mut start = 0;
        for (place, length) in cut.iter().enumerate() {
            outputs.push(Output {
                device_id: device_id.clone(),
                ..run(&output_id(channel * 3 + place), start, *length)
            });
            start += length;
        }
    }
    outputs
}

fn random_zones(
    random: &mut Random,
    wildness: Wildness,
    shared_ids: &[ZoneId],
    devices: &[DeviceId],
) -> Vec<Zone> {
    let suffix = match wildness {
        Wildness::MintedIds | Wildness::Runs => format!("@{}", random.below(3)),
        Wildness::Valid | Wildness::Broken => String::new(),
    };
    let output_id = |light: usize| format!("light-{light}{suffix}");
    let broken = wildness == Wildness::Broken;
    let lights: Vec<Output> = if wildness == Wildness::Runs {
        cut_channels(random, &output_id)
    } else {
        (0..LIGHTS)
            .map(|light| minted(&format!("light-{light}"), &output_id(light)))
            .collect()
    };

    let mut zones: Vec<Zone> = Vec::new();
    let primary = if random.one_in(6) { 9 } else { random.below(4) };
    for index in 0..random.below(5) {
        let shared = *random.pick(shared_ids);
        let free = broken || zones.iter().all(|zone| zone.id != shared);
        let id = if free && random.one_in(2) {
            shared
        } else {
            ZoneId(random.uuid())
        };
        let role = if index == primary || (broken && random.one_in(3)) {
            ZoneRole::Primary
        } else {
            ZoneRole::Custom
        };
        let mut zone = zone(id, random.pick(&ZONE_NAMES), role, Vec::new());
        zone.layers = random_layers(random, &output_id);
        zone.brightness = *random.pick(&[0.25, 0.5, 1.0]);
        zone.enabled = !random.one_in(4);
        zone.layers_version = random.next() % 100;
        zones.push(zone);
    }
    let held = random.below(lights.len() + 1);
    let mut lights = lights;
    random.shuffle(&mut lights);
    let spread = 1 + random.below(zones.len().max(1));
    for light in lights.into_iter().take(held) {
        for _ in 0..if broken && random.one_in(4) { 2 } else { 1 } {
            let index = random.below(spread);
            if let Some(zone) = zones.get_mut(index) {
                zone.layout.zones.push(light.clone());
            }
        }
    }
    for device in devices {
        for _ in 0..if broken {
            random.below(3)
        } else {
            random.below(2)
        } {
            let mut face = screen(ZoneId(random.uuid()), *device);
            face.layers = vec![layer(u128::from(random.next() >> 1))];
            let index = random.below(zones.len() + 1);
            zones.insert(index, face);
        }
    }
    zones
}

fn random_case(seed: u64, wildness: Wildness) -> Case {
    let random = &mut Random(seed);
    let shared_ids = (0..5).map(|_| ZoneId(random.uuid())).collect::<Vec<_>>();
    let devices = [
        DeviceId::from_uuid(random.uuid()),
        DeviceId::from_uuid(random.uuid()),
    ];
    let mut scenes: Vec<Scene> = Vec::new();
    for index in 0..=random.below(5) {
        // A snapshot copies another scene's zones, ids included.
        let zones = if index > 0 && random.one_in(4) {
            let mut zones = random.pick(&scenes).zones.clone();
            if random.one_in(2) && !zones.is_empty() {
                let gone = random.below(zones.len());
                zones.remove(gone);
            }
            zones
        } else {
            random_zones(random, wildness, &shared_ids, &devices)
        };
        let mut scene = scene(random.uuid().as_u128(), &format!("Scene {index}"), zones);
        scene.zones_revision = random.next() % 3;
        if random.one_in(3) {
            scene.unassigned_behavior =
                UnassignedBehavior::Fallback(match scene.zones.as_slice() {
                    zones if !zones.is_empty() && !random.one_in(4) => random.pick(zones).id,
                    _ => *random.pick(&shared_ids),
                });
        }
        scenes.push(scene);
    }
    let mut default = scenes.remove(0);
    default.id = SceneId::DEFAULT;
    let active = match random.below(6) {
        0 => None,
        1 => Some(SceneId::DEFAULT),
        2 => Some(SceneId(random.uuid())),
        _ if scenes.is_empty() => None,
        _ => Some(random.pick(&scenes).id),
    };
    Case {
        default,
        active,
        named: scenes,
    }
}

/// Run `check` on many generated sets, naming the seed that fails.
fn for_any_set(wildness: Wildness, check: impl Fn(&Case, &mut Random)) {
    for seed in 0..4_000 {
        let case = random_case(seed, wildness);
        if wildness != Wildness::Broken {
            for scene in case.scenes() {
                assert_eq!(scene.validate(), Ok(()), "generator, seed {seed}");
            }
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check(&case, &mut Random(!seed));
        }));
        if let Err(panic) = outcome {
            eprintln!("failing seed: {seed}");
            std::panic::resume_unwind(panic);
        }
    }
}

fn led_zones(scene: &Scene) -> Vec<&Zone> {
    scene
        .zones
        .iter()
        .filter(|zone| zone.is_led_zone())
        .collect()
}

fn assert_one_partition(case: &Case, rig: &AdoptedRig) {
    let ids = rig.records.iter().map(|record| record.id);
    assert_eq!(
        ids.clone().collect::<HashSet<_>>().len(),
        rig.records.len(),
        "record ids are unique"
    );
    let source = case.scenes().find(|scene| Some(scene.id) == rig.source);
    let source_ids = source
        .map(|scene| led_zones(scene).iter().map(|zone| zone.id).collect())
        .unwrap_or_else(HashSet::new);
    assert_eq!(
        ids.collect::<HashSet<_>>(),
        source_ids,
        "every LED zone of the source scene is a record, and nothing else is"
    );

    let outputs = rig
        .records
        .iter()
        .flat_map(|record| members(&record.layout))
        .collect::<Vec<_>>();
    assert_eq!(
        outputs.iter().collect::<HashSet<_>>().len(),
        outputs.len(),
        "no output is in two zones"
    );
    let mut lights = Vec::<&Output>::new();
    for output in rig.records.iter().flat_map(|record| &record.layout.zones) {
        assert!(
            lights.iter().all(|light| !light.shares_leds(output)),
            "no LED is in two outputs"
        );
        lights.push(output);
    }

    let names = rig
        .records
        .iter()
        .map(|record| record.name.trim().to_lowercase())
        .collect::<HashSet<_>>();
    assert_eq!(names.len(), rig.records.len(), "names are unique");

    let any_led_zone = case.scenes().any(|scene| !led_zones(scene).is_empty());
    let primaries = rig
        .records
        .iter()
        .filter(|record| record.role == ZoneRole::Primary)
        .count();
    assert_eq!(primaries, usize::from(any_led_zone), "one primary zone");
}

fn assert_scenes_are_looks_over_the_records(rig: &AdoptedRig) {
    for scene in std::iter::once(&rig.default_scene).chain(&rig.named_scenes) {
        assert_eq!(scene.validate(), Ok(()));
        let positions = scene
            .zones
            .iter()
            .map(|zone| {
                if !zone.is_led_zone() {
                    let target = zone.display_target.as_ref().expect("a screen");
                    assert_eq!(zone.id, screen_zone_id(target.device_id));
                    return rig.records.len();
                }
                let index = rig
                    .records
                    .iter()
                    .position(|record| record.id == zone.id)
                    .expect("an LED zone has a record");
                assert_eq!(zone.record(), rig.records[index]);
                index
            })
            .collect::<Vec<_>>();
        assert!(positions.is_sorted(), "rig order, then screens");
        if let UnassignedBehavior::Fallback(zone_id) = scene.unassigned_behavior {
            assert!(
                rig.records.iter().any(|record| record.id == zone_id)
                    || scene.zones.iter().any(|zone| zone.id == zone_id),
                "a fallback names a zone that exists"
            );
        }
    }
    assert_eq!(
        led_zones(&rig.default_scene).len(),
        rig.records.len(),
        "the Default scene covers every zone"
    );
}

/// What one LED of a light shows in a scene: its zone's brightness and power,
/// and the layers that reach it, without the ids and scopes that only address
/// them.
fn shown_on(scene: &Scene, light: &str, led: u32) -> Option<(f32, bool, Vec<SceneLayer>)> {
    led_zones(scene).into_iter().find_map(|zone| {
        let output = zone.layout.zones.iter().find(|output| {
            output.device_id == light && output.led_run().is_none_or(|leds| leds.contains(&led))
        })?;
        let layers = zone
            .layers
            .iter()
            .filter(|layer| {
                layer
                    .scope
                    .as_ref()
                    .is_none_or(|scope| scope.contains(&output.id))
            })
            .map(|layer| SceneLayer {
                id: SceneLayerId::from_uuid(Uuid::nil()),
                scope: None,
                ..layer.clone()
            })
            .collect();
        Some((zone.brightness, zone.enabled, layers))
    })
}

fn assert_the_rig_shows_what_it_showed(case: &Case, rig: &AdoptedRig) {
    let before = case.on_screen();
    let after = std::iter::once(&rig.default_scene)
        .chain(&rig.named_scenes)
        .find(|scene| scene.id == before.id)
        .expect("no scene is lost");
    for output in led_zones(before).iter().flat_map(|zone| &zone.layout.zones) {
        let light = &output.device_id;
        for led in output.led_run().unwrap_or(0..CHANNEL_LEDS).step_by(8) {
            assert_eq!(
                shown_on(after, light, led),
                shown_on(before, light, led),
                "LED {led} of {light}"
            );
        }
    }
}

fn assert_adopting_again_changes_nothing(rig: &AdoptedRig, active: Option<SceneId>) {
    let again = adopt(&rig.default_scene, active, &rig.named_scenes);
    assert_eq!(again.records, rig.records);
    assert_eq!(again.default_scene, rig.default_scene);
    assert_eq!(again.named_scenes, rig.named_scenes);
    assert_eq!(
        AdoptionReport {
            missing_active_scene: None,
            ..again.report
        },
        AdoptionReport::default()
    );
}

#[test]
fn any_set_of_scenes_gets_one_partition_and_keeps_it() {
    for wildness in [Wildness::Valid, Wildness::MintedIds, Wildness::Runs] {
        for_any_set(wildness, |case, _| {
            let rig = case.adopt();
            assert_one_partition(case, &rig);
            assert_scenes_are_looks_over_the_records(&rig);
            assert_the_rig_shows_what_it_showed(case, &rig);
            assert_adopting_again_changes_nothing(&rig, case.active);
            assert_eq!(
                case.adopt().stack,
                adopt(&rig.default_scene, case.active, &rig.named_scenes).stack
            );
        });
    }
}

/// The store and the session are two files, so a crash can leave the scenes
/// adopted and the session as it was.
#[test]
fn a_session_adopted_after_its_scenes_comes_out_the_same() {
    for wildness in [Wildness::Valid, Wildness::MintedIds, Wildness::Runs] {
        for_any_set(wildness, |case, _| {
            let rig = case.adopt();
            let mut report = AdoptionReport::default();
            let AdoptedSession {
                default_scene,
                stack,
            } = adopt_session(
                &rig.records,
                case.default.clone(),
                case.active,
                &rig.named_scenes,
                &mut report,
            );
            assert_eq!(default_scene, rig.default_scene);
            assert_eq!(stack, rig.stack);
            assert_eq!(report.missing_active_scene, rig.report.missing_active_scene);
            assert!(
                report
                    .dropped
                    .iter()
                    .all(|zone| rig.report.dropped.contains(zone))
            );
        });
    }
}

/// A scene the manager refused at startup would be missing from the next
/// save, so nothing an adoption returns may be refused.
#[test]
fn the_manager_takes_every_adopted_rig_as_it_is() {
    for wildness in [Wildness::Valid, Wildness::MintedIds, Wildness::Broken] {
        for_any_set(wildness, |case, _| {
            let rig = case.adopt();
            let mut manager = SceneManager::with_default();
            manager
                .restore_partition(rig.records.clone())
                .expect("the partition is valid");
            let mut default = manager
                .get(&SceneId::DEFAULT)
                .cloned()
                .expect("a Default scene");
            default.zones.clone_from(&rig.default_scene.zones);
            manager.update(default).expect("the Default scene fits");
            for scene in &rig.named_scenes {
                manager.create(scene.clone()).expect("every scene fits");
                assert_eq!(manager.get(&scene.id), Some(scene));
            }
            assert_eq!(
                manager
                    .get(&SceneId::DEFAULT)
                    .map(|scene| scene.zones.as_slice()),
                Some(rig.default_scene.zones.as_slice())
            );

            manager.restore_stack(rig.stack.clone());
            let coverage = |entries: &[StackEntry]| {
                entries
                    .iter()
                    .map(|entry| (entry.scene_id, entry.coverage.clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                coverage(manager.priority_stack().entries()),
                coverage(&rig.stack)
            );
        });
    }
}

#[test]
fn even_scenes_no_build_writes_get_one_partition() {
    for_any_set(Wildness::Broken, |case, _| {
        let rig = case.adopt();
        assert_one_partition(case, &rig);
        assert_scenes_are_looks_over_the_records(&rig);
        assert_adopting_again_changes_nothing(&rig, case.active);
    });
}

#[test]
fn every_zone_is_kept_with_its_layers_or_reported() {
    for_any_set(Wildness::Valid, |case, _| {
        let rig = case.adopt();
        let after = std::iter::once(&rig.default_scene).chain(&rig.named_scenes);
        for (before, after) in case.scenes().zip(after) {
            let dropped = rig
                .report
                .dropped
                .iter()
                .filter(|zone| zone.scene_id == before.id)
                .collect::<Vec<_>>();
            let mut carried = 0;
            for zone in led_zones(before) {
                if let Some(report) = dropped.iter().find(|report| report.zone_id == zone.id) {
                    assert_eq!(report.zone_name, zone.name);
                    assert_eq!(report.scene_name, before.name);
                    assert_eq!(report.layers, zone.layers.len());
                    assert_eq!(report.members, zone.layout.zones.len());
                    carried += report.layers_kept;
                    continue;
                }
                let kept = led_zones(after)
                    .into_iter()
                    .filter(|kept| kept.layers.starts_with(&zone.layers))
                    .find(|kept| {
                        kept.enabled == zone.enabled
                            && kept.layers_version == zone.layers_version
                            && (kept.brightness - zone.brightness).abs() < f32::EPSILON
                    });
                assert!(
                    kept.is_some(),
                    "{} of {} is neither kept nor reported",
                    zone.name,
                    before.name
                );
            }
            assert_eq!(
                dropped
                    .iter()
                    .filter(|report| !before.zones.iter().any(|zone| zone.id == report.zone_id))
                    .count(),
                0,
                "only zones that existed are reported"
            );

            let layers = |scene: &Scene| {
                led_zones(scene)
                    .iter()
                    .flat_map(|zone| zone.layers.iter().map(|layer| layer.id))
                    .collect::<HashSet<_>>()
            };
            let lost = layers(before).difference(&layers(after)).count();
            let expected = dropped.iter().map(|zone| zone.layers).sum::<usize>() - carried;
            assert_eq!(lost, expected, "the report counts every lost layer");
            assert_eq!(
                before.zones.len() - led_zones(before).len(),
                after.zones.len() - led_zones(after).len(),
                "every screen is kept"
            );
        }
    });
}

#[test]
fn the_order_of_scenes_and_of_their_zones_does_not_matter() {
    for wildness in [Wildness::Valid, Wildness::MintedIds, Wildness::Runs] {
        for_any_set(wildness, |case, random| {
            let rig = case.adopt();
            let mut shuffled = Case {
                default: case.default.clone(),
                active: case.active,
                named: case.named.clone(),
            };
            random.shuffle(&mut shuffled.named);
            for scene in std::iter::once(&mut shuffled.default).chain(shuffled.named.iter_mut()) {
                // The order of the source scene's zones is the rig's order,
                // and the order of a scene's screens is kept.
                if Some(scene.id) != rig.source {
                    let (mut led, screens): (Vec<_>, Vec<_>) = std::mem::take(&mut scene.zones)
                        .into_iter()
                        .partition(Zone::is_led_zone);
                    random.shuffle(&mut led);
                    scene.zones = screens.into_iter().chain(led).collect();
                }
            }

            let mut again = shuffled.adopt();
            again.named_scenes.sort_by_key(|scene| {
                case.named
                    .iter()
                    .position(|original| original.id == scene.id)
            });
            assert_eq!(again, rig);
        });
    }
}

#[test]
fn scenes_that_cover_part_of_a_shared_partition_are_left_alone() {
    for_any_set(Wildness::Valid, |case, random| {
        let mut rig = case.adopt();
        for scene in &mut rig.named_scenes {
            // One without any is read as a scene from before the rig had
            // zones, which took all of it.
            let mut left = led_zones(scene).len();
            scene.zones.retain(|zone| {
                let goes = zone.is_led_zone() && left > 1 && random.one_in(2);
                left -= usize::from(goes);
                !goes
            });
        }
        assert_adopting_again_changes_nothing(&rig, None);
        for scene in &rig.named_scenes {
            assert_adopting_again_changes_nothing(&rig, Some(scene.id));
        }
    });
}

// ── A rig that takes another layout ─────────────────────────────────────

/// The layout of a rig with one zone, which follows the active one.
fn layout_of(outputs: Vec<Output>) -> SpatialLayout {
    zone(zone_id(1), "Main", ZoneRole::Primary, outputs).layout
}

/// A layout some of whose outputs are not there.
fn random_layout(random: &mut Random) -> SpatialLayout {
    let suffix = random.below(3);
    let mut outputs = cut_channels(random, &|light| format!("light-{light}@{suffix}"));
    outputs.retain(|_| !random.one_in(5));
    layout_of(outputs)
}

/// What every LED of every light shows in every scene.
fn lighting(manager: &SceneManager) -> HashMap<(SceneId, String, u32), Vec<SceneLayer>> {
    let mut shown = HashMap::new();
    for scene in manager.list() {
        for output in &manager.zone_records()[0].layout.zones {
            let light = &output.device_id;
            for led in (0..CHANNEL_LEDS).step_by(8) {
                if let Some((.., layers)) = shown_on(scene, light, led) {
                    shown.insert((scene.id, light.clone(), led), layers);
                }
            }
        }
    }
    shown
}

/// The scope of every layer.
fn scopes(manager: &SceneManager) -> HashMap<SceneLayerId, Option<LayerScope>> {
    manager
        .list()
        .iter()
        .flat_map(|scene| &scene.zones)
        .flat_map(|zone| &zone.layers)
        .map(|layer| (layer.id, layer.scope.clone()))
        .collect()
}

/// A layer is on no output of another layout, except one it names already,
/// with LEDs it was not on.
fn assert_no_scope_is_wider(
    home: &SpatialLayout,
    scopes: &HashMap<SceneLayerId, Option<LayerScope>>,
    away: &SpatialLayout,
    manager: &SceneManager,
) {
    for (id, scope) in self::scopes(manager) {
        let (Some(scope), Some(before)) = (scope, &scopes[&id]) else {
            continue;
        };
        for output in &away.zones {
            if !scope.contains(&output.id) || before.contains(&output.id) {
                continue;
            }
            for led in output.led_run().unwrap_or(0..CHANNEL_LEDS) {
                let was = home.zones.iter().find(|was| {
                    was.device_id == output.device_id
                        && was.led_run().is_none_or(|leds| leds.contains(&led))
                });
                assert!(
                    was.is_some_and(|was| before.contains(&was.id)),
                    "{output:?}"
                );
            }
        }
    }
}

fn rig_on(layout: &SpatialLayout, scenes: Vec<Vec<SceneLayer>>) -> SceneManager {
    let mut manager = SceneManager::with_default_layout(layout.clone());
    let record = manager.zone_records()[0].clone();
    for layers in scenes {
        let mut scene = make_scene("Scene");
        scene.zones = vec![record.with_look(ZoneLook {
            layers,
            ..ZoneLook::default()
        })];
        manager.create(scene).expect("the scene is valid");
    }
    manager
}

#[test]
fn a_layout_that_divides_a_scoped_component_unevenly_can_be_left_again() {
    let home = layout_of(vec![component("a", 0), component("b", 16)]);
    let uneven = layout_of(vec![run("d", 0, 24), run("c", 24, 8)]);
    let other = layout_of(vec![run("x", 0, 8), run("y", 8, 24)]);
    let mut manager = rig_on(
        &home,
        vec![vec![scoped(1, &["b"])], vec![scoped(2, &["a"])]],
    );
    let before = lighting(&manager);

    for away in [&uneven, &other, &uneven] {
        assert!(manager.sync_primary_zone_layout(away));
        assert!(manager.sync_primary_zone_layout(&home));
        assert_eq!(lighting(&manager), before);
    }
}

#[test]
fn any_other_layout_and_back_leaves_every_scene_lighting_the_same_leds() {
    for seed in 0..4_000 {
        let random = &mut Random(seed);
        let home = random_layout(random);
        let ids = members(&home);
        let scenes = (0..3)
            .map(|_| {
                (0..random.below(4))
                    .map(|_| {
                        let id = u128::from(random.next() >> 1);
                        if ids.is_empty() || random.one_in(4) {
                            return layer(id);
                        }
                        let outputs = (0..=random.below(3))
                            .map(|_| *random.pick(&ids))
                            .collect::<Vec<_>>();
                        scoped(id, &outputs)
                    })
                    .collect()
            })
            .collect();
        let mut manager = rig_on(&home, scenes);
        let before = lighting(&manager);
        let scopes = scopes(&manager);

        for trip in 0..3 {
            let away = random_layout(random);
            manager.sync_primary_zone_layout(&away);
            assert_no_scope_is_wider(&home, &scopes, &away, &manager);
            manager.sync_primary_zone_layout(&home);
            assert_eq!(lighting(&manager), before, "seed {seed}, trip {trip}");
            assert_eq!(self::scopes(&manager), scopes, "seed {seed}, trip {trip}");
        }
    }
}
