//! Tests for TUI state types and their conversions.

use bytes::Bytes;
use hypercolor_tui::state::{
    CanvasFrame, CanvasPreviewState, ConnectionStatus, ControlDefinition, ControlValue,
    DaemonState, DeviceSummary, EffectSummary, Notification, NotificationLevel, PresetTemplate,
    PreviewSource, SimulatedDisplay, SpectrumSnapshot,
};

// ── ControlValue conversion tests ────────────────────────────────

#[test]
fn control_value_float_as_f32() {
    let v = ControlValue::Float(0.75);
    assert_eq!(v.as_effect_f32(), Some(0.75));
}

#[test]
fn control_value_integer_as_f32() {
    let v = ControlValue::Int(42);
    assert_eq!(v.as_effect_f32(), Some(42.0));
}

#[test]
fn control_value_boolean_is_not_numeric() {
    let v = ControlValue::Bool(true);
    assert!(v.as_effect_f32().is_none());
}

#[test]
fn control_value_text_as_f32_returns_none() {
    let v = ControlValue::Text("hello".to_string());
    assert!(v.as_effect_f32().is_none());
}

#[test]
fn control_value_color_as_f32_returns_none() {
    let v = ControlValue::linear_color([1.0, 0.0, 0.5, 1.0]);
    assert!(v.as_effect_f32().is_none());
}

// ── Serde round-trip tests ───────────────────────────────────────

#[test]
fn control_value_float_serde_roundtrip() {
    let v = ControlValue::Float(2.72);
    let json = serde_json::to_string(&v).expect("serialize");
    let parsed: ControlValue = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.as_effect_f32(), Some(2.72));
}

#[test]
fn control_value_boolean_serde_roundtrip() {
    let v = ControlValue::Bool(true);
    let json = serde_json::to_string(&v).expect("serialize");
    let parsed: ControlValue = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed, ControlValue::Bool(true));
}

#[test]
fn control_value_text_serde_roundtrip() {
    let v = ControlValue::Text("rainbow".to_string());
    let json = serde_json::to_string(&v).expect("serialize");
    let parsed: ControlValue = serde_json::from_str(&json).expect("deserialize");
    match parsed {
        ControlValue::Text(s) => assert_eq!(s, "rainbow"),
        other => panic!("expected Text, got {other:?}"),
    }
}

#[test]
fn daemon_state_serde_roundtrip() {
    let state = DaemonState {
        running: true,
        brightness: 75,
        fps_target: 30.0,
        fps_actual: 29.5,
        device_count: 3,
        total_leds: 150,
    };
    let json = serde_json::to_string(&state).expect("serialize");
    let parsed: DaemonState = serde_json::from_str(&json).expect("deserialize");
    assert!(parsed.running);
    assert_eq!(parsed.brightness, 75);
    assert_eq!(parsed.device_count, 3);
}

#[test]
fn effect_summary_deserialize_with_defaults() {
    let json = r#"{
        "id": "test",
        "name": "Test Effect",
        "category": "ambient",
        "source": "native"
    }"#;
    let effect: EffectSummary = serde_json::from_str(json).expect("deserialize");
    assert_eq!(effect.id, "test");
    assert_eq!(effect.name, "Test Effect");
    assert!(effect.description.is_empty());
    assert!(effect.author.is_empty());
    assert!(effect.tags.is_empty());
    assert!(effect.controls.is_empty());
    assert!(!effect.audio_reactive);
}

#[test]
fn preset_template_deserialize_derives_id_for_legacy_snapshots() {
    let preset: PresetTemplate =
        serde_json::from_str(r#"{"name":"Soft Glow","description":null,"controls":{}}"#)
            .expect("deserialize legacy preset template");

    assert_eq!(
        preset.id,
        hypercolor_types::library::PresetId::stable("Soft Glow").to_string()
    );
}

#[test]
fn preset_template_deserialize_preserves_canonical_id() {
    let preset: PresetTemplate = serde_json::from_str(
        r#"{"id":"canonical-id","name":"Soft Glow","description":null,"controls":{}}"#,
    )
    .expect("deserialize canonical preset template");

    assert_eq!(preset.id, "canonical-id");
}

#[test]
fn device_summary_serde_roundtrip() {
    let device = DeviceSummary {
        id: "razer-1".to_string(),
        name: "Razer Huntsman".to_string(),
        family: "razer".to_string(),
        led_count: 104,
        state: "connected".to_string(),
        fps: Some(30.0),
    };
    let json = serde_json::to_string(&device).expect("serialize");
    let parsed: DeviceSummary = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.id, "razer-1");
    assert_eq!(parsed.led_count, 104);
    assert_eq!(parsed.fps, Some(30.0));
}

#[test]
fn simulated_display_summary_deserialize_defaults_enabled() {
    let summary: SimulatedDisplay = serde_json::from_str(
        r#"{
            "id": "0198c5b6-5100-7000-8000-00000000a001",
            "name": "Desk Preview",
            "width": 480,
            "height": 480,
            "circular": true
        }"#,
    )
    .expect("deserialize simulator summary");

    assert_eq!(
        summary.id.to_string(),
        "0198c5b6-5100-7000-8000-00000000a001"
    );
    assert!(summary.enabled);
    assert!(summary.circular);
}

#[test]
fn preview_source_reports_selected_simulator_id() {
    assert_eq!(PreviewSource::Canvas.simulator_id(), None);
    assert_eq!(
        PreviewSource::Simulator("0198c5b6-5100-7000-8000-00000000a001".to_string()).simulator_id(),
        Some("0198c5b6-5100-7000-8000-00000000a001")
    );
}

#[test]
fn control_definition_full_roundtrip() {
    let ctrl = ControlDefinition {
        id: "speed".to_string(),
        name: "Speed".to_string(),
        control_type: "slider".to_string(),
        default_value: ControlValue::Float(0.5),
        min: Some(0.0),
        max: Some(1.0),
        step: Some(0.01),
        labels: vec![],
        group: Some("Animation".to_string()),
        tooltip: Some("Control speed".to_string()),
    };
    let json = serde_json::to_string(&ctrl).expect("serialize");
    let parsed: ControlDefinition = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.id, "speed");
    assert_eq!(parsed.control_type, "slider");
    assert_eq!(parsed.default_value.as_effect_f32(), Some(0.5));
    assert_eq!(parsed.min, Some(0.0));
    assert_eq!(parsed.max, Some(1.0));
}

// ── Default / Clone tests ────────────────────────────────────────

#[test]
fn connection_status_default_is_disconnected() {
    assert_eq!(ConnectionStatus::default(), ConnectionStatus::Disconnected);
}

#[test]
fn notification_level_clone_eq() {
    let level = NotificationLevel::Warning;
    let cloned = level;
    assert_eq!(level, cloned);
}

#[test]
fn notification_clone() {
    let n = Notification {
        message: "Effect applied".to_string(),
        level: NotificationLevel::Success,
    };
    let cloned = n.clone();
    assert_eq!(cloned.message, "Effect applied");
    assert_eq!(cloned.level, NotificationLevel::Success);
}

#[test]
fn spectrum_snapshot_clone() {
    let snap = SpectrumSnapshot {
        timestamp_ms: 1000,
        level: 0.8,
        bass: 0.9,
        mid: 0.5,
        treble: 0.3,
        beat: true,
        beat_confidence: 0.95,
        bpm: Some(120.0),
        bins: vec![0.1, 0.2, 0.3],
    };
    let cloned = snap.clone();
    assert_eq!(cloned.timestamp_ms, 1000);
    assert_eq!(cloned.bins.len(), 3);
    assert_eq!(cloned.bpm, Some(120.0));
}

#[test]
fn canvas_preview_state_captures_frame_metadata_without_pixels() {
    let frame = CanvasFrame {
        frame_number: 42,
        timestamp_ms: 1337,
        width: 320,
        height: 200,
        pixels: Bytes::from(vec![1, 2, 3, 4, 5, 6]),
    };

    let preview = CanvasPreviewState::from(&frame);

    assert_eq!(
        preview,
        CanvasPreviewState {
            frame_number: 42,
            timestamp_ms: 1337,
            width: 320,
            height: 200,
        }
    );
}

// ── Scene & zone state tests ─────────────────────────────────────

use std::sync::Arc;

use hypercolor_tui::state::{
    AppState, SceneDocument, ZoneResource, primary_zone, scene_is_multi_zone,
};

const SCENE_ID: &str = "0198c5b6-1111-7000-8000-000000000001";
const ZONE_A: &str = "0198c5b6-1111-7000-8000-000000000002";
const ZONE_B: &str = "0198c5b6-1111-7000-8000-000000000003";

fn zone(id: &str, name: &str, is_primary: bool) -> ZoneResource {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": name,
        "role": if is_primary { "primary" } else { "custom" },
        "enabled": true,
        "brightness": 1.0,
        "members": [],
        "layers": []
    }))
    .expect("zone fixture should decode")
}

fn scene_with(zones: Vec<ZoneResource>) -> SceneDocument {
    serde_json::from_value(serde_json::json!({
        "id": SCENE_ID,
        "name": "Desk",
        "kind": "named",
        "is_default": false,
        "revision": 1,
        "zones": zones
    }))
    .expect("scene fixture should decode")
}

#[test]
fn returning_to_default_says_which_scene_is_still_on() {
    let alert = scene_with(Vec::new());
    let notice = Notification::returned_to_default(Some(&alert));
    assert_eq!(notice.message, "Default scene is on beneath Desk");
    assert!(matches!(notice.level, NotificationLevel::Warning));

    let mut default = scene_with(Vec::new());
    default.is_default = true;
    let notice = Notification::returned_to_default(Some(&default));
    assert_eq!(notice.message, "Returned to Default scene");
    assert!(matches!(notice.level, NotificationLevel::Success));

    let notice = Notification::returned_to_default(None);
    assert_eq!(
        notice.message,
        "Default scene activated; could not check which scene is on"
    );
    assert!(matches!(notice.level, NotificationLevel::Warning));
}

#[test]
fn active_scene_multi_zone_requires_two_zones() {
    assert!(!scene_is_multi_zone(&scene_with(vec![zone(
        ZONE_A, "A", true
    )])));
    assert!(scene_is_multi_zone(&scene_with(vec![
        zone(ZONE_A, "A", true),
        zone(ZONE_B, "B", false),
    ])));
}

#[test]
fn active_scene_primary_prefers_primary_role_then_first() {
    let scene = scene_with(vec![zone(ZONE_A, "A", false), zone(ZONE_B, "B", true)]);
    assert_eq!(
        primary_zone(&scene).map(|z| z.id.to_string()),
        Some(ZONE_B.to_owned())
    );

    let no_primary = scene_with(vec![zone(ZONE_A, "A", false), zone(ZONE_B, "B", false)]);
    assert_eq!(
        primary_zone(&no_primary).map(|z| z.id.to_string()),
        Some(ZONE_A.to_owned())
    );
}

#[test]
fn target_zone_uses_focus_with_primary_fallback() {
    let mut state = AppState {
        active_scene: Some(Arc::new(scene_with(vec![
            zone(ZONE_A, "A", true),
            zone(ZONE_B, "B", false),
        ]))),
        ..AppState::default()
    };

    // No focus → primary
    assert_eq!(
        state.target_zone().map(|z| z.id.to_string()),
        Some(ZONE_A.to_owned())
    );

    // Focused zone wins
    state.focused_zone = Some(ZONE_B.to_owned());
    assert_eq!(
        state.target_zone().map(|z| z.id.to_string()),
        Some(ZONE_B.to_owned())
    );

    // Stale focus falls back to primary
    state.focused_zone = Some("gone".to_string());
    assert_eq!(
        state.target_zone().map(|z| z.id.to_string()),
        Some(ZONE_A.to_owned())
    );

    // No scene → no target
    state.active_scene = None;
    assert!(state.target_zone().is_none());
}

// ── A zone's effect ──────────────────────────────────────────────────────

fn zone_with_layers(layers: serde_json::Value) -> ZoneResource {
    serde_json::from_value(serde_json::json!({
        "id": "019a0000-0000-7000-8000-0000000000a1",
        "name": "Main",
        "role": "primary",
        "enabled": true,
        "brightness": 1.0,
        "members": [],
        "layers": layers
    }))
    .expect("zone fixture should decode")
}

fn effect_layer_json(layer: u8, effect: u8, scope: Option<&str>) -> serde_json::Value {
    let mut layer = serde_json::json!({
        "id": format!("019a0000-0000-7000-8000-0000000000b{layer}"),
        "source": {
            "type": "effect",
            "effect_id": format!("019a0000-0000-7000-8000-0000000000c{effect}"),
            "controls": { "speed": { "kind": "float", "value": 0.5 } }
        }
    });
    if let Some(output) = scope {
        layer["scope"] = serde_json::json!({ "outputs": [output] });
    }
    layer
}

#[test]
fn the_zones_effect_is_not_a_face_or_a_scoped_overlay_stacked_above_it() {
    use hypercolor_tui::state::{set_zone_effect_control, zone_effect_controls, zone_effect_id};

    const LIGHTING: &str = "019a0000-0000-7000-8000-0000000000c1";
    for overlay in ["pump-display", "keyboard"] {
        let mut zone = zone_with_layers(serde_json::json!([
            effect_layer_json(1, 1, None),
            effect_layer_json(2, 2, Some(overlay)),
        ]));

        assert_eq!(
            zone_effect_id(&zone).as_deref(),
            Some(LIGHTING),
            "a layer scoped to {overlay} is not what the zone is running"
        );
        set_zone_effect_control(&mut zone, "speed", &ControlValue::Float(0.9));
        assert_eq!(
            zone_effect_controls(&zone).get("speed"),
            Some(&ControlValue::Float(0.9))
        );
        let overlay_speed = serde_json::to_value(&zone.layers[1]).expect("layer encodes")["source"]
            ["controls"]["speed"]["value"]
            .clone();
        assert_eq!(
            overlay_speed,
            serde_json::json!(0.5),
            "a control edit lands on the zone's effect, never on the layer above it"
        );
    }

    let only_scoped = zone_with_layers(serde_json::json!([
        effect_layer_json(1, 1, Some("keyboard")),
        effect_layer_json(2, 2, Some("pump-display")),
    ]));
    assert_eq!(zone_effect_id(&only_scoped), None);
    assert!(zone_effect_controls(&only_scoped).is_empty());
}

#[test]
fn a_scene_with_no_primary_zone_falls_back_to_a_lighting_zone_not_a_screen() {
    use hypercolor_tui::state::primary_zone;

    let display: ZoneResource = serde_json::from_value(serde_json::json!({
        "id": "019a0000-0000-7000-8000-0000000000d1",
        "name": "Pump Face",
        "role": "display",
        "enabled": true,
        "brightness": 1.0,
        "members": [],
        "layers": []
    }))
    .expect("zone fixture should decode");
    let desk = zone("019a0000-0000-7000-8000-0000000000d2", "Desk", false);

    let scene = scene_with(vec![display.clone(), desk.clone()]);
    assert_eq!(primary_zone(&scene).map(|zone| zone.id), Some(desk.id));
    assert!(primary_zone(&scene_with(vec![display])).is_none());
}
