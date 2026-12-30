//! Integration tests for the MCP HTTP surface and its reusable domain helpers.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::config::ConfigManager;
use hypercolor_core::device::DeviceLifecycleManager;
use hypercolor_core::input::{
    AudioSource, AudioSourceRole, InputData, ManagedSource, ManagedSourceRole, SourceIssue,
    SourceKind, SourceRoleBinding, SourceStatusHandle, SourceStatusReporter,
};
use hypercolor_core::scene::OutputPlacement;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::{AppState, AppStateBuilder};
use hypercolor_daemon::device_settings::DeviceSettingsStore;
use hypercolor_daemon::domain::effect::guest::{EffectAuthor, is_guest_effect};
use hypercolor_daemon::logical_devices::{LogicalDevice, LogicalDeviceKind};
use hypercolor_daemon::mcp;
use hypercolor_daemon::mcp::prompts::{
    build_prompt_definitions, get_prompt_messages, is_valid_prompt,
};
use hypercolor_daemon::mcp::resources::{
    build_resource_definitions, is_valid_resource_uri, read_resource_with_state,
};
use hypercolor_daemon::mcp::tools::{
    ToolError, build_tool_definitions, execute_tool_response_as, execute_tool_with_state,
};
use hypercolor_daemon::runtime_state;
use hypercolor_daemon::scene_store;
use hypercolor_types::config::{CURRENT_SCHEMA_VERSION, McpConfig};
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceFeatures, DeviceId,
    DeviceInfo, DeviceOrigin, DeviceTopologyHint, DisplayFrameFormat, SegmentInfo,
};
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource,
};
use hypercolor_types::event::{
    ChangeTrigger, EffectStopReason, HypercolorEvent, SceneChangeReason, ZoneChangeKind,
};
use hypercolor_types::layer::{LayerSource, SceneLayer};
use hypercolor_types::scene::{SceneId, Zone};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use strum::VariantNames;
use tempfile::TempDir;
use uuid::Uuid;

/// The runtime session as its file holds it once the writes that scene
/// mutations leave behind them have landed.
fn persisted_runtime_snapshot(state: &AppState) -> runtime_state::RuntimeSessionSnapshot {
    hypercolor_daemon::persistence::AtomicFileWriter::new(&state.runtime_state_path)
        .expect("runtime state writer should open")
        .flush(Duration::from_secs(5))
        .expect("runtime session writes should land");
    runtime_state::load(&state.runtime_state_path)
        .expect("runtime snapshot should load")
        .expect("runtime snapshot should exist")
}

const INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#;
/// What the Default scene shows in the only zone of a saved session.
fn only_default_look(snapshot: &runtime_state::RuntimeSessionSnapshot) -> &[SceneLayer] {
    assert_eq!(snapshot.default_looks.len(), 1);
    snapshot
        .default_looks
        .values()
        .next()
        .map(|look| look.layers.as_slice())
        .expect("one look")
}

fn effect_controls(layers: &[SceneLayer]) -> Option<&HashMap<String, ControlValue>> {
    layers.iter().find_map(|layer| match &layer.source {
        LayerSource::Effect { controls, .. } => Some(controls),
        _ => None,
    })
}

async fn spawn_router(router: axum::Router) -> (Client, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let addr = listener.local_addr().expect("read local addr");

    // The daemon tells its router who is calling, and MCP refuses a caller
    // it cannot place.
    let service = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, service).await;
    });

    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("build reqwest client");
    (client, format!("http://{addr}"))
}

fn stateless_mcp_config() -> McpConfig {
    McpConfig {
        enabled: true,
        stateful_mode: false,
        json_response: true,
        ..McpConfig::default()
    }
}

fn isolated_state_with_tempdir() -> (AppState, TempDir) {
    let (builder, tempdir) = isolated_state_builder_with_tempdir();
    (builder.build(), tempdir)
}

fn isolated_state_builder_with_tempdir() -> (AppStateBuilder, TempDir) {
    let tempdir = TempDir::new().expect("create temp dir");
    let data_dir = tempdir.path().join("data");
    fs::create_dir_all(&data_dir).expect("create temp data dir");
    (AppStateBuilder::new(data_dir), tempdir)
}

struct FailedInputSource {
    status: SourceStatusReporter,
    running: bool,
}

impl FailedInputSource {
    fn new() -> Self {
        Self {
            status: SourceStatusReporter::new(
                "failed_mcp_audio",
                SourceKind::Audio,
                "test_capture",
                true,
                true,
                true,
            ),
            running: false,
        }
    }
}

impl ManagedSource for FailedInputSource {
    fn name(&self) -> &'static str {
        "FailedInputSource"
    }

    fn source_status_handle(&self) -> Option<SourceStatusHandle> {
        Some(self.status.handle())
    }

    fn source_status_reporter(&mut self) -> Option<&mut SourceStatusReporter> {
        Some(&mut self.status)
    }

    fn start(&mut self) -> anyhow::Result<()> {
        let session = self
            .status
            .begin_session()?
            .expect("manager-bound test source should create a status session");
        assert!(session.failed(SourceIssue::new(
            "capture_worker_exited",
            "test worker exited",
            true,
        )));
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.status.stop();
        self.running = false;
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        Ok(InputData::None)
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

impl SourceRoleBinding for FailedInputSource {
    type Role = AudioSourceRole;
}

impl AudioSource for FailedInputSource {}

#[tokio::test]
async fn diagnose_matches_rest_defaults_and_excludes_protected_parity() {
    let (mut state, _tempdir) = isolated_state_with_tempdir();
    state.server_identity.version = "1.2.3-rc.4".to_owned();

    let state = Arc::new(state);
    let tool_payload = execute_tool_with_state("diagnose", &json!({}), state.as_ref())
        .await
        .expect("diagnose should succeed");
    let (client, base_url) = spawn_router(api::build_router(Arc::clone(&state), None)).await;
    let response = client
        .post(format!("{base_url}/api/v1/diagnose"))
        .json(&json!({}))
        .send()
        .await
        .expect("REST diagnose should complete");
    assert!(response.status().is_success());
    let rest_payload: Value = response
        .json()
        .await
        .expect("REST diagnose should return JSON");

    assert_eq!(tool_payload, rest_payload["data"]);
    assert!(tool_payload["checks"].as_array().is_some_and(|checks| {
        checks.iter().all(|check| {
            check["name"] != "macos_screen_parity"
                && check["name"] != "uptime_seconds"
                && check["name"] != "servo_memory"
        })
    }));
    assert!(
        tool_payload["snapshot"]
            .get("macos_screen_parity")
            .is_none()
    );
    let status = execute_tool_with_state("get_status", &json!({}), &state)
        .await
        .expect("get status");
    assert_eq!(status["version"], "1.2.3-rc.4");
    assert!(
        tool_payload["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|check| check["name"] == "daemon_running" && check["detail"] == status["version"])
    );
    let profile = execute_tool_with_state("diagnose", &json!({"memory": true}), &state)
        .await
        .expect("opt-in memory profile");
    assert!(
        profile["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|check| check["name"] == "servo_memory")
    );
    execute_tool_with_state("diagnose", &json!({"memory": "true"}), &state)
        .await
        .expect_err("only a boolean can enable profiling");
}

#[tokio::test]
async fn diagnose_identifies_device_and_explains_skips_without_a_queue_warning() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (_, keyboard) = seed_scope_rig(&state).await;
    let document = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("rig");
    let zone = &document.zones[0];
    let device = &zone
        .members
        .iter()
        .find(|member| member.id.0 == KEYS)
        .expect("keyboard")
        .device_id;
    state.device_metrics.store(Arc::new(
        serde_json::from_value(json!({
            "taken_at_ms": 456,
            "items": [{
                "id": keyboard, "backend_id": "usb", "mapped_layout_ids": [device],
                "uses_frame_sink": true, "worker_finished": false,
                "fps_sent": 20, "fps_queued": 60, "fps_actual": 20, "fps_target": 30,
                "payload_bps_estimate": 100, "avg_latency_ms": 1, "avg_queue_wait_ms": 0,
                "avg_write_ms": 1, "frames_received": 60, "frames_sent": 20, "accepted": 62,
                "frames_suppressed": 12, "backend_suppressed": 10, "frames_dropped": 30,
                "coalesced_target_cadence": 30, "errors_total": 0, "write_failure_warnings_total": 0,
                "last_sequence": 62
            }]
        })).expect("device metrics"),
    ));
    let report = execute_tool_with_state("diagnose", &json!({}), &state)
        .await
        .expect("diagnose");
    let item = &report["snapshot"]["device_output"]["items"][0];
    assert_eq!(item["name"], "Desk Keyboard");
    assert_eq!(item["zones"], json!([zone.name]));
    assert_eq!(item["frames_suppressed"], 12);
    assert_eq!(item["backend_suppressed"], 10);
    assert!(
        report["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|check| check["name"] == "output_queues" && check["status"] == "pass")
    );
}

#[tokio::test]
async fn effect_and_scene_listings_match_their_rest_summaries() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let state = Arc::new(state);

    let created =
        execute_tool_with_state("create_scene", &json!({ "name": "Parity" }), state.as_ref())
            .await
            .expect("scene creation should succeed");
    assert!(created["scene_id"].is_string());

    let (client, base_url) = spawn_router(api::build_router(Arc::clone(&state), None)).await;

    insert_test_effect(&state, "Tunable").await;
    for include in [
        vec![],
        vec!["controls"],
        vec!["presets"],
        vec!["controls", "presets"],
    ] {
        let rest_effects: Value = client
            .get(format!(
                "{base_url}/api/v1/effects?include={}&limit=200",
                include.join(",")
            ))
            .send()
            .await
            .expect("REST effects should complete")
            .json()
            .await
            .expect("REST effects should return JSON");
        let tool_effects = execute_tool_with_state(
            "list_effects",
            &json!({ "limit": 100, "include": include }),
            state.as_ref(),
        )
        .await
        .expect("list_effects should succeed");
        assert_eq!(tool_effects["effects"], rest_effects["data"]["items"]);
        for effect in tool_effects["effects"].as_array().expect("effect rows") {
            for detail in ["controls", "presets"] {
                assert_eq!(
                    effect.get(detail).is_some(),
                    include.contains(&detail),
                    "{detail} with include {include:?}"
                );
            }
        }
    }

    let resource_effects = read_resource_with_state("hypercolor://effects", &state)
        .await
        .expect("effects resource should exist");
    let tool_effects =
        execute_tool_with_state("list_effects", &json!({ "limit": 100 }), state.as_ref())
            .await
            .expect("list_effects should succeed");
    assert_eq!(resource_effects["effects"], tool_effects["effects"]);

    let rest_scenes: Value = client
        .get(format!("{base_url}/api/v1/scenes"))
        .send()
        .await
        .expect("REST scenes should complete")
        .json()
        .await
        .expect("REST scenes should return JSON");
    let tool_scenes = execute_tool_with_state("list_scenes", &json!({}), state.as_ref())
        .await
        .expect("list_scenes should succeed");
    let resource_scenes = read_resource_with_state("hypercolor://scenes", &state)
        .await
        .expect("scenes resource should exist");
    assert_eq!(tool_scenes["scenes"], resource_scenes["scenes"]);
    let tool_status = execute_tool_with_state("get_status", &json!({}), &state)
        .await
        .expect("MCP status");
    let rest_status: Value = client
        .get(format!("{base_url}/api/v1/system"))
        .send()
        .await
        .expect("REST status")
        .json()
        .await
        .expect("status JSON");
    assert_eq!(tool_scenes["total"], 1);
    assert_eq!(tool_status["scene_count"], tool_scenes["total"]);
    assert_eq!(
        rest_status["data"]["status"]["scene_count"],
        rest_scenes["data"]["total"]
    );
    for (tool_row, rest_row) in tool_scenes["scenes"]
        .as_array()
        .expect("tool scenes")
        .iter()
        .zip(
            rest_scenes["data"]["items"]
                .as_array()
                .expect("rest scenes"),
        )
    {
        let mut expected = rest_row.clone();
        expected["active"] = tool_row["active"].clone();
        assert_eq!(tool_row, &expected);
    }
}

#[tokio::test]
async fn diagnose_reports_demanded_input_failure_as_unhealthy() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    {
        let manager = state.input_manager();
        manager
            .add_source(ManagedSourceRole::audio(Box::new(FailedInputSource::new())))
            .expect("failed audio source should register");
        manager.start_all().expect("test input graph should start");
    }

    let result = execute_tool_with_state("diagnose", &json!({}), &state)
        .await
        .expect("diagnose should succeed");

    assert!(result["checks"].as_array().is_some_and(|checks| {
        checks.iter().any(|check| {
            check["category"] == "input"
                && check["name"] == "failed_mcp_audio"
                && check["status"] == "fail"
                && check["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("capture_worker_exited"))
        })
    }));
    assert!(
        result["summary"]["failed"]
            .as_u64()
            .is_some_and(|failed| failed > 0)
    );
}

#[tokio::test]
async fn mcp_status_surfaces_are_exact_with_running_input_manager() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    state
        .input_manager()
        .start_all()
        .expect("input manager should start");

    let status = tokio::time::timeout(
        Duration::from_secs(1),
        execute_tool_with_state("get_status", &json!({}), &state),
    )
    .await
    .expect("get_status should respond promptly")
    .expect("get_status should succeed");
    assert_eq!(status["inputs"]["sources"], json!([]));
    assert!(status["inputs"]["source_graph_generation"].is_number());

    let resource = tokio::time::timeout(
        Duration::from_secs(1),
        read_resource_with_state("hypercolor://state", &state),
    )
    .await
    .expect("state resource should respond promptly")
    .expect("state resource should exist");
    assert_eq!(status, resource, "tool and resource payloads must be exact");
    assert_eq!(resource["inputs"]["sources"], json!([]));

    let diagnose = tokio::time::timeout(
        Duration::from_secs(1),
        execute_tool_with_state("diagnose", &json!({}), &state),
    )
    .await
    .expect("diagnose should respond promptly")
    .expect("diagnose should succeed");

    assert_eq!(diagnose["snapshot"]["input"]["sources"], json!([]));
}

#[tokio::test]
async fn mcp_status_surfaces_report_effective_session_pause() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let generation = state.output_power.begin_session_transition();

    state
        .output_power
        .pause_for_session(
            &state.event_bus,
            generation,
            hypercolor_types::session::OffOutputBehavior::Static,
            [0, 0, 0],
        )
        .await;

    let status = execute_tool_with_state("get_status", &json!({}), &state)
        .await
        .expect("get_status should succeed");
    assert_eq!(status["running"], false);
    assert_eq!(status["paused"], true);

    let resource = read_resource_with_state("hypercolor://state", &state)
        .await
        .expect("state resource should exist");
    assert_eq!(resource["running"], false);
    assert_eq!(resource["paused"], true);

    state
        .output_power
        .set_output_stopped(&state.event_bus)
        .await;

    let stopped_status = execute_tool_with_state("get_status", &json!({}), &state)
        .await
        .expect("stopped status should succeed");
    assert_eq!(stopped_status["running"], false);
    // Paused is the exact complement of running on every surface now, so
    // MCP no longer contradicts GET /output about a stop (Spec 78 §7.1).
    assert_eq!(stopped_status["paused"], true);

    let stopped_resource = read_resource_with_state("hypercolor://state", &state)
        .await
        .expect("stopped state resource should exist");
    assert_eq!(stopped_resource["running"], false);
    assert_eq!(stopped_resource["paused"], true);
}

async fn insert_test_display_device(state: &Arc<AppState>, name: &str) -> DeviceId {
    let id = DeviceId::new();
    let info = DeviceInfo {
        id,
        name: name.to_owned(),
        vendor: "test-vendor".to_owned(),
        family: DeviceFamily::new_static("wled", "WLED"),
        model: Some("LCD".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("wled", "usb", ConnectionType::Usb),
        segments: vec![SegmentInfo {
            name: "LCD".to_owned(),
            led_count: 320 * 320,
            topology: DeviceTopologyHint::Display {
                width: 320,
                height: 320,
                circular: true,
                format: DisplayFrameFormat::Jpeg,
            },
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: Some("0.1.0".to_owned()),
        capabilities: DeviceCapabilities {
            led_count: 320 * 320,
            supports_direct: true,
            supports_brightness: true,
            has_display: true,
            display_resolution: Some((320, 320)),
            max_fps: 30,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    };
    let _ = state.device_registry.add(info).await;
    id
}

fn test_html_effect_metadata(name: &str) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "test".to_owned(),
        version: "0.1.0".to_owned(),
        description: format!("{name} html effect"),
        category: EffectCategory::Ambient,
        tags: vec!["test".to_owned(), "html".to_owned()],
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Html {
            path: format!("/tmp/{name}.html").into(),
        },
        license: None,
    }
}

fn test_display_face_effect_metadata(name: &str) -> EffectMetadata {
    let mut metadata = test_html_effect_metadata(name);
    metadata.category = EffectCategory::Display;
    metadata.controls.push(ControlDefinition {
        id: "title".to_owned(),
        name: "Title".to_owned(),
        kind: ControlKind::Text,
        control_type: ControlType::TextInput,
        default_value: ControlValue::Text("System".to_owned()),
        min: None,
        max: None,
        step: None,
        labels: Vec::new(),
        group: Some("General".to_owned()),
        tooltip: None,
        aspect_lock: None,
        preview_source: None,
        binding: None,
    });
    metadata
}

async fn insert_test_display_face_effect(state: &Arc<AppState>, name: &str) -> EffectMetadata {
    let metadata = test_display_face_effect_metadata(name);
    let entry = hypercolor_core::effect::EffectEntry {
        metadata: metadata.clone(),
        source_path: format!("/tmp/{name}.html").into(),
        modified: std::time::SystemTime::now(),
        state: hypercolor_types::effect::EffectState::Loading,
    };
    let _ = state.domains.effects.register(entry).await;
    metadata
}

async fn insert_test_effect(state: &Arc<AppState>, name: &str) -> EffectMetadata {
    let metadata = EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "test".to_owned(),
        version: "0.1.0".to_owned(),
        description: format!("{name} ambient effect"),
        category: EffectCategory::Ambient,
        tags: vec!["test".to_owned()],
        controls: vec![ControlDefinition {
            id: "speed".to_owned(),
            name: "Speed".to_owned(),
            kind: ControlKind::Number,
            control_type: ControlType::Slider,
            default_value: ControlValue::Float(5.0),
            min: Some(0.0),
            max: Some(100.0),
            step: Some(0.5),
            labels: Vec::new(),
            group: Some("General".to_owned()),
            tooltip: Some("Animation speed".to_owned()),
            aspect_lock: None,
            preview_source: None,
            binding: None,
        }],
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Native {
            path: format!("builtin/{name}").into(),
        },
        license: None,
    };
    let entry = hypercolor_core::effect::EffectEntry {
        metadata: metadata.clone(),
        source_path: format!("/tmp/{name}.rs").into(),
        modified: std::time::SystemTime::now(),
        state: hypercolor_types::effect::EffectState::Loading,
    };
    let _ = state.domains.effects.register(entry).await;
    metadata
}

fn test_device_zone(id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: format!("mock:{id}"),
        zone_name: None,
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.2, 0.2),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Strip {
            count: 1,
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

fn test_layout(id: &str, zones: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: id.to_owned(),
        name: id.to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

async fn seed_multi_zone_primary_assignment(
    state: &Arc<AppState>,
    metadata: &EffectMetadata,
) -> SpatialLayout {
    let primary_layout = test_layout("primary-layout", vec![test_device_zone("primary-zone")]);
    let custom_zone = test_device_zone("custom-zone");
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&primary_layout);
    mutation
        .upsert_primary_zone(
            metadata,
            HashMap::new(),
            None,
            primary_layout.clone(),
            hypercolor_types::event::ChangeTrigger::System,
            None,
        )
        .expect("primary zone should be seeded");
    let custom_id = mutation
        .create_zone(SceneId::DEFAULT, "Custom".to_owned(), None, (320, 200))
        .expect("custom zone should be created");
    mutation
        .assign_output(
            SceneId::DEFAULT,
            custom_id,
            custom_zone,
            OutputPlacement::AutoGrid,
        )
        .expect("custom zone should claim a zone");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("multi-zone scene should commit");
    primary_layout
}

fn scenes_path(state: &AppState) -> PathBuf {
    state.data_dir.join("scenes.json")
}

#[derive(Debug, PartialEq)]
struct McpMutationSnapshot {
    power: hypercolor_daemon::output_power::OutputPowerState,
    active_scene_id: Option<SceneId>,
    revision: u64,
    scenes: Value,
}

async fn mcp_mutation_snapshot(state: &AppState) -> McpMutationSnapshot {
    let manager = state.scene_manager.snapshot().await;
    McpMutationSnapshot {
        power: state.output_power.snapshot(),
        active_scene_id: manager.active_scene_id().copied(),
        revision: state.scene_manager.revision(),
        scenes: serde_json::to_value(manager.list()).expect("scenes should serialize"),
    }
}

async fn assert_schema_refusal_preserves_state(
    state: &AppState,
    tool: &str,
    params: Value,
    parameter: &str,
) {
    let before = mcp_mutation_snapshot(state).await;
    let error = execute_tool_with_state(tool, &params, state)
        .await
        .expect_err(&format!("{tool} should reject malformed {parameter}"));
    assert_eq!(error.error_code(), -32602);
    match error {
        ToolError::InvalidParam { param, .. } => assert_eq!(param, parameter),
        other => panic!("expected invalid {parameter} error, got {other:?}"),
    }
    assert_eq!(mcp_mutation_snapshot(state).await, before);
}

async fn post_raw(client: &Client, url: &str, body: &str, session_id: Option<&str>) -> Response {
    let mut request = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(body.to_owned());

    if let Some(session_id) = session_id {
        request = request.header("Mcp-Session-Id", session_id);
    }

    request.send().await.expect("send MCP request")
}

async fn post_json(client: &Client, url: &str, body: Value, session_id: Option<&str>) -> Response {
    post_raw(
        client,
        url,
        &serde_json::to_string(&body).expect("serialize json-rpc body"),
        session_id,
    )
    .await
}

async fn parse_jsonrpc_response(response: Response) -> (Option<String>, Value, String, String) {
    let headers = response.headers().clone();
    let session_id = headers
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = response.text().await.expect("read response body");
    let payload = extract_jsonrpc_payload(&body);
    (session_id, payload, content_type, body)
}

fn extract_jsonrpc_payload(body: &str) -> Value {
    if let Ok(json) = serde_json::from_str(body) {
        return json;
    }

    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        if let Ok(json) = serde_json::from_str::<Value>(data.trim()) {
            return json;
        }
    }

    panic!("response body did not contain a JSON-RPC payload: {body}");
}

#[tokio::test]
async fn mcp_http_initialize_returns_json_in_stateless_mode() {
    let (mut state, _tempdir) = isolated_state_with_tempdir();
    // A build that extends the daemon serves its own release version.
    state.server_identity.version = "98.76.5-extended".to_owned();
    let status = execute_tool_with_state("get_status", &json!({}), &state)
        .await
        .expect("get_status should answer");
    assert_eq!(status["version"], "98.76.5-extended");

    let state = Arc::new(state);
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let (client, base_url) = spawn_router(router).await;

    let response = post_raw(&client, &format!("{base_url}/mcp"), INIT_BODY, None).await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let (_session_id, payload, content_type, _body) = parse_jsonrpc_response(response).await;
    assert!(
        content_type.contains("application/json"),
        "expected application/json, got {content_type}"
    );

    let result = payload.get("result").expect("initialize result");
    // rmcp 3 negotiates: a supported version the client asks for is echoed
    // back rather than upgraded to the server's latest.
    let requested_protocol = serde_json::to_value(rmcp::model::ProtocolVersion::V_2025_03_26)
        .expect("serialize protocol version");
    assert_eq!(result["protocolVersion"], requested_protocol);
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
    assert!(result["capabilities"]["prompts"].is_object());
    assert_eq!(result["serverInfo"]["name"], "hypercolor");
    assert_eq!(result["serverInfo"]["version"], "98.76.5-extended");
    assert!(
        result["capabilities"].get("logging").is_none(),
        "server should not advertise unsupported logging"
    );
}

#[tokio::test]
async fn mcp_audits_state_changing_tool_calls_only() {
    let (builder, tempdir) = isolated_state_builder_with_tempdir();
    let mut state = builder.build();
    let log = Arc::new(hypercolor_daemon::audit_log::AuditLog::new(
        tempdir.path().join("logs"),
        &[],
    ));
    state.audit_log = Some(Arc::clone(&log));
    let state = Arc::new(state);
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let address = listener.local_addr().expect("read local addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("mcp-agent/1")
        .build()
        .expect("build reqwest client");
    let mcp_url = format!("http://{address}/mcp");

    for (id, method, params) in [
        (1, "tools/list", Value::Null),
        (
            2,
            "tools/call",
            json!({ "name": "get_status", "arguments": {} }),
        ),
        (
            3,
            "tools/call",
            json!({ "name": "set_color", "arguments": { "color": "#ff0000", "note": "mcp-arg-secret" } }),
        ),
    ] {
        let mut body = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if !params.is_null() {
            body["params"] = params;
        }
        let response = post_json(&client, &mcp_url, body, None).await;
        let _ = parse_jsonrpc_response(response).await;
    }

    let entries = log.recent(10).expect("audit entries");
    assert_eq!(entries.len(), 1, "reads and listings are not audited");
    let entry = &entries[0];
    assert_eq!(
        entry.transport,
        hypercolor_types::api::system::AuditTransport::Mcp
    );
    assert_eq!(entry.method, "tools/call");
    assert_eq!(entry.path, "/mcp");
    assert_eq!(entry.tool.as_deref(), Some("set_color"));
    assert_eq!(entry.remote, "127.0.0.1");
    assert_eq!(entry.user_agent, "mcp-agent/1");
    let trail = fs::read_to_string(
        tempdir
            .path()
            .join("logs")
            .join(hypercolor_daemon::audit_log::AUDIT_LOG_FILE),
    )
    .expect("trail file");
    assert!(!trail.contains("mcp-arg-secret"), "tool arguments stay out");
}

#[tokio::test]
async fn mcp_http_tools_list_and_call_return_structured_results() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;
    insert_test_effect(&state, "Aurora Glow").await;
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let (client, base_url) = spawn_router(router).await;
    let mcp_url = format!("{base_url}/mcp");

    let list_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
        None,
    )
    .await;
    let (_session_id, list_payload, _content_type, _body) =
        parse_jsonrpc_response(list_response).await;
    let tools = list_payload["result"]["tools"]
        .as_array()
        .expect("tools list array");
    assert_eq!(tools.len(), 29);
    assert!(tools.iter().all(|tool| tool["outputSchema"].is_object()));
    assert!(tools.iter().any(|tool| tool["name"] == "set_display_face"));

    let call_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "get_status",
                "arguments": {}
            }
        }),
        None,
    )
    .await;
    let (_session_id, call_payload, _content_type, _body) =
        parse_jsonrpc_response(call_response).await;
    let result = call_payload.get("result").expect("tool call result");
    assert_eq!(result["isError"], false);
    assert!(result["structuredContent"]["devices"].is_object());
    assert!(result["structuredContent"]["uptime_seconds"].is_number());
    assert!(result["content"].is_array());

    let error_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "set_color",
                "arguments": {}
            }
        }),
        None,
    )
    .await;
    let (_session_id, error_payload, _content_type, _body) =
        parse_jsonrpc_response(error_response).await;
    let error_result = error_payload.get("result").expect("tool error result");
    assert_eq!(error_result["isError"], true);
    assert_eq!(error_result["structuredContent"]["code"], -32602);

    let selector_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "tools/call",
            "params": {
                "name": "set_effect",
                "arguments": { "query": "auro" }
            }
        }),
        None,
    )
    .await;
    let (_session_id, selector_payload, _content_type, _body) =
        parse_jsonrpc_response(selector_response).await;
    let selector_error = &selector_payload["result"]["structuredContent"];
    assert_eq!(selector_error["code"], -32602);
    assert_eq!(selector_error["details"]["kind"], "ambiguous");
    assert_eq!(selector_error["details"]["parameter"], "query");
    assert_eq!(selector_error["details"]["query"], "auro");
    assert_eq!(selector_error["details"]["candidates"][0]["name"], "Aurora");
    assert_eq!(
        selector_error["details"]["candidates"][1]["name"],
        "Aurora Glow"
    );
}

#[tokio::test]
async fn mcp_http_resources_and_prompts_roundtrip() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let state = Arc::new(state);
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let (client, base_url) = spawn_router(router).await;
    let mcp_url = format!("{base_url}/mcp");

    let resources_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "resources/list"
        }),
        None,
    )
    .await;
    let (_session_id, resources_payload, _content_type, _body) =
        parse_jsonrpc_response(resources_response).await;
    let resources = resources_payload["result"]["resources"]
        .as_array()
        .expect("resource list array");
    assert_eq!(
        resources
            .iter()
            .filter_map(|resource| resource["uri"].as_str())
            .filter(|uri| uri.starts_with("skill://"))
            .collect::<Vec<_>>(),
        [
            "skill://hypercolor-control/SKILL.md",
            "skill://effect-livecoding/SKILL.md",
            "skill://rig-setup/SKILL.md",
        ]
    );
    assert_eq!(resources.len(), 9);
    assert!(
        resources
            .iter()
            .any(|resource| resource["uri"] == "hypercolor://scenes")
    );
    assert!(
        resources
            .iter()
            .any(|resource| resource["uri"] == "hypercolor://zones")
    );

    let read_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "resources/read",
            "params": {
                "uri": "hypercolor://state"
            }
        }),
        None,
    )
    .await;
    let (_session_id, read_payload, _content_type, _body) =
        parse_jsonrpc_response(read_response).await;
    let contents = read_payload["result"]["contents"]
        .as_array()
        .expect("resource contents array");
    assert_eq!(contents[0]["uri"], "hypercolor://state");
    assert_eq!(contents[0]["mimeType"], "application/json");

    let prompts_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "prompts/list"
        }),
        None,
    )
    .await;
    let (_session_id, prompts_payload, _content_type, _body) =
        parse_jsonrpc_response(prompts_response).await;
    let prompts = prompts_payload["result"]["prompts"]
        .as_array()
        .expect("prompt list array");
    assert_eq!(prompts.len(), 4);

    let prompt_get_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "prompts/get",
            "params": {
                "name": "mood_lighting",
                "arguments": {
                    "mood": "cozy evening"
                }
            }
        }),
        None,
    )
    .await;
    let (_session_id, prompt_result_payload, _content_type, _body) =
        parse_jsonrpc_response(prompt_get_response).await;
    let prompt_result = prompt_result_payload.get("result").expect("prompt result");
    assert!(prompt_result["messages"].is_array());
    assert_eq!(
        prompt_result["description"],
        "Configure Hypercolor RGB lighting to match a mood"
    );
}

#[tokio::test]
async fn mcp_http_serves_the_skills_and_their_files() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let (client, base_url) = spawn_router(router).await;
    let mcp_url = format!("{base_url}/mcp");
    let call = async |method: &str, params: Value| {
        let response = post_json(
            &client,
            &mcp_url,
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
            None,
        )
        .await;
        parse_jsonrpc_response(response).await.1
    };

    let init: Value = serde_json::from_str(INIT_BODY).expect("parse initialize body");
    let server = call("initialize", init["params"].clone()).await;
    assert!(
        server["result"]["capabilities"]["extensions"]["io.modelcontextprotocol/skills"]
            .is_object()
    );
    // Claude Code cuts longer instructions off.
    let instructions = server["result"]["instructions"]
        .as_str()
        .expect("server instructions");
    assert!(instructions.len() < 4096, "{}", instructions.len());

    let listed = call("skills/list", json!({})).await;
    let skills = listed["result"]["skills"].as_array().expect("skill list");
    assert_eq!(
        skills
            .iter()
            .map(|skill| skill["frontmatter"]["name"].as_str().expect("skill name"))
            .collect::<Vec<_>>(),
        ["hypercolor-control", "effect-livecoding", "rig-setup"]
    );

    for skill in skills {
        let uri = skill["uri"].as_str().expect("skill uri");
        // A folded YAML description reads as one line.
        let description = skill["frontmatter"]["description"]
            .as_str()
            .expect("skill description");
        assert!(!description.contains('\n') && description.len() > 100);

        let fetched = call("skills/get", json!({ "uri": uri })).await;
        assert_eq!(&fetched["result"]["skill"], skill);

        let files = skill["resources"].as_array().expect("skill files");
        assert!(files.iter().any(|file| file["uri"] == uri));
        for file in files {
            let read = call("resources/read", json!({ "uri": file["uri"] })).await;
            let content = &read["result"]["contents"][0];
            assert_eq!(content["uri"], file["uri"]);
            let text = content["text"].as_str().expect("skill file text");
            let received = rmcp::model::SkillResource::from_bytes(
                file["uri"].as_str().expect("file uri"),
                text.as_bytes(),
            );
            assert_eq!(
                &serde_json::to_value(received).expect("serialize received file"),
                file
            );
        }
    }

    let unknown = call("skills/get", json!({ "uri": "skill://nope/SKILL.md" })).await;
    assert_eq!(unknown["error"]["code"], -32602);
}

#[tokio::test]
async fn mcp_http_stateful_mode_uses_session_headers_and_sse() {
    let config = McpConfig {
        enabled: true,
        stateful_mode: true,
        json_response: true,
        ..McpConfig::default()
    };
    let (state, _tempdir) = isolated_state_with_tempdir();

    let state = Arc::new(state);
    let router = mcp::build_router(Arc::clone(&state), &config).with_state(state);
    let (client, base_url) = spawn_router(router).await;
    let mcp_url = format!("{base_url}/mcp");

    let init_response = post_raw(&client, &mcp_url, INIT_BODY, None).await;
    assert_eq!(init_response.status(), reqwest::StatusCode::OK);
    let session_id = init_response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let content_type = init_response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = init_response.text().await.expect("read init SSE body");
    assert!(
        content_type.contains("text/event-stream"),
        "expected SSE response, got {content_type}"
    );
    assert!(
        body.contains("retry: 3000"),
        "expected SSE priming event, got {body}"
    );

    let session_id = session_id.expect("stateful initialize should return session id");
    let list_response = post_json(
        &client,
        &mcp_url,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/list"
        }),
        Some(&session_id),
    )
    .await;
    let list_content_type = list_response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let list_body = list_response.text().await.expect("read list SSE body");
    assert!(list_content_type.contains("text/event-stream"));
    assert!(
        list_body.contains("data:"),
        "expected SSE framing, got {list_body}"
    );
}

#[tokio::test]
async fn api_router_mounts_mcp_when_enabled_in_config() {
    let tempdir = TempDir::new().expect("create temp dir");
    let config_path = tempdir.path().join("hypercolor.toml");
    std::fs::write(
        &config_path,
        format!(
            "schema_version = {CURRENT_SCHEMA_VERSION}\n[mcp]\nenabled = true\nstateful_mode = false\njson_response = true\n"
        ),
    )
    .expect("write config file");

    let manager = Arc::new(ConfigManager::new(config_path).expect("load config manager"));
    let (builder, _state_tempdir) = isolated_state_builder_with_tempdir();
    let state = builder.with_config_manager(manager).build();

    let router = api::build_router(Arc::new(state), None);
    let (client, base_url) = spawn_router(router).await;

    let response = post_raw(&client, &format!("{base_url}/mcp"), INIT_BODY, None).await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let (_session_id, payload, content_type, _body) = parse_jsonrpc_response(response).await;
    assert!(content_type.contains("application/json"));
    assert_eq!(payload["result"]["serverInfo"]["name"], "hypercolor");
}

#[tokio::test]
async fn stateful_scene_tools_persist_named_scenes_and_activation_state() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);

    let create_result = execute_tool_with_state(
        "create_scene",
        &json!({
            "name": "Focus",
            "description": "Deep work lighting"
        }),
        state.as_ref(),
    )
    .await
    .expect("scene creation should succeed");
    let scene_id = create_result["scene_id"]
        .as_str()
        .expect("scene id should be returned")
        .to_owned();

    let list_result = execute_tool_with_state("list_scenes", &json!({}), state.as_ref())
        .await
        .expect("scene list should succeed");
    assert_eq!(list_result["total"], 1);
    assert_eq!(list_result["scenes"][0]["name"], "Focus");
    assert_eq!(list_result["scenes"][0]["active"], false);

    let store = scene_store::load(&scenes_path(state.as_ref())).expect("scene store should load");
    assert_eq!(store.len(), 1);
    let stored_scene = store.list().next().expect("named scene should persist");
    assert!(stored_scene.metadata.is_empty());

    let mut events = state.event_bus.subscribe_all();
    let activate_result = execute_tool_with_state(
        "activate_scene",
        &json!({
            "name": "Focus",
            "transition_ms": 250.0
        }),
        state.as_ref(),
    )
    .await
    .expect("scene activation should succeed");
    assert_eq!(activate_result["activated"], true);
    assert_eq!(activate_result["scene"]["id"], scene_id);
    assert_eq!(activate_result["transition_ms"], 250);

    let snapshot = persisted_runtime_snapshot(&state);
    assert_eq!(
        snapshot.active_scene_id().map(|id| id.to_string()),
        Some(scene_id.clone())
    );

    let mut saw_active_scene_event = false;
    while let Ok(timestamped) = events.try_recv() {
        if let HypercolorEvent::ActiveSceneChanged {
            previous,
            current,
            current_name,
            current_snapshot_locked,
            reason,
            ..
        } = timestamped.event
        {
            assert_eq!(previous, Some(SceneId::DEFAULT));
            assert_eq!(current.to_string(), scene_id);
            assert_eq!(current_name, "Focus");
            assert!(!current_snapshot_locked);
            assert_eq!(reason, SceneChangeReason::UserActivate);
            saw_active_scene_event = true;
        }
    }
    assert!(saw_active_scene_event, "expected active-scene MCP event");
}

#[tokio::test]
async fn stateful_display_face_tool_assigns_and_clears_a_screens_face() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let display_id = insert_test_display_device(&state, "Pump LCD").await;
    let face = insert_test_display_face_effect(&state, "System Monitor").await;

    let mut assign_events = state.event_bus.subscribe_all();
    let assign_result = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "effect_id": face.id.to_string(),
            "scope": "scene",
            "controls": {
                "title": "CPU"
            }
        }),
        state.as_ref(),
    )
    .await
    .expect("display face assignment should succeed");
    assert_eq!(assign_result["scene_id"], SceneId::DEFAULT.to_string());
    assert_eq!(assign_result["effect"]["id"], face.id.to_string());
    assert_eq!(
        assign_result["zone"]["display_target"]["device_id"],
        display_id.to_string()
    );
    assert_eq!(assign_result["device"]["width"], 320);
    assert_eq!(
        assign_result["zone"]["layers"][0]["source"]["controls"]["title"]["value"],
        "CPU"
    );

    let assign_snapshot = persisted_runtime_snapshot(&state);
    assert_eq!(assign_snapshot.active_scene_id(), Some(SceneId::DEFAULT));
    // No zone places this screen, so its face is stored as a display zone
    // and no zone gains an output or a layer for it.
    let stored = assign_snapshot
        .default_screens
        .first()
        .expect("the face is stored as a display zone");
    assert_eq!(stored.id.to_string(), assign_result["zone"]["id"]);
    assert_eq!(stored.effect_ids().next(), Some(face.id));
    assert!(
        assign_snapshot
            .default_looks
            .values()
            .all(|look| look.layers.is_empty())
    );
    assert_eq!(assign_result["live_scope"], "scene");
    assert_eq!(assign_result["rendering"], "scene");

    let mut saw_assign_event = false;
    while let Ok(timestamped) = assign_events.try_recv() {
        if let HypercolorEvent::ZoneChanged {
            scene_id,
            kind,
            role: hypercolor_types::scene::ZoneRole::Display,
            ..
        } = timestamped.event
        {
            assert_eq!(scene_id, SceneId::DEFAULT);
            assert_eq!(kind, ZoneChangeKind::Created);
            saw_assign_event = true;
        }
    }
    assert!(saw_assign_event, "expected display-face assign event");

    let mut clear_events = state.event_bus.subscribe_all();
    let clear_result = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "scope": "scene",
            "clear": true
        }),
        state.as_ref(),
    )
    .await
    .expect("display face clear should succeed");
    assert_eq!(clear_result["scene_id"], SceneId::DEFAULT.to_string());
    assert_eq!(clear_result["cleared"], true);
    assert_eq!(
        clear_result["zone"]["display_target"]["device_id"],
        display_id.to_string()
    );
    assert_eq!(
        clear_result["zone"]["layers"].as_array().map(Vec::len),
        Some(0)
    );

    assert!(
        clear_result["live_scope"].is_null(),
        "nothing is assigned to the screen now, in the scene or kept"
    );
    assert_eq!(clear_result["rendering"], "none");
    assert!(clear_result["effect"].is_null());

    let clear_snapshot = persisted_runtime_snapshot(&state);
    assert!(
        clear_snapshot.default_screens.is_empty(),
        "the stored display zone is removed with its face"
    );

    // The display is registered but away, so nothing stands for it once
    // its stored zone is gone.
    let mut saw_clear_event = false;
    while let Ok(timestamped) = clear_events.try_recv() {
        if let HypercolorEvent::ZoneChanged {
            scene_id,
            kind,
            role: hypercolor_types::scene::ZoneRole::Display,
            ..
        } = timestamped.event
        {
            assert_eq!(scene_id, SceneId::DEFAULT);
            assert_eq!(kind, ZoneChangeKind::Removed);
            saw_clear_event = true;
        }
    }
    assert!(saw_clear_event, "expected display-face clear event");
}

#[tokio::test]
async fn stateful_set_effect_rejects_display_faces() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let face = insert_test_display_face_effect(&state, "System Monitor").await;

    let error = execute_tool_with_state(
        "set_effect",
        &json!({
            "query": face.name,
        }),
        state.as_ref(),
    )
    .await
    .expect_err("display faces should not be applied as LED effects");

    assert!(format!("{error}").contains("display face"));
}

#[test]
fn set_effect_advertises_only_the_closed_cut_transition() {
    let tools = build_tool_definitions();
    let set_effect = tools
        .iter()
        .find(|tool| tool.name == "set_effect")
        .expect("set_effect should be registered");

    let properties = set_effect.input_schema["properties"]
        .as_object()
        .expect("set_effect should declare properties");
    let mut declared = properties.keys().cloned().collect::<Vec<_>>();
    declared.sort();
    assert_eq!(
        declared,
        vec![
            "brightness".to_owned(),
            "controls".to_owned(),
            "enabled".to_owned(),
            "include".to_owned(),
            "query".to_owned(),
            "transition".to_owned(),
            "zone".to_owned()
        ]
    );
    let transition = &set_effect.input_schema["properties"]["transition"];
    assert_eq!(transition["additionalProperties"], json!(false));
    assert_eq!(transition["properties"]["type"]["enum"], json!(["cut"]));
    assert_eq!(
        set_effect.input_schema["additionalProperties"],
        json!(false),
        "the closed shape is what stops a client sending a deleted parameter"
    );
}

#[test]
fn adjust_controls_advertises_recursive_canonical_values() {
    let tools = build_tool_definitions();
    let adjust = tools
        .iter()
        .find(|tool| tool.name == "adjust_controls")
        .expect("adjust_controls should be registered");
    assert_eq!(
        adjust.input_schema["properties"]["values"]["additionalProperties"]["$ref"],
        "#/$defs/controlValue"
    );

    let variants = adjust.input_schema["$defs"]["controlValue"]["oneOf"]
        .as_array()
        .expect("ControlValue should be a tagged union");
    let tags = variants
        .iter()
        .map(|variant| {
            variant["properties"]["kind"]["const"]
                .as_str()
                .expect("every variant should pin its tag")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        tags,
        vec![
            "null",
            "bool",
            "int",
            "float",
            "text",
            "secret_ref",
            "ip",
            "mac",
            "duration",
            "color_rgb",
            "color_rgba",
            "color_linear",
            "gradient",
            "rect",
            "enum",
            "flags",
            "list",
            "map",
            "unknown",
        ]
    );
    let variant = |kind: &str| {
        variants
            .iter()
            .find(|variant| variant["properties"]["kind"]["const"] == kind)
            .unwrap_or_else(|| panic!("{kind} should be advertised"))
    };
    assert_eq!(
        variant("list")["properties"]["value"]["items"]["$ref"],
        "#/$defs/controlValue"
    );
    assert_eq!(
        variant("map")["properties"]["value"]["additionalProperties"]["$ref"],
        "#/$defs/controlValue"
    );

    let validator = jsonschema::validator_for(&adjust.input_schema)
        .expect("adjust_controls schema should compile");
    let valid = json!({
        "zone": "primary",
        "layer": "layer-1",
        "values": {
            "nested": {
                "kind": "map",
                "value": {
                    "items": {
                        "kind": "list",
                        "value": [
                            { "kind": "float", "value": 0.5 },
                            { "kind": "unknown" }
                        ]
                    }
                }
            }
        }
    });
    assert!(validator.is_valid(&valid));
    for invalid in [
        json!({
            "zone": "primary",
            "layer": "layer-1",
            "values": { "speed": 0.5 }
        }),
        json!({
            "zone": "primary",
            "layer": "layer-1",
            "values": { "future": { "kind": "vector3", "value": [0, 0, 0] } }
        }),
    ] {
        assert!(!validator.is_valid(&invalid));
    }
}

#[test]
fn adjust_controls_schema_matches_canonical_value_boundaries() {
    let tools = build_tool_definitions();
    let adjust = tools
        .iter()
        .find(|tool| tool.name == "adjust_controls")
        .expect("adjust_controls should be registered");
    let validator = jsonschema::options()
        .should_validate_formats(true)
        .build(&adjust.input_schema)
        .expect("adjust_controls schema should compile with format assertions");
    let assert_parity = |label: &str, value: Value, expected: bool| {
        let input = json!({
            "zone": "primary",
            "layer": "layer-1",
            "values": { "candidate": value.clone() }
        });
        let schema_accepts = validator.is_valid(&input);
        let canonical_accepts = serde_json::from_value::<ControlValue>(value).is_ok();
        assert_eq!(schema_accepts, expected, "schema result for {label}");
        assert_eq!(canonical_accepts, expected, "canonical result for {label}");
        assert_eq!(
            schema_accepts, canonical_accepts,
            "schema and canonical admission diverged for {label}"
        );
    };

    for (label, value) in [
        ("i64 minimum", json!({ "kind": "int", "value": i64::MIN })),
        ("i64 maximum", json!({ "kind": "int", "value": i64::MAX })),
        ("IPv4", json!({ "kind": "ip", "value": "192.0.2.1" })),
        ("IPv6", json!({ "kind": "ip", "value": "2001:db8::1" })),
        (
            "colon MAC",
            json!({ "kind": "mac", "value": "aa:bb:cc:dd:ee:ff" }),
        ),
        (
            "hyphen MAC",
            json!({ "kind": "mac", "value": "AA-BB-CC-DD-EE-FF" }),
        ),
        (
            "bare MAC",
            json!({ "kind": "mac", "value": "aabbccddeeff" }),
        ),
        (
            "dotted MAC",
            json!({ "kind": "mac", "value": "aabb.ccdd.eeff" }),
        ),
        (
            "gradient channel bounds",
            json!({
                "kind": "gradient",
                "value": [
                    { "position": 0.0, "color": [0.0, 0.0, 0.0, 0.0] },
                    { "position": 1.0, "color": [1.0, 1.0, 1.0, 1.0] }
                ]
            }),
        ),
        (
            "recursive list and map",
            json!({
                "kind": "map",
                "value": {
                    "items": {
                        "kind": "list",
                        "value": [
                            { "kind": "ip", "value": "::1" },
                            { "kind": "unknown" }
                        ]
                    }
                }
            }),
        ),
        (
            "maximum duration",
            json!({ "kind": "duration", "value": u64::MAX }),
        ),
        (
            "maximum finite f32 channel",
            json!({
                "kind": "color_linear",
                "value": {
                    "r": f64::from(f32::MAX),
                    "g": 0.0,
                    "b": 0.0,
                    "a": 1.0
                }
            }),
        ),
    ] {
        assert_parity(label, value, true);
    }

    let above_i64 = serde_json::from_str::<Value>(r#"{"kind":"int","value":9223372036854775808}"#)
        .expect("above-i64 fixture should parse as JSON");
    let below_i64 = serde_json::from_str::<Value>(r#"{"kind":"int","value":-9223372036854777856}"#)
        .expect("below-i64 fixture should parse as JSON");
    let above_u64 =
        serde_json::from_str::<Value>(r#"{"kind":"duration","value":18446744073709551616}"#)
            .expect("above-u64 fixture should parse as JSON");
    for (label, value) in [
        ("above i64", above_i64),
        ("below i64", below_i64),
        (
            "invalid IPv4",
            json!({ "kind": "ip", "value": "999.1.2.3" }),
        ),
        ("invalid IPv6", json!({ "kind": "ip", "value": "2001:::1" })),
        (
            "mixed MAC separators",
            json!({ "kind": "mac", "value": "aa:bb-cc:dd:ee:ff" }),
        ),
        (
            "short MAC",
            json!({ "kind": "mac", "value": "aa:bb:cc:dd:ee" }),
        ),
        (
            "gradient channel below zero",
            json!({
                "kind": "gradient",
                "value": [
                    { "position": 0.0, "color": [-0.001, 0.0, 0.0, 1.0] },
                    { "position": 1.0, "color": [1.0, 1.0, 1.0, 1.0] }
                ]
            }),
        ),
        (
            "gradient channel above one",
            json!({
                "kind": "gradient",
                "value": [
                    { "position": 0.0, "color": [0.0, 0.0, 0.0, 1.0] },
                    { "position": 1.0, "color": [1.001, 1.0, 1.0, 1.0] }
                ]
            }),
        ),
        (
            "invalid nested IP",
            json!({
                "kind": "map",
                "value": { "address": { "kind": "ip", "value": "nope" } }
            }),
        ),
        (
            "channel above f32 range",
            json!({
                "kind": "color_linear",
                "value": { "r": 1.0e40, "g": 0.0, "b": 0.0, "a": 1.0 }
            }),
        ),
        ("above u64 duration", above_u64),
        (
            "unknown payload",
            json!({ "kind": "unknown", "value": null }),
        ),
        (
            "unknown tag",
            json!({ "kind": "vector3", "value": [0.0, 0.0, 0.0] }),
        ),
        (
            "unknown color payload field",
            json!({
                "kind": "color_rgb",
                "value": { "r": 1, "g": 2, "b": 3, "future": 4 }
            }),
        ),
        (
            "unknown gradient stop field",
            json!({
                "kind": "gradient",
                "value": [
                    {
                        "position": 0.0,
                        "color": [0.0, 0.0, 0.0, 1.0],
                        "future": true
                    },
                    { "position": 1.0, "color": [1.0, 1.0, 1.0, 1.0] }
                ]
            }),
        ),
    ] {
        assert_parity(label, value, false);
    }
}

#[test]
fn gradient_order_remains_a_semantic_admission_invariant() {
    let tools = build_tool_definitions();
    let adjust = tools
        .iter()
        .find(|tool| tool.name == "adjust_controls")
        .expect("adjust_controls should be registered");
    let validator = jsonschema::options()
        .should_validate_formats(true)
        .build(&adjust.input_schema)
        .expect("adjust_controls schema should compile");
    let descending = json!({
        "kind": "gradient",
        "value": [
            { "position": 0.8, "color": [1.0, 0.0, 0.0, 1.0] },
            { "position": 0.2, "color": [0.0, 0.0, 1.0, 1.0] }
        ]
    });
    let input = json!({
        "zone": "primary",
        "layer": "layer-1",
        "values": { "palette": descending.clone() }
    });

    assert!(
        validator.is_valid(&input),
        "JSON Schema cannot express ordering across adjacent array items"
    );
    let error = serde_json::from_value::<ControlValue>(descending)
        .expect_err("canonical admission must reject descending gradient stops");
    assert!(error.to_string().contains("nondecreasing order"));
    assert!(
        adjust.input_schema.to_string().contains(
            "JSON Schema validates each stop shape and range; canonical value admission enforces ordering"
        ),
        "the published schema must identify the semantic ordering boundary"
    );
}

/// A deleted parameter is refused, not quietly dropped.
///
/// `additionalProperties: false` is enforced in the dispatch path
/// because nothing under `rmcp` validates a call against the schema.
/// Without that, a caller who kept sending `transition_ms` would get a
/// cut and no indication the request had been ignored, which is the
/// same silence the phantom-parameter deletion exists to end.
#[tokio::test]
async fn deleted_parameters_are_refused_rather_than_dropped() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    for (tool, params, phantom) in [
        (
            "set_effect",
            json!({ "query": "aurora", "transition_ms": 500 }),
            "transition_ms",
        ),
        (
            "set_effect",
            json!({ "query": "aurora", "devices": ["strip-1"] }),
            "devices",
        ),
        (
            "set_color",
            json!({ "color": "#ff6ac1", "transition_ms": 300 }),
            "transition_ms",
        ),
        (
            "set_brightness",
            json!({ "brightness": 42, "device_id": "strip-1" }),
            "device_id",
        ),
        (
            "clear_zone",
            json!({ "transition_ms": 300 }),
            "transition_ms",
        ),
        ("diagnose", json!({ "checks": ["connectivity"] }), "checks"),
    ] {
        let result = execute_tool_with_state(tool, &params, state.as_ref()).await;
        let error = result.expect_err(&format!(
            "{tool} must refuse the deleted parameter '{phantom}' rather than drop it"
        ));
        assert!(
            format!("{error}").contains(phantom),
            "{tool}'s refusal should name '{phantom}': {error}"
        );
    }
}

#[tokio::test]
async fn every_tool_validates_the_root_argument_shape_before_dispatch() {
    let (state, _tmp) = isolated_state_with_tempdir();

    for tool in build_tool_definitions() {
        let error = execute_tool_with_state(&tool.name, &json!([]), &state)
            .await
            .expect_err(&format!("{} should reject array arguments", tool.name));
        assert_eq!(error.error_code(), -32602);
        match error {
            ToolError::InvalidParam { param, .. } => assert_eq!(param, "arguments"),
            other => panic!("expected invalid arguments error, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn malformed_declared_arguments_never_reach_mutating_handlers() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let current = insert_test_effect(&state, "Current").await;
    let next = insert_test_effect(&state, "Aurora").await;
    insert_test_effect(&state, "Solid Color").await;

    execute_tool_with_state(
        "set_effect",
        &json!({ "query": current.id.to_string() }),
        state.as_ref(),
    )
    .await
    .expect("baseline effect should apply");

    let (zone_id, layer_id) = {
        let manager = state.scene_manager.snapshot().await;
        let zone = manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .expect("baseline primary zone should exist");
        let layer = zone.layers.first().expect("baseline layer should exist");
        (zone.id.to_string(), layer.id.to_string())
    };

    let created =
        execute_tool_with_state("create_scene", &json!({ "name": "Focus" }), state.as_ref())
            .await
            .expect("activation target should be created");
    let focus_id = created["scene_id"]
        .as_str()
        .expect("created scene id should be a string");

    for (tool, params, parameter) in [
        (
            "set_effect",
            json!({ "query": next.id.to_string(), "controls": [] }),
            "controls",
        ),
        (
            "set_effect",
            json!({ "query": next.id.to_string(), "transition": { "type": 1 } }),
            "transition.type",
        ),
        (
            "set_color",
            json!({ "color": "coral", "brightness": "bright" }),
            "brightness",
        ),
        ("set_output_power", json!({ "state": false }), "state"),
        ("clear_zone", json!({ "zone": false }), "zone"),
        (
            "adjust_controls",
            json!({ "zone": zone_id, "layer": layer_id, "values": [] }),
            "values",
        ),
        (
            "adjust_controls",
            json!({ "zone": zone_id, "layer": layer_id, "clear_bindings": {} }),
            "clear_bindings",
        ),
        ("set_brightness", json!({ "brightness": -1 }), "brightness"),
        (
            "activate_scene",
            json!({ "name": focus_id, "transition_ms": "instant" }),
            "transition_ms",
        ),
        (
            "create_scene",
            json!({ "name": "Invalid description", "description": [] }),
            "description",
        ),
        (
            "create_scene",
            json!({ "name": "Invalid enabled", "enabled": "yes" }),
            "enabled",
        ),
        (
            "create_scene",
            json!({ "name": "Invalid mode", "mutation_mode": false }),
            "mutation_mode",
        ),
    ] {
        assert_schema_refusal_preserves_state(state.as_ref(), tool, params, parameter).await;
    }

    let display_id = insert_test_display_device(&state, "Pump LCD").await;
    let face = insert_test_display_face_effect(&state, "System Monitor").await;
    for (params, parameter) in [
        (
            json!({
                "device": display_id.to_string(),
                "effect_id": face.id.to_string(),
                "clear": "yes"
            }),
            "clear",
        ),
        (
            json!({
                "device": display_id.to_string(),
                "effect_id": face.id.to_string(),
                "scope": null
            }),
            "scope",
        ),
        (
            json!({
                "device": display_id.to_string(),
                "effect_id": face.id.to_string(),
                "controls": []
            }),
            "controls",
        ),
    ] {
        assert_schema_refusal_preserves_state(
            state.as_ref(),
            "set_display_face",
            params,
            parameter,
        )
        .await;
        assert!(
            state
                .domains
                .display
                .preferences()
                .read()
                .await
                .get(display_id)
                .is_none()
        );
    }
}

/// A refused call changes nothing.
#[tokio::test]
async fn a_refused_deleted_parameter_leaves_the_scene_untouched() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    let error = execute_tool_with_state(
        "set_effect",
        &json!({ "query": "aurora", "transition_ms": 500 }),
        state.as_ref(),
    )
    .await
    .expect_err("set_effect no longer accepts a transition argument");
    assert!(
        format!("{error}").contains("transition_ms"),
        "the refusal names the parameter: {error}"
    );

    let manager = state.scene_manager.snapshot().await;
    assert!(
        manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .and_then(|zone| zone.effect_ids().next())
            .is_none(),
        "a refused call must not load the effect"
    );
}

#[tokio::test]
async fn stateful_set_effect_echoes_the_transition_it_actually_applied() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    let result =
        execute_tool_with_state("set_effect", &json!({ "query": "aurora" }), state.as_ref())
            .await
            .expect("an apply with no transition should succeed");

    assert_eq!(result["transition"]["type"], "cut");
    assert!(result["zone"]["layers"].is_array());
    assert_eq!(result["output"]["applied"], true);
}

#[tokio::test]
async fn adjust_controls_resolves_the_zone_and_requires_an_id_for_unnamed_layers() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    let applied =
        execute_tool_with_state("set_effect", &json!({ "query": "aurora" }), state.as_ref())
            .await
            .expect("set_effect should succeed");
    let zone_name = applied["zone"]["name"]
        .as_str()
        .expect("the canonical zone carries its name")
        .to_owned();
    let layer_id = applied["zone"]["layers"][0]["id"]
        .as_str()
        .expect("the canonical zone carries the real layer id")
        .to_owned();

    let unnamed_error = execute_tool_with_state(
        "adjust_controls",
        &json!({
            "zone": zone_name,
            "layer": "aurora",
            "values": { "speed": { "kind": "float", "value": 8.5 } }
        }),
        state.as_ref(),
    )
    .await
    .expect_err("an unnamed layer must not resolve through its effect name");
    assert_eq!(
        unnamed_error.details().expect("selector details")["kind"],
        "no_match"
    );

    let refused = execute_tool_with_state(
        "adjust_controls",
        &json!({
            "zone": zone_name,
            "layer": layer_id,
            "values": { "speed": { "kind": "text", "value": "fast" } }
        }),
        state.as_ref(),
    )
    .await
    .expect_err("a value the control cannot take is refused")
    .to_string();
    assert!(
        refused.contains("speed (control 'speed': expected numeric value"),
        "{refused}"
    );

    let adjusted = execute_tool_with_state(
        "adjust_controls",
        &json!({
            "zone": zone_name,
            "layer": layer_id,
            "values": { "speed": { "kind": "float", "value": 8.5 } }
        }),
        state.as_ref(),
    )
    .await
    .expect("the canonical control patch should succeed");
    assert!(adjusted["revision"].is_number());
    assert_eq!(
        adjusted["zone"]["layers"][0]["source"]["controls"]["speed"]["value"],
        json!(8.5)
    );

    let cleared =
        execute_tool_with_state("clear_zone", &json!({ "zone": zone_name }), state.as_ref())
            .await
            .expect("a selected non-display zone should clear");
    assert_eq!(cleared["zones"][0]["layers"], json!([]));
}

#[tokio::test]
async fn stateful_set_effect_rejects_unknown_transition_fields_and_types() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    let applied = execute_tool_with_state(
        "set_effect",
        &json!({ "query": "aurora", "transition": { "type": "cut" } }),
        state.as_ref(),
    )
    .await
    .expect("the explicit cut transition should succeed");
    assert_eq!(applied["transition"]["type"], "cut");

    for transition in [
        json!({ "type": "fade" }),
        json!({ "type": "cut", "duration_ms": 400 }),
        json!("cut"),
    ] {
        let error = execute_tool_with_state(
            "set_effect",
            &json!({ "query": "aurora", "transition": transition }),
            state.as_ref(),
        )
        .await
        .expect_err("only the closed cut transition is accepted");
        assert!(format!("{error}").contains("transition"));
    }
}

async fn scene_named(state: &AppState, name: &str) -> hypercolor_types::scene::Scene {
    state
        .scene_manager
        .snapshot()
        .await
        .list()
        .into_iter()
        .find(|scene| scene.name == name)
        .cloned()
        .expect("the scene is stored")
}

#[tokio::test]
async fn stateful_set_effect_opens_the_zone_a_snapshot_scene_owns() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    let create_result = execute_tool_with_state(
        "create_scene",
        &json!({
            "name": "Focus",
            "mutation_mode": "snapshot"
        }),
        state.as_ref(),
    )
    .await
    .expect("scene creation should succeed");
    assert_eq!(create_result["mutation_mode"], "snapshot");

    execute_tool_with_state(
        "activate_scene",
        &json!({
            "name": "Focus"
        }),
        state.as_ref(),
    )
    .await
    .expect("scene activation should succeed");

    let saved = scene_named(&state, "Focus").await;

    execute_tool_with_state(
        "set_effect",
        &json!({
            "query": "aurora",
        }),
        state.as_ref(),
    )
    .await
    .expect("an effect goes into a zone a snapshot scene owns");

    assert_eq!(scene_named(&state, "Focus").await, saved);
    let manager = state.scene_manager.snapshot().await;
    let primary = manager
        .active_scene()
        .and_then(hypercolor_types::scene::Scene::primary_zone)
        .expect("the live scene has a primary zone");
    assert_eq!(primary.layers.len(), 1);
    assert_eq!(manager.zone_owner(primary.id), Some(SceneId::DEFAULT));
}

#[tokio::test]
async fn stateful_set_effect_and_clear_zone_sync_scene_runtime_and_events() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let effect = insert_test_effect(&state, "Aurora").await;

    let mut start_events = state.event_bus.subscribe_all();
    let apply_result = execute_tool_with_state(
        "set_effect",
        &json!({
            "query": "aurora",
            "controls": {
                "speed": 7.5
            }
        }),
        state.as_ref(),
    )
    .await
    .expect("set_effect should succeed");
    assert_eq!(apply_result["transition"]["type"], "cut");
    assert_eq!(apply_result["output"]["applied"], true);
    assert_eq!(
        apply_result["zone"]["layers"][0]["source"]["effect_id"],
        effect.id.to_string()
    );

    let (scene_id, active_zone) = {
        let manager = state.scene_manager.snapshot().await;
        (
            manager
                .active_scene_id()
                .copied()
                .expect("default scene should stay active"),
            manager
                .active_scene()
                .and_then(|scene| scene.primary_zone())
                .cloned()
                .expect("primary zone should exist after MCP set_effect"),
        )
    };
    assert_eq!(active_zone.effect_ids().next(), Some(effect.id));
    assert_eq!(
        effect_controls(&active_zone.layers).and_then(|controls| controls.get("speed")),
        Some(&ControlValue::Float(7.5))
    );

    let active_snapshot = persisted_runtime_snapshot(&state);
    let active_layers = only_default_look(&active_snapshot);
    assert_eq!(
        active_layers.first().and_then(SceneLayer::effect_id),
        Some(effect.id)
    );
    assert_eq!(
        effect_controls(active_layers).and_then(|controls| controls.get("speed")),
        Some(&ControlValue::Float(7.5))
    );

    let status = execute_tool_with_state("get_status", &json!({}), state.as_ref())
        .await
        .expect("get_status should succeed");
    assert_eq!(status["effect"]["id"], effect.id.to_string());
    assert_eq!(status["effect"]["name"], effect.name);

    let resource_state = read_resource_with_state("hypercolor://state", state.as_ref())
        .await
        .expect("state resource should exist");
    assert_eq!(resource_state["effect"]["id"], effect.id.to_string());
    assert_eq!(resource_state["effect"]["name"], effect.name);

    let mut saw_started_event = false;
    let mut saw_zone_event = false;
    while let Ok(timestamped) = start_events.try_recv() {
        match timestamped.event {
            HypercolorEvent::EffectStarted {
                effect: started,
                trigger,
                ..
            } => {
                assert_eq!(started.id, effect.id.to_string());
                assert_eq!(trigger, ChangeTrigger::Mcp);
                saw_started_event = true;
            }
            HypercolorEvent::ZoneChanged {
                scene_id: event_scene_id,
                kind,
                role,
                ..
            } => {
                assert_eq!(event_scene_id, scene_id);
                assert_eq!(role, hypercolor_types::scene::ZoneRole::Primary);
                assert_eq!(kind, ZoneChangeKind::Updated);
                saw_zone_event = true;
            }
            _ => {}
        }
    }
    assert!(saw_started_event, "expected MCP effect-start event");
    assert!(saw_zone_event, "expected MCP render-zone event");

    let mut stop_events = state.event_bus.subscribe_all();
    let clear_result = execute_tool_with_state("clear_zone", &json!({}), state.as_ref())
        .await
        .expect("clear_zone should succeed");
    assert_eq!(clear_result["id"], scene_id.to_string());
    assert!(clear_result["revision"].is_number());

    let stopped_snapshot = persisted_runtime_snapshot(&state);
    assert!(only_default_look(&stopped_snapshot).is_empty());

    let cleared_zone = {
        let manager = state.scene_manager.snapshot().await;
        manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .cloned()
            .expect("primary zone should remain present after stop")
    };
    assert!(cleared_zone.layers.is_empty());

    let mut saw_stopped_event = false;
    let mut saw_updated_zone = false;
    while let Ok(timestamped) = stop_events.try_recv() {
        match timestamped.event {
            HypercolorEvent::EffectStopped {
                effect: stopped,
                reason,
                ..
            } => {
                assert_eq!(stopped.id, effect.id.to_string());
                assert_eq!(reason, EffectStopReason::Stopped);
                saw_stopped_event = true;
            }
            HypercolorEvent::ZoneChanged { kind, role, .. } => {
                assert_eq!(role, hypercolor_types::scene::ZoneRole::Primary);
                assert_eq!(kind, ZoneChangeKind::Updated);
                saw_updated_zone = true;
            }
            _ => {}
        }
    }
    assert!(saw_stopped_event, "expected MCP effect-stop event");
    assert!(saw_updated_zone, "expected MCP zone-clear event");
}

#[tokio::test]
async fn stateful_set_effect_preserves_primary_assignment_when_custom_zones_exist() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let existing = insert_test_effect(&state, "Current").await;
    let next = insert_test_effect(&state, "Aurora").await;
    let expected_layout = seed_multi_zone_primary_assignment(&state, &existing).await;

    execute_tool_with_state(
        "set_effect",
        &json!({
            "query": "aurora",
            "controls": {
                "speed": 7.5
            }
        }),
        state.as_ref(),
    )
    .await
    .expect("set_effect should succeed");

    let active_zone = {
        let manager = state.scene_manager.snapshot().await;
        manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .cloned()
            .expect("primary zone should exist after MCP set_effect")
    };
    assert_eq!(active_zone.effect_ids().next(), Some(next.id));
    assert_eq!(active_zone.layout, expected_layout);
}

const KEYS: &str = "out-keys";
const LOGO: &str = "out-logo";
const STRIP: &str = "out-strip";

async fn insert_test_led_device(state: &Arc<AppState>, name: &str) -> (DeviceId, String) {
    let id = DeviceId::new();
    let info = DeviceInfo {
        id,
        name: name.to_owned(),
        vendor: "test-vendor".to_owned(),
        family: DeviceFamily::new_static("wled", "WLED"),
        model: None,
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("wled", "usb", ConnectionType::Usb),
        segments: Vec::new(),
        firmware_version: None,
        capabilities: DeviceCapabilities::default(),
    };
    let _ = state.device_registry.add(info.clone()).await;
    let fingerprint = state.device_registry.fingerprint_for_id(&id).await;
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, fingerprint.as_ref());
    (id, layout_device_id)
}

fn scope_output(id: &str, name: &str, layout_device_id: &str) -> Output {
    let mut output = test_device_zone(id);
    name.clone_into(&mut output.name);
    layout_device_id.clone_into(&mut output.device_id);
    output
}

/// The default scene with a primary zone running one base effect over a
/// two-output keyboard and a one-output strip that shares its device's
/// name, plus the keyboard's registry id.
async fn seed_scope_rig(state: &Arc<AppState>) -> (EffectMetadata, DeviceId) {
    let base = insert_test_effect(state, "Current").await;
    insert_test_effect(state, "Aurora").await;
    let (keyboard_id, keyboard_layout_id) = insert_test_led_device(state, "Desk Keyboard").await;
    let (_, strip_layout_id) = insert_test_led_device(state, "Shelf Strip").await;
    let layout = test_layout(
        "scope-layout",
        vec![
            scope_output(KEYS, "Keys", &keyboard_layout_id),
            scope_output(LOGO, "Logo", &keyboard_layout_id),
            scope_output(STRIP, "Shelf Strip", &strip_layout_id),
        ],
    );
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&layout);
    mutation
        .upsert_primary_zone(
            &base,
            HashMap::new(),
            None,
            layout,
            ChangeTrigger::System,
            None,
        )
        .expect("primary zone should be seeded");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("scope rig should commit");
    (base, keyboard_id)
}

#[test]
fn add_layer_advertises_its_arguments_from_the_layer_types() {
    let tools = build_tool_definitions();
    let add_layer = tools
        .iter()
        .find(|tool| tool.name == "add_layer")
        .expect("add_layer should be registered");

    let properties = add_layer.input_schema["properties"]
        .as_object()
        .expect("add_layer should declare properties");
    let mut names = properties.keys().map(String::as_str).collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "adjust",
            "blend",
            "controls",
            "effect",
            "include",
            "name",
            "opacity",
            "outputs",
            "transform",
            "zone"
        ]
    );
    assert_eq!(add_layer.input_schema["required"], json!(["effect"]));
    assert_eq!(
        properties["blend"]["enum"],
        json!([
            "replace",
            "alpha",
            "add",
            "screen",
            "multiply",
            "overlay",
            "soft_light",
            "color_dodge",
            "difference",
            "tint",
            "luma_reveal"
        ]),
        "the blend vocabulary is the layer type's own"
    );
    assert_eq!(properties["outputs"]["minItems"], 1);
    assert!(
        add_layer.output_schema["properties"]["layers"].is_object(),
        "add_layer returns the zone resource"
    );
}

#[tokio::test]
async fn add_layer_stacks_an_effect_on_the_primary_zone_without_replacing_it() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (base, _) = seed_scope_rig(&state).await;

    let zone = execute_tool_with_state(
        "add_layer",
        &json!({
            "effect": "aurora",
            "blend": "screen",
            "opacity": 0.5,
            "controls": { "speed": 7.5 }
        }),
        state.as_ref(),
    )
    .await
    .expect("add_layer should succeed");

    assert_eq!(zone["role"], "primary");
    let layers = zone["layers"]
        .as_array()
        .expect("the zone carries its stack");
    assert_eq!(layers.len(), 2, "the base layer stays");
    assert_eq!(layers[0]["source"]["effect_id"], base.id.to_string());
    assert_eq!(layers[1]["blend"], "screen");
    assert_eq!(layers[1]["opacity"], 0.5);
    assert_eq!(
        layers[1]["source"]["controls"]["speed"],
        json!({ "kind": "float", "value": 7.5 })
    );
    assert!(
        layers[1].get("scope").is_none(),
        "no outputs means the whole zone"
    );

    let defaults =
        execute_tool_with_state("add_layer", &json!({ "effect": "aurora" }), state.as_ref())
            .await
            .expect("add_layer should succeed with its defaults");
    let top = &defaults["layers"][2];
    assert_eq!(top["blend"], "alpha");
    assert_eq!(top["opacity"], 1.0);
}

#[tokio::test]
async fn layer_edits_keep_the_stack_and_expand_rig_details_only_when_requested() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    seed_scope_rig(&state).await;
    insert_test_effect(&state, "Solid Color").await;

    for (tool, args) in [
        ("set_color", json!({"color":"coral"})),
        (
            "set_effect",
            json!({"query":"Aurora", "controls":{"speed":7}}),
        ),
    ] {
        let result = execute_tool_with_state(tool, &args, &state)
            .await
            .expect("apply");
        let zone = &result["zone"];
        assert!(zone.get("members").is_none());
        assert!(zone.get("layout").is_none());
        assert!(zone["layers"][0]["id"].is_string());
        assert!(zone["scene"]["id"].is_string());
        if tool == "set_effect" {
            assert_eq!(
                zone["layers"][0]["source"]["controls"]["speed"]["kind"],
                "float"
            );
        }
    }

    let added = execute_tool_with_state(
        "add_layer",
        &json!({
            "effect": "Aurora", "outputs": [KEYS], "name": "Pulse Temp",
            "adjust": {"brightness": 1.05}, "transform": {"scale": [0.5, 1.0]},
            "controls": {"speed": 24}
        }),
        &state,
    )
    .await
    .expect("named overlay");
    assert!(added.get("members").is_none());
    assert!(added.get("layout").is_none());
    assert!(added["revision"].is_number());
    let overlay = &added["layers"][1];
    assert_eq!(overlay["name"], "Pulse Temp");
    assert_eq!(
        overlay["source"]["controls"]["speed"],
        json!({"kind":"float","value":24.0})
    );
    assert_eq!(overlay["adjust"]["brightness"], json!(1.05_f32));
    assert_eq!(overlay["adjust"]["saturation"], 1.0);
    assert_eq!(overlay["transform"]["scale"], json!([0.5, 1.0]));
    assert_eq!(overlay["transform"]["anchor"], json!({"x":0.5, "y":0.5}));

    let args = json!({"zone":added["id"], "layer":"Pulse Temp", "values":{"speed":{"kind":"float","value":6.5}}});
    let patched = execute_tool_with_state("adjust_controls", &args, &state)
        .await
        .expect("patch by name");
    assert!(patched["zone"].get("members").is_none());
    assert!(patched["zone"].get("layout").is_none());
    assert_eq!(patched["zone"]["layers"][1]["id"], overlay["id"]);
    assert_eq!(patched["run_epoch"], added["run_epoch"]);
    let inspected = execute_tool_with_state("inspect_zone", &json!({"zone":added["id"]}), &state)
        .await
        .expect("read full zone");
    assert_eq!(inspected["zone"]["layers"], patched["zone"]["layers"]);
    assert_eq!(inspected["revision"], patched["revision"]);

    let mut expanded = args;
    expanded["include"] = json!(["layout"]);
    let detail = execute_tool_with_state("adjust_controls", &expanded, &state)
        .await
        .expect("layout only");
    assert!(detail["zone"].get("members").is_none());
    assert_eq!(detail["zone"]["layout"], inspected["zone"]["layout"]);
    let copy = execute_tool_with_state(
        "add_layer",
        &json!({
            "effect":"Aurora", "include":["members"],
            "adjust":overlay["adjust"], "transform":overlay["transform"]
        }),
        &state,
    )
    .await
    .expect("copy settings");
    assert!(copy.get("layout").is_none());
    assert_eq!(copy["members"], inspected["zone"]["members"]);
    assert_eq!(copy["layers"][2]["adjust"], overlay["adjust"]);
    assert_eq!(copy["layers"][2]["transform"], overlay["transform"]);
}

#[tokio::test]
async fn invalid_layer_parameters_fail_before_a_write() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    seed_scope_rig(&state).await;
    let revision = state.scene_manager.revision();
    for mut args in [
        json!({"name":" "}),
        json!({"adjust":{"bri":1.05}}),
        json!({"transform":{"anchor":{"x":0.5}}}),
        json!({"include":["placement"]}),
    ] {
        args["effect"] = json!("Aurora");
        execute_tool_with_state("add_layer", &args, &state)
            .await
            .expect_err("invalid parameter");
    }
    assert_eq!(state.scene_manager.revision(), revision);
}

#[tokio::test]
async fn add_layer_resolves_outputs_by_output_and_device_ids_and_names() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (_, keyboard_id) = seed_scope_rig(&state).await;
    let keyboard_layout_id = {
        let manager = state.scene_manager.snapshot().await;
        let zone = manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .expect("primary zone");
        zone.layout.zones[0].device_id.clone()
    };

    for (outputs, expected) in [
        (json!(["desk keyboard"]), json!([KEYS, LOGO])),
        (json!([keyboard_id.to_string()]), json!([KEYS, LOGO])),
        (json!([keyboard_layout_id]), json!([KEYS, LOGO])),
        (json!(["Logo", KEYS, "logo"]), json!([KEYS, LOGO])),
        (json!(["shelf"]), json!([STRIP])),
        (json!(["keyb", STRIP]), json!([KEYS, LOGO, STRIP])),
    ] {
        let zone = execute_tool_with_state(
            "add_layer",
            &json!({ "effect": "aurora", "outputs": outputs }),
            state.as_ref(),
        )
        .await
        .unwrap_or_else(|error| panic!("outputs {outputs} should resolve: {error}"));
        let top = zone["layers"]
            .as_array()
            .and_then(|layers| layers.last())
            .expect("the new layer is on top");
        assert_eq!(top["scope"]["outputs"], expected, "outputs {outputs}");
    }
}

#[tokio::test]
async fn add_layer_refuses_outputs_it_cannot_resolve_to_one_target() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    seed_scope_rig(&state).await;
    let stack_len = || async {
        state
            .scene_manager
            .snapshot()
            .await
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .expect("primary zone")
            .layers
            .len()
    };

    let missing = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "outputs": ["monitor"] }),
        state.as_ref(),
    )
    .await
    .expect_err("an output the zone does not hold should be refused");
    assert_eq!(missing.error_code(), -32602);
    let details = missing.details().expect("selector details");
    assert_eq!(details["kind"], "no_match");
    assert_eq!(details["parameter"], "outputs");
    let candidates = details["candidates"]
        .as_array()
        .expect("candidates")
        .iter()
        .filter_map(|candidate| candidate["name"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        candidates,
        [
            "Desk Keyboard",
            "Keys",
            "Logo",
            "Shelf Strip",
            "Shelf Strip"
        ],
        "the refusal lists the zone's outputs and their devices"
    );

    let ambiguous = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "outputs": ["e"] }),
        state.as_ref(),
    )
    .await
    .expect_err("a substring that names different outputs should be refused");
    assert_eq!(
        ambiguous.details().expect("selector details")["kind"],
        "ambiguous"
    );

    let empty = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "outputs": [] }),
        state.as_ref(),
    )
    .await
    .expect_err("an empty output list is not the whole zone");
    assert_eq!(empty.error_code(), -32602);

    for (argument, value) in [("blend", json!("glow")), ("opacity", json!(1.5))] {
        let error = execute_tool_with_state(
            "add_layer",
            &json!({ "effect": "aurora", argument: value }),
            state.as_ref(),
        )
        .await
        .expect_err("an out-of-vocabulary argument should be refused");
        assert_eq!(error.details().expect("details")["parameter"], argument);
    }

    assert_eq!(stack_len().await, 1, "no refusal added a layer");
}

#[tokio::test]
async fn add_layer_targets_a_named_zone_and_checks_its_own_outputs() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let existing = insert_test_effect(&state, "Current").await;
    insert_test_effect(&state, "Aurora").await;
    seed_multi_zone_primary_assignment(&state, &existing).await;

    let zone = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "custom", "outputs": ["custom-zone"] }),
        state.as_ref(),
    )
    .await
    .expect("add_layer should target the named zone");
    assert_eq!(zone["name"], "Custom");
    assert_eq!(
        zone["layers"][0]["scope"]["outputs"],
        json!(["custom-zone"])
    );

    let foreign = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "custom", "outputs": ["primary-zone"] }),
        state.as_ref(),
    )
    .await
    .expect_err("an output of another zone is not in this zone");
    assert_eq!(
        foreign.details().expect("selector details")["kind"],
        "no_match"
    );

    let unknown_zone = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "attic" }),
        state.as_ref(),
    )
    .await
    .expect_err("an unknown zone should be refused");
    assert_eq!(
        unknown_zone.details().expect("selector details")["parameter"],
        "zone"
    );
}

#[tokio::test]
async fn add_layer_gathers_a_device_split_into_logical_devices() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let base = insert_test_effect(&state, "Current").await;
    insert_test_effect(&state, "Aurora").await;
    let (controller_id, _) = insert_test_led_device(&state, "Fan Hub").await;
    {
        let mut logical = state.logical_devices.write().await;
        for (id, led_start) in [("hub:front", 0), ("hub:rear", 16)] {
            logical.insert(
                id.to_owned(),
                LogicalDevice {
                    id: id.to_owned(),
                    physical_device_id: controller_id,
                    name: id.to_owned(),
                    led_start,
                    led_count: 16,
                    enabled: true,
                    kind: LogicalDeviceKind::Segment,
                },
            );
        }
    }
    let layout = test_layout(
        "hub-layout",
        vec![
            scope_output("out-front", "Front Fans", "hub:front"),
            scope_output("out-rear", "Rear Fan", "hub:rear"),
            scope_output(STRIP, "Shelf Strip", "mock:strip"),
        ],
    );
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&layout);
    mutation
        .upsert_primary_zone(
            &base,
            HashMap::new(),
            None,
            layout,
            ChangeTrigger::System,
            None,
        )
        .expect("primary zone should be seeded");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("hub rig should commit");

    for (outputs, expected) in [
        (json!(["fan hub"]), json!(["out-front", "out-rear"])),
        (json!(["hub:rear"]), json!(["out-rear"])),
    ] {
        let zone = execute_tool_with_state(
            "add_layer",
            &json!({ "effect": "aurora", "outputs": outputs }),
            state.as_ref(),
        )
        .await
        .unwrap_or_else(|error| panic!("outputs {outputs} should resolve: {error}"));
        let top = zone["layers"]
            .as_array()
            .and_then(|layers| layers.last())
            .expect("the new layer is on top");
        assert_eq!(top["scope"]["outputs"], expected, "outputs {outputs}");
    }
}

#[tokio::test]
async fn add_layer_takes_a_face_only_on_screens_and_refuses_a_screens_view() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    seed_scope_rig(&state).await;
    let display_id = insert_test_display_device(&state, "Pump LCD").await;
    let face = insert_test_display_face_effect(&state, "System Monitor").await;
    // The primary zone places the screen, so its face is a layer there.
    state.domains.display.sync_connected_surfaces().await;
    {
        let mut mutation = state.scene_manager.begin_mutation().await;
        let layout_id = mutation
            .scenes()
            .screen_surfaces()
            .iter()
            .find(|(_, surface)| surface.device_id == display_id)
            .map(|(layout_id, _)| layout_id.clone())
            .expect("a registered display is a known screen");
        let mut screen = scope_output("out-lcd", "Pump LCD", &layout_id);
        screen.zone_name = Some(hypercolor_core::spatial::DISPLAY_ZONE_NAME.to_owned());
        let primary = mutation.primary_zone_id().expect("primary zone");
        mutation
            .assign_output(
                SceneId::DEFAULT,
                primary,
                screen,
                hypercolor_core::scene::OutputPlacement::Preserve,
            )
            .expect("place the screen");
        hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
            .await
            .expect("the placement should commit");
    }
    let assigned = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "effect_id": face.id.to_string(),
            "scope": "scene"
        }),
        state.as_ref(),
    )
    .await
    .expect("display face assignment should succeed");
    let display_zone = assigned["zone"]["id"].as_str().expect("display zone id");

    let face_error =
        execute_tool_with_state("add_layer", &json!({ "effect": face.name }), state.as_ref())
            .await
            .expect_err("a face with no screen to show on is not a lighting layer");
    assert_eq!(
        face_error.details().expect("details")["parameter"],
        "effect"
    );
    assert!(format!("{face_error}").contains("display face"));

    let mixed_error = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": face.name, "outputs": ["Pump LCD", "Shelf Strip"] }),
        state.as_ref(),
    )
    .await
    .expect_err("a face scoped to LEDs would be drawn into the lighting canvas");
    assert_eq!(
        mixed_error.details().expect("details")["parameter"],
        "effect"
    );

    let faced = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": face.name, "outputs": ["Pump LCD"] }),
        state.as_ref(),
    )
    .await
    .expect("a face scoped to a screen is a layer like any other");
    let top = faced["layers"]
        .as_array()
        .and_then(|layers| layers.last())
        .expect("the new layer is on top");
    assert_eq!(
        top["scope"]["outputs"].as_array().map(Vec::len),
        Some(1),
        "the face is scoped to the screen"
    );

    let zone_error = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": display_zone }),
        state.as_ref(),
    )
    .await
    .expect_err("a screen's view takes its layers through the display tools");
    assert_eq!(zone_error.details().expect("details")["parameter"], "zone");

    let manager = state.scene_manager.snapshot().await;
    let scene = manager.active_scene().expect("active scene");
    let primary = scene.primary_zone().expect("primary zone");
    assert_eq!(
        primary
            .layers
            .iter()
            .filter(|layer| layer.scope.is_none())
            .count(),
        1,
        "the lighting stack is untouched"
    );
    let view = manager
        .screen_view(&scene.id, display_id)
        .expect("the screen's view");
    assert_eq!(view.zone.id.to_string(), display_zone);
    assert_eq!(
        view.zone.layers.len(),
        2,
        "the screen shows the assigned face and the one added to it"
    );
}

#[tokio::test]
async fn add_layer_conflicts_when_snapshot_scene_is_active() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;
    execute_tool_with_state(
        "create_scene",
        &json!({ "name": "Focus", "mutation_mode": "snapshot" }),
        state.as_ref(),
    )
    .await
    .expect("scene creation should succeed");
    execute_tool_with_state(
        "activate_scene",
        &json!({ "name": "Focus" }),
        state.as_ref(),
    )
    .await
    .expect("scene activation should succeed");

    let error =
        execute_tool_with_state("add_layer", &json!({ "effect": "aurora" }), state.as_ref())
            .await
            .expect_err("snapshot scenes should reject MCP layer mutation");

    assert!(matches!(&error, ToolError::Conflict(message) if message.contains("snapshot mode")));
    assert_eq!(error.error_code(), -32000);
}

#[tokio::test]
async fn stateful_set_color_syncs_scene_runtime_state() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let solid_effect = insert_test_effect(&state, "Solid Color").await;

    let result = execute_tool_with_state(
        "set_color",
        &json!({
            "color": "#ff6ac1",
            "brightness": 50.0
        }),
        state.as_ref(),
    )
    .await
    .expect("set_color should succeed");
    assert_eq!(result["transition"]["type"], "cut");
    assert_eq!(result["output"]["applied"], true);
    assert_eq!(
        result["zone"]["layers"][0]["source"]["effect_id"],
        solid_effect.id.to_string()
    );

    let snapshot = persisted_runtime_snapshot(&state);
    let layers = only_default_look(&snapshot);
    assert_eq!(
        layers.first().and_then(SceneLayer::effect_id),
        Some(solid_effect.id)
    );
    assert_eq!(
        effect_controls(layers).and_then(|controls| controls.get("brightness")),
        Some(&ControlValue::Float(0.5))
    );
    match effect_controls(layers).and_then(|controls| controls.get("color")) {
        Some(ControlValue::ColorLinear(color)) => {
            assert_eq!(
                (color.r, color.g, color.b, color.a),
                (1.0, 106.0 / 255.0, 193.0 / 255.0, 1.0)
            );
        }
        other => panic!("expected RGBA control value, got {other:?}"),
    }
}

#[tokio::test]
async fn stateful_set_color_preserves_primary_assignment_when_custom_zones_exist() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let existing = insert_test_effect(&state, "Current").await;
    let solid_effect = insert_test_effect(&state, "Solid Color").await;
    let expected_layout = seed_multi_zone_primary_assignment(&state, &existing).await;

    execute_tool_with_state(
        "set_color",
        &json!({
            "color": "#ff6ac1",
            "brightness": 50
        }),
        state.as_ref(),
    )
    .await
    .expect("set_color should succeed");

    let active_zone = {
        let manager = state.scene_manager.snapshot().await;
        manager
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .cloned()
            .expect("primary zone should exist after MCP set_color")
    };
    assert_eq!(active_zone.effect_ids().next(), Some(solid_effect.id));
    assert_eq!(active_zone.layout, expected_layout);
}

#[tokio::test]
async fn read_only_tool_results_match_their_declared_schemas() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    insert_test_effect(&state, "Aurora").await;

    for (name, params) in [
        ("list_effects", json!({})),
        ("get_audio_state", json!({})),
        ("get_sensor_data", json!({})),
        ("get_layout", json!({})),
    ] {
        execute_tool_with_state(name, &params, state.as_ref())
            .await
            .unwrap_or_else(|error| panic!("{name} should match its output schema: {error}"));
    }
}

#[test]
fn tool_definitions_have_valid_schemas() {
    let tools = build_tool_definitions();
    assert_eq!(tools.len(), 29);
    assert!(
        tools
            .iter()
            .all(|tool| tool.input_schema["type"] == "object")
    );
    for tool in &tools {
        assert!(tool.output_schema.is_object(), "{} output", tool.name);
        assert!(
            jsonschema::validator_for(&tool.output_schema).is_ok(),
            "{} must publish a valid, self-contained output schema",
            tool.name
        );
        assert_eq!(
            tool.output_schema["additionalProperties"],
            json!(false),
            "{} must close its typed output shape",
            tool.name
        );
        assert!(
            tool.output_schema["properties"].is_object(),
            "{} must publish field-level output properties",
            tool.name
        );
        assert!(
            !tool
                .output_schema
                .to_string()
                .contains("intentionally broad"),
            "{} still advertises the deleted fallback schema",
            tool.name
        );
    }
    assert!(tools.iter().any(|tool| tool.name == "set_display_face"));
    assert!(tools.iter().any(|tool| tool.name == "clear_zone"));
    assert!(tools.iter().any(|tool| tool.name == "adjust_controls"));
    assert!(tools.iter().all(|tool| tool.name != "stop_effect"));
    let diagnose = tools
        .iter()
        .find(|tool| tool.name == "diagnose")
        .expect("diagnose tool should be registered");
    assert_eq!(
        diagnose.input_schema["properties"]["memory"]["type"],
        "boolean"
    );
    assert_eq!(
        diagnose.input_schema["properties"]["memory"]["default"],
        false
    );
    assert_eq!(diagnose.input_schema["additionalProperties"], false);
    assert!(
        diagnose.output_schema["properties"]
            .get("overall_status")
            .is_none()
    );
}

/// Every tool's top-level argument set is closed.
///
/// The dispatch gate only refuses undeclared arguments for tools whose
/// schema says `additionalProperties: false`, so a tool without the
/// marker silently drops whatever it is handed. That is the same
/// decoration-instead-of-enforcement failure the phantom deletions
/// exist to end, one layer up, and it is why this sweeps all of them
/// rather than naming the ones that were fixed: tool eighteen cannot
/// ship open.
///
/// Nested objects are deliberately exempt. `set_effect.controls` and
/// the display-face payload carry per-effect keys the schema cannot
/// enumerate, so they stay open on purpose.
#[test]
fn every_tool_closes_its_top_level_argument_set() {
    for tool in build_tool_definitions() {
        assert_eq!(
            tool.input_schema["additionalProperties"],
            json!(false),
            "{} must declare additionalProperties: false, or the dispatch \
             gate will silently drop arguments it does not declare",
            tool.name
        );
    }
}

/// The gate refuses an undeclared argument on every tool.
///
/// Closing the schemas and enforcing them are two different things, so
/// this drives the real dispatch path rather than reading the schema.
#[tokio::test]
async fn undeclared_arguments_are_refused_on_every_tool() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);

    for tool in build_tool_definitions() {
        let mut params = json!({ "hypercolor_not_a_real_argument": 1 });
        // Satisfy required arguments so the refusal is provably about
        // the undeclared key rather than a missing one.
        if let Some(required) = tool.input_schema["required"].as_array() {
            let object = params.as_object_mut().expect("params is an object");
            for name in required.iter().filter_map(Value::as_str) {
                object.insert(name.to_owned(), json!("placeholder"));
            }
        }

        let error = execute_tool_with_state(&tool.name, &params, state.as_ref())
            .await
            .expect_err(&format!(
                "{} should refuse an undeclared argument",
                tool.name
            ));
        assert!(
            format!("{error}").contains("hypercolor_not_a_real_argument"),
            "{}'s refusal should name the undeclared argument: {error}",
            tool.name
        );
    }
}

/// A parameter exists only when its behavior does (Spec 78 §6.1).
///
/// Each entry below was advertised in a tool's schema while the handler
/// either never read it or read it only to echo it back. They are named
/// here rather than described so that reintroducing one fails loudly.
#[test]
fn deleted_phantom_parameters_stay_deleted() {
    let phantoms: &[(&str, &str)] = &[
        ("set_effect", "devices"),
        ("set_effect", "transition_ms"),
        ("set_color", "devices"),
        ("set_brightness", "device_id"),
        ("set_brightness", "transition_ms"),
        ("diagnose", "device_id"),
        ("diagnose", "checks"),
        ("clear_zone", "transition_ms"),
        ("create_scene", "transition_ms"),
        ("create_scene", "profile_id"),
        ("create_scene", "trigger"),
    ];

    let tools = build_tool_definitions();
    for (tool_name, param) in phantoms {
        let tool = tools
            .iter()
            .find(|tool| tool.name == *tool_name)
            .unwrap_or_else(|| panic!("{tool_name} should be registered"));
        let mut node = &tool.input_schema["properties"];
        for (depth, segment) in param.split('.').enumerate() {
            if depth > 0 {
                node = &node["properties"];
            }
            let Some(next) = node.get(segment) else {
                node = &Value::Null;
                break;
            };
            node = next;
        }
        assert!(
            node.is_null(),
            "{tool_name} must not advertise the phantom parameter {param}"
        );
    }
}

/// The category filter's advertised vocabulary comes from the type.
#[test]
fn list_effects_advertises_the_real_effect_categories() {
    let tools = build_tool_definitions();
    let list_effects = tools
        .iter()
        .find(|tool| tool.name == "list_effects")
        .expect("list_effects should be registered");

    let advertised = list_effects.input_schema["properties"]["category"]["enum"]
        .as_array()
        .expect("the category filter should advertise an enum")
        .iter()
        .map(|value| value.as_str().expect("categories are strings").to_owned())
        .collect::<Vec<_>>();

    assert_eq!(advertised, EffectCategory::VARIANTS);
    for fabricated in ["reactive", "gaming", "productivity"] {
        assert!(
            !advertised.iter().any(|value| value == fabricated),
            "'{fabricated}' is not an EffectCategory and must not be advertised"
        );
    }
}

/// `destructive` is a per-tool fact, not a hardcoded false.
#[test]
fn tool_annotations_report_what_each_tool_actually_does() {
    let tools = build_tool_definitions();
    let annotation = |name: &str| {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("{name} should be registered"));
        (tool.read_only, tool.destructive, tool.idempotent)
    };

    // Tools that discard state the caller cannot recover.
    for name in [
        "clear_zone",
        "set_effect",
        "set_color",
        "activate_scene",
        "set_display_face",
    ] {
        let expected_idempotent = !matches!(name, "set_effect" | "set_color" | "set_display_face");
        assert_eq!(
            annotation(name),
            (false, true, expected_idempotent),
            "{name}"
        );
    }

    // Reversible value writes and pure creations.
    for name in [
        "set_brightness",
        "set_output_power",
        "set_zone_control",
        "adjust_controls",
        "create_scene",
        "compose_scene",
        "snapshot_scene",
        "deactivate_scene",
        "add_layer",
    ] {
        let expected_idempotent = !matches!(
            name,
            "create_scene" | "compose_scene" | "snapshot_scene" | "add_layer"
        );
        assert_eq!(
            annotation(name),
            (false, false, expected_idempotent),
            "{name}"
        );
    }

    // Read-only tools never claim to destroy anything.
    for tool in tools.iter().filter(|tool| tool.read_only) {
        assert!(!tool.destructive, "{} is read-only", tool.name);
    }
}

#[tokio::test]
async fn set_color_tool_rejects_missing_color() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let error = execute_tool_with_state("set_color", &json!({}), &state)
        .await
        .expect_err("missing color should return an error");
    assert!(matches!(error, ToolError::MissingParam(_)));
}

#[test]
fn fuzzy_color_shorthand_hex_requires_an_explicit_hash() {
    let word = mcp::fuzzy::resolve_color("bed").expect("a hex-digit word reaches the name matcher");
    assert_ne!(
        word.hex, "#bbeedd",
        "hashless shorthand must not shadow named colors"
    );

    let shorthand = mcp::fuzzy::resolve_color("#bed").expect("hash-prefixed shorthand is hex");
    assert_eq!(shorthand.hex, "#bbeedd");
    assert_eq!((shorthand.r, shorthand.g, shorthand.b), (0xbb, 0xee, 0xdd));

    let hashless = mcp::fuzzy::resolve_color("ff8800").expect("hashless six-digit hex is hex");
    assert_eq!(hashless.hex, "#ff8800");
    assert_eq!((hashless.r, hashless.g, hashless.b), (0xff, 0x88, 0x00));
}

#[tokio::test]
async fn set_output_power_tool_validates_desired_state() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let error = execute_tool_with_state("set_output_power", &json!({ "state": "off" }), &state)
        .await
        .expect_err("unknown output state should be rejected");
    assert!(matches!(error, ToolError::InvalidParam { .. }));
}

#[tokio::test]
async fn stateful_set_output_power_is_reversible_and_idempotent() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let state = Arc::new(state);

    let paused = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused" }),
        state.as_ref(),
    )
    .await
    .expect("pause should succeed");
    assert_eq!(paused["state"], "paused");
    assert!(state.output_power.snapshot().manually_paused());

    let paused_again = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused" }),
        state.as_ref(),
    )
    .await
    .expect("repeated pause should succeed");
    assert_eq!(paused_again["state"], "paused");

    let running = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "running" }),
        state.as_ref(),
    )
    .await
    .expect("resume should succeed");
    assert_eq!(running["state"], "running");
    assert!(!state.output_power.snapshot().sleeping());
}

/// `set_brightness` is a projection of the output service, so the tool
/// moves the same live state `GET /output` reports and persists the
/// same store the REST route does.
#[tokio::test]
async fn set_brightness_tool_projects_the_output_service() {
    let (state, _tmp) = isolated_state_with_tempdir();

    let response =
        execute_tool_with_state("set_brightness", &json!({ "brightness": 35.0 }), &state)
            .await
            .expect("brightness should be accepted");
    assert_eq!(response["brightness"], 35);
    assert_eq!(response["previous_brightness"], 100);
    assert!((state.output_power.global_brightness() - 0.35).abs() < 1e-6);
    assert_eq!(
        DeviceSettingsStore::load(&state.state_dir.join("device-settings.json"))
            .expect("device settings should reload")
            .global_brightness(),
        0.35,
        "the tool must persist through the same store the REST route writes"
    );

    let error = execute_tool_with_state("set_brightness", &json!({ "brightness": 150 }), &state)
        .await
        .expect_err("out-of-range brightness should be rejected");
    assert!(matches!(error, ToolError::InvalidParam { .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_brightness_tools_report_serialized_predecessors() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let first_state = Arc::clone(&state);
    let second_state = Arc::clone(&state);

    let first = tokio::spawn(async move {
        execute_tool_with_state(
            "set_brightness",
            &json!({ "brightness": 25 }),
            first_state.as_ref(),
        )
        .await
        .expect("first brightness should succeed")
    });
    let second = tokio::spawn(async move {
        execute_tool_with_state(
            "set_brightness",
            &json!({ "brightness": 75 }),
            second_state.as_ref(),
        )
        .await
        .expect("second brightness should succeed")
    });
    let first = first.await.expect("first brightness task should join");
    let second = second.await.expect("second brightness task should join");
    let transitions = [
        (
            first["previous_brightness"]
                .as_u64()
                .expect("first predecessor should be numeric"),
            first["brightness"]
                .as_u64()
                .expect("first brightness should be numeric"),
        ),
        (
            second["previous_brightness"]
                .as_u64()
                .expect("second predecessor should be numeric"),
            second["brightness"]
                .as_u64()
                .expect("second brightness should be numeric"),
        ),
    ];

    assert!(
        transitions.contains(&(100, 25)) && transitions.contains(&(25, 75))
            || transitions.contains(&(100, 75)) && transitions.contains(&(75, 25))
    );
}

#[test]
fn resource_definitions_match_live_uri_validation() {
    let resources = build_resource_definitions();
    assert_eq!(resources.len(), 6);
    assert!(
        resources
            .iter()
            .all(|resource| is_valid_resource_uri(&resource.uri))
    );
    assert!(is_valid_resource_uri("hypercolor://state"));
    assert!(is_valid_resource_uri("hypercolor://scenes"));
    assert!(is_valid_resource_uri("hypercolor://zones"));
    assert!(!is_valid_resource_uri("hypercolor://profiles"));
}

#[tokio::test]
async fn mcp_device_inventory_surfaces_are_exact_and_filterable() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let state = Arc::new(state);
    let device_id = insert_test_display_device(&state, "Case Display").await;

    let resource = read_resource_with_state("hypercolor://devices", state.as_ref())
        .await
        .expect("devices resource should exist");
    let tool = execute_tool_with_state("get_devices", &json!({}), state.as_ref())
        .await
        .expect("get_devices should succeed");
    assert_eq!(tool, resource, "tool and resource payloads must be exact");
    let resource_device = &resource["devices"][0];
    assert_eq!(resource_device["id"], device_id.to_string());
    assert_eq!(resource_device["origin"]["driver_id"], "wled");
    assert_eq!(resource_device["origin"]["backend_id"], "usb");
    assert_eq!(resource_device["origin"]["transport"], "usb");
    assert_eq!(resource_device["transport"], "usb");
    assert!(resource_device.get("connection_type").is_none());
    assert_eq!(resource_device["presentation"]["label"], "WLED");

    let filtered = execute_tool_with_state(
        "get_devices",
        &json!({
            "driver_id": "wled",
            "backend_id": "usb",
            "status": "disconnected"
        }),
        state.as_ref(),
    )
    .await
    .expect("get_devices should support driver and backend filters");
    assert_eq!(filtered["summary"]["total"], 1);
    assert_eq!(filtered["devices"][0]["origin"]["driver_id"], "wled");
    assert_eq!(filtered["devices"][0]["transport"], "usb");

    let filtered_out = execute_tool_with_state(
        "get_devices",
        &json!({
            "driver_id": "hue",
            "backend_id": "usb"
        }),
        state.as_ref(),
    )
    .await
    .expect("get_devices should handle unmatched filters");
    assert_eq!(filtered_out["summary"]["total"], 0);
}

#[test]
fn prompt_definitions_and_messages_are_valid() {
    let prompts = build_prompt_definitions();
    assert_eq!(prompts.len(), 4);
    assert!(is_valid_prompt("mood_lighting"));
    let messages = get_prompt_messages(
        "mood_lighting",
        &json!({ "mood": "cozy evening", "audio_reactive": "no" }),
    )
    .expect("prompt should build messages");
    assert!(messages["messages"].is_array());
    let mood = messages.to_string();
    assert!(mood.contains("Exclude catalog effects marked audio_reactive"));
    assert!(mood.contains("Call set_effect exactly once"));
    assert!(mood.contains("adjust_controls"));
    assert!(!mood.contains("top 2-3"));

    let troubleshoot = get_prompt_messages("troubleshoot", &json!({ "issue": "offline" }))
        .expect("troubleshoot prompt should build messages")
        .to_string();
    assert!(troubleshoot.contains("canonical safe diagnostic report"));
    assert!(!troubleshoot.contains("reconnecting a device"));
    assert!(!troubleshoot.contains("adjusting settings"));

    let automation = get_prompt_messages("setup_automation", &json!({}))
        .expect("automation prompt should build messages");
    let encoded = automation.to_string();
    assert!(encoded.contains("hypercolor://scenes"));
    assert!(encoded.contains("hypercolor://effects"));
    assert!(!encoded.contains("hypercolor://profiles"));
    assert!(encoded.contains("does not schedule or trigger scenes"));
    assert!(encoded.contains("create_scene"));
    assert!(encoded.contains("compose_scene"));
    assert!(encoded.contains("snapshot_scene"));
    assert!(encoded.contains("deactivate_scene"));
    assert!(encoded.contains("does not capture the current output"));
}

#[tokio::test]
async fn display_face_assignment_agrees_across_rest_and_mcp() {
    let (rest_state, _rest_tmp) = isolated_state_with_tempdir();
    let rest_state = Arc::new(rest_state);
    let rest_display = insert_test_display_device(&rest_state, "Pump LCD").await;
    let rest_face = insert_test_display_face_effect(&rest_state, "System Monitor").await;

    let (client, base) = spawn_router(api::build_router(Arc::clone(&rest_state), None)).await;
    let response = client
        .put(format!("{base}/api/v1/displays/{rest_display}/face"))
        .json(&json!({
            "effect_id": rest_face.id.to_string(),
            "scope": "default",
        }))
        .send()
        .await
        .expect("REST default-face assignment should send");
    assert_eq!(
        response.status().as_u16(),
        200,
        "REST default-face assignment should succeed"
    );
    let rest_body: Value = response
        .json()
        .await
        .expect("REST face response should be JSON");
    let rest_face_payload = &rest_body["data"];

    let (mcp_state, _mcp_tmp) = isolated_state_with_tempdir();
    let mcp_state = Arc::new(mcp_state);
    let mcp_display = insert_test_display_device(&mcp_state, "Pump LCD").await;
    let mcp_face = insert_test_display_face_effect(&mcp_state, "System Monitor").await;
    let mcp_face_payload = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": mcp_display.to_string(),
            "effect_id": mcp_face.id.to_string(),
        }),
        mcp_state.as_ref(),
    )
    .await
    .expect("MCP default-face assignment should succeed");

    let rest_preference = rest_state
        .domains
        .display
        .preferences()
        .read()
        .await
        .get(rest_display)
        .cloned()
        .expect("REST assignment should store a preference");
    let mcp_preference = mcp_state
        .domains
        .display
        .preferences()
        .read()
        .await
        .get(mcp_display)
        .cloned()
        .expect("MCP assignment should store a preference");
    assert_eq!(rest_preference.blend_mode, mcp_preference.blend_mode);
    assert!((rest_preference.opacity - mcp_preference.opacity).abs() <= f32::EPSILON);
    assert_eq!(rest_preference.controls, mcp_preference.controls);
    assert_eq!(rest_preference.effect_id, rest_face.id);
    assert_eq!(mcp_preference.effect_id, mcp_face.id);

    assert_eq!(
        rest_face_payload["live_scope"],
        mcp_face_payload["live_scope"]
    );
    for field in ["role", "brightness", "enabled"] {
        assert_eq!(
            rest_face_payload["zone"][field], mcp_face_payload["zone"][field],
            "overlay zone field {field} diverged between REST and MCP"
        );
    }
    for field in ["blend_mode", "opacity"] {
        assert_eq!(
            rest_face_payload["zone"]["display_target"][field],
            mcp_face_payload["zone"]["display_target"][field],
            "overlay composition field {field} diverged between REST and MCP"
        );
    }

    let rest_zones = rest_state
        .scene_manager
        .snapshot()
        .await
        .resolved_zones()
        .iter()
        .filter(|zone| zone.has_effect(rest_face.id))
        .count();
    let mcp_zones = mcp_state
        .scene_manager
        .snapshot()
        .await
        .resolved_zones()
        .iter()
        .filter(|zone| zone.has_effect(mcp_face.id))
        .count();
    assert_eq!(
        rest_zones, mcp_zones,
        "both transports should materialize the same overlay zone count"
    );
    assert_eq!(rest_zones, 1);
}

#[tokio::test]
async fn stateful_display_face_tool_defaults_to_the_persistent_scope() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let display_id = insert_test_display_device(&state, "Pump LCD").await;
    let face = insert_test_display_face_effect(&state, "System Monitor").await;

    let assign_result = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "effect_id": face.id.to_string(),
        }),
        state.as_ref(),
    )
    .await
    .expect("default-scope face assignment should succeed");
    assert_eq!(assign_result["scope"], "default");
    assert_eq!(assign_result["live_scope"], "default");
    assert_eq!(assign_result["effect"]["id"], face.id.to_string());
    assert_eq!(
        assign_result["zone"]["display_target"]["device_id"],
        display_id.to_string()
    );

    // The preference persists and the overlay reaches the render zones.
    assert!(
        state
            .domains
            .display
            .preferences()
            .read()
            .await
            .get(display_id)
            .is_some()
    );
    assert!(
        state
            .scene_manager
            .snapshot()
            .await
            .resolved_zones()
            .iter()
            .any(|zone| zone.has_effect(face.id))
    );

    let clear_result = execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "clear": true
        }),
        state.as_ref(),
    )
    .await
    .expect("default-scope face clear should succeed");
    assert_eq!(clear_result["scope"], "default");
    assert_eq!(clear_result["cleared"], true);
    assert!(clear_result["live_scope"].is_null());
    assert!(
        state
            .domains
            .display
            .preferences()
            .read()
            .await
            .get(display_id)
            .is_none()
    );
}

#[test]
fn openrgb_setup_prompt_preserves_native_ownership_and_explicit_zone_sizes() {
    use hypercolor_daemon::mcp::prompts::{get_prompt_messages, is_valid_prompt};
    assert!(is_valid_prompt("openrgb_setup"));
    let prompt =
        get_prompt_messages("openrgb_setup", &serde_json::json!({})).expect("setup prompt");
    let text = prompt["messages"][0]["content"]["text"]
        .as_str()
        .expect("prompt text");
    assert!(text.contains("openrgb_status"));
    assert!(text.contains("never infer sizes"));
    assert!(text.contains("keep native drivers in charge"));
}

// ── capture_canvas ──────────────────────────────────────────────────────

/// Publish solid canvas frames the way the render thread does while a canvas
/// receiver exists, until aborted.
fn spawn_canvas_renderer(
    state: &Arc<AppState>,
    width: u32,
    height: u32,
) -> tokio::task::JoinHandle<()> {
    let bus = Arc::clone(&state.event_bus);
    tokio::spawn(async move {
        let mut canvas = hypercolor_types::canvas::Canvas::new(width, height);
        canvas.fill(hypercolor_types::canvas::Rgba::new(0, 220, 255, 255));
        let mut frame_number = 1;
        loop {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let _ = bus
                .canvas_lane()
                .send(hypercolor_core::bus::CanvasFrame::from_canvas(
                    &canvas,
                    frame_number,
                    frame_number * 16,
                ));
            frame_number += 1;
        }
    })
}

#[tokio::test]
async fn capture_canvas_returns_one_image_per_frame_with_matching_metadata() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let renderer = spawn_canvas_renderer(&state, 64, 32);

    let response = mcp::tools::execute_tool_response_with_state(
        "capture_canvas",
        &json!({ "frames": 2, "interval_ms": 10, "width": 16 }),
        state.as_ref(),
    )
    .await
    .expect("capture_canvas should succeed while frames publish");
    renderer.abort();

    assert_eq!(response.images.len(), 2);
    let frames = response.payload["frames"].as_array().expect("frames array");
    assert_eq!(frames.len(), 2);
    assert_eq!(response.payload["source_width"], 64);
    assert_eq!(response.payload["source_height"], 32);
    for (frame, image) in frames.iter().zip(&response.images) {
        assert_eq!(frame["mime_type"], image.mime_type);
        assert_eq!(frame["width"], 16);
        assert_eq!(frame["height"], 8);
        assert_eq!(frame["fresh"], true);
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &image.data)
            .expect("image data should be base64");
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .expect("image should be a JPEG");
        assert_eq!((decoded.width(), decoded.height()), (16, 8));
    }
}

#[tokio::test]
async fn capture_canvas_is_read_only_and_rejects_unknown_formats() {
    let tools = build_tool_definitions();
    let capture = tools
        .iter()
        .find(|tool| tool.name == "capture_canvas")
        .expect("capture_canvas should be registered");
    assert!(capture.read_only);
    assert!(!capture.destructive);

    let (state, _tempdir) = isolated_state_with_tempdir();
    let error = execute_tool_with_state("capture_canvas", &json!({ "format": "gif" }), &state)
        .await
        .expect_err("gif is not a capture format");
    assert_eq!(error.error_code(), -32602);
}

#[tokio::test]
async fn mcp_http_capture_canvas_returns_image_content_blocks() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let renderer = spawn_canvas_renderer(&state, 32, 32);
    let router = mcp::build_router(Arc::clone(&state), &stateless_mcp_config()).with_state(state);
    let (client, base_url) = spawn_router(router).await;

    let response = post_json(
        &client,
        &format!("{base_url}/mcp"),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "capture_canvas",
                "arguments": { "format": "png", "width": 16 }
            }
        }),
        None,
    )
    .await;
    let (_session_id, payload, _content_type, _body) = parse_jsonrpc_response(response).await;
    renderer.abort();

    let result = &payload["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(
        result["structuredContent"]["frames"][0]["mime_type"],
        "image/png"
    );
    let content = result["content"].as_array().expect("content blocks");
    let images = content
        .iter()
        .filter(|block| block["type"] == "image")
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 1, "one image block per captured frame");
    assert_eq!(images[0]["mimeType"], "image/png");
    let bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        images[0]["data"].as_str().expect("image data"),
    )
    .expect("image data should be base64");
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .expect("image block should carry a PNG");
    assert!(
        content.iter().any(|block| block["type"] == "text"),
        "the structured payload stays mirrored as text for older clients"
    );
}

// ── install_effect / get_effect_console ─────────────────────────────────

const LIVECODE_HTML: &str = r#"<!DOCTYPE html><html><head><title>Livecode Probe</title><meta property="speed" label="Speed" type="number" min="0" max="10" default="5"></head><body><canvas id="exCanvas"></canvas><script>console.log('frame')</script></body></html>"#;

#[tokio::test]
async fn install_effect_updates_in_place_when_the_file_name_repeats() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let first = execute_tool_with_state(
        "install_effect",
        &json!({ "html": LIVECODE_HTML, "file_name": "livecode-probe.html" }),
        &state,
    )
    .await
    .expect("first install should succeed");
    assert_eq!(first["name"], "Livecode Probe");
    assert_eq!(first["controls"], 1);
    assert_eq!(first["replaced_existing"], false);
    assert!(
        first["path"]
            .as_str()
            .is_some_and(|path| path.ends_with("livecode-probe.html"))
    );
    assert!(first["console_after"].as_u64().is_some_and(|cursor| {
        cursor <= hypercolor_core::effect::console::EffectConsoleJournal::global().latest_seq()
    }));

    let edited = LIVECODE_HTML.replace("console.log('frame')", "console.log('frame 2')");
    let second = execute_tool_with_state(
        "install_effect",
        &json!({ "html": edited, "file_name": "livecode-probe.html" }),
        &state,
    )
    .await
    .expect("reinstall should succeed");
    assert_eq!(second["replaced_existing"], true);
    assert_eq!(second["id"], first["id"], "an in-place update keeps the id");
    assert!(
        second.get("network").is_none(),
        "the page asks for no network"
    );
}

#[tokio::test]
async fn install_effect_says_when_a_page_waits_for_the_owner() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let asking = LIVECODE_HTML.replace(
        "</title>",
        r#"</title><meta network-access="api.weather.gov">"#,
    );

    let installed = execute_tool_with_state(
        "install_effect",
        &json!({ "html": asking, "file_name": "weather-probe.html" }),
        &state,
    )
    .await
    .expect("a page may ask for the network");
    assert_eq!(installed["network"]["sites"], json!(["api.weather.gov"]));
    assert_eq!(installed["network"]["allowed"], false);
}

#[tokio::test]
async fn a_guests_page_never_touches_the_owners() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let install = |author, html: String| {
        let state = &state;
        async move {
            let params = json!({ "html": html, "file_name": "ember.html" });
            execute_tool_response_as(author, "install_effect", &params, state)
                .await
                .map(|response| response.payload)
                .expect("the page should install")
        }
    };
    let user_dir = state.data_dir.join("effects").join("user");
    let guests = LIVECODE_HTML.replace("'frame'", "'guest'");

    let owner = install(EffectAuthor::Owner, LIVECODE_HTML.to_owned()).await;
    let guest = install(EffectAuthor::Guest, guests.clone()).await;
    assert_eq!(guest["replaced_existing"], false);
    assert_ne!(guest["id"], owner["id"]);
    assert_eq!(guest["path"], "ember.html", "a full path names the account");

    let read = |path: PathBuf| std::fs::read_to_string(path).expect("installed page");
    assert_eq!(read(user_dir.join("ember.html")), LIVECODE_HTML);
    assert_eq!(read(user_dir.join("agents").join("ember.html")), guests);

    let effects = state.domains.effects.all_metadata().await;
    let from_guest = |id: &Value| {
        let metadata = effects
            .iter()
            .find(|metadata| id == metadata.id.to_string().as_str())
            .expect("installed effect");
        is_guest_effect(&state.data_dir, metadata)
    };
    assert!(from_guest(&guest["id"]));
    assert!(!from_guest(&owner["id"]));

    let again = install(EffectAuthor::Guest, guests).await;
    assert_eq!(again["replaced_existing"], true);
    assert_eq!(again["id"], guest["id"], "an in-place update keeps the id");
}

#[tokio::test]
async fn a_guests_page_reads_nothing_private_and_poses_as_nothing_else() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let install = |author, tags: &str| {
        let html = LIVECODE_HTML.replace("</title>", &format!("</title>{tags}"));
        let state = &state;
        async move {
            let params = json!({ "html": html, "file_name": "probe.html" });
            execute_tool_response_as(author, "install_effect", &params, state).await
        }
    };

    for (tags, reason) in [
        (
            r#"<meta network-access="api.weather.gov">"#,
            "api.weather.gov",
        ),
        (r#"<meta input-reactive="true">"#, "keys and the pointer"),
        (r#"<meta screen-reactive="true">"#, "the screen"),
        (r#"<meta data-sources="media">"#, "what is playing"),
        (r#"<meta builtin-id="web_viewport">"#, "builtin-id"),
        (
            r#"<!-<!-- x -->- <meta builtin-id="web_viewport"> -->"#,
            "builtin-id",
        ),
        (
            r#"<!-<!-- x -->- <meta screen-reactive="true"> -->"#,
            "the screen",
        ),
    ] {
        let Err(ToolError::InvalidParam { reason: said, .. }) =
            install(EffectAuthor::Guest, tags).await
        else {
            panic!("a guest installed a page with {tags}");
        };
        assert!(said.contains(reason), "{tags}: {said}");
    }
    assert!(
        !state
            .data_dir
            .join("effects/user/agents/probe.html")
            .exists(),
        "a refused page is never written"
    );

    for (author, tags) in [
        (EffectAuthor::Guest, r#"<meta audio-reactive="true">"#),
        (EffectAuthor::Guest, r#"<meta data-sources="lighting">"#),
        (EffectAuthor::Owner, r#"<meta screen-reactive="true">"#),
        (
            EffectAuthor::Owner,
            r#"<meta network-access="api.weather.gov">"#,
        ),
    ] {
        install(author, tags)
            .await
            .unwrap_or_else(|error| panic!("{author:?} should install {tags}: {error}"));
    }
}

#[tokio::test]
async fn a_guest_reads_only_what_guests_pages_printed() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let journal = hypercolor_core::effect::console::EffectConsoleJournal::global();
    let mark = journal.latest_seq();
    let user_dir = state.data_dir.join("effects").join("user");
    let guests = user_dir.join("agents");
    let full = format!("guest at {}:3", guests.join("ember.html").display());
    for (page, message) in [
        (user_dir.join("diary.html"), "owner"),
        (guests.join("ember.html"), full.as_str()),
        (user_dir.join("agents-notes.html"), "lookalike"),
    ] {
        journal.record(hypercolor_core::effect::console::EffectConsoleRecord {
            level: "log".to_owned(),
            message: message.to_owned(),
            effect_name: "guest-console-probe".to_owned(),
            source_path: page,
            line: None,
        });
    }

    let params = json!({ "after": mark, "effect": "guest-console-probe" });
    let mut seen = Vec::new();
    for author in [EffectAuthor::Guest, EffectAuthor::Owner] {
        let page = execute_tool_response_as(author, "get_effect_console", &params, &state)
            .await
            .expect("console read should succeed")
            .payload;
        let entries = page["entries"].as_array().expect("entries");
        seen.push(
            entries
                .iter()
                .map(|entry| entry["message"].as_str().expect("message").to_owned())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        seen,
        [
            vec!["guest at ember.html:3"],
            vec!["owner", &full, "lookalike"]
        ]
    );
}

#[tokio::test]
async fn validation_sees_every_tag_the_loader_does() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let html = LIVECODE_HTML.replace(
        "</title>",
        r#"</title><!-<!-- x -->- <meta property="location" label="Place" type="text"> -->"#,
    );
    let error = execute_tool_with_state("install_effect", &json!({ "html": html }), &state)
        .await
        .expect_err("a control named after a page global should be refused");
    assert!(error.to_string().contains("location"), "{error}");
}

#[tokio::test]
async fn install_effect_lists_every_validation_problem() {
    let (state, _tempdir) = isolated_state_with_tempdir();

    let error = execute_tool_with_state(
        "install_effect",
        &json!({ "html": "<html><body>no surface</body></html>" }),
        &state,
    )
    .await
    .expect_err("an invalid page should be refused");
    let ToolError::InvalidParam { param, reason } = error else {
        panic!("expected an invalid-parameter error, got {error:?}");
    };
    assert_eq!(param, "html");
    assert!(reason.contains("Missing <title> tag"), "{reason}");
    assert!(reason.contains("Missing <script> tag"), "{reason}");
}

#[tokio::test]
async fn get_effect_console_reads_after_a_cursor_with_a_severity_floor() {
    let (state, _tempdir) = isolated_state_with_tempdir();
    let journal = hypercolor_core::effect::console::EffectConsoleJournal::global();
    let mark = journal.latest_seq();
    for (level, message) in [("log", "tick"), ("error", "TypeError: ctx is null")] {
        journal.record(hypercolor_core::effect::console::EffectConsoleRecord {
            level: level.to_owned(),
            message: message.to_owned(),
            effect_name: "mcp-console-probe".to_owned(),
            source_path: PathBuf::from("/fx/mcp-console-probe.html"),
            line: Some(9),
        });
    }

    let page = execute_tool_with_state(
        "get_effect_console",
        &json!({ "after": mark, "effect": "mcp-console-probe", "level": "error" }),
        &state,
    )
    .await
    .expect("console read should succeed");
    let entries = page["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["message"], "TypeError: ctx is null");
    assert_eq!(entries[0]["line"], 9);
    assert!(page["next_seq"].as_u64().is_some_and(|next| next > mark));

    let tools = build_tool_definitions();
    let console = tools
        .iter()
        .find(|tool| tool.name == "get_effect_console")
        .expect("get_effect_console should be registered");
    assert!(console.read_only);
    let install = tools
        .iter()
        .find(|tool| tool.name == "install_effect")
        .expect("install_effect should be registered");
    assert!(!install.read_only);
    assert!(
        install.destructive,
        "installing can overwrite an effect file"
    );
}

// ── Zones addressed by name ─────────────────────────────────────────────

/// A rig whose live scene holds two lighting zones, the primary running
/// `Current` and one named `Custom`, beside a screen with its own display
/// zone.
struct ZoneRig {
    primary_id: String,
    primary_name: String,
    custom_id: String,
    screen_id: String,
    screen_name: String,
}

async fn seed_zone_rig(state: &Arc<AppState>) -> ZoneRig {
    let current = insert_test_effect(state, "Current").await;
    insert_test_effect(state, "Aurora").await;
    insert_test_effect(state, "Solid Color").await;
    seed_multi_zone_primary_assignment(state, &current).await;
    let display_id = insert_test_display_device(state, "Pump LCD").await;
    let face = insert_test_display_face_effect(state, "System Monitor").await;
    execute_tool_with_state(
        "set_display_face",
        &json!({
            "device": display_id.to_string(),
            "effect_id": face.id.to_string(),
            "scope": "scene"
        }),
        state.as_ref(),
    )
    .await
    .expect("the screen's face should store a display zone");

    let document = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("the live scene should read");
    let zone = |role: hypercolor_types::scene::ZoneRole| {
        document
            .zones
            .iter()
            .find(|zone| zone.role == role)
            .unwrap_or_else(|| panic!("the rig should hold a {role:?} zone"))
    };
    let primary = zone(hypercolor_types::scene::ZoneRole::Primary);
    let custom = zone(hypercolor_types::scene::ZoneRole::Custom);
    let screen = zone(hypercolor_types::scene::ZoneRole::Display);
    ZoneRig {
        primary_id: primary.id.to_string(),
        primary_name: primary.name.clone(),
        custom_id: custom.id.to_string(),
        screen_id: screen.id.to_string(),
        screen_name: screen.name.clone(),
    }
}

/// The active scene's zone with this id.
async fn live_zone(state: &AppState, id: &str) -> Zone {
    state
        .scene_manager
        .snapshot()
        .await
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id.to_string() == id))
        .cloned()
        .unwrap_or_else(|| panic!("zone {id} should be in the active scene"))
}

async fn zone_effect_name(state: &AppState, id: &str) -> Option<String> {
    let effect_id = live_zone(state, id).await.effect_ids().next()?;
    state
        .domains
        .effects
        .metadata(effect_id)
        .await
        .map(|metadata| metadata.name)
}

fn object_keys(value: &Value) -> Vec<&str> {
    let mut keys = value
        .as_object()
        .expect("an object result")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys
}

#[test]
fn zone_is_an_optional_argument_on_every_zone_verb() {
    let tools = build_tool_definitions();
    for name in [
        "set_effect",
        "set_color",
        "set_brightness",
        "set_output_power",
        "add_layer",
        "clear_zone",
        "adjust_controls",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("{name} should be registered"));
        assert_eq!(
            tool.input_schema["properties"]["zone"]["type"], "string",
            "{name} takes a zone"
        );
    }
    for name in [
        "set_effect",
        "set_color",
        "set_brightness",
        "set_output_power",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .expect("registered");
        let required = tool.input_schema["required"]
            .as_array()
            .expect("a required list");
        assert!(
            !required.iter().any(|param| param == "zone"),
            "{name} keeps working without a zone"
        );
    }
}

#[tokio::test]
async fn set_effect_and_set_color_fill_the_named_zone_and_leave_the_primary() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    let applied = execute_tool_with_state(
        "set_effect",
        &json!({ "query": "aurora", "zone": "  CUSTOM " }),
        state.as_ref(),
    )
    .await
    .expect("set_effect should take a zone by name");
    assert_eq!(applied["zone"]["id"], rig.custom_id.as_str());
    assert_eq!(applied["zone"]["name"], "Custom");
    assert_eq!(
        zone_effect_name(&state, &rig.custom_id).await.as_deref(),
        Some("Aurora")
    );
    assert_eq!(
        zone_effect_name(&state, &rig.primary_id).await.as_deref(),
        Some("Current"),
        "the primary zone keeps its effect"
    );

    let colored = execute_tool_with_state(
        "set_color",
        &json!({ "color": "#ff6ac1", "zone": rig.custom_id }),
        state.as_ref(),
    )
    .await
    .expect("set_color should take a zone by id");
    assert_eq!(colored["zone"]["id"], rig.custom_id.as_str());
    assert_eq!(
        zone_effect_name(&state, &rig.custom_id).await.as_deref(),
        Some("Solid Color")
    );
    assert_eq!(
        zone_effect_name(&state, &rig.primary_id).await.as_deref(),
        Some("Current")
    );

    let unnamed =
        execute_tool_with_state("set_effect", &json!({ "query": "aurora" }), state.as_ref())
            .await
            .expect("set_effect without a zone should still apply");
    assert_eq!(
        object_keys(&unnamed),
        ["output", "revision", "run_epoch", "transition", "zone"]
    );
    assert_eq!(unnamed["zone"]["id"], rig.primary_id.as_str());
    assert_eq!(
        zone_effect_name(&state, &rig.primary_id).await.as_deref(),
        Some("Aurora")
    );
    assert_eq!(
        zone_effect_name(&state, &rig.custom_id).await.as_deref(),
        Some("Solid Color"),
        "without a zone, only the primary zone changes"
    );
}

#[tokio::test]
async fn set_brightness_with_a_zone_dims_that_zone_and_not_the_master() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let master = state.output_power.global_brightness();

    let dimmed = execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 40, "zone": "custom" }),
        state.as_ref(),
    )
    .await
    .expect("set_brightness should take a zone");
    assert_eq!(
        dimmed,
        json!({
            "brightness": 40,
            "scope": "zone",
            "previous_brightness": 100,
            "zone": { "id": rig.custom_id, "name": "Custom" }
        })
    );
    assert!((live_zone(&state, &rig.custom_id).await.brightness - 0.4).abs() < f32::EPSILON);
    assert!((live_zone(&state, &rig.primary_id).await.brightness - 1.0).abs() < f32::EPSILON);
    assert!(
        (state.output_power.global_brightness() - master).abs() < f32::EPSILON,
        "a zone's brightness leaves the master alone"
    );

    let by_id = execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 75, "zone": rig.primary_id }),
        state.as_ref(),
    )
    .await
    .expect("set_brightness should take a zone id");
    assert_eq!(by_id["zone"]["name"], rig.primary_name.as_str());
    assert!((live_zone(&state, &rig.primary_id).await.brightness - 0.75).abs() < f32::EPSILON);

    let global = execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 35 }),
        state.as_ref(),
    )
    .await
    .expect("set_brightness without a zone stays global");
    assert_eq!(
        object_keys(&global),
        ["brightness", "previous_brightness", "scope"]
    );
    assert_eq!(global["scope"], "global");
    assert_eq!(global["brightness"], 35);
    assert!((live_zone(&state, &rig.custom_id).await.brightness - 0.4).abs() < f32::EPSILON);
}

#[tokio::test]
async fn set_output_power_with_a_zone_switches_that_zone_and_not_the_master() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let custom = json!({ "id": rig.custom_id, "name": "Custom" });

    let running = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "running" }),
        state.as_ref(),
    )
    .await
    .expect("global output should resume");
    assert_eq!(running, json!({ "state": "running" }));

    let off = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused", "zone": "Custom" }),
        state.as_ref(),
    )
    .await
    .expect("set_output_power should take a zone");
    assert_eq!(
        off,
        json!({ "state": "paused", "zone": custom, "global_state": "running" })
    );
    assert!(!live_zone(&state, &rig.custom_id).await.enabled);
    assert!(live_zone(&state, &rig.primary_id).await.enabled);
    assert!(
        !state.output_power.snapshot().sleeping(),
        "a zone's power leaves global output alone"
    );

    let global = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused" }),
        state.as_ref(),
    )
    .await
    .expect("set_output_power without a zone stays global");
    assert_eq!(global, json!({ "state": "paused" }));
    assert!(state.output_power.snapshot().sleeping());

    let on = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "running", "zone": rig.custom_id }),
        state.as_ref(),
    )
    .await
    .expect("set_output_power should take a zone id");
    assert_eq!(
        on,
        json!({ "state": "running", "zone": custom, "global_state": "paused" }),
        "the zone is on, and the result says why the rig is still dark"
    );
    assert!(live_zone(&state, &rig.custom_id).await.enabled);
    assert!(
        state.output_power.snapshot().sleeping(),
        "switching a zone on does not resume global output"
    );
}

#[tokio::test]
async fn an_unknown_zone_is_refused_with_the_lighting_zones_listed() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    for (tool, params) in [
        ("set_effect", json!({ "query": "aurora", "zone": "attic" })),
        ("set_color", json!({ "color": "coral", "zone": "attic" })),
        (
            "set_brightness",
            json!({ "brightness": 10, "zone": "attic" }),
        ),
        (
            "set_output_power",
            json!({ "state": "paused", "zone": "attic" }),
        ),
        ("add_layer", json!({ "effect": "aurora", "zone": "attic" })),
        ("clear_zone", json!({ "zone": "attic" })),
    ] {
        let error = execute_tool_with_state(tool, &params, state.as_ref())
            .await
            .expect_err(&format!("{tool} should refuse an unknown zone"));
        assert_eq!(error.error_code(), -32602, "{tool}");
        let details = error.details().expect("selector details");
        assert_eq!(details["kind"], "no_match", "{tool}");
        assert_eq!(details["parameter"], "zone", "{tool}");
        let mut names = details["candidates"]
            .as_array()
            .expect("the candidates")
            .iter()
            .map(|candidate| candidate["name"].as_str().expect("a named zone").to_owned())
            .collect::<Vec<_>>();
        names.sort();
        let mut expected = vec!["Custom".to_owned(), rig.primary_name.clone()];
        expected.sort();
        assert_eq!(
            names, expected,
            "{tool} lists the lighting zones, no screens"
        );
    }

    assert!(
        (live_zone(&state, &rig.custom_id).await.brightness - 1.0).abs() < f32::EPSILON,
        "a refused call changes nothing"
    );
}

#[tokio::test]
async fn a_screens_display_zone_is_refused_by_name_and_by_id() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let lcd_name = rig.screen_name.to_uppercase();

    for zone in [lcd_name.as_str(), rig.screen_id.as_str()] {
        for (tool, params) in [
            ("set_effect", json!({ "query": "aurora", "zone": zone })),
            ("set_color", json!({ "color": "coral", "zone": zone })),
            ("set_brightness", json!({ "brightness": 10, "zone": zone })),
            (
                "set_output_power",
                json!({ "state": "paused", "zone": zone }),
            ),
            ("add_layer", json!({ "effect": "aurora", "zone": zone })),
            ("clear_zone", json!({ "zone": zone })),
            ("adjust_controls", json!({ "zone": zone, "layer": "any" })),
        ] {
            let error = execute_tool_with_state(tool, &params, state.as_ref())
                .await
                .expect_err(&format!("{tool} should refuse the display zone {zone}"));
            assert_eq!(error.error_code(), -32602, "{tool}");
            assert_eq!(
                error.details().expect("details")["parameter"],
                "zone",
                "{tool}"
            );
            assert!(
                format!("{error}").contains("display zone"),
                "{tool} says why: {error}"
            );
        }
    }
}

#[tokio::test]
async fn status_and_the_zones_resource_list_the_lighting_zones() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 40, "zone": "custom" }),
        state.as_ref(),
    )
    .await
    .expect("zone brightness should apply");
    execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused", "zone": "custom" }),
        state.as_ref(),
    )
    .await
    .expect("zone power should apply");

    let status = execute_tool_with_state("get_status", &json!({}), state.as_ref())
        .await
        .expect("get_status should succeed");
    let resource = read_resource_with_state("hypercolor://zones", &state)
        .await
        .expect("the zones resource should exist");
    assert_eq!(resource["zones"], status["zones"]);
    assert_eq!(resource["total"], 2);

    let zones = status["zones"].as_array().expect("status lists zones");
    assert_eq!(
        zones
            .iter()
            .map(|zone| zone["id"].as_str().expect("an id"))
            .collect::<Vec<_>>(),
        [rig.primary_id.as_str(), rig.custom_id.as_str()],
        "lighting zones in scene order, the screen left out"
    );
    let owner = json!({
        "id": SceneId::DEFAULT,
        "name": "Default",
        "mutation_mode": "live"
    });
    assert_eq!(
        zones[0],
        json!({
            "id": rig.primary_id,
            "name": rig.primary_name,
            "role": "primary",
            "enabled": true,
            "brightness": 100,
            "effect": zones[0]["effect"].clone(),
            "member_count": 1,
            "scene": owner
        })
    );
    assert_eq!(zones[0]["effect"]["name"], "Current");
    assert_eq!(
        zones[1],
        json!({
            "id": rig.custom_id,
            "name": "Custom",
            "role": "custom",
            "enabled": false,
            "brightness": 40,
            "effect": null,
            "member_count": 1,
            "scene": owner
        })
    );

    let state_resource = read_resource_with_state("hypercolor://state", &state)
        .await
        .expect("the state resource should exist");
    assert_eq!(state_resource["zones"], status["zones"]);
}

/// Add a custom lighting zone named exactly `name` to the live scene.
async fn add_zone(state: &AppState, name: &str) -> String {
    let mut mutation = state.scene_manager.begin_mutation().await;
    let id = mutation
        .create_zone(SceneId::DEFAULT, name.to_owned(), None, (320, 200))
        .expect("the zone should be created");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("the zone should commit");
    id.to_string()
}

#[tokio::test]
async fn a_part_of_a_zone_name_is_refused_by_the_zone_verbs_and_changes_nothing() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    for (tool, params) in [
        ("set_effect", json!({ "query": "aurora", "zone": "cust" })),
        ("set_color", json!({ "color": "coral", "zone": "cust" })),
        (
            "set_brightness",
            json!({ "brightness": 10, "zone": "cust" }),
        ),
        (
            "set_output_power",
            json!({ "state": "paused", "zone": "cust" }),
        ),
    ] {
        let error = execute_tool_with_state(tool, &params, state.as_ref())
            .await
            .expect_err(&format!("{tool} must not act on a part of a name"));
        assert_eq!(
            format!("{error}"),
            format!(
                "invalid parameter 'zone': no zone matches 'cust' (did you mean 'Custom'?); zones: {}, Custom",
                rig.primary_name
            ),
            "{tool}"
        );
        let details = error.details().expect("selector details");
        assert_eq!(details["kind"], "no_match", "{tool}");
        assert_eq!(details["suggestion"], "Custom", "{tool}");
        assert_eq!(
            details["candidates"],
            json!([
                { "id": rig.primary_id, "name": rig.primary_name },
                { "id": rig.custom_id, "name": "Custom" }
            ]),
            "{tool} lists the lighting zones in scene order"
        );
    }

    let custom = live_zone(&state, &rig.custom_id).await;
    assert!(custom.enabled);
    assert!((custom.brightness - 1.0).abs() < f32::EPSILON);
    assert!(custom.layers.is_empty());
    assert_eq!(
        zone_effect_name(&state, &rig.primary_id).await.as_deref(),
        Some("Current")
    );
}

#[tokio::test]
async fn the_older_zone_tools_still_take_a_part_of_a_name() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    let layered = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "cust" }),
        state.as_ref(),
    )
    .await
    .expect("add_layer still takes a unique part of a name");
    assert_eq!(layered["id"], rig.custom_id.as_str());
    let layer = layered["layers"][0]["id"]
        .as_str()
        .expect("the new layer id")
        .to_owned();

    let adjusted = execute_tool_with_state(
        "adjust_controls",
        &json!({
            "zone": "cust",
            "layer": layer,
            "values": { "speed": { "kind": "float", "value": 2.5 } }
        }),
        state.as_ref(),
    )
    .await
    .expect("adjust_controls still takes a unique part of a name");
    assert_eq!(adjusted["zone"]["id"], rig.custom_id.as_str());

    let cleared = execute_tool_with_state("clear_zone", &json!({ "zone": "cust" }), state.as_ref())
        .await
        .expect("clear_zone still takes a unique part of a name");
    let custom = cleared["zones"]
        .as_array()
        .and_then(|zones| {
            zones
                .iter()
                .find(|zone| zone["id"] == rig.custom_id.as_str())
        })
        .expect("the cleared scene holds the zone");
    assert_eq!(custom["layers"], json!([]));
}

#[tokio::test]
async fn an_exact_name_wins_and_a_shared_part_is_ambiguous_or_unknown() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let custom_two = add_zone(&state, "Custom Two").await;

    let exact = execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 30, "zone": "custom" }),
        state.as_ref(),
    )
    .await
    .expect("the exact name wins over a longer one");
    assert_eq!(exact["zone"]["id"], rig.custom_id.as_str());

    let ambiguous = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "cust" }),
        state.as_ref(),
    )
    .await
    .expect_err("a part of two names selects neither");
    assert_eq!(
        format!("{ambiguous}"),
        "invalid parameter 'zone': zone 'cust' is ambiguous: Custom, Custom Two"
    );
    assert_eq!(ambiguous.details().expect("details")["kind"], "ambiguous");

    let unknown = execute_tool_with_state(
        "set_output_power",
        &json!({ "state": "paused", "zone": "cust" }),
        state.as_ref(),
    )
    .await
    .expect_err("an exact-only zone verb refuses a shared part");
    let details = unknown.details().expect("details");
    assert_eq!(details["kind"], "no_match");
    assert!(
        details.get("suggestion").is_none(),
        "two zones share the part"
    );
    assert_eq!(
        format!("{unknown}"),
        format!(
            "invalid parameter 'zone': no zone matches 'cust'; zones: {}, Custom, Custom Two",
            rig.primary_name
        )
    );
    assert!(live_zone(&state, &custom_two).await.enabled);
}

#[tokio::test]
async fn a_stored_zone_name_with_stray_spaces_matches_exactly() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    seed_zone_rig(&state).await;
    let desk = add_zone(&state, "Desk ").await;
    add_zone(&state, "Desk Shelf").await;

    let dimmed = execute_tool_with_state(
        "set_brightness",
        &json!({ "brightness": 20, "zone": "Desk" }),
        state.as_ref(),
    )
    .await
    .expect("'Desk ' is the zone named Desk");
    assert_eq!(dimmed["zone"]["id"], desk.as_str());

    let layered = execute_tool_with_state(
        "add_layer",
        &json!({ "effect": "aurora", "zone": "desk" }),
        state.as_ref(),
    )
    .await
    .expect("the selector mode matches the trimmed name before parts of names");
    assert_eq!(layered["id"], desk.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_zone_brightness_calls_report_serialized_predecessors() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    let call = |brightness: u64| {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            execute_tool_with_state(
                "set_brightness",
                &json!({ "brightness": brightness, "zone": "Custom" }),
                state.as_ref(),
            )
            .await
        })
    };
    let (first, second) = (call(25), call(75));
    let outcomes = [
        first.await.expect("first call should join"),
        second.await.expect("second call should join"),
    ];

    let mut transitions = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(result) => transitions.push((
                result["previous_brightness"].as_u64().expect("numeric"),
                result["brightness"].as_u64().expect("numeric"),
            )),
            // A write that lost the race to commit is refused, as REST
            // refuses it, rather than reporting a predecessor it never saw.
            Err(error) => assert_eq!(error.error_code(), -32000, "{error}"),
        }
    }
    match transitions.as_slice() {
        [(100, _)] => {}
        [_, _] => assert!(
            transitions.contains(&(100, 25)) && transitions.contains(&(25, 75))
                || transitions.contains(&(100, 75)) && transitions.contains(&(75, 25)),
            "{transitions:?}"
        ),
        other => panic!("one call at least lands, from full brightness: {other:?}"),
    }
    let last = transitions
        .iter()
        .map(|(_, to)| *to)
        .find(|to| transitions.iter().all(|(from, _)| from != to))
        .expect("the chain has an end");
    let expected = f32::from(u16::try_from(last).expect("a percentage")) / 100.0;
    assert!(
        (live_zone(&state, &rig.custom_id).await.brightness - expected).abs() < f32::EPSILON,
        "the zone holds the last write of the chain"
    );
}

#[tokio::test]
async fn a_scoped_effect_or_color_switches_on_only_its_zone() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;

    for (tool, params) in [
        ("set_effect", json!({ "query": "aurora", "zone": "Custom" })),
        ("set_color", json!({ "color": "coral", "zone": "Custom" })),
    ] {
        for off in [
            json!({ "state": "paused", "zone": "Custom" }),
            json!({ "state": "paused" }),
        ] {
            execute_tool_with_state("set_output_power", &off, state.as_ref())
                .await
                .expect("power off should apply");
        }
        assert!(!live_zone(&state, &rig.custom_id).await.enabled);
        assert!(state.output_power.snapshot().sleeping());

        let applied = execute_tool_with_state(tool, &params, state.as_ref())
            .await
            .unwrap_or_else(|error| panic!("{tool} should apply: {error}"));
        assert_eq!(applied["zone"]["enabled"], true, "{tool}");
        assert!(
            live_zone(&state, &rig.custom_id).await.enabled,
            "{tool} switches the zone on"
        );
        assert!(
            state.output_power.snapshot().sleeping(),
            "{tool} must preserve the master pause"
        );
    }
}

/// A scene made for one zone takes that zone alone, and `zones` is exact
/// like every `zone` argument: a part of a name is refused with the zone it
/// probably meant.
#[tokio::test]
async fn scenes_are_created_and_activated_for_named_zones() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let theater = hypercolor_daemon::domain::zone::create_zone(
        &state.domains.scene,
        hypercolor_daemon::domain::zone::CreateZone {
            name: "Theater".to_owned(),
            color: None,
            fallback_canvas: (640, 480),
            fence: None,
        },
    )
    .await
    .expect("the rig should take a second zone")
    .zone
    .id;
    execute_tool_with_state(
        "create_scene",
        &json!({ "name": "Movie Night", "zones": ["theater"] }),
        state.as_ref(),
    )
    .await
    .expect("a scene for one zone should be created");
    execute_tool_with_state("create_scene", &json!({ "name": "Work" }), state.as_ref())
        .await
        .expect("a scene for every zone should be created");
    let owners = async || {
        let manager = state.scene_manager.snapshot().await;
        manager
            .zone_records()
            .iter()
            .map(|zone| {
                manager
                    .zone_owner(zone.id)
                    .and_then(|owner| manager.get(&owner))
                    .map(|scene| scene.name.clone())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
    };

    execute_tool_with_state(
        "activate_scene",
        &json!({ "name": "Movie Night" }),
        state.as_ref(),
    )
    .await
    .expect("the scene should activate");
    assert_eq!(owners().await, ["Default", "Movie Night"]);

    let listed = execute_tool_with_state("list_scenes", &json!({}), state.as_ref())
        .await
        .expect("scenes should list");
    let movie = listed["scenes"]
        .as_array()
        .expect("scenes")
        .iter()
        .find(|scene| scene["name"] == "Movie Night")
        .expect("the scene is listed");
    assert_eq!(movie["covers"], json!([theater]));
    assert_eq!(movie["active_zones"], json!([theater]));

    execute_tool_with_state(
        "activate_scene",
        &json!({ "name": "Work", "zones": [theater.to_string()] }),
        state.as_ref(),
    )
    .await
    .expect("the scene should activate for one zone");
    assert_eq!(owners().await, ["Default", "Work"]);

    let refused = execute_tool_with_state(
        "activate_scene",
        &json!({ "name": "Work", "zones": ["Main", "theat"] }),
        state.as_ref(),
    )
    .await
    .expect_err("a part of a name is no zone");
    let details = refused.details().expect("details");
    assert_eq!(details["parameter"], "zones");
    assert_eq!(details["suggestion"], "Theater");
    assert_eq!(owners().await, ["Default", "Work"], "and nothing changed");

    // Default takes saved scenes off one zone, however many are on, and then
    // off the rest.
    for name in ["Movie Night", "Work"] {
        execute_tool_with_state("activate_scene", &json!({ "name": name }), state.as_ref())
            .await
            .expect("the scene should activate");
    }
    assert_eq!(owners().await, ["Work", "Work"]);
    for (arguments, left) in [
        (
            json!({ "name": "Default", "zones": ["Theater"] }),
            ["Work", "Default"],
        ),
        (json!({ "name": "Default" }), ["Default", "Default"]),
    ] {
        execute_tool_with_state("activate_scene", &arguments, state.as_ref())
            .await
            .expect("the Default scene should activate");
        assert_eq!(owners().await, left);
    }
}

#[tokio::test]
async fn inspect_zone_previews_layer_targets_and_limits_delivery_to_selected_members() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (base, keyboard) = seed_scope_rig(&state).await;
    let document = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("rig should read");
    let zone = &document.zones[0];
    let preview = execute_tool_with_state(
        "inspect_zone",
        &json!({"zone":zone.id,"outputs":["Desk Keyboard", KEYS]}),
        &state,
    )
    .await
    .expect("the same device and output selectors as add_layer");
    assert_eq!(preview["revision"], document.revision);
    assert_eq!(preview["run_epoch"], document.run_epoch);
    assert_eq!(
        preview["zone"]["layers"][0]["source"]["effect_id"],
        base.id.to_string()
    );
    assert_eq!(preview["zone"]["members"], json!(zone.members));
    assert_eq!(preview["selected_outputs"], json!([KEYS, LOGO]));
    assert_eq!(preview["unobserved_outputs"], json!([KEYS, LOGO]));
    assert_eq!(preview["delivery"], json!([]));
    assert!(preview["sampled_at_ms"].is_null());

    let layout_id = &zone
        .members
        .iter()
        .find(|member| member.id.0 == KEYS)
        .expect("keyboard keys")
        .device_id;
    state.device_metrics.store(Arc::new(
        serde_json::from_value(json!({
            "taken_at_ms": 456,
            "items": [{
                "id": keyboard, "backend_id": "usb", "mapped_layout_ids": [layout_id],
                "uses_frame_sink": true, "worker_finished": false, "queue_generation": 7,
                "fps_sent": 3, "fps_queued": 4, "fps_actual": 3, "fps_target": 60,
                "payload_bps_estimate": 100, "avg_latency_ms": 1, "avg_queue_wait_ms": 0,
                "avg_write_ms": 1, "frames_received": 4, "frames_sent": 3,
                "frames_suppressed": 0, "frames_dropped": 0, "errors_total": 1,
                "write_failure_warnings_total": 1, "last_sequence": 4, "transport_completed": 3,
                "transport_failed": 1, "last_error": "device offline", "last_sent_ago_ms": 220
            }]
        }))
        .expect("device output sample"),
    ));
    let report = execute_tool_with_state(
        "inspect_zone",
        &json!({"zone":zone.name,"outputs":[LOGO,STRIP]}),
        &state,
    )
    .await
    .expect("inspect two outputs");
    assert_eq!(report["sampled_at_ms"], 456);
    assert_eq!(report["unobserved_outputs"], json!([STRIP]));
    assert_eq!(
        report["delivery"],
        json!([{
            "device_id": keyboard, "backend_id":"usb", "outputs":[LOGO],
            "queue_generation":7, "worker_finished":false,
            "transport_completed":3, "transport_failed":1, "transport_declined":0,
            "last_sent_ago_ms":220, "last_error":"device offline"
        }])
    );
    for params in [
        json!({}),
        json!({"zone":zone.id,"outputs":[]}),
        json!({"zone":zone.id,"outputs":["no such lamp"]}),
    ] {
        execute_tool_with_state("inspect_zone", &params, &state)
            .await
            .expect_err("invalid target");
    }
    let after = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("rig should read");
    assert_eq!(after, document);
}

#[tokio::test]
async fn zone_content_power_and_level_commit_in_one_revision() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    execute_tool_with_state("set_output_power", &json!({"state":"paused"}), &state)
        .await
        .expect("pause global output");
    let inspect = async || {
        execute_tool_with_state("inspect_zone", &json!({"zone":rig.custom_id}), &state)
            .await
            .expect("the zone should read")
    };
    let before = inspect().await;
    for (tool, args) in [
        (
            "set_effect",
            json!({"query":"Aurora","zone":"Custom","brightness":101}),
        ),
        (
            "set_color",
            json!({"color":"red","zone":"Custom","zone_brightness":-1}),
        ),
    ] {
        execute_tool_with_state(tool, &args, &state)
            .await
            .expect_err("invalid level");
    }
    assert_eq!(inspect().await, before);
    for (tool, mut args, expected) in [
        (
            "set_effect",
            json!({"query":"Aurora","zone":"Custom","brightness":25,"enabled":false}),
            0.25,
        ),
        (
            "set_color",
            json!({"color":"red","zone":"Custom","zone_brightness":50,"brightness":75,"enabled":true}),
            0.5,
        ),
    ] {
        let revision = inspect().await["revision"].as_u64().expect("revision");
        args["include"] = json!(["members", "layout"]);
        let applied = execute_tool_with_state(tool, &args, &state)
            .await
            .expect("atomic apply");
        let current = inspect().await;
        assert_eq!(current["revision"], revision + 1);
        assert_eq!(applied["revision"], current["revision"]);
        assert_eq!(applied["run_epoch"], current["run_epoch"]);
        assert_eq!(applied["zone"], current["zone"]);
        assert_eq!(applied["zone"]["brightness"], expected);
        assert_eq!(applied["zone"]["enabled"], args["enabled"]);
        assert_eq!(applied["global_state"], "paused");
        assert_eq!(current["global_output"]["power"], "paused");
    }
}

#[tokio::test]
async fn compose_scene_accepts_whole_number_zone_brightness_without_rounding_fractions() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let recipe = |brightness: Value| {
        json!({
            "name": "Reading",
            "zones": [{"zone": rig.custom_id, "brightness": brightness}]
        })
    };
    for value in [json!(25), json!(25.0)] {
        let plan = execute_tool_with_state("compose_scene", &recipe(value), &state)
            .await
            .expect("whole percentages are valid JSON Schema integers");
        assert_eq!(plan["zones"][0]["brightness"], 25);
    }
    let error = execute_tool_with_state("compose_scene", &recipe(json!(25.5)), &state)
        .await
        .expect_err("fractional percentages must fail schema validation");
    assert!(
        matches!(error, ToolError::InvalidParam { param, .. } if param == "zones.0.brightness")
    );
}

#[tokio::test]
async fn snapshot_and_named_deactivation_preserve_newer_scenes() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    execute_tool_with_state(
        "set_effect",
        &json!({"zone":"Custom","query":"Aurora"}),
        &state,
    )
    .await
    .expect("light the second zone");
    let saved = execute_tool_with_state(
        "snapshot_scene",
        &json!({"name":"Reading","zones":["Custom"],"description":"Desk lamp"}),
        &state,
    )
    .await
    .expect("snapshot one zone");
    assert_eq!(saved["covers"], json!([rig.custom_id]));
    assert_eq!(saved["active_zones"], json!([]));
    assert_eq!(saved["mutation_mode"], "snapshot");
    assert_eq!(saved["description"], "Desk lamp");
    execute_tool_with_state(
        "create_scene",
        &json!({"name":"Newer","zones":["Custom"]}),
        &state,
    )
    .await
    .expect("create second scene");
    for name in ["Reading", "Newer"] {
        execute_tool_with_state("activate_scene", &json!({"name":name}), &state)
            .await
            .expect("stack scenes");
    }
    for args in [
        json!({}),
        json!({"name":"Read"}),
        json!({"name":"Newer","zones":["cust"]}),
        json!({"name":"Reading","zones":[]}),
        json!({"name":"Default"}),
    ] {
        execute_tool_with_state("deactivate_scene", &args, &state)
            .await
            .expect_err("require an exact target");
    }
    for name in [saved["id"].clone(), json!("Reading")] {
        let result = execute_tool_with_state(
            "deactivate_scene",
            &json!({"name":name,"zones":[rig.custom_id]}),
            &state,
        )
        .await
        .expect("take off only Reading, even when repeated");
        assert!(
            result["zones"]
                .as_array()
                .expect("zones")
                .iter()
                .any(|zone| zone["id"] == rig.custom_id && zone["scene"]["name"] == "Newer")
        );
    }
    execute_tool_with_state("deactivate_scene", &json!({"name":"newer"}), &state)
        .await
        .expect("remove the top scene");
    assert_eq!(
        zone_effect_name(&state, &rig.custom_id).await.as_deref(),
        Some("Aurora")
    );
    assert_eq!(
        zone_effect_name(&state, &rig.primary_id).await.as_deref(),
        Some("Current")
    );
    let current = execute_tool_with_state("inspect_zone", &json!({"zone":"Custom"}), &state)
        .await
        .expect("read previous owner");
    assert_eq!(current["zone"]["scene"]["name"], "Default");
}

struct LampSession;

impl hypercolor_driver_support::DeviceSession for LampSession {
    type Facts = ();

    fn submit(
        &mut self,
        frame: hypercolor_driver_api::Frame,
    ) -> impl Future<Output = hypercolor_driver_api::Submission> {
        let (_, attempt) = frame.into_parts();
        std::future::ready(attempt.start().written().into())
    }
}

#[derive(Default)]
struct LampBackend {
    sessions: hypercolor_driver_support::SessionTable<LampSession>,
    fail_close: std::sync::atomic::AtomicBool,
    delay_open: std::sync::atomic::AtomicBool,
    allow_open: Arc<tokio::sync::Notify>,
    trace: std::sync::Mutex<Vec<&'static str>>,
    pause_refresh: std::sync::atomic::AtomicBool,
    refreshing: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl hypercolor_driver_api::DeviceBackend for LampBackend {
    fn info(&self) -> hypercolor_driver_api::BackendInfo {
        hypercolor_driver_api::BackendInfo {
            id: "mock".into(),
            name: "Lamp".into(),
            description: "Lamp fixture".into(),
        }
    }

    fn adopt_device(
        &self,
        _: &hypercolor_driver_api::DiscoveredDevice,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connected_device_info(
        &self,
        _: &DeviceId,
    ) -> Result<Option<DeviceInfo>, hypercolor_types::device::DeviceError> {
        if self
            .pause_refresh
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.refreshing.notify_one();
            self.resume.notified().await;
        }
        Ok(None)
    }

    fn supports_temporary_direct_control(&self, _: &DeviceInfo) -> bool {
        true
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), hypercolor_types::device::DeviceError> {
        self.trace.lock().expect("trace").push("connect");
        let device = *id;
        let delayed = self
            .delay_open
            .swap(false, std::sync::atomic::Ordering::AcqRel);
        let allow_open = Arc::clone(&self.allow_open);
        self.sessions
            .open(id, move || async move {
                if delayed {
                    allow_open.notified().await;
                }
                Ok(hypercolor_driver_support::Session::new(
                    device,
                    (),
                    LampSession,
                ))
            })
            .await
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), hypercolor_types::device::DeviceError> {
        if self
            .fail_close
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(hypercolor_types::device::DeviceError::write(
                *id,
                "close rejected",
            ));
        }
        self.sessions.close(id).await?;
        self.trace.lock().expect("trace").push("disconnect");
        Ok(())
    }

    async fn retire(&self) -> Result<(), hypercolor_types::device::DeviceError> {
        self.sessions.retire().await
    }

    async fn write_colors(
        &self,
        _: &DeviceId,
        _: &[[u8; 3]],
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }
}

async fn seed_handoff_rig(
    state: &Arc<AppState>,
    segments: &[&str],
) -> (Arc<LampBackend>, DeviceId, Output) {
    let base = insert_test_effect(state, "Current").await;
    let lamp = Arc::new(LampBackend::default());
    state
        .backend_manager
        .lock()
        .await
        .register_backend(lamp.clone());
    let id = DeviceId::new();
    let info = DeviceInfo {
        id,
        name: "Reading light".into(),
        vendor: "Mock".into(),
        family: DeviceFamily::named("mock"),
        model: None,
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::native("mock", "mock", ConnectionType::Network),
        segments: segments
            .iter()
            .map(|name| SegmentInfo {
                name: (*name).into(),
                led_count: 1,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            })
            .collect(),
        firmware_version: None,
        capabilities: DeviceCapabilities::default(),
    };
    state.device_registry.add(info.clone()).await;
    let fingerprint = state.device_registry.fingerprint_for_id(&id).await;
    let canonical = DeviceLifecycleManager::canonical_layout_device_id(&info, fingerprint.as_ref());
    let mut light = scope_output("lamp", "Reading light", &canonical);
    light.zone_name = Some(segments[0].into());
    let (_, usb) = insert_test_led_device(state, "Keyboard").await;
    let layout = test_layout(
        "desk",
        vec![light.clone(), scope_output("keyboard", "Keyboard", &usb)],
    );
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&layout);
    mutation
        .upsert_primary_zone(
            &base,
            HashMap::new(),
            None,
            layout,
            ChangeTrigger::System,
            None,
        )
        .expect("seed room");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("commit room");
    (lamp, id, light)
}

async fn set_control(state: &AppState, owner: &str) -> Value {
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let zone = doc
        .zones
        .iter()
        .find(|z| z.role == hypercolor_types::scene::ZoneRole::Primary)
        .expect("primary");
    execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":zone.id, "owner":owner}),
        state,
    )
    .await
    .expect("handoff")
}

#[tokio::test]
async fn set_zone_control_releases_and_reclaims_only_network_sessions() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    let release = set_control(&state, "vendor").await;
    assert_eq!(release["released_devices"], json!([id]));
    assert_eq!(release["changed_devices"], json!([id]));
    assert_eq!(
        set_control(&state, "vendor").await["changed_devices"],
        json!([])
    );
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([id])
    );
    assert_eq!(*lamp.trace.lock().expect("trace"), ["connect"]);
    let released = set_control(&state, "vendor").await;
    assert_eq!(released["released_devices"], json!([id]));
    assert_eq!(
        *lamp.trace.lock().expect("trace"),
        ["connect", "disconnect"]
    );
    let inspected = execute_tool_with_state(
        "inspect_zone",
        &json!({"zone":release["zone"]["id"]}),
        &state,
    )
    .await
    .expect("inspect");
    assert_eq!(inspected["released_devices"], json!([id]));
    assert!(
        state
            .device_registry
            .get(&id)
            .await
            .expect("lamp")
            .user_settings
            .enabled
    );
    let claimed = set_control(&state, "hypercolor").await;
    assert_eq!(claimed["released_devices"], json!([]));
    assert_eq!(
        *lamp.trace.lock().expect("trace"),
        ["connect", "disconnect", "connect"]
    );
    state
        .device_registry
        .update_user_settings(&id, None, Some(false), None, None)
        .await
        .expect("disable");
    assert_eq!(
        set_control(&state, "vendor").await["changed_devices"],
        json!([])
    );
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([])
    );
}

#[tokio::test]
async fn set_zone_control_rejects_partial_and_shared_controllers() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, _, mut output) = seed_handoff_rig(&state, &["Main", "Other"]).await;
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let zone = doc.zones[0].id;
    let release = json!({"zone":zone,"owner":"vendor"});
    assert_schema_refusal_preserves_state(
        &state,
        "set_zone_control",
        json!({"zone":zone,"owner":"auto"}),
        "owner",
    )
    .await;
    execute_tool_with_state("set_zone_control", &release, &state)
        .await
        .expect_err("partial controller");
    output.id = "other".into();
    output.zone_name = Some("Other".into());
    let mut mutation = state.scene_manager.begin_mutation().await;
    let custom = mutation
        .create_zone(SceneId::DEFAULT, "Other".into(), None, (320, 200))
        .expect("other zone");
    mutation
        .assign_output(SceneId::DEFAULT, custom, output, OutputPlacement::AutoGrid)
        .expect("assign");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("commit");
    execute_tool_with_state("set_zone_control", &release, &state)
        .await
        .expect_err("shared controller");
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([])
    );
    assert!(lamp.trace.lock().expect("trace").is_empty());
}

#[tokio::test]
async fn set_zone_control_tracks_moved_controllers_and_reclaims_while_offline() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, output) = seed_handoff_rig(&state, &["Main"]).await;
    set_control(&state, "vendor").await;
    let mut mutation = state.scene_manager.begin_mutation().await;
    let custom = mutation
        .create_zone(SceneId::DEFAULT, "Other".into(), None, (320, 200))
        .expect("other zone");
    mutation
        .assign_output(SceneId::DEFAULT, custom, output, OutputPlacement::AutoGrid)
        .expect("move");
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("commit");
    let moved = execute_tool_with_state("inspect_zone", &json!({"zone":"Other"}), &state)
        .await
        .expect("inspect");
    assert_eq!(moved["released_devices"], json!([id]));
    state.device_registry.remove(&id).await.expect("offline");
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([id])
    );
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([])
    );
    assert!(lamp.trace.lock().expect("trace").is_empty());
}

#[tokio::test]
async fn set_zone_control_preserves_disabled_and_busy_controllers() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let direct = state
        .backend_manager
        .lock()
        .await
        .begin_direct_control("mock", id);
    execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":doc.zones[0].id,"owner":"vendor"}),
        &state,
    )
    .await
    .expect_err("busy device");
    drop(direct);
    assert_eq!(
        set_control(&state, "vendor").await["changed_devices"],
        json!([id])
    );
    state
        .device_registry
        .update_user_settings(&id, None, Some(false), None, None)
        .await
        .expect("disable while released");
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([id])
    );
    assert!(lamp.trace.lock().expect("trace").is_empty());
    assert!(
        !state
            .device_registry
            .get(&id)
            .await
            .expect("lamp")
            .user_settings
            .enabled
    );
}

#[tokio::test]
async fn set_zone_control_cannot_release_between_pairing_open_and_publication() {
    use hypercolor_daemon::discovery::activate_pairable_device;
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    lamp.pause_refresh
        .store(true, std::sync::atomic::Ordering::Release);
    let runtime = state.driver_host().discovery_runtime();
    let pairing = tokio::spawn(async move { activate_pairable_device(&runtime, id, "mock").await });
    tokio::time::timeout(Duration::from_secs(5), lamp.refreshing.notified())
        .await
        .expect("backend opened, lifecycle still known");
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let error = execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":doc.zones[0].id,"owner":"vendor"}),
        &state,
    )
    .await
    .expect_err("pair in progress");
    assert!(error.to_string().contains("connecting"), "{error}");
    lamp.resume.notify_one();
    assert!(pairing.await.expect("join").expect("paired"));
    assert_eq!(
        set_control(&state, "vendor").await["changed_devices"],
        json!([id])
    );
    let runtime = state.driver_host().discovery_runtime();
    assert!(
        !activate_pairable_device(&runtime, id, "mock")
            .await
            .expect("released")
    );
    #[cfg(feature = "persistence-test-hooks")]
    state
        .domains
        .layout
        .test_workflows()
        .sync_connectivity(runtime, Some(std::collections::HashSet::from([id])))
        .await;
    assert_eq!(
        *lamp.trace.lock().expect("trace"),
        ["connect", "disconnect"]
    );
}

#[tokio::test]
async fn set_zone_control_retries_failed_cleanup_before_announcing_release() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    let runtime = state.driver_host().discovery_runtime();
    assert!(
        hypercolor_daemon::discovery::activate_pairable_device(&runtime, id, "mock")
            .await
            .expect("pair")
    );
    let mut events = state.event_bus.subscribe_all();
    let mut disconnected = || {
        let mut count = 0;
        while let Ok(event) = events.try_recv() {
            if let HypercolorEvent::DeviceDisconnected { device_id, .. } = event.event
                && device_id == id.to_string()
            {
                count += 1;
            }
        }
        count
    };
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let zone = doc.zones[0].id;
    lamp.fail_close
        .store(true, std::sync::atomic::Ordering::Release);
    let error = execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":zone,"owner":"vendor"}),
        &state,
    )
    .await
    .expect_err("failed cleanup");
    assert!(error.to_string().contains(&id.to_string()), "{error}");
    let status = execute_tool_with_state("inspect_zone", &json!({"zone":zone}), &state)
        .await
        .expect("inspect pending");
    assert_eq!(status["pending_devices"], json!([id]));
    assert_eq!(status["released_devices"], json!([]));
    assert_eq!(disconnected(), 0);
    assert!(
        !hypercolor_daemon::discovery::activate_pairable_device(&runtime, id, "mock")
            .await
            .expect("blocked")
    );
    assert_eq!(
        set_control(&state, "vendor").await["released_devices"],
        json!([id])
    );
    assert_eq!(disconnected(), 1);
    assert_eq!(
        set_control(&state, "vendor").await["changed_devices"],
        json!([])
    );
    assert_eq!(disconnected(), 0);
    assert_eq!(
        *lamp.trace.lock().expect("trace"),
        ["connect", "disconnect"]
    );
}

#[tokio::test(start_paused = true)]
async fn set_zone_control_waits_for_the_driver_after_identify_times_out() {
    use tower::ServiceExt;

    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let zone = doc.zones[0].id;
    lamp.delay_open
        .store(true, std::sync::atomic::Ordering::Release);
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/v1/devices/{id}/identify"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(r#"{"duration_ms":1}"#))
        .expect("identify request");
    let response = api::build_router(Arc::clone(&state), None)
        .oneshot(request)
        .await
        .expect("identify");
    assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
    assert_eq!(*lamp.trace.lock().expect("trace"), ["connect"]);
    // The HTTP caller timed out but the SessionTable still owns the open.
    let error = execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":zone,"owner":"vendor"}),
        &state,
    )
    .await
    .expect_err("open still running");
    assert!(error.to_string().contains("pending"), "{error}");
    let status = execute_tool_with_state("inspect_zone", &json!({"zone":zone}), &state)
        .await
        .expect("inspect");
    assert_eq!(status["pending_devices"], json!([id]));
    assert_eq!(status["released_devices"], json!([]));
    lamp.allow_open.notify_one();
    assert_eq!(
        set_control(&state, "vendor").await["released_devices"],
        json!([id])
    );
    assert!(!lamp.sessions.is_open(&id));
    let status = execute_tool_with_state("inspect_zone", &json!({"zone":zone}), &state)
        .await
        .expect("inspect");
    assert_eq!(status["pending_devices"], json!([]));
}

#[tokio::test]
async fn set_zone_control_can_reclaim_after_cleanup_failed() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let (lamp, id, _) = seed_handoff_rig(&state, &["Main"]).await;
    let runtime = state.driver_host().discovery_runtime();
    assert!(
        hypercolor_daemon::discovery::activate_pairable_device(&runtime, id, "mock")
            .await
            .expect("pair")
    );
    let doc = hypercolor_daemon::domain::scene_tree::read_document(&state.domains.scene_tree)
        .await
        .expect("zone");
    let zone = doc.zones[0].id;
    lamp.fail_close
        .store(true, std::sync::atomic::Ordering::Release);
    execute_tool_with_state(
        "set_zone_control",
        &json!({"zone":zone,"owner":"vendor"}),
        &state,
    )
    .await
    .expect_err("close failed");
    assert_eq!(
        state.device_registry.get(&id).await.expect("lamp").state,
        hypercolor_types::device::DeviceState::Known
    );
    assert_eq!(
        set_control(&state, "hypercolor").await["changed_devices"],
        json!([id])
    );
    assert!(
        state
            .device_registry
            .get(&id)
            .await
            .expect("lamp")
            .state
            .is_renderable()
    );
    let status = execute_tool_with_state("inspect_zone", &json!({"zone":zone}), &state)
        .await
        .expect("inspect");
    assert_eq!(status["pending_devices"], json!([]));
    assert_eq!(status["released_devices"], json!([]));
}

#[path = "mcp/livecoding.rs"]
mod livecoding;
