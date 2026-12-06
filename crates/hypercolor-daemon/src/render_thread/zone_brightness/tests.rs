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

fn assert_factor(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{what}: expected {expected}, got {actual}"
    );
}

/// The old scene lights `both` at full and `old_only` at 0.4. The new one
/// lights `both` at 0.2, `new_only` at 0.6, and paints unassigned outputs
/// with its dimmed zone.
#[test]
fn a_transition_fades_the_factors_by_its_eased_progress() {
    let old = [zone(1.0, &["both"]), zone(0.4, &["old_only"])];
    let dimmed = zone(0.2, &["both"]);
    let new_fallback = UnassignedBehavior::Fallback(dimmed.id);
    let new = [dimmed, zone(0.6, &["new_only"])];
    let mut cache = SceneZoneBrightnessCache::default();

    let steady = Arc::clone(cache.table(&runtime(&old, 1, UnassignedBehavior::Off, None)));
    assert!(
        Arc::ptr_eq(
            &steady,
            cache.table(&runtime(&old, 1, UnassignedBehavior::Off, None))
        ),
        "a steady frame hands back the table it already built"
    );

    let first = Arc::clone(cache.table(&runtime(&new, 2, new_fallback.clone(), Some((1, 0.0)))));
    assert_factor(first.get("both"), 1.0, "first frame, both scenes");
    assert_factor(first.get("old_only"), 0.4, "first frame, old scene only");
    assert_factor(first.get("new_only"), 0.6, "first frame, new scene only");
    assert_factor(first.unassigned(), 1.0, "first frame, unassigned");

    let middle = Arc::clone(cache.table(&runtime(&new, 2, new_fallback.clone(), Some((1, 0.5)))));
    assert_factor(middle.get("both"), 0.6, "middle frame, both scenes");
    assert_factor(middle.get("old_only"), 0.4, "middle frame, old scene only");
    assert_factor(middle.get("new_only"), 0.6, "middle frame, new scene only");
    assert_factor(middle.unassigned(), 0.6, "middle frame, unassigned");

    let last = Arc::clone(cache.table(&runtime(&new, 2, new_fallback.clone(), Some((1, 1.0)))));
    assert_factor(last.get("both"), 0.2, "last frame, both scenes");
    assert_factor(last.get("new_only"), 0.6, "last frame, new scene only");
    assert_factor(last.unassigned(), 0.2, "last frame, unassigned");

    let settled = Arc::clone(cache.table(&runtime(&new, 2, new_fallback.clone(), None)));
    assert_factor(settled.get("both"), 0.2, "after the transition");
    assert_factor(
        settled.get("old_only"),
        1.0,
        "the old scene's output is gone",
    );
    assert!(
        Arc::ptr_eq(&settled, cache.table(&runtime(&new, 2, new_fallback, None))),
        "once the transition ends the steady path builds nothing per frame"
    );
}

#[test]
fn an_interrupted_transition_fades_on_from_where_it_stood() {
    let start = [zone(1.0, &["room"])];
    let half = [zone(0.5, &["room"])];
    let dark = [zone(0.0, &["room"])];
    let mut cache = SceneZoneBrightnessCache::default();
    let _ = cache.table(&runtime(&start, 1, UnassignedBehavior::Off, None));

    let halfway = cache.table(&runtime(&half, 2, UnassignedBehavior::Off, Some((1, 0.5))));
    assert_factor(halfway.get("room"), 0.75, "halfway to 0.5");

    let restarted = cache.table(&runtime(&dark, 3, UnassignedBehavior::Off, Some((2, 0.0))));
    assert_factor(
        restarted.get("room"),
        0.75,
        "a new transition starts where the last stood",
    );
    let onward = cache.table(&runtime(&dark, 3, UnassignedBehavior::Off, Some((2, 0.5))));
    assert_factor(onward.get("room"), 0.375, "and fades on to the new scene");
}

#[test]
fn a_transition_that_dims_nothing_hands_over_the_target_table() {
    let old = [zone(1.0, &["room"])];
    let new = [zone(1.0, &["room"]), zone(1.0, &["desk"])];
    let mut cache = SceneZoneBrightnessCache::default();
    let _ = cache.table(&runtime(&old, 1, UnassignedBehavior::Off, None));

    let fading =
        Arc::clone(cache.table(&runtime(&new, 2, UnassignedBehavior::Off, Some((1, 0.3)))));
    let settled = cache.table(&runtime(&new, 2, UnassignedBehavior::Off, None));

    assert!(
        Arc::ptr_eq(&fading, settled),
        "no factor moves, so no crossfade table is built"
    );
}
