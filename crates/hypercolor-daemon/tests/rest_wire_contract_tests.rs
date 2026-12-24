//! REST wire matrix: the pinned shapes.
//!
//! Every assertion here describes what the daemon emits. Under Spec 76 §0's
//! lockstep doctrine these pins are intentionality fences, not freezes: a
//! deliberate shape change updates the pin, every in-repo client, and this
//! file in the same PR, while an unintended byte shift still fails CI. A
//! failure here that nobody meant is a wire regression.
//!
//! The human-readable companion is `tests/fixtures/rest_v1/MATRIX.md`; the two
//! are edited together.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use axum::body::Body;
use http::{Request, StatusCode};
use hypercolor_core::effect::EffectEntry;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::AppState;
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource, EffectState,
};
use hypercolor_types::event::ChangeTrigger;
use hypercolor_types::scene::ZoneId;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

// ── Harness ──────────────────────────────────────────────────────────────

fn isolated_state() -> (Arc<AppState>, tempfile::TempDir) {
    let tempdir = tempfile::tempdir().expect("tempdir should be created");
    let data_dir = tempdir.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("temp data dir should be created");
    (Arc::new(AppState::new_with_data_dir(data_dir)), tempdir)
}

fn test_app(state: &Arc<AppState>) -> axum::Router {
    api::build_router(Arc::clone(state), None)
}

async fn send(app: &axum::Router, request: Request<Body>) -> axum::response::Response {
    app.clone()
        .oneshot(request)
        .await
        .expect("request should be served")
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body should read");
    serde_json::from_slice(&bytes).expect("response body should be JSON")
}

fn empty_request(method: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request should build")
}

fn get(uri: &str) -> Request<Body> {
    empty_request("GET", uri)
}

fn json_request(method: &str, uri: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request should build")
}

/// Serve the router over a real loopback socket.
///
/// `tower::oneshot` cannot reach any code behind the `WebSocketUpgrade`
/// extractor: without a live hyper connection the extractor rejects with 426
/// before the handler body runs, so an upgrade-path contract needs real I/O.
async fn spawn_server(state: &Arc<AppState>) -> std::net::SocketAddr {
    let router = test_app(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("ephemeral port should bind");
    let addr = listener
        .local_addr()
        .expect("listener should have an address");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    addr
}

// ── Shape assertions ─────────────────────────────────────────────────────

/// Assert an object carries exactly these keys, in any order.
///
/// Key-set equality (rather than "contains") is what makes this a fence: a
/// field appearing on a v1 body is as much a break as one disappearing.
fn assert_keys(value: &Value, expected: &[&str], what: &str) {
    let object = value
        .as_object()
        .unwrap_or_else(|| panic!("{what} should be a JSON object, got {value}"));
    let mut actual: Vec<&str> = object.keys().map(String::as_str).collect();
    actual.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(actual, expected, "{what} key set changed");
}

/// The `meta` block carried by both the success and the error envelope.
///
/// `request_id` and `timestamp` vary per response, so they are pinned by
/// grammar rather than value; `api_version` is an exact literal.
fn assert_meta(meta: &Value) {
    assert_keys(
        meta,
        &["api_version", "request_id", "timestamp"],
        "v1 envelope meta",
    );
    assert_eq!(
        meta["api_version"],
        json!("1.0"),
        "meta.api_version must be the string \"1.0\""
    );

    let request_id = meta["request_id"]
        .as_str()
        .expect("meta.request_id should be a string");
    let uuid = request_id
        .strip_prefix("req_")
        .expect("meta.request_id should carry the `req_` prefix");
    Uuid::parse_str(uuid).expect("meta.request_id should suffix a UUID");

    assert_iso8601_millis(
        meta["timestamp"]
            .as_str()
            .expect("meta.timestamp should be a string"),
    );
}

/// The timestamp grammar: `YYYY-MM-DDTHH:MM:SS.mmmZ`. Always UTC,
/// always exactly three fractional digits, never an offset form.
fn assert_iso8601_millis(timestamp: &str) {
    let shaped = timestamp.len() == 24
        && timestamp
            .as_bytes()
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                10 => *byte == b'T',
                13 | 16 => *byte == b':',
                19 => *byte == b'.',
                23 => *byte == b'Z',
                _ => byte.is_ascii_digit(),
            });
    assert!(
        shaped,
        "timestamp should match YYYY-MM-DDTHH:MM:SS.mmmZ, got {timestamp}"
    );
}

/// The v1 success envelope: `{ data, meta }`.
fn assert_envelope(body: &Value) {
    assert_keys(body, &["data", "meta"], "v1 success envelope");
    assert_meta(&body["meta"]);
}

/// The canonical error envelope: `{ error: { code, message, details? }, meta }`.
///
/// `details` carries `skip_serializing_if = "Option::is_none"`, so the key is
/// **absent** — not null — on errors with no structured context. Key-set
/// equality against the expected presence is what makes this a fence: a
/// `details` block appearing where none was intended fails as loudly as one
/// disappearing.
/// A retired path may fall to the unmatched-route fallback or to a live
/// route whose resource misses, so only the not-found family is pinned.
fn assert_not_found_envelope(body: &Value) {
    let code = body["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        code.ends_with("_not_found"),
        "error.code should be a not-found code, got {code:?}"
    );
    assert_error_envelope(body, &code);
}

fn assert_error_envelope(body: &Value, code: &str) {
    assert_keys(body, &["error", "meta"], "canonical error envelope");
    assert_meta(&body["meta"]);
    let error = &body["error"];
    assert_keys(error, &["code", "message"], "canonical error body");
    assert_eq!(error["code"], json!(code), "error.code is pinned");
    assert!(
        error["message"].is_string(),
        "error.message should be a string, got {}",
        error["message"]
    );
}

fn assert_page(page: &Value, offset: usize, limit: usize, has_more: bool) {
    assert_keys(page, &["offset", "limit", "has_more"], "paging block");
    assert_eq!(page["offset"], json!(offset));
    assert_eq!(page["limit"], json!(limit));
    assert_eq!(page["has_more"], json!(has_more));
}

fn assert_complete_list(data: &Value, expected_items: usize) {
    assert_keys(data, &["items", "total"], "complete list body");
    let items = data["items"].as_array().expect("items should be an array");
    assert_eq!(items.len(), expected_items, "the list returns every row");
    assert_eq!(data["total"], json!(expected_items));
}

// ── Fixtures ─────────────────────────────────────────────────────────────

fn sample_effect(name: &str) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "test".to_owned(),
        version: "0.1.0".to_owned(),
        description: format!("{name} description"),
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
            tooltip: None,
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
    }
}

async fn register_effect(state: &Arc<AppState>, name: &str) -> EffectMetadata {
    let metadata = sample_effect(name);
    let _ = state
        .domains
        .effects
        .register(EffectEntry {
            metadata: metadata.clone(),
            source_path: format!("/tmp/{name}.html").into(),
            modified: SystemTime::now(),
            state: EffectState::Loading,
        })
        .await;
    metadata
}

// ── Envelope ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn success_envelope_matches_the_wire_contract() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/scenes")).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_envelope(&body_json(response).await);
}

#[tokio::test]
async fn health_probe_stays_outside_the_envelope() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    // `/health` is mounted on the outer router, not under `/api/v1`.
    let response = send(&app, get("/health")).await;
    assert_eq!(response.status(), StatusCode::OK);

    let json = body_json(response).await;
    assert_keys(
        &json,
        &["status", "version", "uptime_seconds", "checks"],
        "health probe body",
    );
    assert_eq!(json["status"], json!("healthy"));
    assert!(json["version"].is_string(), "health.version is a string");
    assert!(
        json["uptime_seconds"].is_u64(),
        "health.uptime_seconds is an unsigned integer"
    );
    assert_keys(
        &json["checks"],
        &["render_loop", "device_backends", "event_bus"],
        "health checks block",
    );
    assert_eq!(json["checks"]["render_loop"], json!("idle"));
    assert_eq!(json["checks"]["device_backends"], json!("ok"));
    assert_eq!(json["checks"]["event_bus"], json!("idle"));

    // There is no `/api/v1/health` alias; the probe lives at one path only.
    let nested = send(&app, get("/api/v1/health")).await;
    assert_eq!(nested.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn health_probe_reports_503_when_degraded() {
    let (state, _tmp) = isolated_state();
    state.render_loop.write().await.stop();
    let app = test_app(&state);

    let response = send(&app, get("/health")).await;

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let json = body_json(response).await;
    assert_eq!(json["status"], json!("degraded"));
    assert_eq!(json["checks"]["render_loop"], json!("degraded"));
}

// ── List semantics ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn effects_list_reports_a_complete_list() {
    let (state, _tmp) = isolated_state();
    register_effect(&state, "solid_color").await;
    register_effect(&state, "rainbow").await;
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/effects")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 2);
}

#[tokio::test]
async fn scenes_list_reports_a_complete_list() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    // The default scene is ephemeral, and the list filters ephemeral scenes
    // out before counting, so a fresh daemon reports zero rows.
    let empty = send(&app, get("/api/v1/scenes")).await;
    assert_eq!(empty.status(), StatusCode::OK);
    assert_complete_list(&body_json(empty).await["data"], 0);

    let created = send(
        &app,
        json_request("POST", "/api/v1/scenes", &json!({ "name": "Evening" })),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let response = send(&app, get("/api/v1/scenes")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 1);
}

#[tokio::test]
async fn library_favorites_list_reports_a_complete_list() {
    let (state, _tmp) = isolated_state();
    register_effect(&state, "solid_color").await;
    let app = test_app(&state);

    let added = send(
        &app,
        json_request(
            "POST",
            "/api/v1/library/favorites",
            &json!({ "effect": "solid_color" }),
        ),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK);

    let response = send(&app, get("/api/v1/library/favorites")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 1);
}

#[tokio::test]
async fn library_presets_list_reports_a_complete_list() {
    let (state, _tmp) = isolated_state();
    register_effect(&state, "solid_color").await;
    let app = test_app(&state);

    let created = send(
        &app,
        json_request(
            "POST",
            "/api/v1/library/presets",
            &json!({ "name": "Warm Sweep", "effect": "solid_color" }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let response = send(&app, get("/api/v1/library/presets")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 1);
}

#[tokio::test]
async fn library_playlists_list_reports_a_complete_list() {
    let (state, _tmp) = isolated_state();
    register_effect(&state, "solid_color").await;
    let app = test_app(&state);

    let created = send(
        &app,
        json_request(
            "POST",
            "/api/v1/library/playlists",
            &json!({
                "name": "Night Rotation",
                "items": [{
                    "target": { "type": "effect", "effect": "solid_color" },
                    "duration_ms": 2000
                }]
            }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let response = send(&app, get("/api/v1/library/playlists")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 1);
}

#[tokio::test]
async fn complete_list_endpoints_ignore_unknown_paging_query_params() {
    let (state, _tmp) = isolated_state();
    register_effect(&state, "solid_color").await;
    register_effect(&state, "rainbow").await;
    register_effect(&state, "aurora").await;
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/effects?offset=2&limit=1")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_complete_list(&json["data"], 3);
}

#[tokio::test]
async fn devices_list_pagination_stays_honest() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/devices?offset=0&limit=10")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_keys(&json["data"], &["items", "total", "page"], "paged list");
    assert_page(&json["data"]["page"], 0, 10, false);
}

// ── Deleted routes leave no compatibility surface ────────────────────────

#[tokio::test]
async fn deleted_scene_singleton_routes_leave_nothing_behind() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);
    let removed = [
        ("GET", "/api/v1/effects/active"),
        ("GET", "/api/v1/effects/active/cover"),
        ("PATCH", "/api/v1/effects/active/controls"),
        ("PUT", "/api/v1/effects/active/controls/speed/binding"),
        ("POST", "/api/v1/effects/active/reset"),
        ("POST", "/api/v1/effects/stop"),
        ("PATCH", "/api/v1/effects/effect-id/controls"),
        ("GET", "/api/v1/effects/effect-id/layout"),
        ("PUT", "/api/v1/effects/effect-id/layout"),
        ("DELETE", "/api/v1/effects/effect-id/layout"),
        ("GET", "/api/v1/scenes/active"),
        ("POST", "/api/v1/scenes/deactivate"),
        ("GET", "/api/v1/scenes/default/zones"),
        ("POST", "/api/v1/scenes/default/zones"),
        ("GET", "/api/v1/scenes/default/zones/zone-id"),
        ("PATCH", "/api/v1/scenes/default/zones/zone-id"),
        ("DELETE", "/api/v1/scenes/default/zones/zone-id"),
        ("POST", "/api/v1/scenes/default/zones/zone-id/devices"),
        (
            "DELETE",
            "/api/v1/scenes/default/zones/zone-id/devices/device-zone-id",
        ),
        ("PUT", "/api/v1/scenes/default/zones/zone-id/layout"),
        ("GET", "/api/v1/scenes/default/zones/zone-id/layers"),
        ("POST", "/api/v1/scenes/default/zones/zone-id/layers"),
        ("PATCH", "/api/v1/scenes/default/zones/zone-id/layers/order"),
        (
            "PUT",
            "/api/v1/scenes/default/zones/zone-id/layers/layer-id",
        ),
        (
            "DELETE",
            "/api/v1/scenes/default/zones/zone-id/layers/layer-id",
        ),
        (
            "PATCH",
            "/api/v1/scenes/default/zones/zone-id/layers/layer-id/controls",
        ),
        ("PATCH", "/api/v1/scenes/default/unassigned-behavior"),
        ("POST", "/api/v1/scenes/default/layers/broadcast-media"),
        ("POST", "/api/v1/library/presets/preset-id/apply"),
    ];

    for (method, path) in removed {
        let response = send(&app, empty_request(method, path)).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{method} {path} should be absent"
        );
        assert_not_found_envelope(&body_json(response).await);
    }
}

#[tokio::test]
async fn deleted_dead_resource_routes_leave_nothing_behind() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);
    let removed = [
        ("GET", "/api/v1/server"),
        ("GET", "/api/v1/status"),
        ("GET", "/api/v1/attachments/categories"),
        ("GET", "/api/v1/attachments/templates/template-id"),
        ("PUT", "/api/v1/attachments/templates/template-id"),
        ("DELETE", "/api/v1/attachments/templates/template-id"),
        ("GET", "/api/v1/attachments/vendors"),
        ("GET", "/api/v1/devices/bindings"),
        ("POST", "/api/v1/devices/rebind"),
        ("GET", "/api/v1/devices/debug/queues"),
        ("GET", "/api/v1/devices/debug/routing"),
        ("GET", "/api/v1/devices/metrics"),
        ("POST", "/api/v1/devices/device-id/zones/zone-id/identify"),
        ("POST", "/api/v1/devices/device-id/attachments/preview"),
        ("GET", "/api/v1/devices/device-id/logical-devices"),
        ("POST", "/api/v1/devices/device-id/logical-devices"),
        ("GET", "/api/v1/logical-devices"),
        ("GET", "/api/v1/logical-devices/logical-id"),
        ("PUT", "/api/v1/logical-devices/logical-id"),
        ("DELETE", "/api/v1/logical-devices/logical-id"),
        ("POST", "/api/v1/diagnose/memory"),
        ("GET", "/api/v1/effects/screenshots"),
        ("GET", "/api/v1/displays/display-id/preview.jpg"),
        ("POST", "/api/v1/capture/source/pick"),
        ("POST", "/api/v1/library/playlists/stop"),
        ("GET", "/api/v1/system/sensors/sensor-label"),
    ];

    for (method, path) in removed {
        let response = send(&app, empty_request(method, path)).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{method} {path} should be absent"
        );
        assert_not_found_envelope(&body_json(response).await);
    }
}

#[tokio::test]
async fn config_key_reads_keep_their_key_value_body() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/config/keys/daemon.port")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_keys(&json["data"], &["key", "value"], "config key read body");
    assert_eq!(json["data"]["key"], json!("daemon.port"));
}

#[tokio::test]
async fn config_key_reads_report_unknown_keys_through_the_error_envelope() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/config/keys/nope.not.a.key")).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_error_envelope(&body_json(response).await, "config_key_not_found");
}

#[tokio::test]
async fn display_collections_report_complete_lists() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    for uri in ["/api/v1/displays", "/api/v1/simulators/displays"] {
        let response = send(&app, get(uri)).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let json = body_json(response).await;
        assert_envelope(&json);
        assert_complete_list(&json["data"], 0);
    }
}

#[tokio::test]
async fn config_schema_is_served_as_a_list_of_entries() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/config/schema")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_keys(&json["data"], &["items", "total"], "config schema list");
    let entries = json["data"]["items"].as_array().expect("schema is a list");
    assert_keys(
        &entries[0],
        &[
            "pattern",
            "apply",
            "redaction",
            "has_validator",
            "protection",
        ],
        "config schema entry",
    );
}

#[tokio::test]
async fn effect_console_is_a_cursor_window_not_a_list() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/effects/console?limit=1")).await;

    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_keys(
        &json["data"],
        &["entries", "next_seq", "truncated"],
        "effect console window",
    );
    assert!(json["data"]["entries"].is_array());
}

#[tokio::test]
async fn config_key_writes_take_the_value_as_the_body() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    // Without a live `ConfigManager` this state cannot persist, and that
    // case answers 500 through the standard error envelope rather than a
    // routing failure.
    let response = send(
        &app,
        json_request("PUT", "/api/v1/config/keys/daemon.port", &json!(9420)),
    )
    .await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_error_envelope(&body_json(response).await, "internal_error");
}

#[tokio::test]
async fn config_key_deletes_reset_one_key() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(
        &app,
        empty_request("DELETE", "/api/v1/config/keys/daemon.port"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_error_envelope(&body_json(response).await, "internal_error");
}

// ── Layer scope ──────────────────────────────────────────────────────────

/// A primary zone in the default scene holding one output.
async fn seed_zone_with_one_output(state: &Arc<AppState>) -> ZoneId {
    let base = register_effect(state, "Base").await;
    let layout = SpatialLayout {
        id: "wire-layout".to_owned(),
        name: "Wire".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![Output {
            id: "out-keys".to_owned(),
            name: "Keys".to_owned(),
            device_id: "mock:keyboard".to_owned(),
            zone_name: None,
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(1.0, 1.0),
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
        }],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&layout);
    let zone_id = mutation
        .upsert_primary_zone(
            &base,
            HashMap::new(),
            None,
            layout,
            ChangeTrigger::System,
            None,
        )
        .expect("primary zone should be seeded")
        .id;
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("seed should commit");
    zone_id
}

#[tokio::test]
async fn scene_zones_list_reports_a_complete_list_of_summaries() {
    let (state, _tmp) = isolated_state();
    let zone_id = seed_zone_with_one_output(&state).await;
    let app = test_app(&state);

    let response = send(&app, get("/api/v1/scene/zones")).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers().contains_key(http::header::ETAG),
        "the zone list carries the scene fence"
    );
    let json = body_json(response).await;
    assert_envelope(&json);
    assert_complete_list(&json["data"], 1);
    let zone = &json["data"]["items"][0];
    assert_keys(
        zone,
        &[
            "id",
            "name",
            "color",
            "role",
            "enabled",
            "brightness",
            "member_count",
            "effect",
            "scene",
        ],
        "zone summary",
    );
    assert_keys(
        &zone["scene"],
        &["id", "name", "mutation_mode"],
        "zone summary scene",
    );
    assert_eq!(zone["id"], json!(zone_id.to_string()));
    assert_eq!(zone["role"], json!("primary"));
    assert_eq!(zone["member_count"], json!(1));
    assert_keys(&zone["effect"], &["id", "name"], "zone summary effect");
    assert_eq!(zone["effect"]["name"], json!("Base"));
}

#[tokio::test]
async fn a_scene_summary_names_the_zones_it_covers_and_is_on_in() {
    let (state, _tmp) = isolated_state();
    let zone_id = seed_zone_with_one_output(&state).await;
    let app = test_app(&state);
    let body = json!({ "name": "Movie Night", "zones": [zone_id] });

    let created = send(&app, json_request("POST", "/api/v1/scenes/snapshot", &body)).await;

    assert_eq!(created.status(), StatusCode::CREATED);
    let summary = body_json(created).await["data"].clone();
    assert_keys(
        &summary,
        &[
            "id",
            "name",
            "description",
            "enabled",
            "priority",
            "mutation_mode",
            "layout_id",
            "covers",
            "active_zones",
        ],
        "scene summary",
    );
    assert_eq!(summary["covers"], json!([zone_id]));
    assert_eq!(summary["active_zones"], json!([]));
}

#[tokio::test]
async fn a_layer_carries_scope_only_when_it_has_one() {
    let (state, _tmp) = isolated_state();
    let zone_id = seed_zone_with_one_output(&state).await;
    let app = test_app(&state);
    let layers_uri = format!("/api/v1/scene/zones/{zone_id}/layers");
    let source = json!({ "type": "color_fill", "rgba": [1.0, 0.0, 0.5, 1.0] });

    let created = send(
        &app,
        json_request(
            "POST",
            &layers_uri,
            &json!({ "source": source, "scope": { "outputs": ["out-keys"] } }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let body = body_json(created).await;
    assert_envelope(&body);
    let layers = body["data"]["layers"].as_array().expect("layer stack");
    let layer_keys = [
        "id",
        "source",
        "blend",
        "opacity",
        "transform",
        "adjust",
        "enabled",
    ];
    assert_keys(&layers[0], &layer_keys, "whole-zone layer");
    assert_keys(
        &layers[1],
        &[&layer_keys[..], &["scope"]].concat(),
        "scoped layer",
    );
    assert_keys(&layers[1]["scope"], &["outputs"], "layer scope");
    assert_eq!(layers[1]["scope"]["outputs"], json!(["out-keys"]));

    let scoped_id = layers[1]["id"].as_str().expect("layer id");
    let cleared = send(
        &app,
        json_request(
            "PUT",
            &format!("{layers_uri}/{scoped_id}"),
            &json!({ "source": source, "scope": null }),
        ),
    )
    .await;
    assert_eq!(cleared.status(), StatusCode::OK);
    let body = body_json(cleared).await;
    assert_keys(
        &body["data"]["layers"][1],
        &layer_keys,
        "a layer whose scope was cleared",
    );
}

#[tokio::test]
async fn a_scope_naming_a_non_member_is_a_validation_error_with_the_id() {
    let (state, _tmp) = isolated_state();
    let zone_id = seed_zone_with_one_output(&state).await;
    let app = test_app(&state);

    let response = send(
        &app,
        json_request(
            "POST",
            &format!("/api/v1/scene/zones/{zone_id}/layers"),
            &json!({
                "source": { "type": "color_fill", "rgba": [1.0, 0.0, 0.5, 1.0] },
                "scope": { "outputs": ["out-elsewhere"] },
            }),
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = body_json(response).await;
    assert_keys(&body, &["error", "meta"], "canonical error envelope");
    assert_meta(&body["meta"]);
    assert_keys(
        &body["error"],
        &["code", "message", "details"],
        "scope validation error",
    );
    assert_eq!(body["error"]["code"], json!("validation_error"));
    assert_eq!(
        body["error"]["message"],
        json!("a layer's scope may only name outputs its zone holds")
    );
    assert_eq!(
        body["error"]["details"],
        json!({ "unknown_member": "out-elsewhere" })
    );
}

// ── Error shapes ─────────────────────────────────────────────────────────

#[tokio::test]
async fn error_envelope_omits_details_when_the_error_carries_none() {
    let (state, _tmp) = isolated_state();
    let app = test_app(&state);

    let response = send(
        &app,
        get("/api/v1/scenes/00000000-0000-0000-0000-000000000001"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let json = body_json(response).await;
    assert_error_envelope(&json, "scene_not_found");
    assert_eq!(
        json["error"]["details"],
        Value::Null,
        "serde_json reads an absent key as Null; the key-set assertion above is \
         what proves it was never serialized"
    );
    assert_eq!(
        json["error"]["message"],
        json!("scene not found: 00000000-0000-0000-0000-000000000001"),
        "not-found prose is derived from the resource kind, not hand-written per route"
    );
}

#[tokio::test]
async fn rejected_websocket_origin_serves_the_canonical_forbidden_envelope() {
    let (state, _tmp) = isolated_state();
    let addr = spawn_server(&state).await;

    // `tower::oneshot` cannot reach this handler: the `WebSocketUpgrade`
    // extractor answers first without a live hyper connection, so the origin
    // check needs real I/O to exercise.
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/api/v1/ws"))
        .header(http::header::CONNECTION, "Upgrade")
        .header(http::header::UPGRADE, "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header(http::header::ORIGIN, "https://evil.example")
        .send()
        .await
        .expect("upgrade request should reach the daemon");

    assert_eq!(response.status().as_u16(), StatusCode::FORBIDDEN.as_u16());
    let json: Value = response
        .json()
        .await
        .expect("the origin rejection carries the canonical envelope");
    assert_error_envelope(&json, "forbidden");
}
