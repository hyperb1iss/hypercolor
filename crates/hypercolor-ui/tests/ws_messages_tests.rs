use std::collections::HashMap;

use hypercolor_types::event::{LayerHealth, SceneLibraryChangeKind, ZoneChangeKind};
use hypercolor_types::scene::{SceneKind, SceneMutationMode, ZoneRole};
use hypercolor_ui::api::EffectLayerTarget;
use hypercolor_ui::ws::messages::{
    EFFECT_STARTED_EVENTS, EFFECT_STOPPED_EVENTS, FailedLayer, InitialSubscriptionAdmission,
    OutputPowerReconciler, PerformanceMetrics, SCENE_EVENTS, extract_effect_error_hint,
    extract_layer_health, extract_scene_event_hint, hello_run_epoch,
    initial_subscription_admission, is_resync_required, layer_health_key, reset_layer_health_cache,
    scene_event_affects_active_effect, scene_event_requires_effect_refresh,
    sequence_scene_event_hint, zone_has_degraded_layer,
};
use serde_json::json;

#[test]
fn effect_lifecycle_vocabulary_has_no_retired_global_aliases() {
    assert_eq!(EFFECT_STARTED_EVENTS, ["effect_started"]);
    assert_eq!(EFFECT_STOPPED_EVENTS, ["effect_stopped"]);
}

#[test]
fn output_power_reconciliation_rejects_an_older_rest_response() {
    let mut reconciler = OutputPowerReconciler::default();
    let started_fetch = reconciler.begin();
    let stopped_fetch = reconciler.begin();

    assert!(!reconciler.accepts(started_fetch));
    assert!(reconciler.accepts(stopped_fetch));
}

#[test]
fn initial_subscription_admission_requires_a_real_acknowledgment() {
    assert_eq!(
        initial_subscription_admission(&serde_json::json!({ "type": "subscribed" })),
        InitialSubscriptionAdmission::Admitted
    );
    assert_eq!(
        initial_subscription_admission(&serde_json::json!({
            "type": "error",
            "code": "invalid_subscription"
        })),
        InitialSubscriptionAdmission::Rejected
    );
    assert_eq!(
        initial_subscription_admission(&serde_json::json!({ "type": "hello" })),
        InitialSubscriptionAdmission::Pending
    );
}

#[test]
fn resync_required_is_only_recognized_as_an_event() {
    assert!(is_resync_required(&serde_json::json!({
        "type": "event",
        "event": "resync_required",
    })));
    assert!(!is_resync_required(&serde_json::json!({
        "type": "hello",
        "event": "resync_required",
    })));
    assert!(!is_resync_required(&serde_json::json!({
        "type": "event",
        "event": "paused",
    })));
}

#[test]
fn layout_changes_invalidate_layout_resources_without_control_chatter() {
    use hypercolor_ui::ws::messages::LAYOUT_EVENTS;

    assert!(LAYOUT_EVENTS.contains(&"layout_changed"));
    assert!(!LAYOUT_EVENTS.contains(&"effect_control_changed"));
    assert!(!LAYOUT_EVENTS.contains(&"device_state_changed"));
}

#[test]
fn control_changes_do_not_invalidate_effect_metadata() {
    assert!(SCENE_EVENTS.contains(&"effect_control_changed"));
    let hint = extract_scene_event_hint(
        "effect_control_changed",
        &serde_json::json!({
            "zone_id": "zone-2",
            "layer_id": "layer-4",
            "control_id": "speed",
        }),
    );
    assert_eq!(hint.zone_id.as_deref(), Some("zone-2"));
    assert!(!scene_event_affects_active_effect(&hint));
}

#[test]
fn a_compound_control_edit_invalidates_the_scene_once_without_reloading_faces() {
    let before = sequence_scene_event_hint(
        None,
        extract_scene_event_hint(
            "active_scene_changed",
            &serde_json::json!({"current": "scene-1"}),
        ),
    );
    let commit = sequence_scene_event_hint(
        Some(&before),
        extract_scene_event_hint(
            "zone_changed",
            &serde_json::json!({"zone_id": "screen", "kind": "controls_patched", "role": "display"}),
        ),
    );
    let first = sequence_scene_event_hint(
        Some(&commit),
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "screen", "control_id": "glow"}),
        ),
    );
    let second = sequence_scene_event_hint(
        Some(&first),
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "screen", "control_id": "speed"}),
        ),
    );
    assert_eq!(second.scene_generation, before.scene_generation + 1);
    assert_eq!(second.control_generations.get("screen"), Some(&1));
    assert_eq!(second.structural_generation, before.structural_generation);
    assert!(!scene_event_requires_effect_refresh(
        Some(&before),
        &second,
        Some("primary")
    ));
    assert!(scene_event_requires_effect_refresh(
        Some(&before),
        &second,
        Some("screen")
    ));
}

#[test]
fn the_zone_commit_refreshes_primary_controls_without_per_control_notifications() {
    let commit = sequence_scene_event_hint(
        None,
        extract_scene_event_hint(
            "zone_changed",
            &serde_json::json!({"zone_id": "primary", "kind": "controls_patched"}),
        ),
    );
    assert_eq!(commit.scene_generation, 1);
    assert!(scene_event_requires_effect_refresh(
        None,
        &commit,
        Some("primary")
    ));
    assert!(!scene_event_requires_effect_refresh(
        None,
        &commit,
        Some("screen")
    ));
}

#[test]
fn batched_control_hints_preserve_primary_and_structural_invalidations() {
    let before = sequence_scene_event_hint(
        None,
        extract_scene_event_hint(
            "active_scene_changed",
            &serde_json::json!({"current": "scene-1"}),
        ),
    );
    let primary = sequence_scene_event_hint(
        Some(&before),
        extract_scene_event_hint(
            "zone_changed",
            &serde_json::json!({"zone_id": "primary", "kind": "controls_patched"}),
        ),
    );
    let screen = sequence_scene_event_hint(
        Some(&primary),
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "screen"}),
        ),
    );
    assert!(scene_event_requires_effect_refresh(
        Some(&before),
        &screen,
        Some("primary")
    ));

    let structural = sequence_scene_event_hint(
        Some(&screen),
        extract_scene_event_hint(
            "zone_changed",
            &serde_json::json!({"zone_id": "primary", "role": "primary", "kind": "updated"}),
        ),
    );
    let later_control = sequence_scene_event_hint(
        Some(&structural),
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "screen"}),
        ),
    );
    assert_eq!(
        later_control.structural_generation,
        screen.structural_generation + 1
    );
    assert!(scene_event_requires_effect_refresh(
        Some(&screen),
        &later_control,
        Some("primary")
    ));

    let activated = sequence_scene_event_hint(
        Some(&later_control),
        extract_scene_event_hint(
            "active_scene_changed",
            &serde_json::json!({"current": "scene-2"}),
        ),
    );
    assert!(activated.control_generations.is_empty());
    assert!(scene_event_requires_effect_refresh(
        Some(&later_control),
        &activated,
        Some("primary")
    ));
}

#[test]
fn identical_scene_hints_remain_distinct_invalidation_edges() {
    let first = sequence_scene_event_hint(
        None,
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "zone-2", "layer_id": "layer-4"}),
        ),
    );
    let second = sequence_scene_event_hint(
        Some(&first),
        extract_scene_event_hint(
            "effect_control_changed",
            &serde_json::json!({"zone_id": "zone-2", "layer_id": "layer-4"}),
        ),
    );

    assert_ne!(first, second);
    assert_eq!(first.generation, 1);
    assert_eq!(second.generation, 2);
}

#[test]
fn reconnect_reset_drops_accumulated_layer_health() {
    let mut health = HashMap::from([(
        layer_health_key("scene-1", "zone-1", "layer-1"),
        LayerHealth::AssetMissing,
    )]);
    reset_layer_health_cache(&mut health);
    assert!(health.is_empty());
}

#[test]
fn extract_scene_event_hint_parses_active_scene_payload() {
    let hint = extract_scene_event_hint(
        "active_scene_changed",
        &serde_json::json!({
            "current": "scene-1",
            "current_name": "Named Scene",
            "current_kind": "named",
            "current_mutation_mode": "snapshot",
            "current_snapshot_locked": true,
        }),
    );

    assert_eq!(hint.event_type, "active_scene_changed");
    assert_eq!(hint.scene_id.as_deref(), Some("scene-1"));
    assert_eq!(hint.scene_name.as_deref(), Some("Named Scene"));
    assert_eq!(hint.scene_kind, Some(SceneKind::Named));
    assert_eq!(hint.scene_mutation_mode, Some(SceneMutationMode::Snapshot));
    assert_eq!(hint.scene_snapshot_locked, Some(true));
    assert_eq!(hint.zone_role, None);
    assert_eq!(hint.zone_change_kind, None);
    assert!(scene_event_affects_active_effect(&hint));
}

#[test]
fn extract_scene_event_hint_parses_zone_identity() {
    let hint = extract_scene_event_hint(
        "zone_changed",
        &serde_json::json!({
            "scene_id": "scene-1",
            "zone_id": "zone-2",
            "role": "custom",
            "kind": "updated",
        }),
    );

    assert_eq!(hint.scene_id.as_deref(), Some("scene-1"));
    assert_eq!(hint.zone_id.as_deref(), Some("zone-2"));
    assert_eq!(hint.zone_role, Some(ZoneRole::Custom));
    assert_eq!(hint.zone_change_kind, Some(ZoneChangeKind::Updated));
    // The overloaded `kind` field must not leak into the scene-kind slot.
    assert_eq!(hint.scene_kind, None);
    assert!(scene_event_affects_active_effect(&hint));
}

#[test]
fn extract_scene_event_hint_parses_scene_library_change() {
    let hint = extract_scene_event_hint(
        "scene_library_changed",
        &serde_json::json!({
            "scene_id": "scene-9",
            "kind": "created",
            "name": "Movie Night",
        }),
    );

    assert_eq!(hint.scene_id.as_deref(), Some("scene-9"));
    assert_eq!(hint.scene_name.as_deref(), Some("Movie Night"));
    assert_eq!(
        hint.library_change_kind,
        Some(SceneLibraryChangeKind::Created)
    );
    assert_eq!(hint.scene_kind, None);
    assert!(
        !scene_event_affects_active_effect(&hint),
        "library CRUD must not trigger an active-effect refetch"
    );
}

#[test]
fn performance_metrics_deserializes_renderer_diagnostics() {
    let metrics: PerformanceMetrics = serde_json::from_value(serde_json::json!({
        "fps": {
            "target": 60,
            "ceiling": 60,
            "capacity": 60.0,
            "delivered": 58.4,
            "dropped": 1
        },
        "frame_time": { "avg_ms": 8.1, "p95_ms": 12.4, "p99_ms": 15.9, "max_ms": 18.2 },
        "input_latency": {
            "sample_count": 600,
            "avg_ms": 0.31,
            "p95_ms": 0.72,
            "p99_ms": 0.91,
            "max_ms": 1.08
        },
        "stages": {
            "producer_effect_rendering_ms": 2.1,
            "producer_preview_compose_ms": 3.4,
            "composition_ms": 4.2,
            "publish_frame_data_ms": 0.1,
            "publish_zone_canvas_ms": 0.2,
            "publish_preview_ms": 0.3,
            "publish_events_ms": 0.4
        },
        "pacing": {
            "gpu_zone_sampling": 114,
            "gpu_sample_cpu_fallback": 2,
            "gpu_readback_failed_frames": 4,
            "scene_canvas_forced_surface": 5,
            "full_frame_copy_frames": 6
        },
        "effect_health": {
            "servo_render_gpu_frames_total": 120,
            "servo_render_cpu_frames_total": 3,
            "servo_render_cached_frames_total": 9,
            "servo_gpu_import_failures_total": 1,
            "servo_gpu_import_fallbacks_total": 2,
            "servo_gpu_import_fallback_reason": "unsupported format",
            "servo_gpu_import_windows_sync_mode": "gl_finish",
            "servo_gpu_import_stale_frame_total": 3,
            "servo_gpu_import_adapter_mismatch_total": 4,
            "servo_gpu_import_max_ms": 1.7,
            "producer_gpu_frames_total": 130,
            "producer_cpu_frames_total": 5,
            "servo_render_readback_max_ms": 0.0
        },
        "timeline": {
            "frame_token": 42,
            "compositor_backend": "gpu",
            "gpu_zone_sampling": true,
            "gpu_readback_failed": true,
            "budget_ms": 16.67
        },
        "render_surfaces": {
            "scene_pool_saturation_reallocs": 7,
            "direct_pool_saturation_reallocs": 8,
            "scene_pool_grown_slots": 1,
            "scene_pool_slot_count": 4,
            "scene_pool_shared_published_slots": 2
        },
        "preview": {
            "canvas_receivers": 1,
            "canvas_demand": {
                "subscribers": 1,
                "max_fps": 60,
                "max_width": 1280,
                "max_height": 720,
                "any_rgba": true
            }
        },
        "display_output": {
            "captured_devices": 1,
            "preview_subscribers": 2,
            "write_failures_total": 3,
            "retry_attempts_total": 4,
            "display_lane": {
                "display_frames_total": 100,
                "display_frames_delayed_for_led_total": 6,
                "display_led_priority_wait_max_ms": 0.8
            }
        },
        "copies": {
            "full_frame_count": 2,
            "full_frame_kb": 2400.0,
            "producer_reason": "readback",
            "publication_reason": "canvas",
            "session_full_frame_count": 7,
            "session_full_frame_frames": 4,
            "session_full_frame_bytes": 9830400
        },
        "memory": { "daemon_rss_mb": 100.0, "canvas_buffer_kb": 1200 },
        "devices": { "connected": 2, "total_leds": 300, "output_errors": 0 },
        "websocket": { "client_count": 1, "bytes_sent_per_sec": 2048.0 }
    }))
    .expect("metrics payload should include renderer diagnostics");

    assert_eq!(metrics.fps.ceiling, 60);
    assert_eq!(metrics.fps.capacity, 60.0);
    assert_eq!(metrics.fps.delivered, 58.4);
    assert_eq!(metrics.input_latency.sample_count, 600);
    assert_eq!(metrics.input_latency.p99_ms, 0.91);
    assert_eq!(metrics.stages.producer_scene_compose_ms, 3.4);
    assert_eq!(metrics.effect_health.servo_render_gpu_frames_total, 120);
    assert_eq!(
        metrics
            .effect_health
            .servo_gpu_import_fallback_reason
            .as_deref(),
        Some("unsupported format")
    );
    assert_eq!(
        metrics
            .effect_health
            .servo_gpu_import_windows_sync_mode
            .as_deref(),
        Some("gl_finish")
    );
    assert_eq!(metrics.effect_health.servo_gpu_import_stale_frame_total, 3);
    assert_eq!(
        metrics
            .effect_health
            .servo_gpu_import_adapter_mismatch_total,
        4
    );
    assert!(metrics.timeline.gpu_readback_failed);
    assert_eq!(metrics.render_surfaces.scene_pool_saturation_reallocs, 7);
    assert_eq!(metrics.display_output.write_failures_total, 3);
    assert_eq!(metrics.copies.producer_reason.as_deref(), Some("readback"));
    assert_eq!(metrics.copies.session_full_frame_count, 7);
    assert_eq!(metrics.copies.session_full_frame_frames, 4);
    assert_eq!(metrics.copies.session_full_frame_bytes, 9_830_400);
}

#[test]
fn performance_metrics_preserves_zero_delivered_fps() {
    let metrics: PerformanceMetrics = serde_json::from_value(serde_json::json!({
        "fps": {
            "target": 60,
            "capacity": 60.0,
            "delivered": 0.0
        }
    }))
    .expect("new metrics payload should deserialize");

    assert_eq!(metrics.fps.delivered, 0.0);
}

#[test]
fn performance_metrics_decodes_hidden_stage_durations() {
    let metrics: PerformanceMetrics = serde_json::from_value(serde_json::json!({
        "timeline": {
            "input_done_ms": 0.32,
            "deferred_sample_ms": 0.25,
            "producer_done_ms": 1.04,
            "composition_done_ms": 1.34,
            "preview_advance_ms": 1.4,
            "sampling_done_ms": 2.9,
            "future_stage_ms": 3.5
        }
    }))
    .expect("timeline with hidden stage durations should deserialize");

    assert_eq!(metrics.timeline.deferred_sample_ms, 0.25);
    assert_eq!(metrics.timeline.preview_advance_ms, 1.4);
    assert_eq!(metrics.timeline.producer_done_ms, 1.04);
}

#[test]
fn performance_metrics_defaults_missing_optional_stage_durations() {
    let metrics: PerformanceMetrics = serde_json::from_value(serde_json::json!({
        "timeline": {
            "input_done_ms": 0.32,
            "producer_done_ms": 1.04,
            "composition_done_ms": 1.34,
            "sampling_done_ms": 2.9
        }
    }))
    .expect("partial timeline payload should deserialize");

    assert_eq!(metrics.timeline.deferred_sample_ms, 0.0);
    assert_eq!(metrics.timeline.preview_advance_ms, 0.0);
    assert_eq!(metrics.timeline.sampling_done_ms, 2.9);
}

#[test]
fn extract_scene_event_hint_parses_display_zone_metadata() {
    let hint = extract_scene_event_hint(
        "zone_changed",
        &serde_json::json!({
            "scene_id": "scene-1",
            "zone_id": "zone-1",
            "role": "display",
            "kind": "controls_patched",
        }),
    );

    assert_eq!(hint.event_type, "zone_changed");
    assert_eq!(hint.scene_id.as_deref(), Some("scene-1"));
    assert_eq!(hint.zone_role, Some(ZoneRole::Display));
    assert_eq!(hint.zone_change_kind, Some(ZoneChangeKind::ControlsPatched));
}

#[test]
fn scene_event_affects_active_effect_ignores_display_zone_changes() {
    let hint = extract_scene_event_hint(
        "zone_changed",
        &serde_json::json!({
            "scene_id": "scene-1",
            "zone_id": "zone-1",
            "role": "display",
            "kind": "updated",
        }),
    );

    assert!(!scene_event_affects_active_effect(&hint));
}

#[test]
fn scene_event_affects_active_effect_keeps_primary_zone_changes() {
    let hint = extract_scene_event_hint(
        "zone_changed",
        &serde_json::json!({
            "scene_id": "scene-1",
            "zone_id": "zone-1",
            "role": "primary",
            "kind": "updated",
        }),
    );

    assert_eq!(hint.zone_role, Some(ZoneRole::Primary));
    assert_eq!(hint.zone_change_kind, Some(ZoneChangeKind::Updated));
    assert!(scene_event_affects_active_effect(&hint));
}

#[test]
fn extract_effect_error_hint_parses_fallback_payload() {
    let hint = extract_effect_error_hint(
        "effect_error",
        &serde_json::json!({
            "effect_id": "effect-1",
            "error": "render exploded",
            "fallback": "clear_zones",
        }),
    )
    .expect("effect error hint");

    assert_eq!(hint.event_type, "effect_error");
    assert_eq!(hint.effect_id, "effect-1");
    assert_eq!(hint.error, "render exploded");
    assert_eq!(hint.fallback.as_deref(), Some("clear_zones"));
}

#[test]
fn an_effect_error_is_over_once_its_own_layer_plays_again() {
    let error = |fallback: Option<&str>, reason: &str| {
        extract_effect_error_hint(
            "effect_error",
            &json!({
                "effect_id": "effect-1",
                "error": "zone 'Main' effect 'Web Viewport' (effect-1) failed: no answer",
                "fallback": fallback,
            }),
        )
        .expect("an effect error")
        .about(&mut Some(FailedLayer {
            key: "scene/zone/a".to_owned(),
            reason: reason.to_owned(),
        }))
    };

    let (a, b) = ("scene/zone/a", "scene/zone/b");
    let refused = error(None, "no answer");
    assert!(refused.is_over(a, &LayerHealth::Active));
    // Another layer can fail for the same reason and recover on its own.
    assert!(!refused.is_over(b, &LayerHealth::Active));
    // Trying again can still fail.
    assert!(!refused.is_over(a, &LayerHealth::Loading));
    assert!(refused.is_retrying(&HashMap::from([(a.to_owned(), LayerHealth::Loading)])));
    assert!(!refused.is_retrying(&HashMap::from([(b.to_owned(), LayerHealth::Loading)])));
    // The error is about something other than the last layer that failed.
    assert!(!error(None, "no shader").is_over(a, &LayerHealth::Active));
    // The effect was taken off, and what plays now is something else.
    assert!(!error(Some("clear_zones"), "no answer").is_over(a, &LayerHealth::Active));
}

#[test]
fn an_effect_error_is_about_one_layer_only() {
    let failed = |layer: Option<&str>| {
        extract_effect_error_hint(
            "effect_error",
            &json!({ "effect_id": "effect-1", "error": "no answer" }),
        )
        .expect("an effect error")
        .about(&mut layer.map(|layer| FailedLayer {
            key: layer_health_key("scene", "zone-1", layer),
            reason: "no answer".to_owned(),
        }))
    };
    let target = |effect: &str, zone: &str, layer: &str| EffectLayerTarget {
        effect_id: effect.to_owned(),
        zone_id: zone.to_owned(),
        layer_id: layer.to_owned(),
    };

    let error = failed(Some("layer-1"));
    assert!(error.is_about(&target("effect-1", "zone-1", "layer-1")));
    // The same effect plays elsewhere, with a URL of its own.
    assert!(!error.is_about(&target("effect-1", "zone-2", "layer-1")));
    assert!(!error.is_about(&target("effect-1", "zone-1", "layer-2")));
    // The layer plays something else by now.
    assert!(!error.is_about(&target("effect-2", "zone-1", "layer-1")));
    assert!(!failed(None).is_about(&target("effect-1", "zone-1", "layer-1")));
}

/// The daemon applies a fallback in the background, so its message can arrive
/// between another layer's failure and the error about it.
#[test]
fn news_of_a_fallback_leaves_the_failure_to_its_own_error() {
    let error = |effect: &str, fallback: Option<&str>| {
        extract_effect_error_hint(
            "effect_error",
            &json!({ "effect_id": effect, "error": "no answer", "fallback": fallback }),
        )
        .expect("an effect error")
    };
    let key = layer_health_key("scene", "zone-2", "layer-1");
    let mut last_failure = Some(FailedLayer {
        key: key.clone(),
        reason: "no answer".to_owned(),
    });

    let applied = error("effect-1", Some("clear_zones")).about(&mut last_failure);
    assert_eq!(applied.layer, None);
    let failed = error("effect-2", None).about(&mut last_failure);
    assert_eq!(failed.layer, Some(key));
    // Each failure has one error.
    assert_eq!(error("effect-3", None).about(&mut last_failure).layer, None);
}

#[test]
fn effect_fallback_ui_consumers_keep_zone_vocabulary() {
    for source in [
        include_str!("../src/app/effect_state.rs"),
        include_str!("../src/components/settings_sections.rs"),
        include_str!("../src/pages/effects.rs"),
    ] {
        assert!(!source.contains("clear_groups"));
        assert!(!source.contains("ClearGroups"));
    }
}

#[test]
fn extract_layer_health_keys_by_scene_zone_and_layer() {
    let (key, health) = extract_layer_health(&serde_json::json!({
        "scene_id": "scene-1",
        "zone_id": "zone-1",
        "layer_id": "layer-7",
        "health": "stalled",
    }))
    .expect("layer health hint");

    assert_eq!(key, layer_health_key("scene-1", "zone-1", "layer-7"));
    assert_eq!(health, LayerHealth::Stalled);
}

#[test]
fn extract_layer_health_parses_a_failure_reason() {
    let (_, health) = extract_layer_health(&serde_json::json!({
        "scene_id": "scene-1",
        "zone_id": "zone-1",
        "layer_id": "layer-7",
        "health": { "failed": { "reason": "decode error" } },
    }))
    .expect("layer health hint");

    assert_eq!(
        health,
        LayerHealth::Failed {
            reason: "decode error".to_owned(),
        }
    );
}

#[test]
fn extract_layer_health_rejects_a_payload_missing_an_identity_field() {
    // All three identity fields are mandatory. Dropping any one leaves a
    // key that could collide across zones, so the event is rejected.
    assert!(extract_layer_health(&serde_json::json!({ "health": "active" })).is_none());
    assert!(
        extract_layer_health(&serde_json::json!({
            "zone_id": "zone-1",
            "layer_id": "layer-7",
            "health": "active",
        }))
        .is_none()
    );
    assert!(
        extract_layer_health(&serde_json::json!({
            "scene_id": "scene-1",
            "layer_id": "layer-7",
            "health": "active",
        }))
        .is_none()
    );
}

#[test]
fn layer_health_key_separates_zones_that_share_a_layer_id() {
    // A SceneLayerId is unique only within its zone; two zones can
    // hold the same id, so the composite key must keep their rows distinct.
    let shared_layer = "layer-7";
    let zone_a = layer_health_key("scene-1", "zone-a", shared_layer);
    let zone_b = layer_health_key("scene-1", "zone-b", shared_layer);
    assert_ne!(zone_a, zone_b);
}

/// The zone's live layer-id set, as `zone_has_degraded_layer` expects it.
fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn zone_has_degraded_layer_flags_only_the_owning_zone() {
    let mut map = HashMap::new();
    map.insert(
        layer_health_key("scene-1", "zone-a", "layer-1"),
        LayerHealth::Failed {
            reason: "boom".to_owned(),
        },
    );
    map.insert(
        layer_health_key("scene-1", "zone-b", "layer-2"),
        LayerHealth::Active,
    );

    // zone-a owns the failed layer; zone-b and an unrelated scene do not.
    assert!(zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-a",
        &ids(&["layer-1"]),
    ));
    assert!(!zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-b",
        &ids(&["layer-2"]),
    ));
    assert!(!zone_has_degraded_layer(
        &map,
        "scene-2",
        "zone-a",
        &ids(&["layer-1"]),
    ));
}

#[test]
fn zone_has_degraded_layer_ignores_transient_states() {
    let mut map = HashMap::new();
    map.insert(
        layer_health_key("scene-1", "zone-a", "layer-1"),
        LayerHealth::Stalled,
    );
    map.insert(
        layer_health_key("scene-1", "zone-a", "layer-2"),
        LayerHealth::Loading,
    );
    // Loading and Stalled are transient — not a degraded surface.
    assert!(!zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-a",
        &ids(&["layer-1", "layer-2"]),
    ));

    map.insert(
        layer_health_key("scene-1", "zone-a", "layer-3"),
        LayerHealth::AssetMissing,
    );
    // A missing asset does count as degraded.
    assert!(zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-a",
        &ids(&["layer-1", "layer-2", "layer-3"]),
    ));
}

#[test]
fn zone_has_degraded_layer_ignores_stale_removed_layers() {
    let mut map = HashMap::new();
    map.insert(
        layer_health_key("scene-1", "zone-a", "layer-gone"),
        LayerHealth::Failed {
            reason: "boom".to_owned(),
        },
    );

    // The failed layer was removed from the stack. The daemon drops its
    // health silently, leaving a stale map entry — but with the layer no
    // longer in the live set, the surface must not read as degraded.
    assert!(!zone_has_degraded_layer(&map, "scene-1", "zone-a", &[]));
    assert!(!zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-a",
        &ids(&["layer-still-here"]),
    ));

    // It does flag while the failed layer is still in the stack.
    assert!(zone_has_degraded_layer(
        &map,
        "scene-1",
        "zone-a",
        &ids(&["layer-gone"]),
    ));
}

#[test]
fn a_hello_names_the_daemon_run_its_scene_belongs_to() {
    let hello = serde_json::json!({
        "type": "hello",
        "state": { "scene": { "id": "s", "revision": 7, "run_epoch": "run-a" } },
    });
    assert_eq!(hello_run_epoch(&hello), Some("run-a".to_owned()));
    // Daemons that predate run epochs, and every other message, name none.
    let older = serde_json::json!({
        "type": "hello",
        "state": { "scene": { "id": "s", "revision": 7 } },
    });
    assert_eq!(hello_run_epoch(&older), None);
    let blank = serde_json::json!({
        "type": "hello",
        "state": { "scene": { "run_epoch": "" } },
    });
    assert_eq!(hello_run_epoch(&blank), None);
    let event = serde_json::json!({
        "type": "event",
        "state": { "scene": { "run_epoch": "run-a" } },
    });
    assert_eq!(hello_run_epoch(&event), None);
}
