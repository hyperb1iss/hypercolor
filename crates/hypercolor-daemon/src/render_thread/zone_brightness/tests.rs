use std::collections::HashMap;
use std::sync::Arc;

use hypercolor_types::scene::{UnassignedBehavior, Zone, ZoneId, ZoneRole};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
};

use super::SceneZoneBrightnessCache;
use crate::render_thread::scene_snapshot::{SceneRuntimeSnapshot, SceneTransitionSnapshot};

fn output(id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: format!("mock:{id}"),
        zone_name: None,
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(1.0, 1.0),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Point,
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

fn zone(brightness: f32, outputs: &[&str]) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: outputs.join("+"),
        description: None,
        layers: Vec::new(),
        layout: SpatialLayout {
            id: "zone-brightness".to_owned(),
            name: "Zone Brightness".to_owned(),
            description: None,
            canvas_width: 320,
            canvas_height: 200,
            zones: outputs.iter().map(|id| output(id)).collect(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        },
        brightness,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Custom,
        controls_version: 0,
        layers_version: 0,
    }
}

fn runtime(
    zones: &[Zone],
    revision: u64,
    unassigned_behavior: UnassignedBehavior,
    transition: Option<(u64, f32)>,
) -> SceneRuntimeSnapshot {
    SceneRuntimeSnapshot {
        active_scene_id: None,
        active_scene_name: None,
        active_transition: transition.map(|(epoch, eased_progress)| SceneTransitionSnapshot {
            epoch,
            progress: eased_progress,
            eased_progress,
            ..SceneTransitionSnapshot::default()
        }),
        arrived_transition: None,
        resolved_zones: zones.to_vec().into(),
        resolved_zones_revision: revision,
        zone_layout_preview_generation: 0,
        active_render_zone_count: u32::try_from(zones.len()).unwrap_or(u32::MAX),
        active_display_zone_target_fps: HashMap::new(),
        active_display_zone_output_routes: HashMap::new(),
        active_display_zone_descriptors: HashMap::new(),
        unassigned_behavior,
        device_registry_generation: 0,
    }
}

/// A steady scene hands the router the table it already built, through a
/// transition as after it: the router fades each LED's brightness itself.
#[test]
fn the_table_is_rebuilt_only_for_another_scene() {
    let old = [zone(0.4, &["room"])];
    let new = [zone(0.2, &["room"])];
    let mut cache = SceneZoneBrightnessCache::default();

    let steady = Arc::clone(cache.table(&runtime(&old, 1, UnassignedBehavior::Off, None)));
    assert!(Arc::ptr_eq(
        &steady,
        cache.table(&runtime(&old, 1, UnassignedBehavior::Off, None))
    ));

    let fading =
        Arc::clone(cache.table(&runtime(&new, 2, UnassignedBehavior::Off, Some((1, 0.0)))));
    assert!((fading.get("room") - 0.2).abs() < 1e-6);
    for transition in [Some((1, 0.5)), None] {
        assert!(
            Arc::ptr_eq(
                &fading,
                cache.table(&runtime(&new, 2, UnassignedBehavior::Off, transition))
            ),
            "at {transition:?}"
        );
    }
}
