//! How scenes that each carry their own zones come to share one partition:
//! which record a zone is, whose zones become the records, and what every
//! scene keeps.

use std::collections::HashMap;

use hypercolor_core::scene::make_scene;
use hypercolor_core::scene::partition::{
    AdoptedRig, AdoptionReport, DropReason, DroppedZone, RenamedZone, StackedScene,
    adopt_partition, match_zones,
};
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

fn screen_id(device_id: DeviceId) -> ZoneId {
    ZoneId(Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        device_id.as_uuid().as_bytes(),
    ))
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
    Output {
        id: id.to_owned(),
        attachment: Some(OutputComponent {
            template_id: "fan".to_owned(),
            slot_id: "channel-1".to_owned(),
            instance: 0,
            led_start: Some(led_start),
            led_count: Some(16),
            led_mapping: None,
        }),
        ..output("hub")
    }
}

fn zone(id: ZoneId, name: &str, role: ZoneRole, outputs: Vec<Output>) -> Zone {
    Zone {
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
    adopt_partition(default.clone(), active, named.to_vec(), screen_id)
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
            StackedScene {
                scene_id: SceneId::DEFAULT,
                coverage: vec![DESK, THEATER],
            },
            StackedScene {
                scene_id: studio.id,
                coverage: vec![DESK, THEATER],
            },
        ]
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

#[test]
fn an_active_scene_nobody_has_leaves_the_default_scene_on_screen() {
    let default = default_scene(vec![primary(DESK, "Desk", &["keys"])]);
    let missing = SceneId(Uuid::from_u128(0xff));

    let rig = adopt(&default, Some(missing), &[]);

    assert_eq!(rig.default_scene, default);
    assert_eq!(
        rig.stack,
        [StackedScene {
            scene_id: SceneId::DEFAULT,
            coverage: vec![DESK],
        }]
    );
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
        [SceneId::DEFAULT, faces.id],
        "a scene that stores a screen still shows it"
    );

    let rig = adopt(&default_scene(Vec::new()), Some(blank.id), &[blank]);
    assert_eq!(
        rig.stack.len(),
        1,
        "a scene with nothing in it shows nothing"
    );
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
            id: screen_id(device),
            ..studio.zones[0].clone()
        },
        "only the id changes, and screens follow the LED zones"
    );
    assert_eq!(zone_ids(&rig.named_scenes[1]), [DESK, screen_id(device)]);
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
        [DESK, THEATER, screen_id(device)]
    );
}
