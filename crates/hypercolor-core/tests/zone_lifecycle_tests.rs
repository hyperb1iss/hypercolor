use std::collections::HashMap;

use hypercolor_core::scene::screens::ScreenSurfaces;
use hypercolor_core::scene::{
    OutputPlacement, SceneManager, ZoneMetaPatch, ZoneMutationError, make_scene,
};
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::layer::LayerSource;
use hypercolor_types::scene::{
    SceneId, SceneMutationMode, UnassignedBehavior, ZoneId, ZoneLook, ZoneRole,
};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use uuid::Uuid;

fn sample_effect(name: &str) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "test".to_owned(),
        version: "0.1.0".to_owned(),
        description: format!("{name} description"),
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

fn sample_layout(zone_id: &str) -> SpatialLayout {
    SpatialLayout {
        id: format!("layout-{zone_id}"),
        name: format!("Layout {zone_id}"),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![sample_zone(zone_id)],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn sample_zone(id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: format!("mock:{id}"),
        zone_name: Some("main".to_owned()),
        position: NormalizedPosition::new(0.1, 0.2),
        size: NormalizedPosition::new(0.3, 0.4),
        rotation: 0.75,
        scale: 1.5,
        display_order: 7,
        orientation: None,
        topology: LedTopology::Strip {
            count: 3,
            direction: StripDirection::LeftToRight,
        },
        led_positions: Vec::new(),
        led_mapping: Some(vec![2, 1, 0]),
        sampling_mode: Some(SamplingMode::Bilinear),
        edge_behavior: Some(EdgeBehavior::Clamp),
        shape: None,
        shape_preset: None,
        attachment: None,
        brightness: None,
    }
}

/// Store a display zone the way builds before screen layers wrote one: a
/// `Display` zone holding one face layer, targeted at the device.
fn store_display_zone(
    manager: &mut SceneManager,
    device_id: DeviceId,
    device_name: &str,
    effect: &EffectMetadata,
    controls: HashMap<String, hypercolor_types::control::ControlValue>,
    layout: SpatialLayout,
) -> Option<hypercolor_types::scene::Zone> {
    use hypercolor_types::layer::{SceneLayer, SceneLayerId};
    use hypercolor_types::scene::{DisplayFaceTarget, Zone};

    let mut scene = manager.active_scene().cloned()?;
    let zone = Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: hypercolor_core::scene::screens::screen_zone_id(device_id),
        name: format!("{device_name} Face"),
        description: None,
        layers: vec![SceneLayer::from_effect(
            SceneLayerId::new(),
            effect.id,
            controls,
            HashMap::new(),
            None,
        )],
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: Some(DisplayFaceTarget::new(device_id)),
        role: ZoneRole::Display,
        controls_version: 0,
        layers_version: 0,
    };
    scene.zones.push(zone.clone());
    manager.update(scene).ok()?;
    Some(zone)
}

#[test]
fn create_and_delete_custom_zone_refreshes_resolved_zone_cache() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    let zones_revision = manager
        .active_scene()
        .expect("default scene should be active")
        .zones_revision;
    let cache_revision = manager.resolved_zones_revision();

    let zone_id = manager
        .create_zone(
            &scene_id,
            "Desk".to_owned(),
            Some("#80ffea".to_owned()),
            (320, 200),
        )
        .expect("custom zone should be created");

    let scene = manager
        .active_scene()
        .expect("default scene should stay active");
    let zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .expect("new custom zone should be in the active scene");
    assert_eq!(zone.role, ZoneRole::Custom);
    assert!(zone.layout.zones.is_empty());
    assert!(scene.zones_revision > zones_revision);
    assert!(manager.resolved_zones_revision() > cache_revision);
    assert!(
        manager
            .resolved_zones()
            .iter()
            .any(|zone| zone.id == zone_id)
    );

    manager
        .delete_zone(&scene_id, zone_id, &ScreenSurfaces::new())
        .expect("custom zone should be deleted");

    assert!(
        !manager
            .active_scene()
            .expect("default scene should stay active")
            .zones
            .iter()
            .any(|zone| zone.id == zone_id)
    );
}

#[test]
fn a_snapshot_scene_neither_refuses_nor_gains_a_new_zone() {
    let mut manager = SceneManager::with_default();
    let mut scene = manager.active_scene().expect("default scene").clone();
    scene.id = SceneId::new();
    scene.kind = hypercolor_types::scene::SceneKind::Named;
    scene.mutation_mode = SceneMutationMode::Snapshot;
    let scene_id = scene.id;
    manager
        .create(scene.clone())
        .expect("snapshot scene should register");
    manager.activate(&scene_id, None).expect("activate");

    let zone_id = manager
        .create_zone(&scene_id, "Hallway".to_owned(), None, (320, 200))
        .expect("a zone belongs to the rig, which no scene locks");

    assert_eq!(manager.get(&scene_id), Some(&scene));
    assert_eq!(manager.zone_owner(zone_id), Some(SceneId::DEFAULT));
}

#[test]
fn metadata_patch_can_promote_primary_atomically() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    let custom_id = manager
        .create_zone(&scene_id, "Ambient".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let before = manager
        .active_scene()
        .expect("default scene should be active")
        .zones_revision;

    let updated = manager
        .update_zone_meta(
            &scene_id,
            custom_id,
            ZoneMetaPatch {
                name: Some("Room".to_owned()),
                brightness: Some(1.7),
                make_primary: Some(true),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("custom zone should promote to primary");

    let scene = manager
        .active_scene()
        .expect("default scene should stay active");
    assert_eq!(updated.role, ZoneRole::Primary);
    assert_eq!(updated.name, "Room");
    assert_eq!(updated.brightness, 1.0);
    assert_eq!(
        scene
            .zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Primary)
            .count(),
        1
    );
    assert!(scene.zones_revision > before);
}

/// The default scene holding a primary zone and two custom zones, in
/// that order.
fn three_zone_manager() -> (SceneManager, [ZoneId; 3]) {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    let primary = manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created")
        .id;
    let desk = manager
        .create_zone(&scene_id, "Desk".to_owned(), None, (320, 200))
        .expect("desk zone should be created");
    let shelf = manager
        .create_zone(&scene_id, "Shelf".to_owned(), None, (320, 200))
        .expect("shelf zone should be created");
    (manager, [primary, desk, shelf])
}

fn zone_order(manager: &SceneManager) -> Vec<ZoneId> {
    manager
        .active_scene()
        .expect("default scene should be active")
        .zones
        .iter()
        .map(|zone| zone.id)
        .collect()
}

fn resolved_order(manager: &SceneManager) -> Vec<ZoneId> {
    manager
        .resolved_zones()
        .iter()
        .map(|zone| zone.id)
        .collect()
}

fn zones_revision(manager: &SceneManager) -> u64 {
    manager
        .active_scene()
        .expect("default scene should be active")
        .zones_revision
}

fn move_to(index: usize) -> ZoneMetaPatch {
    ZoneMetaPatch {
        index: Some(index),
        ..ZoneMetaPatch::default()
    }
}

#[test]
fn a_zone_moves_forward_in_the_zone_order() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();
    let before = zones_revision(&manager);

    let moved = manager
        .update_zone_meta(&SceneId::DEFAULT, primary, move_to(2))
        .expect("the primary zone should move to the last slot");

    assert_eq!(moved.id, primary);
    assert_eq!(moved.role, ZoneRole::Primary, "a move never changes a role");
    assert_eq!(zone_order(&manager), [desk, shelf, primary]);
    assert_eq!(
        resolved_order(&manager),
        [desk, shelf, primary],
        "the render zones follow the new order"
    );
    assert_eq!(zones_revision(&manager), before + 1);
}

#[test]
fn a_zone_moves_backward_in_the_zone_order() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();
    let before = zones_revision(&manager);

    manager
        .update_zone_meta(&SceneId::DEFAULT, shelf, move_to(0))
        .expect("the shelf zone should move to the first slot");

    assert_eq!(zone_order(&manager), [shelf, primary, desk]);
    assert_eq!(resolved_order(&manager), [shelf, primary, desk]);
    assert_eq!(zones_revision(&manager), before + 1);
}

#[test]
fn a_move_past_the_end_clamps_to_the_last_slot() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();

    let moved = manager
        .update_zone_meta(&SceneId::DEFAULT, desk, move_to(99))
        .expect("an index past the end should clamp");

    assert_eq!(moved.id, desk);
    assert_eq!(zone_order(&manager), [primary, shelf, desk]);
}

#[test]
fn a_move_to_the_current_slot_leaves_every_revision_untouched() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();
    let zones_before = zones_revision(&manager);
    let resolved_before = manager.resolved_zones_revision();

    for (zone_id, index) in [(desk, 1), (shelf, 2), (shelf, 7)] {
        manager
            .update_zone_meta(&SceneId::DEFAULT, zone_id, move_to(index))
            .expect("a move to the current slot should succeed");
    }

    assert_eq!(zone_order(&manager), [primary, desk, shelf]);
    assert_eq!(zones_revision(&manager), zones_before);
    assert_eq!(manager.resolved_zones_revision(), resolved_before);
}

#[test]
fn a_move_lands_with_the_other_fields_in_one_patch() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();
    let before = zones_revision(&manager);

    let updated = manager
        .update_zone_meta(
            &SceneId::DEFAULT,
            shelf,
            ZoneMetaPatch {
                name: Some("Bookshelf".to_owned()),
                brightness: Some(0.4),
                enabled: Some(false),
                index: Some(0),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("a rename, dim, pause, and move should land together");

    assert_eq!(updated.id, shelf);
    assert_eq!(updated.name, "Bookshelf");
    assert_eq!(updated.brightness, 0.4);
    assert!(!updated.enabled);
    let scene = manager
        .active_scene()
        .expect("default scene should stay active");
    assert_eq!(
        scene.zones[0], updated,
        "the moved slot holds the patched zone"
    );
    assert_eq!(zone_order(&manager), [shelf, primary, desk]);
    assert_eq!(
        zones_revision(&manager),
        before + 1,
        "one patch is one structural change"
    );
}

#[test]
fn a_move_reorders_the_rig_in_a_snapshot_scene_too() {
    let (mut manager, [primary, desk, shelf]) = three_zone_manager();
    let mut scene = make_scene("Locked");
    scene.mutation_mode = SceneMutationMode::Snapshot;
    scene.zones = manager
        .zone_records()
        .iter()
        .filter(|record| record.id != shelf)
        .map(|record| record.with_look(ZoneLook::default()))
        .collect();
    let scene_id = scene.id;
    manager
        .create(scene)
        .expect("snapshot scene should register");

    manager
        .update_zone_meta(&scene_id, desk, move_to(0))
        .expect("the order is the rig's, which no scene locks");

    assert_eq!(zone_order(&manager), [desk, primary, shelf]);
    let order = manager
        .get(&scene_id)
        .expect("snapshot scene should still exist")
        .zones
        .iter()
        .map(|zone| zone.id)
        .collect::<Vec<_>>();
    assert_eq!(order, [desk, primary], "in the zones it covers");
}

#[test]
fn apply_effect_to_zone_targets_a_named_zone_and_keeps_its_layout() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    let custom_id = manager
        .create_zone(&scene_id, "Ambient".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let custom_layout = manager
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == custom_id))
        .map(|zone| zone.layout.clone())
        .expect("custom zone should exist");

    let aurora = sample_effect("Aurora");
    let updated = manager
        .apply_effect_to_zone(custom_id, &aurora, HashMap::new(), None)
        .expect("effect should apply to the named zone");
    assert_eq!(updated.id, custom_id);
    assert_eq!(
        updated.layers.iter().find_map(|layer| match layer.source {
            LayerSource::Effect { effect_id, .. } => Some(effect_id),
            _ => None,
        }),
        Some(aurora.id)
    );
    // A named-zone apply never reshapes the zone — role and layout hold.
    assert_eq!(updated.role, ZoneRole::Custom);
    assert_eq!(updated.layout, custom_layout);

    // The Primary zone keeps whatever effect it had.
    let primary_effect = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .and_then(|zone| {
            zone.layers.iter().find_map(|layer| match layer.source {
                LayerSource::Effect { effect_id, .. } => Some(effect_id),
                _ => None,
            })
        });
    assert_ne!(primary_effect, Some(aurora.id));
}

#[test]
fn apply_effect_to_zone_rejects_an_unknown_zone() {
    let mut manager = SceneManager::with_default();
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");

    let result = manager.apply_effect_to_zone(
        ZoneId::new(),
        &sample_effect("Aurora"),
        HashMap::new(),
        None,
    );
    assert!(result.is_err(), "an unknown zone id must be rejected");
}

#[test]
fn assignment_moves_zones_and_resets_cross_zone_placement() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("device-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("device-zone"),
        )
        .expect("primary should be created");
    let custom_id = manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let mut zone = sample_zone("device-zone");
    zone.position = NormalizedPosition::new(0.9, 0.8);
    zone.rotation = 1.2;
    zone.scale = 2.0;

    manager
        .assign_output_to_zone(
            &scene_id,
            custom_id,
            zone.clone(),
            OutputPlacement::AutoGrid,
        )
        .expect("zone should move into custom zone");

    let scene = manager
        .active_scene()
        .expect("default scene should stay active");
    let custom_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == custom_id)
        .and_then(|zone| zone.layout.zones.first())
        .expect("custom zone should own moved zone");
    assert_eq!(custom_zone.id, "device-zone");
    assert_eq!(custom_zone.position, NormalizedPosition::new(0.2, 0.2));
    assert_eq!(custom_zone.size, NormalizedPosition::new(0.2, 0.15));
    assert_eq!(custom_zone.rotation, 0.0);
    assert_eq!(custom_zone.scale, 1.0);
    assert_eq!(custom_zone.display_order, 0);
    assert_eq!(custom_zone.led_mapping, Some(vec![2, 1, 0]));
    assert!(
        scene
            .primary_zone()
            .expect("primary should still exist")
            .layout
            .zones
            .is_empty()
    );

    manager
        .unassign_output(&scene_id, "device-zone")
        .expect("zone should unassign");

    assert!(
        manager
            .active_scene()
            .expect("default scene should stay active")
            .zones
            .iter()
            .all(|zone| zone.layout.zones.is_empty())
    );
}

#[test]
fn preserved_assignment_keeps_caller_placement() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("device-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("device-zone"),
        )
        .expect("primary should be created");
    let custom_id = manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let mut zone = sample_zone("device-zone");
    zone.position = NormalizedPosition::new(0.9, 0.8);
    zone.size = NormalizedPosition::new(0.42, 0.11);
    zone.rotation = 1.2;
    zone.scale = 2.0;

    manager
        .assign_output_to_zone(
            &scene_id,
            custom_id,
            zone.clone(),
            OutputPlacement::Preserve,
        )
        .expect("zone should move into custom zone");

    let scene = manager
        .active_scene()
        .expect("default scene should stay active");
    let custom_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == custom_id)
        .and_then(|zone| zone.layout.zones.first())
        .expect("custom zone should own moved zone");
    assert_eq!(custom_zone.position, zone.position);
    assert_eq!(custom_zone.size, zone.size);
    assert_eq!(custom_zone.rotation, zone.rotation);
    assert_eq!(custom_zone.scale, zone.scale);
    assert_eq!(
        custom_zone.display_order, 0,
        "display_order still tracks the slot so outputs stack predictably"
    );
}

#[test]
fn primary_and_display_zones_cannot_be_deleted_as_custom_zones() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    let primary_id = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.id)
        .expect("primary zone should exist");
    let device_id = DeviceId::new();
    store_display_zone(
        &mut manager,
        device_id,
        "Face",
        &sample_effect("Display"),
        HashMap::new(),
        sample_layout("display-zone"),
    )
    .expect("display zone should be created");
    let display_id = manager
        .active_scene()
        .and_then(|scene| scene.display_zone_for(device_id))
        .map(|zone| zone.id)
        .expect("display zone should exist");

    assert_eq!(
        manager.delete_zone(&scene_id, primary_id, &ScreenSurfaces::new()),
        Err(ZoneMutationError::InvalidRole {
            role: ZoneRole::Primary
        })
    );
    assert_eq!(
        manager.delete_zone(&scene_id, display_id, &ScreenSurfaces::new()),
        Err(ZoneMutationError::InvalidRole {
            role: ZoneRole::Display
        })
    );
}

#[test]
fn unassigned_behavior_validates_fallback_zone() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    let custom_id = manager
        .create_zone(&scene_id, "Fallback".to_owned(), None, (320, 200))
        .expect("custom fallback zone should be created");
    let revision = manager
        .active_scene()
        .expect("default scene should be active")
        .zones_revision;

    let behavior = manager
        .set_unassigned_behavior(&scene_id, UnassignedBehavior::Fallback(custom_id))
        .expect("fallback should accept existing LED zone");

    assert_eq!(behavior, UnassignedBehavior::Fallback(custom_id));
    assert!(
        manager
            .active_scene()
            .expect("default scene should stay active")
            .zones_revision
            > revision
    );
    assert_eq!(
        manager.set_unassigned_behavior(&scene_id, UnassignedBehavior::Fallback(ZoneId::new())),
        Err(ZoneMutationError::ZoneMissing)
    );
}

#[test]
fn fallback_unassigned_behavior_rejects_display_zone() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    let device_id = DeviceId::new();
    store_display_zone(
        &mut manager,
        device_id,
        "Face",
        &sample_effect("Display"),
        HashMap::new(),
        sample_layout("display-zone"),
    )
    .expect("display zone should be created");
    let display_id = manager
        .active_scene()
        .and_then(|scene| scene.display_zone_for(device_id))
        .map(|zone| zone.id)
        .expect("display zone should exist");

    assert_eq!(
        manager.set_unassigned_behavior(&scene_id, UnassignedBehavior::Fallback(display_id)),
        Err(ZoneMutationError::ZoneMissing)
    );
}

#[test]
fn effect_apply_preserves_primary_assignment_when_custom_zones_exist() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    let custom_id = manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    manager
        .assign_output_to_zone(
            &scene_id,
            custom_id,
            sample_zone("custom-zone"),
            OutputPlacement::AutoGrid,
        )
        .expect("custom zone should claim a device zone");
    let before = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.clone())
        .expect("primary zone should exist");
    let full_layout = SpatialLayout {
        zones: vec![sample_zone("primary-zone"), sample_zone("custom-zone")],
        ..sample_layout("primary-zone")
    };

    manager
        .upsert_primary_zone(
            &sample_effect("Next"),
            HashMap::new(),
            None,
            full_layout.clone(),
        )
        .expect("Default-zone effect update should succeed");

    let after = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.clone())
        .expect("primary zone should exist");
    assert_eq!(after, before);
}

#[test]
fn a_document_without_zones_takes_none_from_the_rig() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    let custom_id = manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    manager
        .assign_output_to_zone(
            &scene_id,
            custom_id,
            sample_zone("custom-zone"),
            OutputPlacement::AutoGrid,
        )
        .expect("custom zone should claim a device zone");
    let mut default_scene = manager
        .active_scene()
        .expect("default scene should be active")
        .clone();
    let primary_id = default_scene.primary_zone().expect("primary zone").id;
    default_scene.zones.clear();
    manager
        .update(default_scene)
        .expect("default scene should update");
    let full_layout = SpatialLayout {
        zones: vec![sample_zone("primary-zone"), sample_zone("custom-zone")],
        ..sample_layout("primary-zone")
    };

    let primary = manager
        .upsert_primary_zone(&sample_effect("Primary"), HashMap::new(), None, full_layout)
        .expect("the effect should apply")
        .clone();

    assert_eq!(primary.id, primary_id, "the primary zone outlives its look");
    assert!(
        primary.layout.zones.is_empty(),
        "and takes no output another zone holds"
    );
    let custom = manager
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == custom_id))
        .expect("the custom zone is still the rig's");
    assert_eq!(custom.layout.zones[0].id, "custom-zone");
}

#[test]
fn layout_sync_preserves_primary_assignment_when_custom_zones_exist() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let before = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.clone())
        .expect("primary zone should exist");

    let changed = manager.sync_primary_zone_layout(&sample_layout("new-full-layout"));

    let after = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.clone())
        .expect("primary zone should exist");
    assert!(!changed);
    assert_eq!(after, before);
}

#[test]
fn primary_zone_follows_active_layout_until_a_custom_led_zone_exists() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    let follows = |manager: &SceneManager| manager.followed_primary_zone().is_some();
    assert!(follows(&manager));

    let custom = manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    assert!(
        !follows(&manager),
        "an empty custom LED zone already gives the primary zone a layout of its own"
    );

    manager
        .delete_zone(&scene_id, custom, &ScreenSurfaces::new())
        .expect("custom zone should delete");
    assert!(follows(&manager));
}

#[test]
fn update_zone_layout_merges_placement_and_preserves_identity() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("out-1"));
    manager
        .upsert_primary_zone(
            &sample_effect("Glow"),
            HashMap::new(),
            None,
            sample_layout("out-1"),
        )
        .expect("primary should be created");
    let zone_id = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.id)
        .expect("primary zone should exist");
    let revision_before = manager
        .active_scene()
        .expect("default scene should be active")
        .zones_revision;

    // A placement edit that also attempts to rewrite hardware identity.
    let mut moved = sample_zone("out-1");
    moved.position = NormalizedPosition::new(0.9, 0.95);
    moved.display_order = 42;
    moved.device_id = "mock:HIJACKED".to_owned();
    moved.zone_name = Some("rewired".to_owned());
    moved.topology = LedTopology::Strip {
        count: 99,
        direction: StripDirection::RightToLeft,
    };
    moved.led_mapping = Some(vec![9, 9, 9]);
    let mut request = sample_layout("out-1");
    request.id = "attacker-layout".to_owned();
    request.zones = vec![moved];

    let updated = manager
        .update_zone_layout(&scene_id, zone_id, request)
        .expect("placement merge should apply");
    let output = &updated.layout.zones[0];

    // Placement and visual fields are taken from the request.
    assert_eq!(output.position, NormalizedPosition::new(0.9, 0.95));
    assert_eq!(output.display_order, 42);
    // Identity and hardware binding are preserved from the stored output.
    assert_eq!(output.device_id, "mock:out-1");
    assert_eq!(output.zone_name.as_deref(), Some("main"));
    assert!(matches!(
        output.topology,
        LedTopology::Strip { count: 3, .. }
    ));
    assert_eq!(output.led_mapping, Some(vec![2, 1, 0]));
    // The layout's own identity is preserved, not read from the request.
    assert_eq!(updated.layout.id, "layout-out-1");
    assert!(
        manager
            .active_scene()
            .expect("default scene should be active")
            .zones_revision
            > revision_before
    );
}

#[test]
fn update_zone_layout_rejects_output_set_changes() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("out-1"));
    manager
        .upsert_primary_zone(
            &sample_effect("Glow"),
            HashMap::new(),
            None,
            sample_layout("out-1"),
        )
        .expect("primary should be created");
    let zone_id = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.id)
        .expect("primary zone should exist");

    // Adding a foreign output is rejected.
    let mut extra = sample_layout("out-1");
    extra.zones.push(sample_zone("out-2"));
    assert_eq!(
        manager
            .update_zone_layout(&scene_id, zone_id, extra)
            .expect_err("an added output should be rejected"),
        ZoneMutationError::LayoutOutputMismatch
    );

    // Dropping an owned output is rejected.
    let mut empty = sample_layout("out-1");
    empty.zones.clear();
    assert_eq!(
        manager
            .update_zone_layout(&scene_id, zone_id, empty)
            .expect_err("a dropped output should be rejected"),
        ZoneMutationError::LayoutOutputMismatch
    );
}

#[test]
fn update_zone_layout_retunes_sampling_but_led_canvas_follows_the_layout() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("out-1"));
    manager
        .upsert_primary_zone(
            &sample_effect("Glow"),
            HashMap::new(),
            None,
            sample_layout("out-1"),
        )
        .expect("primary should be created");
    let zone_id = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.id)
        .expect("primary zone should exist");

    let mut request = sample_layout("out-1");
    request.canvas_width = 800;
    request.canvas_height = 600;
    request.default_sampling_mode = SamplingMode::Nearest;
    request.default_edge_behavior = EdgeBehavior::Wrap;

    let updated = manager
        .update_zone_layout(&scene_id, zone_id, request)
        .expect("sampling retune should apply");
    // An LED zone's canvas is the active layout's; a Studio save cannot give
    // it a shape of its own.
    assert_eq!(updated.layout.canvas_width, 320);
    assert_eq!(updated.layout.canvas_height, 200);
    assert_eq!(updated.layout.default_sampling_mode, SamplingMode::Nearest);
    assert_eq!(updated.layout.default_edge_behavior, EdgeBehavior::Wrap);
}

#[test]
fn update_zone_layout_adopts_request_output_order() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    let mut seed = sample_layout("out-a");
    seed.zones.push(sample_zone("out-b"));
    manager.sync_primary_zone_layout(&seed);
    manager
        .upsert_primary_zone(&sample_effect("Glow"), HashMap::new(), None, seed)
        .expect("primary should be created");
    let zone_id = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.id)
        .expect("primary zone should exist");

    // The same outputs in reversed order — the merge adopts request order,
    // since vector order is the canvas tie-breaker and drives routing.
    let mut request = sample_layout("out-a");
    request.zones = vec![sample_zone("out-b"), sample_zone("out-a")];
    let updated = manager
        .update_zone_layout(&scene_id, zone_id, request)
        .expect("reorder should apply");
    let order = updated
        .layout
        .zones
        .iter()
        .map(|zone| zone.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(order, ["out-b", "out-a"]);
}

fn led_canvases(manager: &SceneManager) -> Vec<(u32, u32)> {
    manager
        .active_scene()
        .expect("default scene should be active")
        .zones
        .iter()
        .filter(|zone| zone.display_target.is_none())
        .map(|zone| (zone.layout.canvas_width, zone.layout.canvas_height))
        .collect()
}

#[test]
fn every_led_zone_follows_a_resized_layout_canvas() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    manager
        .create_zone(&scene_id, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    let primary_outputs = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.zones.clone())
        .expect("primary zone should exist");

    let mut resized = sample_layout("new-full-layout");
    resized.canvas_width = 640;
    resized.canvas_height = 630;

    // The prepared render zones a layout transaction builds must match what
    // the commit then installs, or the transaction is rejected as stale.
    let (prepared, prepared_revision) = manager.resolved_zones_for_primary_layout(&resized);
    assert!(manager.sync_primary_zone_layout(&resized));
    assert_eq!(manager.resolved_zones().as_ref(), prepared.as_ref());
    assert_eq!(manager.resolved_zones_revision(), prepared_revision);

    assert_eq!(led_canvases(&manager), vec![(640, 630), (640, 630)]);
    let primary = manager
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .expect("primary zone should exist");
    assert_eq!(
        primary.layout.zones, primary_outputs,
        "a custom-zone scene keeps the primary zone's own placements"
    );
}

#[test]
fn a_new_custom_zone_shares_its_aligned_siblings_canvas() {
    let mut manager = SceneManager::with_default();
    let scene_id = SceneId::DEFAULT;
    manager.sync_primary_zone_layout(&sample_layout("primary-zone"));
    manager
        .upsert_primary_zone(
            &sample_effect("Primary"),
            HashMap::new(),
            None,
            sample_layout("primary-zone"),
        )
        .expect("primary should be created");
    manager
        .create_zone(&scene_id, "First".to_owned(), None, (320, 200))
        .expect("first custom zone should be created");
    let mut resized = sample_layout("new-full-layout");
    resized.canvas_width = 640;
    resized.canvas_height = 630;
    assert!(manager.sync_primary_zone_layout(&resized));

    // The caller sampled the canvas before the resize landed; the new zone
    // still joins its siblings on the current canvas.
    let custom = manager
        .create_zone(&scene_id, "Second".to_owned(), None, (320, 200))
        .expect("second custom zone should be created");
    let zone = manager
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == custom))
        .expect("custom zone should exist");
    assert_eq!(
        (zone.layout.canvas_width, zone.layout.canvas_height),
        (640, 630)
    );
    assert_eq!(led_canvases(&manager), vec![(640, 630); 3]);
}

// ── Zone names ───────────────────────────────────────────────────────────

fn rename(name: &str) -> ZoneMetaPatch {
    ZoneMetaPatch {
        name: Some(name.to_owned()),
        ..ZoneMetaPatch::default()
    }
}

fn zone_names(manager: &SceneManager) -> Vec<String> {
    manager
        .active_scene()
        .expect("a scene should be active")
        .zones
        .iter()
        .map(|zone| zone.name.clone())
        .collect()
}

#[test]
fn creating_an_led_zone_under_a_taken_name_is_refused() {
    let (mut manager, [_, desk, _]) = three_zone_manager();
    let before = zone_names(&manager);

    for name in ["Desk", "desk", "  DESK  ", "\tDesk\n"] {
        assert_eq!(
            manager.create_zone(&SceneId::DEFAULT, name.to_owned(), None, (320, 200)),
            Err(ZoneMutationError::DuplicateName {
                name: name.trim().to_owned(),
                holder: desk,
            }),
            "{name:?} is the desk zone's name"
        );
    }
    assert_eq!(zone_names(&manager), before, "no zone was created");
    manager
        .create_zone(&SceneId::DEFAULT, "Desk lamp".to_owned(), None, (320, 200))
        .expect("a different name is free");
}

#[test]
fn renaming_an_led_zone_onto_a_taken_name_is_refused_whole() {
    let (mut manager, [_, desk, shelf]) = three_zone_manager();

    for name in ["Desk", " desk ", "DESK"] {
        let refused = manager
            .update_zone_meta(
                &SceneId::DEFAULT,
                shelf,
                ZoneMetaPatch {
                    name: Some(name.to_owned()),
                    brightness: Some(0.25),
                    index: Some(0),
                    ..ZoneMetaPatch::default()
                },
            )
            .expect_err("the desk zone holds that name");
        assert_eq!(
            refused,
            ZoneMutationError::DuplicateName {
                name: name.trim().to_owned(),
                holder: desk,
            }
        );
    }
    let scene = manager.active_scene().expect("default scene");
    let shelf_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == shelf)
        .expect("shelf zone");
    assert_eq!(shelf_zone.name, "Shelf");
    assert!(
        (shelf_zone.brightness - 1.0).abs() < f32::EPSILON,
        "a refused rename lands none of its patch"
    );
    assert_eq!(scene.zones.last().map(|zone| zone.id), Some(shelf));

    let renamed = manager
        .update_zone_meta(&SceneId::DEFAULT, shelf, rename("  SHELF "))
        .expect("a zone may restyle its own name");
    assert_eq!(renamed.name, "  SHELF ");
}

#[test]
fn display_zones_neither_hold_nor_claim_led_zone_names() {
    let mut manager = SceneManager::with_default();
    let face = sample_effect("Face");
    let first = store_display_zone(
        &mut manager,
        DeviceId::new(),
        "Lian Li LCD",
        &face,
        HashMap::new(),
        sample_layout("lcd-a"),
    )
    .expect("first screen");
    let second = store_display_zone(
        &mut manager,
        DeviceId::new(),
        "Lian Li LCD",
        &face,
        HashMap::new(),
        sample_layout("lcd-b"),
    )
    .expect("a second screen of the same model");
    assert_eq!(first.name, second.name);

    let led = manager
        .create_zone(
            &SceneId::DEFAULT,
            "Lian Li LCD Face".to_owned(),
            None,
            (320, 200),
        )
        .expect("a display zone's name does not hold an LED zone's");
    manager
        .update_zone_meta(&SceneId::DEFAULT, second.id, rename("lian li lcd face"))
        .expect("a display zone may take any name");
    assert_eq!(
        manager.create_zone(
            &SceneId::DEFAULT,
            "LIAN LI LCD FACE".to_owned(),
            None,
            (320, 200),
        ),
        Err(ZoneMutationError::DuplicateName {
            name: "LIAN LI LCD FACE".to_owned(),
            holder: led,
        }),
        "the LED zone holds the name against other LED zones"
    );
}

#[test]
fn a_rig_never_holds_two_zones_of_one_name() {
    let (mut manager, [_, kitchen, pantry]) = three_zone_manager();
    manager
        .update_zone_meta(&SceneId::DEFAULT, kitchen, rename("Kitchen"))
        .expect("rename");
    let mut twins = manager.zone_records().to_vec();
    twins[2].name = " kitchen".to_owned();
    assert!(
        manager.restore_partition(twins).is_err(),
        "a stored partition with twins does not load"
    );

    let patched = manager
        .update_zone_meta(
            &SceneId::DEFAULT,
            kitchen,
            ZoneMetaPatch {
                name: Some("Kitchen".to_owned()),
                brightness: Some(0.5),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("a patch that keeps a zone's name lands");
    assert!((patched.brightness - 0.5).abs() < f32::EPSILON);
    assert_eq!(
        manager
            .update_zone_meta(&SceneId::DEFAULT, kitchen, rename("KITCHEN"))
            .map(|zone| zone.name),
        Ok("KITCHEN".to_owned()),
        "restyling a zone's own name is not a collision"
    );
    assert_eq!(
        manager.update_zone_meta(&SceneId::DEFAULT, pantry, rename("kitchen")),
        Err(ZoneMutationError::DuplicateName {
            name: "kitchen".to_owned(),
            holder: kitchen,
        })
    );
}
