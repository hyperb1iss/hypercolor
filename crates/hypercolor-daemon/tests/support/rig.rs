//! A rig for tests that author their own zones.
//!
//! A scene can only show zones the rig has, so a test that writes a scene
//! document installs the zones of every scene it is about to create first.

#![allow(
    dead_code,
    reason = "every test binary compiles this module and none calls all of it"
)]

use hypercolor_daemon::domain::scene::SceneMutation;
use hypercolor_types::event::SceneChangeReason;
use hypercolor_types::scene::{Scene, Zone, ZoneLook, ZoneRecord, ZoneRole};

/// The partition the lighting zones among `zones` describe.
///
/// A zone that appears twice counts once. Exactly one zone of a rig is the
/// primary one: the first marked so, or the first of all.
pub fn rig_of<'a>(zones: impl IntoIterator<Item = &'a Zone>) -> Vec<ZoneRecord> {
    let mut records: Vec<ZoneRecord> = Vec::new();
    for zone in zones.into_iter().filter(|zone| zone.is_led_zone()) {
        if !records.iter().any(|record| record.id == zone.id) {
            records.push(zone.record());
        }
    }
    let primary = records
        .iter()
        .position(|record| record.role == ZoneRole::Primary)
        .unwrap_or(0);
    for (index, record) in records.iter_mut().enumerate() {
        record.role = if index == primary {
            ZoneRole::Primary
        } else {
            ZoneRole::Custom
        };
    }
    records
}

/// Make the lighting zones among `zones` the rig's, in place of its own.
pub fn install_rig<'a>(mutation: &mut SceneMutation, zones: impl IntoIterator<Item = &'a Zone>) {
    mutation
        .restore_partition(rig_of(zones))
        .expect("the test's zones are a partition");
}

/// Every zone of a rig with nothing in it, for a scene that covers them all.
pub fn blank_looks(records: &[ZoneRecord]) -> Vec<Zone> {
    records
        .iter()
        .map(|record| record.with_look(ZoneLook::default()))
        .collect()
}

/// Put a scene on, over a rig made of the zones it brings.
///
/// Render tests author the zone lists the renderer moves between, and two
/// such lists need not describe one rig. Installing a scene's zones along
/// with it hands the renderer exactly those lists. A scene that brings no
/// lighting zone shows nothing in every zone the rig has.
pub fn show_scene(mutation: &mut SceneMutation, scene: &Scene) {
    write_scene(mutation, scene);
    mutation
        .activate(scene.id, None, SceneChangeReason::UserActivate)
        .expect("the scene should activate");
}

/// Store a scene over a rig made of the zones it brings; see [`show_scene`].
pub fn write_scene(mutation: &mut SceneMutation, scene: &Scene) {
    let mut scene = scene.clone();
    if scene.zones.iter().any(Zone::is_led_zone) {
        install_rig(mutation, &scene.zones);
    } else {
        scene
            .zones
            .extend(blank_looks(mutation.scenes().zone_records()));
    }
    if mutation.scenes().get(&scene.id).is_some() {
        mutation
            .update_scene(scene)
            .expect("the scene should update");
    } else {
        mutation
            .create_scene(scene)
            .expect("the scene should be created");
    }
}
