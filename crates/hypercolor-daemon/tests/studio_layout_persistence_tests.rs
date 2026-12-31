//! A Studio placement saved on a primary zone that follows the active
//! layout lands in that layout, so every path that rebuilds the zone from
//! the active layout (effect and preset applies, layout publications, scene
//! switches, the startup restore) keeps it. Only what the Save changed
//! lands there: outputs, stored edits, and positions saved from other
//! scenes stay as they were.
#![cfg(feature = "persistence-test-hooks")]

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use http::{Request, StatusCode, header};
use hypercolor_core::effect::EffectEntry;
use hypercolor_daemon::LayoutTransactionRejection;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::{AppState, AppStateBuilder};
use hypercolor_daemon::{layout_store, runtime_state};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource, EffectState, PresetTemplate,
};
use hypercolor_types::event::ChangeTrigger;
use hypercolor_types::library::PresetId;
use hypercolor_types::scene::SceneId;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

const ACTIVE_LAYOUT_ID: &str = "layout-active";
const AUTO_POSITION: (f64, f64) = (0.25, 0.25);
const SAVED_POSITION: (f64, f64) = (0.8, 0.7);

struct Rig {
    state: Arc<AppState>,
    app: axum::Router,
    effect_id: EffectId,
    tmp: tempfile::TempDir,
}

impl Rig {
    fn layouts_path(&self) -> PathBuf {
        self.tmp.path().join("data").join("layouts.json")
    }
}

/// Boot the shape a fresh user rig has: one stored layout that is also the
/// published one, and an effect running in the Default scene's primary zone.
async fn rig_with_running_effect() -> Rig {
    let tmp = tempfile::tempdir().expect("tempdir should be created");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("temp data dir should be created");
    let layouts_path = data_dir.join("layouts.json");
    let state = Arc::new(
        AppStateBuilder::new(data_dir)
            .with_runtime_state_path(tmp.path().join("runtime-state.json"))
            .build(),
    );
    let app = api::build_router(Arc::clone(&state), None);
    install_active_layout(&state, &layouts_path, active_layout()).await;
    let aurora = effect("Aurora");
    register(&state, &aurora).await;
    let (started, _) = send(
        &state,
        &app,
        json_request(
            "POST",
            format!("/api/v1/effects/{}/apply", aurora.id),
            json!({}),
        ),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    Rig {
        state,
        app,
        effect_id: aurora.id,
        tmp,
    }
}

/// Store `layout`, persist the store the way a running daemon keeps it,
/// and publish it as the active layout, which the rig's only zone follows.
async fn install_active_layout(state: &AppState, layouts_path: &Path, layout: SpatialLayout) {
    let fixture = state.domains.layout.test_fixture();
    let stored = {
        let mut catalog = fixture.catalog().write().await;
        catalog.insert(layout.id.clone(), layout.clone());
        let mut stored = catalog.values().cloned().collect::<Vec<_>>();
        stored.sort_by(|left, right| left.id.cmp(&right.id));
        stored
    };
    std::fs::write(
        layouts_path,
        serde_json::to_vec_pretty(&stored).expect("layout store should serialize"),
    )
    .expect("layout store should be written");
    fixture.replace_current(layout);
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&state.domains.layout.current());
    hypercolor_daemon::domain::scene::commit_scene(&state.domains.scene, mutation)
        .await
        .expect("the zone should follow the layout");
}

/// Run `work` to completion, retiring every layout publication it queues
/// the way the render thread would. Returns how many layouts it published.
async fn drive<F: Future>(state: &AppState, work: F) -> (F::Output, usize) {
    tokio::pin!(work);
    let executor = state.layout_publication_test_executor();
    let mut publications = Vec::new();
    let output = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                output = &mut work => break output,
                () = tokio::time::sleep(Duration::from_millis(1)) => {
                    if executor.pending_layout_publications() > 0 {
                        let executor = executor.clone();
                        publications.push(tokio::spawn(async move {
                            executor.execute_next_layout_publication().await
                        }));
                    }
                }
            }
        }
    })
    .await
    .expect("work should finish");
    let mut published = 0;
    for publication in publications {
        let layout = publication
            .await
            .expect("layout publication task should not panic")
            .expect("layout publication should succeed");
        published += usize::from(layout.is_some());
    }
    (output, published)
}

async fn send(
    state: &AppState,
    app: &axum::Router,
    request: Request<Body>,
) -> (axum::response::Response, usize) {
    let (response, published) = drive(state, app.clone().oneshot(request)).await;
    (response.expect("request should succeed"), published)
}

async fn body_json(response: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body should read");
    serde_json::from_slice(&bytes).expect("response body should be JSON")
}

fn json_request(method: &str, uri: String, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request should build")
}

fn empty_request(method: &str, uri: String) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request should build")
}

fn etag_revision(response: &axum::response::Response) -> u64 {
    response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| hypercolor_types::api::scene::SceneFence::parse(value).ok())
        .map(|fence| fence.revision)
        .expect("mutation responses carry the scene revision")
}

fn effect(name: &str) -> EffectMetadata {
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
            default_value: ControlValue::Float(0.25),
            min: Some(0.0),
            max: Some(1.0),
            step: Some(0.05),
            labels: Vec::new(),
            group: None,
            tooltip: None,
            aspect_lock: None,
            preview_source: None,
            binding: None,
        }],
        presets: vec![PresetTemplate {
            id: PresetId::stable("test-fast"),
            name: "Fast".to_owned(),
            description: None,
            controls: HashMap::from([("speed".to_owned(), ControlValue::Float(0.9))]),
        }],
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

async fn register(state: &Arc<AppState>, metadata: &EffectMetadata) {
    let _ = state
        .domains
        .effects
        .register(EffectEntry {
            metadata: metadata.clone(),
            source_path: format!("/tmp/{}.rs", metadata.name).into(),
            modified: SystemTime::now(),
            state: EffectState::Loading,
        })
        .await;
}

fn strip(id: &str, segment: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: "mock:controller".to_owned(),
        zone_name: Some(segment.to_owned()),
        position: NormalizedPosition::new(0.25, 0.25),
        size: NormalizedPosition::new(0.5, 0.1),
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
        sampling_mode: Some(SamplingMode::Bilinear),
        edge_behavior: Some(EdgeBehavior::Clamp),
        shape: None,
        shape_preset: None,
        attachment: None,
        brightness: None,
    }
}

/// Two strips, both at the auto-layout default position.
fn active_layout() -> SpatialLayout {
    SpatialLayout {
        id: ACTIVE_LAYOUT_ID.to_owned(),
        name: "Active".to_owned(),
        description: Some("The rig".to_owned()),
        canvas_width: 640,
        canvas_height: 480,
        zones: vec![strip("strip-a", "ch1"), strip("strip-b", "ch2")],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 3,
    }
}

async fn primary_zone(app: &axum::Router) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(empty_request("GET", "/api/v1/scene".into()))
        .await
        .expect("request should succeed");
    assert_eq!(response.status(), StatusCode::OK);
    let document = body_json(response).await;
    document["data"]["zones"]
        .as_array()
        .expect("zones array")
        .iter()
        .find(|zone| zone["role"] == "primary")
        .cloned()
        .expect("the live tree always carries a primary zone")
}

async fn scene_revision(app: &axum::Router) -> u64 {
    let response = app
        .clone()
        .oneshot(empty_request("GET", "/api/v1/scene".into()))
        .await
        .expect("request should succeed");
    etag_revision(&response)
}

// Positions are f32 on the wire and in the store; round so 0.8f32 compares
// as 0.8.
fn rounded(x: f64, y: f64) -> (f64, f64) {
    let round = |value: f64| (value * 1000.0).round() / 1000.0;
    (round(x), round(y))
}

fn strip_a_in_zone(zone: &serde_json::Value) -> (f64, f64) {
    let member_id = zone["members"]
        .as_array()
        .expect("members")
        .iter()
        .find(|member| member["segment"] == "ch1")
        .expect("strip-a member")["id"]
        .clone();
    let placement = zone["layout"]["placements"]
        .as_array()
        .expect("placements")
        .iter()
        .find(|placement| placement["member"] == member_id)
        .expect("strip-a placement");
    rounded(
        placement["position"]["x"].as_f64().expect("x"),
        placement["position"]["y"].as_f64().expect("y"),
    )
}

fn output_in_layout(layout: &SpatialLayout, id: &str) -> (f64, f64) {
    let output = layout
        .zones
        .iter()
        .find(|output| output.id == id)
        .unwrap_or_else(|| panic!("{id} output"));
    rounded(f64::from(output.position.x), f64::from(output.position.y))
}

fn strip_a_in_layout(layout: &SpatialLayout) -> (f64, f64) {
    output_in_layout(layout, "strip-a")
}

fn output_ids(layout: &SpatialLayout) -> Vec<&str> {
    layout
        .zones
        .iter()
        .map(|output| output.id.as_str())
        .collect()
}

/// Studio's Save request: move one segment's member and persist through
/// the per-zone route, guarded by the revision the editor last saw.
async fn studio_save_request(rig: &Rig, segment: &str, to: (f64, f64)) -> Request<Body> {
    let zone = primary_zone(&rig.app).await;
    let zone_id = zone["id"].as_str().expect("zone id").to_owned();
    let member = zone["members"]
        .as_array()
        .expect("members")
        .iter()
        .find(|member| member["segment"] == segment)
        .expect("moved member")["id"]
        .clone();
    let mut placements = zone["layout"]["placements"].clone();
    for placement in placements.as_array_mut().expect("placements") {
        if placement["member"] == member {
            placement["position"] = json!({ "x": to.0, "y": to.1 });
        }
    }
    let mut request = json_request(
        "PUT",
        format!("/api/v1/scene/zones/{zone_id}/layout"),
        json!({ "placements": placements }),
    );
    let revision = scene_revision(&rig.app).await;
    request.headers_mut().insert(
        header::IF_MATCH,
        format!("\"{revision}\"").parse().expect("valid If-Match"),
    );
    request
}

/// Save a move of one segment's member. Returns the response and how many
/// layouts the Save published.
async fn studio_moves(
    rig: &Rig,
    segment: &str,
    to: (f64, f64),
) -> (axum::response::Response, usize) {
    let request = studio_save_request(rig, segment, to).await;
    let (saved, published) = send(&rig.state, &rig.app, request).await;
    assert_eq!(saved.status(), StatusCode::OK, "Studio Save should land");
    (saved, published)
}

/// Studio's Save of strip-a at [`SAVED_POSITION`].
async fn studio_moves_strip_a(rig: &Rig) -> (axum::response::Response, usize) {
    let (saved, published) = studio_moves(rig, "ch1", SAVED_POSITION).await;
    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "the saved position is live right after Save"
    );
    (saved, published)
}

async fn apply_preset(rig: &Rig) {
    let preset_id = PresetId::stable("test-fast");
    let (applied, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            format!(
                "/api/v1/effects/{}/presets/{preset_id}/apply",
                rig.effect_id
            ),
            json!({}),
        ),
    )
    .await;
    assert_eq!(applied.status(), StatusCode::OK);
}

#[tokio::test]
async fn saved_primary_zone_placement_survives_a_preset_apply() {
    let rig = rig_with_running_effect().await;
    studio_moves_strip_a(&rig).await;

    apply_preset(&rig).await;

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "changing presets must not move a strip the user positioned and saved in Studio"
    );
}

#[tokio::test]
async fn saved_primary_zone_placement_survives_an_effect_switch() {
    let rig = rig_with_running_effect().await;
    studio_moves_strip_a(&rig).await;

    let nebula = effect("Nebula");
    register(&rig.state, &nebula).await;
    let (applied, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            format!("/api/v1/effects/{}/apply", nebula.id),
            json!({}),
        ),
    )
    .await;
    assert_eq!(applied.status(), StatusCode::OK);

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "switching effects must not move a strip the user positioned and saved in Studio"
    );
}

#[tokio::test]
async fn a_followed_primary_zone_save_answers_with_the_zone_its_revision_holds() {
    let rig = rig_with_running_effect().await;
    let (saved, published) = studio_moves_strip_a(&rig).await;
    assert_eq!(published, 1, "the Save republishes the active layout");
    let revision = etag_revision(&saved);
    let reply = body_json(saved).await;
    let zone_id = reply["data"]["id"].as_str().expect("zone id").to_owned();

    let (current, _) = send(
        &rig.state,
        &rig.app,
        empty_request("GET", format!("/api/v1/scene/zones/{zone_id}")),
    )
    .await;
    assert_eq!(
        etag_revision(&current),
        revision,
        "nothing committed after the Save and its layout sync"
    );
    assert_eq!(
        reply["data"],
        body_json(current).await["data"],
        "the Save's zone is the zone as the layout sync left it at the revision it carries"
    );
}

/// Another writer commits after the Save's zone write and before its
/// layout publication. The reply still carries the publication's own
/// commit (zone after the sync, revision past the bystander's), never a
/// guess from the live revision.
#[tokio::test]
async fn a_save_answers_with_its_own_publication_when_another_commit_lands_first() {
    let rig = rig_with_running_effect().await;
    let request = studio_save_request(&rig, "ch1", SAVED_POSITION).await;
    let save = tokio::spawn(rig.app.clone().oneshot(request));
    let executor = rig.state.layout_publication_test_executor();
    tokio::time::timeout(Duration::from_secs(10), async {
        while executor.pending_layout_publications() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the Save queues its layout publication");
    let zone_write = rig.state.scene_manager.revision();

    let scenes = rig.state.domains.scene.clone();
    executor
        .execute_next_layout_publication_with_hook(move || async move {
            let mutation = scenes.begin_mutation().await;
            scenes
                .commit(mutation)
                .await
                .expect("a bystander commit lands between the two");
        })
        .await
        .expect("the publication lands");

    let saved = save
        .await
        .expect("save task finishes")
        .expect("save answers");
    assert_eq!(saved.status(), StatusCode::OK);
    let revision = etag_revision(&saved);
    assert_eq!(
        revision,
        zone_write + 2,
        "the reply carries the publication's revision, past the bystander's"
    );
    let reply = body_json(saved).await;
    let zone_id = reply["data"]["id"].as_str().expect("zone id").to_owned();
    let (current, _) = send(
        &rig.state,
        &rig.app,
        empty_request("GET", format!("/api/v1/scene/zones/{zone_id}")),
    )
    .await;
    assert_eq!(etag_revision(&current), revision);
    assert_eq!(reply["data"], body_json(current).await["data"]);
    assert_eq!(strip_a_in_zone(&reply["data"]), SAVED_POSITION);
}

#[tokio::test]
async fn saved_primary_zone_placement_lands_in_the_active_layout_and_its_store() {
    let rig = rig_with_running_effect().await;
    let (saved, published) = studio_moves_strip_a(&rig).await;
    assert_eq!(published, 1, "the Save republishes the active layout");

    assert_eq!(
        etag_revision(&saved),
        scene_revision(&rig.app).await,
        "the Save answers with the revision the next guarded write needs"
    );

    let published = rig.state.domains.layout.current();
    assert_eq!(strip_a_in_layout(&published), SAVED_POSITION);
    let expected_identity = active_layout();
    assert_eq!(published.id, expected_identity.id);
    assert_eq!(published.name, expected_identity.name);
    assert_eq!(published.description, expected_identity.description);
    assert_eq!(
        (published.canvas_width, published.canvas_height),
        (
            expected_identity.canvas_width,
            expected_identity.canvas_height
        )
    );
    assert_eq!(published.version, expected_identity.version);
    assert_eq!(
        published
            .zones
            .iter()
            .map(|output| output.id.as_str())
            .collect::<Vec<_>>(),
        vec!["strip-a", "strip-b"]
    );

    let (active, _) = send(
        &rig.state,
        &rig.app,
        empty_request("GET", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}")),
    )
    .await;
    assert_eq!(active.status(), StatusCode::OK);
    let mut active = body_json(active).await;
    let active: SpatialLayout =
        serde_json::from_value(active["data"].take()).expect("stored layout");
    assert_eq!(strip_a_in_layout(&active), SAVED_POSITION);

    let on_disk = layout_store::load(&rig.layouts_path()).expect("layout store should load");
    assert_eq!(
        strip_a_in_layout(
            on_disk
                .get(ACTIVE_LAYOUT_ID)
                .expect("active layout persisted")
        ),
        SAVED_POSITION
    );
}

#[tokio::test]
async fn saved_primary_zone_placement_survives_reapplying_the_active_layout() {
    let rig = rig_with_running_effect().await;
    studio_moves_strip_a(&rig).await;

    let (applied, published) = send(
        &rig.state,
        &rig.app,
        empty_request("POST", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}/apply")),
    )
    .await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(published, 1, "the stored layout republishes");

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION
    );
    apply_preset(&rig).await;
    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION
    );
}

#[tokio::test]
async fn saved_primary_zone_placement_survives_a_republication_of_the_live_layout() {
    let rig = rig_with_running_effect().await;
    studio_moves_strip_a(&rig).await;

    // Device hotplug and auto-layout repair republish the live layout.
    let live = rig.state.domains.layout.current();
    let workflows = rig.state.domains.layout.test_workflows();
    let (result, published) = drive(&rig.state, workflows.publish(live)).await;
    result.expect("republication should land");
    assert_eq!(published, 1);

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION
    );
}

#[tokio::test]
async fn saved_primary_zone_placement_is_restored_after_a_restart() {
    let rig = rig_with_running_effect().await;
    studio_moves_strip_a(&rig).await;

    // Startup restores the stored layout the runtime session names, then
    // re-aligns the primary zone to it.
    let snapshot = runtime_state::load(&rig.state.runtime_state_path)
        .expect("runtime state should load")
        .expect("runtime state should exist after Save");
    assert_eq!(snapshot.active_scene_id(), Some(SceneId::DEFAULT));
    assert_eq!(snapshot.active_layout_id.as_deref(), Some(ACTIVE_LAYOUT_ID));
    let mut stored = layout_store::load(&rig.layouts_path())
        .expect("layout store should load")
        .remove(ACTIVE_LAYOUT_ID)
        .expect("the runtime session's active layout is stored");
    assert_eq!(strip_a_in_layout(&stored), SAVED_POSITION);

    let restarted = rig_with_running_effect().await;
    // Startup binds normalized stored geometry to the configured canvas.
    let canvas = restarted.state.domains.layout.current();
    stored.canvas_width = canvas.canvas_width;
    stored.canvas_height = canvas.canvas_height;
    install_active_layout(&restarted.state, &restarted.layouts_path(), stored).await;
    apply_preset(&restarted).await;

    assert_eq!(
        strip_a_in_zone(&primary_zone(&restarted.app).await),
        SAVED_POSITION,
        "the first preset change after a restart keeps the saved placement"
    );
}

#[tokio::test]
async fn custom_led_zone_keeps_the_primary_layout_scene_local() {
    let rig = rig_with_running_effect().await;
    let (created, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            "/api/v1/scene/zones".into(),
            json!({ "name": "Desk" }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let (_, published) = studio_moves_strip_a(&rig).await;
    assert_eq!(published, 0, "a scene-local Save publishes no layout");

    apply_preset(&rig).await;
    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "a scene-local primary layout survives an apply on its own"
    );
    assert_eq!(
        strip_a_in_layout(&rig.state.domains.layout.current()),
        AUTO_POSITION,
        "the active layout is untouched"
    );
    let stored = rig
        .state
        .domains
        .layout
        .resolve(ACTIVE_LAYOUT_ID)
        .await
        .expect("active layout stays stored");
    assert_eq!(strip_a_in_layout(&stored), AUTO_POSITION);
}

async fn create_named_scene(rig: &Rig, name: &str) -> String {
    let (created, _) = send(
        &rig.state,
        &rig.app,
        json_request("POST", "/api/v1/scenes".into(), json!({ "name": name })),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    body_json(created).await["data"]["id"]
        .as_str()
        .expect("scene id")
        .to_owned()
}

async fn activate(rig: &Rig, scene_id: &str) {
    let (activated, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            format!("/api/v1/scenes/{scene_id}/activate"),
            json!({}),
        ),
    )
    .await;
    assert_eq!(activated.status(), StatusCode::OK);
}

/// Store an edit of the active layout without applying it.
async fn store_layout_edit(rig: &Rig, body: serde_json::Value) {
    let (updated, _) = send(
        &rig.state,
        &rig.app,
        json_request("PUT", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}"), body),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
}

fn stored_active_layout(rig: &Rig) -> SpatialLayout {
    layout_store::load(&rig.layouts_path())
        .expect("layout store should load")
        .remove(ACTIVE_LAYOUT_ID)
        .expect("active layout is stored")
}

fn strip_c_on_another_device() -> Output {
    let mut strip_c = strip("strip-c", "ch1");
    "mock:other".clone_into(&mut strip_c.device_id);
    strip_c
}

#[tokio::test]
async fn activating_a_named_scene_realigns_its_primary_zone_to_the_active_layout() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    studio_moves_strip_a(&rig).await;

    activate(&rig, &gaming).await;

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "a scene created before the Save shows the saved position, not its snapshot"
    );
}

#[tokio::test]
async fn a_save_in_another_scene_keeps_positions_saved_elsewhere() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    studio_moves_strip_a(&rig).await;
    activate(&rig, &gaming).await;

    studio_moves(&rig, "ch2", (0.1, 0.9)).await;

    let published = rig.state.domains.layout.current();
    let stored = stored_active_layout(&rig);
    for layout in [&published, &stored] {
        assert_eq!(strip_a_in_layout(layout), SAVED_POSITION);
        assert_eq!(output_in_layout(layout, "strip-b"), (0.1, 0.9));
    }
}

#[tokio::test]
async fn a_save_in_a_stale_named_scene_keeps_outputs_only_the_active_layout_holds() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    let mut zones = active_layout().zones;
    zones.push(strip_c_on_another_device());
    store_layout_edit(&rig, json!({ "zones": zones })).await;
    let (applied, _) = send(
        &rig.state,
        &rig.app,
        empty_request("POST", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}/apply")),
    )
    .await;
    assert_eq!(applied.status(), StatusCode::OK);
    activate(&rig, &gaming).await;

    studio_moves_strip_a(&rig).await;

    let published = rig.state.domains.layout.current();
    let stored = stored_active_layout(&rig);
    for layout in [&published, &stored] {
        assert_eq!(output_ids(layout), vec!["strip-a", "strip-b", "strip-c"]);
        assert_eq!(strip_a_in_layout(layout), SAVED_POSITION);
    }
    let exclusions = std::fs::read_to_string(
        rig.tmp
            .path()
            .join("data")
            .join("layout-auto-exclusions.json"),
    )
    .unwrap_or_default();
    assert!(
        !exclusions.contains("mock:other"),
        "a Save never excludes a device from auto-layout: {exclusions}"
    );
}

#[tokio::test]
async fn a_save_keeps_stored_layout_edits_that_were_never_applied() {
    let rig = rig_with_running_effect().await;
    let mut zones = active_layout().zones;
    zones.push(strip_c_on_another_device());
    store_layout_edit(&rig, json!({ "name": "Renamed", "zones": zones })).await;

    studio_moves_strip_a(&rig).await;

    let stored = stored_active_layout(&rig);
    assert_eq!(stored.name, "Renamed");
    assert_eq!(output_ids(&stored), vec!["strip-a", "strip-b", "strip-c"]);
    assert_eq!(strip_a_in_layout(&stored), SAVED_POSITION);
    let published = rig.state.domains.layout.current();
    assert_eq!(published.name, "Active", "the stored edit stays unapplied");
    assert_eq!(output_ids(&published), vec!["strip-a", "strip-b"]);
    assert_eq!(strip_a_in_layout(&published), SAVED_POSITION);
}

async fn scene_with_stored_layout(rig: &Rig, own: &SpatialLayout) -> String {
    let gaming = create_named_scene(rig, "Gaming").await;
    rig.state
        .domains
        .layout
        .test_fixture()
        .catalog()
        .write()
        .await
        .insert(own.id.clone(), own.clone());
    let response = rig
        .app
        .clone()
        .oneshot(empty_request("GET", format!("/api/v1/scenes/{gaming}")))
        .await
        .expect("request should succeed");
    let mut document = body_json(response).await["data"].take();
    document["layout_id"] = json!(own.id);
    let (replaced, _) = send(
        &rig.state,
        &rig.app,
        json_request("PUT", format!("/api/v1/scenes/{gaming}"), document),
    )
    .await;
    assert_eq!(replaced.status(), StatusCode::OK);
    gaming
}

#[tokio::test]
async fn switching_to_a_saved_overlap_leaves_the_scene_and_layout_alone() {
    let rig = rig_with_running_effect().await;
    let mut own = active_layout();
    own.id = "layout-gaming".to_owned();
    // Deleting the active layout selects the first remaining name, ahead
    // of the default layout in this fixture.
    own.name = "A conflicting layout".to_owned();
    own.zones.push(strip("legacy", "ch1"));
    let gaming = scene_with_stored_layout(&rig, &own).await;
    let revision = scene_revision(&rig.app).await;
    let current = rig.state.domains.layout.current();
    for request in [
        empty_request("POST", format!("/api/v1/layouts/{}/apply", own.id)),
        json_request(
            "POST",
            format!("/api/v1/scenes/{gaming}/activate"),
            json!({}),
        ),
        empty_request("DELETE", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}")),
    ] {
        let target = request.uri().clone();
        let (rejected, published) = send(&rig.state, &rig.app, request).await;
        assert_eq!(
            rejected.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{target}"
        );
        assert_eq!(published, 0);
        assert_eq!(scene_revision(&rig.app).await, revision);
        assert_eq!(rig.state.domains.layout.current(), current);
    }
}

#[tokio::test]
async fn a_scene_that_names_its_own_layout_takes_it_on_activation() {
    let rig = rig_with_running_effect().await;
    let mut own = active_layout();
    own.id = "layout-gaming".to_owned();
    own.name = "Gaming".to_owned();
    own.zones[0].position = NormalizedPosition::new(0.4, 0.6);
    let gaming = scene_with_stored_layout(&rig, &own).await;
    studio_moves_strip_a(&rig).await;

    activate(&rig, &gaming).await;

    assert_eq!(rig.state.domains.layout.current().id, own.id);
    assert_eq!(strip_a_in_zone(&primary_zone(&rig.app).await), (0.4, 0.6));
}

#[tokio::test]
async fn a_rejected_publication_leaves_the_save_undone() {
    let rig = rig_with_running_effect().await;
    let request = studio_save_request(&rig, "ch1", SAVED_POSITION).await;
    let work = rig.app.clone().oneshot(request);
    tokio::pin!(work);
    let executor = rig.state.layout_publication_test_executor();
    let rejected = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                response = &mut work => break response.expect("request should succeed"),
                () = tokio::time::sleep(Duration::from_millis(1)) => {
                    executor.reject_next_layout_publication(
                        LayoutTransactionRejection::Superseded,
                    );
                }
            }
        }
    })
    .await
    .expect("the Save should answer");

    assert_eq!(rejected.status(), StatusCode::CONFLICT);
    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        AUTO_POSITION,
        "a Save that could not reach the active layout is not left half applied"
    );
    assert_eq!(
        strip_a_in_layout(&rig.state.domains.layout.current()),
        AUTO_POSITION
    );
    assert_eq!(
        strip_a_in_layout(&stored_active_layout(&rig)),
        AUTO_POSITION
    );
}

#[tokio::test]
async fn returning_to_the_default_scene_realigns_its_primary_zone() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    activate(&rig, &gaming).await;
    studio_moves_strip_a(&rig).await;

    let (deactivated, _) = send(
        &rig.state,
        &rig.app,
        empty_request("POST", "/api/v1/scene/deactivate".into()),
    )
    .await;
    assert_eq!(deactivated.status(), StatusCode::OK);

    assert_eq!(
        strip_a_in_zone(&primary_zone(&rig.app).await),
        SAVED_POSITION,
        "the Default scene shows the placement saved while another scene was active"
    );
}

#[tokio::test]
async fn a_save_adopts_members_neither_layout_holds_yet() {
    let rig = rig_with_running_effect().await;
    // A member assigned in Studio lives in the primary zone only.
    let mut minted = strip("strip-m", "ch9");
    minted.device_id = "mock:minted".to_owned();
    minted.position = NormalizedPosition::new(0.6, 0.6);
    let mut zone_layout = active_layout();
    zone_layout.zones.push(minted);
    let glow = effect("Glow");
    register(&rig.state, &glow).await;
    let mut mutation = rig.state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&zone_layout);
    mutation
        .upsert_primary_zone(
            &glow,
            HashMap::new(),
            None,
            zone_layout,
            ChangeTrigger::System,
            None,
        )
        .expect("primary zone should take the minted member");
    hypercolor_daemon::domain::scene::commit_scene(&rig.state.domains.scene, mutation)
        .await
        .expect("seeded zone should commit");

    studio_moves_strip_a(&rig).await;

    let published = rig.state.domains.layout.current();
    let stored = stored_active_layout(&rig);
    for layout in [&published, &stored] {
        assert_eq!(output_ids(layout), vec!["strip-a", "strip-b", "strip-m"]);
        assert_eq!(output_in_layout(layout, "strip-m"), (0.6, 0.6));
    }
    apply_preset(&rig).await;
    let zone = primary_zone(&rig.app).await;
    assert_eq!(
        zone["members"].as_array().map(Vec::len),
        Some(3),
        "the adopted member survives the next apply"
    );
}

// ── Membership edits ─────────────────────────────────────────────────────
//
// A device or screen assigned to a primary zone that follows the active
// layout is a change to that layout too, and so is a screen taken out of
// one. The daemon writes it there in the commit that changes the zone. A
// light taken out stays in the layout, which is the rig.

/// The outputs the live primary zone holds, in order.
async fn live_members(rig: &Rig) -> Vec<Output> {
    rig.state
        .scene_manager
        .snapshot()
        .await
        .active_scene()
        .and_then(|scene| scene.primary_zone())
        .map(|zone| zone.layout.zones.clone())
        .expect("the live scene has a primary zone")
}

fn ids(outputs: &[Output]) -> Vec<&str> {
    outputs.iter().map(|output| output.id.as_str()).collect()
}

/// Outputs as the layout store keeps them: LED positions are generated
/// from the topology at load, never stored.
fn as_stored(outputs: &[Output]) -> Vec<Output> {
    outputs
        .iter()
        .cloned()
        .map(|mut output| {
            output.led_positions.clear();
            output
        })
        .collect()
}

/// Send membership changes through the member edit route, fenced by the
/// revision the editor last saw. Returns the receipt and how many layouts
/// the edit published through the renderer.
async fn submit_members(
    rig: &Rig,
    changes: serde_json::Value,
) -> (axum::response::Response, usize) {
    let response = rig
        .app
        .clone()
        .oneshot(empty_request("GET", "/api/v1/scene".into()))
        .await
        .expect("request should succeed");
    let revision = etag_revision(&response);
    let scene_id = body_json(response).await["data"]["id"].clone();
    let mut request = json_request(
        "POST",
        "/api/v1/scene/members/edit".into(),
        json!({ "scene_id": scene_id, "changes": changes }),
    );
    request.headers_mut().insert(
        header::IF_MATCH,
        format!("\"{revision}\"").parse().expect("valid If-Match"),
    );
    send(&rig.state, &rig.app, request).await
}

async fn edit_members(rig: &Rig, changes: serde_json::Value) -> (serde_json::Value, usize) {
    let (edited, published) = submit_members(rig, changes).await;
    let status = edited.status();
    let body = body_json(edited).await;
    assert_eq!(status, StatusCode::OK, "the member edit answered {body}");
    (body["data"].clone(), published)
}

/// Assign `output` to the live primary zone at `index`, the write Studio's
/// "+" ends in.
async fn assign(rig: &Rig, output: &Output, index: usize) -> serde_json::Value {
    let zone = primary_zone(&rig.app).await;
    let changes = json!([{
        "before": null,
        "after": { "zone_id": zone["id"], "index": index, "output": output },
    }]);
    edit_members(rig, changes).await.0
}

/// Take the output `id` out of the live primary zone.
async fn unassign(rig: &Rig, id: &str) -> serde_json::Value {
    let zone = primary_zone(&rig.app).await;
    let members = live_members(rig).await;
    let index = members
        .iter()
        .position(|output| output.id == id)
        .unwrap_or_else(|| panic!("{id} is a member"));
    let changes = json!([{
        "before": { "zone_id": zone["id"], "index": index, "output": members[index] },
        "after": null,
    }]);
    edit_members(rig, changes).await.0
}

/// Undo a member edit the way Studio's journal does: replay its receipt
/// reversed, layer moves included.
async fn undo(rig: &Rig, receipt: &serde_json::Value) -> serde_json::Value {
    let changes = receipt["changes"]
        .as_array()
        .expect("a receipt lists its changes")
        .iter()
        .map(|change| json!({ "before": change["after"], "after": change["before"] }))
        .collect::<Vec<_>>();
    edit_members(rig, json!(changes)).await.0
}

async fn reapply_active_layout(rig: &Rig) {
    let (applied, _) = send(
        &rig.state,
        &rig.app,
        empty_request("POST", format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}/apply")),
    )
    .await;
    assert_eq!(applied.status(), StatusCode::OK);
}

/// Switch to `other` and back to the Default scene.
async fn leave_and_return(rig: &Rig, other: &str) {
    activate(rig, other).await;
    let (deactivated, _) = send(
        &rig.state,
        &rig.app,
        empty_request("POST", "/api/v1/scene/deactivate".into()),
    )
    .await;
    assert_eq!(deactivated.status(), StatusCode::OK);
}

/// Every path that rebuilds a following primary zone from the active
/// layout, each checked against the members the zone should still hold.
async fn assert_members_survive_every_realign(rig: &Rig, other_scene: &str, expected: &[&str]) {
    reapply_active_layout(rig).await;
    assert_eq!(
        ids(&live_members(rig).await),
        expected,
        "after the active layout is applied again"
    );
    leave_and_return(rig, other_scene).await;
    assert_eq!(
        ids(&live_members(rig).await),
        expected,
        "after leaving for another scene and coming back"
    );
    apply_preset(rig).await;
    assert_eq!(
        ids(&live_members(rig).await),
        expected,
        "after a preset is applied"
    );
}

#[tokio::test]
async fn a_light_assigned_to_a_followed_zone_survives_every_realign() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;

    assign(&rig, &strip_c_on_another_device(), 2).await;
    assert_eq!(
        ids(&live_members(&rig).await),
        ["strip-a", "strip-b", "strip-c"]
    );

    assert_members_survive_every_realign(&rig, &gaming, &["strip-a", "strip-b", "strip-c"]).await;
    activate(&rig, &gaming).await;
    assert_eq!(
        ids(&live_members(&rig).await),
        ["strip-a", "strip-b", "strip-c"],
        "another scene that follows the layout holds the light too"
    );
}

/// The layout is the rig. Taking a light out of a zone does not take its
/// device out of the rig, so the layout keeps the output and the device
/// stays targeted. Nothing yet records "in the rig, not in this scene's
/// zone", so the next rebuild of the zone from the layout brings the light
/// back. That gap is open, and these tests pin it as it stands.
async fn assert_light_stays_in_the_rig_and_returns(rig: &Rig, layout_before: &SpatialLayout) {
    assert_eq!(ids(&live_members(rig).await), ["strip-a"]);
    assert_eq!(
        &rig.state.domains.layout.current(),
        layout_before,
        "the published layout still holds the light"
    );
    assert_eq!(
        stored_active_layout(rig).zones,
        as_stored(&layout_before.zones),
        "and so does its store"
    );
    reapply_active_layout(rig).await;
    assert_eq!(
        ids(&live_members(rig).await),
        ["strip-a", "strip-b"],
        "the next rebuild of the zone from the layout brings the light back"
    );
}

#[tokio::test]
async fn a_light_unassigned_from_a_followed_zone_stays_in_the_rig_and_returns_at_the_next_realign()
{
    let rig = rig_with_running_effect().await;
    let layout_before = rig.state.domains.layout.current();
    let revision = scene_revision(&rig.app).await;

    unassign(&rig, "strip-b").await;

    assert_eq!(scene_revision(&rig.app).await, revision + 1);
    assert_light_stays_in_the_rig_and_returns(&rig, &layout_before).await;
}

#[tokio::test]
async fn a_layout_cannot_save_or_preview_an_output_twice() {
    let rig = rig_with_running_effect().await;
    let original = stored_active_layout(&rig);
    let published = rig.state.domains.layout.current();
    for id in ["strip-a", "other-id"] {
        let mut layout = published.clone();
        layout.zones.push(strip(id, "ch1"));
        for request in [
            json_request(
                "PUT",
                format!("/api/v1/layouts/{ACTIVE_LAYOUT_ID}"),
                json!({"zones":layout.zones}),
            ),
            json_request(
                "PUT",
                "/api/v1/layouts/active/preview".into(),
                json!(layout),
            ),
        ] {
            let (response, publications) = send(&rig.state, &rig.app, request).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(publications, 0);
            assert_eq!(stored_active_layout(&rig), original);
            assert_eq!(rig.state.domains.layout.current(), published);
        }
    }
}

#[tokio::test]
async fn replacing_an_unassigned_light_does_not_bring_it_back_on_realign() {
    let rig = rig_with_running_effect().await;
    unassign(&rig, "strip-b").await;
    assign(&rig, &strip("replacement", "ch2"), 1).await;

    assert_eq!(
        output_ids(&stored_active_layout(&rig)),
        ["strip-a", "replacement"]
    );
    assert_eq!(
        output_ids(&rig.state.domains.layout.current()),
        ["strip-a", "replacement"]
    );
    reapply_active_layout(&rig).await;
    assert_eq!(ids(&live_members(&rig).await), ["strip-a", "replacement"]);
}

#[tokio::test]
async fn a_member_edit_lands_in_the_active_layout_and_its_store_in_one_commit() {
    let rig = rig_with_running_effect().await;
    let revision = scene_revision(&rig.app).await;
    let zone = primary_zone(&rig.app).await;
    let mut strip_c = strip_c_on_another_device();
    strip_c.position = NormalizedPosition::new(0.6, 0.4);

    let (receipt, published) = edit_members(
        &rig,
        json!([{
            "before": null,
            "after": { "zone_id": zone["id"], "index": 1, "output": strip_c },
        }]),
    )
    .await;

    assert_eq!(
        published, 0,
        "the layout changes in the scene commit, not in a publication of its own"
    );
    assert_eq!(
        scene_revision(&rig.app).await,
        revision + 1,
        "the zone and the layout it follows change in one commit"
    );
    assert_eq!(receipt["document"]["revision"], revision + 1);
    let live = live_members(&rig).await;
    assert_eq!(ids(&live), ["strip-a", "strip-c", "strip-b"]);
    let layout = rig.state.domains.layout.current();
    let stored = stored_active_layout(&rig);
    assert_eq!(
        layout.zones, live,
        "the layout holds the zone's outputs, in the zone's order"
    );
    assert_eq!(stored.zones, as_stored(&live), "and so does its store");
    for held in [&layout, &stored] {
        assert_eq!(output_in_layout(held, "strip-c"), (0.6, 0.4));
        assert_eq!(held.name, "Active");
        assert_eq!(held.version, 3);
    }
}

/// An undo of an assignment and a plain unassignment are the same request,
/// so the undo cannot say "take back what this receipt put in the layout".
/// A light never leaves the layout through a member write, and this undo
/// is no exception: the zone is as it was, the light stays in the rig, and
/// the next rebuild returns it to the zone.
#[tokio::test]
async fn undoing_a_light_assignment_empties_the_zone_and_leaves_the_light_in_the_rig() {
    let rig = rig_with_running_effect().await;
    let before = live_members(&rig).await;

    let receipt = assign(&rig, &strip_c_on_another_device(), 1).await;
    undo(&rig, &receipt).await;

    assert_eq!(live_members(&rig).await, before);
    assert_eq!(
        ids(&rig.state.domains.layout.current().zones),
        ["strip-a", "strip-c", "strip-b"]
    );
    assert_eq!(
        ids(&stored_active_layout(&rig).zones),
        ["strip-a", "strip-c", "strip-b"]
    );
    reapply_active_layout(&rig).await;
    assert_eq!(
        ids(&live_members(&rig).await),
        ["strip-a", "strip-c", "strip-b"],
        "the next rebuild of the zone from the layout brings the light back"
    );
}

#[tokio::test]
async fn undoing_a_light_unassignment_restores_the_zone_and_never_moves_the_layout() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    let before = live_members(&rig).await;
    let layout_before = rig.state.domains.layout.current();

    let receipt = unassign(&rig, "strip-a").await;
    assert_eq!(ids(&live_members(&rig).await), ["strip-b"]);
    assert_eq!(rig.state.domains.layout.current(), layout_before);
    undo(&rig, &receipt).await;

    assert_eq!(live_members(&rig).await, before);
    assert_eq!(rig.state.domains.layout.current(), layout_before);
    assert_eq!(stored_active_layout(&rig).zones, as_stored(&before));
    assert_members_survive_every_realign(&rig, &gaming, &["strip-a", "strip-b"]).await;
}

#[tokio::test]
async fn a_member_edit_cannot_overlap_an_unapplied_layout_edit() {
    let rig = rig_with_running_effect().await;
    let mut zones = active_layout().zones;
    zones.push(strip("held-back", "ch7"));
    store_layout_edit(&rig, json!({"zones":zones})).await;
    let stored = stored_active_layout(&rig);
    let published = rig.state.domains.layout.current();
    let revision = scene_revision(&rig.app).await;
    let zone = primary_zone(&rig.app).await;
    let (response, publications) = submit_members(
        &rig,
        json!([{"after": {"zone_id":zone["id"],"index":2,"output":strip("other", "ch7")}}]),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(publications, 0);
    assert_eq!(scene_revision(&rig.app).await, revision);
    assert_eq!(stored_active_layout(&rig), stored);
    assert_eq!(rig.state.domains.layout.current(), published);
}

#[tokio::test]
async fn a_member_edit_keeps_stored_layout_edits_that_were_never_applied() {
    let rig = rig_with_running_effect().await;
    let mut held_back = strip("strip-x", "ch7");
    "mock:held-back".clone_into(&mut held_back.device_id);
    let mut zones = active_layout().zones;
    zones.push(held_back);
    store_layout_edit(&rig, json!({ "name": "Renamed", "zones": zones })).await;

    assign(&rig, &strip_c_on_another_device(), 2).await;
    unassign(&rig, "strip-a").await;

    let stored = stored_active_layout(&rig);
    assert_eq!(stored.name, "Renamed");
    assert_eq!(
        output_ids(&stored),
        vec!["strip-a", "strip-b", "strip-c", "strip-x"],
        "the stored layout learns the light that arrived, keeps the one that left its zone, \
         and keeps its own"
    );
    let published = rig.state.domains.layout.current();
    assert_eq!(published.name, "Active", "the stored edit stays unapplied");
    assert_eq!(
        output_ids(&published),
        vec!["strip-a", "strip-b", "strip-c"]
    );
}

/// The live primary zone's state for one member, as a member edit names it.
async fn member_state(rig: &Rig, id: &str) -> serde_json::Value {
    let zone = primary_zone(&rig.app).await;
    let members = live_members(rig).await;
    let index = members
        .iter()
        .position(|output| output.id == id)
        .unwrap_or_else(|| panic!("{id} is a member"));
    json!({ "zone_id": zone["id"], "index": index, "output": members[index] })
}

#[tokio::test]
async fn a_member_edit_copies_placement_onto_a_stored_output_and_keeps_what_only_the_store_holds() {
    let rig = rig_with_running_effect().await;
    // A stored edit that was never applied: strip-b moved and dimmed, and
    // an output only the store holds.
    let mut zones = active_layout().zones;
    zones[1].position = NormalizedPosition::new(0.9, 0.9);
    zones[1].brightness = Some(0.5);
    let mut held_back = strip("strip-x", "ch7");
    "mock:held-back".clone_into(&mut held_back.device_id);
    held_back.brightness = Some(0.25);
    zones.push(held_back.clone());
    store_layout_edit(&rig, json!({ "zones": zones })).await;
    let stored_output = |id: &str| {
        stored_active_layout(&rig)
            .zones
            .into_iter()
            .find(|output| output.id == id)
            .unwrap_or_else(|| panic!("{id} is stored"))
    };

    // An edit that names strip-b and changes nothing about it leaves the
    // stored copy alone.
    let state = member_state(&rig, "strip-b").await;
    edit_members(&rig, json!([{ "before": state, "after": state }])).await;
    assert_eq!(
        output_in_layout(&stored_active_layout(&rig), "strip-b"),
        (0.9, 0.9)
    );
    assert_eq!(stored_output("strip-b").brightness, Some(0.5));

    // An edit that moves it carries the placement and nothing else.
    let before = member_state(&rig, "strip-b").await;
    let mut after = before.clone();
    after["output"]["position"] = json!({ "x": 0.3, "y": 0.3 });
    edit_members(&rig, json!([{ "before": before, "after": after }])).await;
    assert_eq!(
        output_in_layout(&stored_active_layout(&rig), "strip-b"),
        (0.3, 0.3)
    );
    assert_eq!(
        stored_output("strip-b").brightness,
        Some(0.5),
        "the stored brightness is not the zone's to overwrite"
    );
    assert_eq!(
        output_in_layout(&rig.state.domains.layout.current(), "strip-b"),
        (0.3, 0.3)
    );

    // An output the store already holds arrives in the zone: the store
    // takes where it landed and keeps the rest of its own copy.
    held_back.brightness = None;
    held_back.position = NormalizedPosition::new(0.6, 0.6);
    assign(&rig, &held_back, 2).await;
    assert_eq!(
        output_ids(&stored_active_layout(&rig)),
        vec!["strip-a", "strip-b", "strip-x"]
    );
    assert_eq!(
        output_in_layout(&stored_active_layout(&rig), "strip-x"),
        (0.6, 0.6)
    );
    assert_eq!(stored_output("strip-x").brightness, Some(0.25));
    assert_eq!(
        output_ids(&rig.state.domains.layout.current()),
        vec!["strip-a", "strip-b", "strip-x"]
    );
}

#[tokio::test]
async fn a_member_edit_in_a_scene_with_a_custom_led_zone_leaves_the_layout_alone() {
    let rig = rig_with_running_effect().await;
    let (created, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            "/api/v1/scene/zones".into(),
            json!({ "name": "Desk" }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let layout_before = rig.state.domains.layout.current();
    let stored_before = stored_active_layout(&rig);

    assign(&rig, &strip_c_on_another_device(), 2).await;
    unassign(&rig, "strip-a").await;

    assert_eq!(ids(&live_members(&rig).await), ["strip-b", "strip-c"]);
    assert_eq!(
        rig.state.domains.layout.current(),
        layout_before,
        "a scene with zones of its own keeps its members itself"
    );
    assert_eq!(stored_active_layout(&rig), stored_before);
    apply_preset(&rig).await;
    assert_eq!(
        ids(&live_members(&rig).await),
        ["strip-b", "strip-c"],
        "and they survive an apply on their own"
    );
}

/// A device with a ring of lights and a round panel, the shape of an AIO
/// pump.
fn pump_info() -> hypercolor_types::device::DeviceInfo {
    use hypercolor_types::device::{
        ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceFeatures,
        DeviceId, DeviceInfo, DeviceOrigin, DeviceTopologyHint, SegmentInfo,
    };
    let segment = |name: &str, led_count: u32, topology: DeviceTopologyHint| SegmentInfo {
        name: name.into(),
        led_count,
        topology,
        color_format: DeviceColorFormat::Rgb,
        layout_hint: None,
    };
    DeviceInfo {
        id: DeviceId::new(),
        name: "Pump".into(),
        vendor: "TestVendor".into(),
        family: DeviceFamily::named("test"),
        model: None,
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::native("test", "test", ConnectionType::Network),
        segments: vec![
            segment("Ring", 12, DeviceTopologyHint::Strip),
            segment(
                "Display",
                1,
                DeviceTopologyHint::Display {
                    width: 480,
                    height: 480,
                    circular: true,
                    format: hypercolor_types::device::DisplayFrameFormat::default(),
                },
            ),
        ],
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: 12,
            supports_direct: true,
            supports_brightness: false,
            has_display: true,
            display_resolution: Some((480, 480)),
            max_fps: 60,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

/// Register a pump. Returns its id and the id its outputs carry.
async fn connect_pump(rig: &Rig) -> (hypercolor_types::device::DeviceId, String) {
    let info = pump_info();
    let layout_device_id =
        hypercolor_core::device::DeviceLifecycleManager::canonical_layout_device_id(&info, None);
    let device_id = info.id;
    let _ = rig.state.device_registry.add(info).await;
    (device_id, layout_device_id)
}

/// Assign a device, or the named segments of it, to the live primary zone
/// the way Studio's "+" does.
async fn assign_device(rig: &Rig, device_id: &str, segments: &[&str]) {
    let response = rig
        .app
        .clone()
        .oneshot(empty_request("GET", "/api/v1/scene".into()))
        .await
        .expect("request should succeed");
    let revision = etag_revision(&response);
    let document = body_json(response).await;
    let zone = primary_zone(&rig.app).await;
    let mut request = json_request(
        "POST",
        "/api/v1/scene/members/edit".into(),
        json!({
            "scene_id": document["data"]["id"],
            "assignment": {
                "zone_id": zone["id"],
                "device_id": device_id,
                "segments": segments,
            },
        }),
    );
    request.headers_mut().insert(
        header::IF_MATCH,
        format!("\"{revision}\"").parse().expect("valid If-Match"),
    );
    let (assigned, _) = send(&rig.state, &rig.app, request).await;
    let status = assigned.status();
    let body = body_json(assigned).await;
    assert_eq!(status, StatusCode::OK, "the assignment answered {body}");
}

#[tokio::test]
async fn a_screen_assigned_beside_its_devices_lights_stays_through_layout_repair() {
    // A placed screen is in the layout its zone follows, under an
    // automatic id like its device's lights. The pass that repairs the
    // active layout's automatic outputs against what each connected device
    // reports, which every device connect and rescan runs, must leave it.
    use hypercolor_types::device::DeviceState;
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    let (device, pump) = connect_pump(&rig).await;
    let of_pump = |outputs: &[Output]| {
        outputs
            .iter()
            .filter(|output| output.device_id == pump)
            .filter_map(|output| output.zone_name.clone())
            .collect::<Vec<_>>()
    };
    assign_device(&rig, &pump, &[]).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["Ring"]);
    assign_device(&rig, &pump, &["Display"]).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["Ring", "Display"]);
    assert_eq!(
        of_pump(&rig.state.domains.layout.current().zones),
        ["Ring", "Display"]
    );

    assert!(
        rig.state
            .device_registry
            .set_state(&device, DeviceState::Connected)
            .await
    );
    let workflows = rig.state.domains.layout.test_workflows();
    drive(
        &rig.state,
        workflows.sync_active_layout_for_renderable_devices(
            rig.state.driver_host().discovery_runtime(),
            None,
        ),
    )
    .await;

    assert_eq!(
        of_pump(&rig.state.domains.layout.current().zones),
        ["Ring", "Display"],
        "the repair leaves a placed screen in the layout"
    );
    reapply_active_layout(&rig).await;
    leave_and_return(&rig, &gaming).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["Ring", "Display"]);
}

// ── The per-zone member routes ───────────────────────────────────────────
//
// `POST /scene/zones/{zone}/members` and `DELETE
// /scene/zones/{zone}/members/{member}` change the same memberships as the
// member edit route, so they reach the followed layout the same way.

/// Assign segments of a device through the zone's own member route.
/// Returns how many layouts the write published through the renderer.
async fn assign_through_zone_route(rig: &Rig, device_id: &str, segments: &[&str]) -> usize {
    let zone = primary_zone(&rig.app).await;
    let (assigned, published) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            format!(
                "/api/v1/scene/zones/{}/members",
                zone["id"].as_str().expect("zone id")
            ),
            json!({ "device_id": device_id, "segments": segments }),
        ),
    )
    .await;
    let status = assigned.status();
    let body = body_json(assigned).await;
    assert!(status.is_success(), "the assignment answered {body}");
    published
}

/// Take one member out through the zone's own member route.
async fn unassign_through_zone_route(rig: &Rig, member: &str) -> usize {
    let zone = primary_zone(&rig.app).await;
    let (unassigned, published) = send(
        &rig.state,
        &rig.app,
        empty_request(
            "DELETE",
            format!(
                "/api/v1/scene/zones/{}/members/{member}",
                zone["id"].as_str().expect("zone id")
            ),
        ),
    )
    .await;
    let status = unassigned.status();
    let body = body_json(unassigned).await;
    assert!(status.is_success(), "the unassignment answered {body}");
    published
}

#[tokio::test]
async fn a_device_assigned_through_the_zone_route_survives_every_realign() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    let (_, pump) = connect_pump(&rig).await;
    let revision = scene_revision(&rig.app).await;

    let published = assign_through_zone_route(&rig, &pump, &["Ring", "Display"]).await;

    assert_eq!(
        published, 0,
        "the layout changes in the scene commit, not in a publication of its own"
    );
    assert_eq!(
        scene_revision(&rig.app).await,
        revision + 1,
        "the zone and the layout it follows change in one commit"
    );
    let live = live_members(&rig).await;
    assert_eq!(
        live.iter()
            .map(|output| output.zone_name.as_deref())
            .collect::<Vec<_>>(),
        [Some("ch1"), Some("ch2"), Some("Ring"), Some("Display")],
        "the device's lights and its screen joined the zone"
    );
    // The published layout generates LED positions for the screen's one
    // cell, which this route leaves empty in the zone, so the two are
    // compared the way the store keeps them.
    assert_eq!(
        as_stored(&rig.state.domains.layout.current().zones),
        as_stored(&live),
        "the layout the zone follows holds them where the zone does"
    );
    assert_eq!(stored_active_layout(&rig).zones, as_stored(&live));
    let expected = ids(&live);
    assert_members_survive_every_realign(&rig, &gaming, &expected).await;
}

#[tokio::test]
async fn a_light_unassigned_through_the_zone_route_stays_in_the_rig_and_returns_at_the_next_realign()
 {
    let rig = rig_with_running_effect().await;
    let layout_before = rig.state.domains.layout.current();
    let revision = scene_revision(&rig.app).await;

    let published = unassign_through_zone_route(&rig, "strip-b").await;

    assert_eq!(published, 0);
    assert_eq!(scene_revision(&rig.app).await, revision + 1);
    assert_light_stays_in_the_rig_and_returns(&rig, &layout_before).await;
}

#[tokio::test]
async fn a_screen_unassigned_through_the_zone_route_stays_out_through_every_realign() {
    let rig = rig_with_running_effect().await;
    let gaming = create_named_scene(&rig, "Gaming").await;
    let (_, pump) = connect_pump(&rig).await;
    assign_through_zone_route(&rig, &pump, &["Ring", "Display"]).await;
    let screen = live_members(&rig)
        .await
        .into_iter()
        .find(|output| output.zone_name.as_deref() == Some("Display"))
        .expect("the screen is placed")
        .id;
    let kept: Vec<String> = live_members(&rig)
        .await
        .into_iter()
        .filter(|output| output.id != screen)
        .map(|output| output.id)
        .collect();
    let kept: Vec<&str> = kept.iter().map(String::as_str).collect();

    let published = unassign_through_zone_route(&rig, &screen).await;

    assert_eq!(published, 0);
    assert_eq!(ids(&live_members(&rig).await), kept);
    assert_eq!(ids(&rig.state.domains.layout.current().zones), kept);
    assert_eq!(ids(&stored_active_layout(&rig).zones), kept);
    assert_members_survive_every_realign(&rig, &gaming, &kept).await;
}

#[tokio::test]
async fn the_zone_routes_leave_the_layout_alone_in_a_scene_with_a_custom_led_zone() {
    let rig = rig_with_running_effect().await;
    let (created, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "POST",
            "/api/v1/scene/zones".into(),
            json!({ "name": "Desk" }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let (_, pump) = connect_pump(&rig).await;
    let layout_before = rig.state.domains.layout.current();
    let stored_before = stored_active_layout(&rig);

    assign_through_zone_route(&rig, &pump, &["Ring"]).await;
    unassign_through_zone_route(&rig, "strip-a").await;

    let live = live_members(&rig).await;
    assert_eq!(
        live.iter()
            .map(|output| output.zone_name.as_deref())
            .collect::<Vec<_>>(),
        [Some("ch2"), Some("Ring")]
    );
    assert_eq!(
        rig.state.domains.layout.current(),
        layout_before,
        "a scene with zones of its own keeps its members itself"
    );
    assert_eq!(stored_active_layout(&rig), stored_before);
    let expected = ids(&live);
    apply_preset(&rig).await;
    assert_eq!(
        ids(&live_members(&rig).await),
        expected,
        "and they survive an apply on their own"
    );
}

// ── The rig keeps its lights ─────────────────────────────────────────────

/// A backend that counts the disconnects it is asked for.
struct CountingBackend {
    disconnects: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl hypercolor_driver_api::DeviceBackend for CountingBackend {
    fn info(&self) -> hypercolor_driver_api::BackendInfo {
        hypercolor_driver_api::BackendInfo {
            id: "test".to_owned(),
            name: "Counting".to_owned(),
            description: "Counts disconnects".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(
        &self,
        _id: &hypercolor_types::device::DeviceId,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn disconnect(
        &self,
        _id: &hypercolor_types::device::DeviceId,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        self.disconnects
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn write_colors(
        &self,
        _id: &hypercolor_types::device::DeviceId,
        _colors: &[[u8; 3]],
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }
}

#[tokio::test]
async fn unassigning_a_devices_last_light_keeps_it_connected_and_its_screen_showing() {
    use hypercolor_types::device::DeviceState;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let rig = rig_with_running_effect().await;
    let info = pump_info();
    let device = info.id;
    let disconnects = Arc::new(AtomicUsize::new(0));
    rig.state
        .backend_manager
        .lock()
        .await
        .register_backend(Arc::new(CountingBackend {
            disconnects: Arc::clone(&disconnects),
        }));
    let _ = rig.state.device_registry.add(info.clone()).await;
    let runtime = rig.state.driver_host().discovery_runtime();
    let pump = {
        let mut lifecycle = runtime.lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device, &info, None);
        lifecycle
            .layout_device_id_for(device)
            .expect("the pump has a layout id")
            .to_owned()
    };
    // Its ring is in the zone and in the rig layout before it comes up,
    // as a device the rig already holds is when the daemon finds it.
    assign_through_zone_route(&rig, &pump, &["Ring"]).await;
    rig.state
        .backend_manager
        .lock()
        .await
        .connect_device("test", device, &pump)
        .await
        .expect("the pump connects");
    runtime
        .lifecycle_manager
        .lock()
        .await
        .on_connected(device)
        .expect("the pump is connected");
    assert!(
        rig.state
            .device_registry
            .set_state(&device, DeviceState::Connected)
            .await
    );
    // Its screen is in no zone and shows a face of its own.
    rig.state.domains.display.sync_connected_surfaces().await;
    let mut clock = effect("Clock");
    clock.category = EffectCategory::Display;
    clock.source = EffectSource::Html {
        path: "/tmp/Clock.html".into(),
    };
    register(&rig.state, &clock).await;
    let (faced, _) = send(
        &rig.state,
        &rig.app,
        json_request(
            "PUT",
            format!("/api/v1/displays/{device}/face"),
            json!({ "effect_id": clock.id.to_string(), "scope": "scene" }),
        ),
    )
    .await;
    let status = faced.status();
    let body = body_json(faced).await;
    assert_eq!(status, StatusCode::OK, "the face write answered {body}");
    let ring = live_members(&rig)
        .await
        .into_iter()
        .find(|output| output.device_id == pump)
        .expect("the ring is in the zone")
        .id;

    unassign_through_zone_route(&rig, &ring).await;

    assert!(
        live_members(&rig)
            .await
            .iter()
            .all(|output| output.device_id != pump),
        "the ring left the zone"
    );
    assert_eq!(
        disconnects.load(Ordering::Relaxed),
        0,
        "the device is not disconnected"
    );
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(device),
        Some(DeviceState::Connected)
    );
    assert!(
        rig.state
            .domains
            .layout
            .current()
            .zones
            .iter()
            .any(|output| output.id == ring),
        "its ring stays in the rig layout, which is what keeps its device targeted"
    );
    assert_eq!(
        rig.state
            .device_registry
            .get(&device)
            .await
            .map(|tracked| tracked.state),
        Some(DeviceState::Connected)
    );
    rig.state.domains.display.sync_connected_surfaces().await;
    let manager = rig.state.scene_manager.snapshot().await;
    assert!(
        manager
            .screen_surfaces()
            .values()
            .any(|surface| surface.device_id == device && surface.connected),
        "its screen can still take frames"
    );
    assert!(
        manager.resolved_zones().iter().any(|zone| zone
            .display_target
            .as_ref()
            .is_some_and(|target| target.device_id == device)
            && !zone.layers.is_empty()),
        "and its face is still in the render list"
    );
}

#[tokio::test]
async fn a_light_assigned_again_is_the_output_the_rig_layout_already_holds() {
    // A stored layout names its outputs as it likes. A light that left
    // its zone is still in the rig under that name, so putting the device
    // back means that output, not a second one minted beside it.
    let rig = rig_with_running_effect().await;
    let (_, pump) = connect_pump(&rig).await;
    let mut ring = strip("pump-ring", "Ring");
    ring.device_id.clone_from(&pump);
    ring.position = NormalizedPosition::new(0.7, 0.2);
    let mut zones = active_layout().zones;
    zones.push(ring);
    store_layout_edit(&rig, json!({ "zones": zones })).await;
    reapply_active_layout(&rig).await;
    let of_pump = |outputs: &[Output]| {
        outputs
            .iter()
            .filter(|output| output.device_id == pump)
            .map(|output| output.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(of_pump(&live_members(&rig).await), ["pump-ring"]);

    // Through the member edit route, the way Studio's "+" does.
    unassign(&rig, "pump-ring").await;
    assert!(of_pump(&live_members(&rig).await).is_empty());
    assign_device(&rig, &pump, &[]).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["pump-ring"]);
    assert_eq!(
        of_pump(&rig.state.domains.layout.current().zones),
        ["pump-ring"]
    );
    assert_eq!(
        output_in_layout(&rig.state.domains.layout.current(), "pump-ring"),
        (0.7, 0.2),
        "it comes back where the rig holds it"
    );

    // And through the zone's own member routes.
    unassign_through_zone_route(&rig, "pump-ring").await;
    assert!(of_pump(&live_members(&rig).await).is_empty());
    assign_through_zone_route(&rig, &pump, &["Ring"]).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["pump-ring"]);
    assert_eq!(of_pump(&stored_active_layout(&rig).zones), ["pump-ring"]);
    reapply_active_layout(&rig).await;
    assert_eq!(of_pump(&live_members(&rig).await), ["pump-ring"]);
}
