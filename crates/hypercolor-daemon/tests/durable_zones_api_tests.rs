//! Zones belong to the rig, over the REST API: a zone keeps its id and its
//! members under every scene, and a scene covers the zones it has looks for.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::AppState;
use hypercolor_types::spatial::{LedTopology, NormalizedPosition, Output, StripDirection};
use serde_json::{Value, json};
use tower::ServiceExt;

/// A daemon with three strips, each on a device of its own: `desk`, `shelf`,
/// and `couch`.
struct Home {
    state: Arc<AppState>,
    app: axum::Router,
    tempdir: tempfile::TempDir,
    layout: String,
    _layouts: LayoutPublisher,
}

/// Publishes queued layout changes, the render thread's part of a layout
/// transaction, so a test can apply a layout.
struct LayoutPublisher(tokio::task::JoinHandle<()>);

impl Drop for LayoutPublisher {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn strip(id: &str, x: f32) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: format!("mock:{id}"),
        zone_name: None,
        position: NormalizedPosition::new(x, 0.5),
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

impl Home {
    /// One zone, which follows the active layout and holds every strip.
    async fn new() -> Self {
        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let state = Arc::new(AppState::new_with_data_dir(tempdir.path().to_path_buf()));
        let executor = state.layout_publication_test_executor();
        let layouts = LayoutPublisher(tokio::spawn(async move {
            loop {
                executor
                    .execute_next_layout_publication()
                    .await
                    .expect("layout publication should succeed");
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }));
        let mut home = Self {
            app: api::build_router(Arc::clone(&state), None),
            state,
            tempdir,
            layout: String::new(),
            _layouts: layouts,
        };
        let created = home
            .post("/api/v1/layouts", json!({ "name": "Home" }))
            .await;
        home.layout = text(&created["id"]);
        let outputs = [strip("desk", 0.2), strip("shelf", 0.5), strip("couch", 0.8)];
        home.ok(
            Method::PUT,
            &format!("/api/v1/layouts/{}", home.layout),
            json!({ "zones": outputs }),
        )
        .await;
        home.apply_layout().await;
        home
    }

    /// The same strips in two zones: the primary one, and `Theater` with the
    /// couch in it. Returns the theater's id.
    async fn with_theater() -> (Self, String) {
        let home = Self::new().await;
        let theater = home.create_zone("Theater").await;
        home.post(
            &format!("/api/v1/scene/zones/{theater}/members"),
            json!({ "device_id": "mock:couch", "segments": [] }),
        )
        .await;
        (home, theater)
    }

    async fn call(&self, method: Method, uri: &str, body: Value) -> (StatusCode, Value) {
        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(body)
            .expect("request should build");
        let response = self
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("request should run");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("response body should read");
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    async fn ok(&self, method: Method, uri: &str, body: Value) -> Value {
        let (status, value) = self.call(method, uri, body).await;
        assert!(status.is_success(), "{uri} answered {status}: {value}");
        value["data"].clone()
    }

    async fn get(&self, uri: &str) -> Value {
        self.ok(Method::GET, uri, Value::Null).await
    }

    async fn post(&self, uri: &str, body: Value) -> Value {
        self.ok(Method::POST, uri, body).await
    }

    async fn apply_layout(&self) {
        self.post(&format!("/api/v1/layouts/{}/apply", self.layout), json!({}))
            .await;
    }

    async fn create_zone(&self, name: &str) -> String {
        let created = self
            .post("/api/v1/scene/zones", json!({ "name": name }))
            .await;
        text(&created["id"])
    }

    async fn zone(&self, id: &str) -> Value {
        self.get(&format!("/api/v1/scene/zones/{id}")).await
    }

    async fn primary(&self) -> String {
        let document = self.get("/api/v1/scene").await;
        let primary = document["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .find(|zone| zone["role"] == "primary")
            .expect("a rig has a primary zone");
        text(&primary["id"])
    }
}

fn text(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

fn members(zone: &Value) -> Vec<String> {
    zone["members"]
        .as_array()
        .expect("a zone lists its members")
        .iter()
        .map(|member| text(&member["name"]))
        .collect()
}

/// The primary zone follows the active layout again once the last custom
/// zone is gone, and that layout still describes the rig as it was before it
/// was split. The zone on screen wins: only the deleted zone's strip moves,
/// and it ends up in no zone.
#[tokio::test]
async fn deleting_the_last_custom_zone_leaves_every_other_output_where_it_was() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    let mut placements = home.zone(&primary).await["layout"]["placements"].clone();
    placements[0]["position"]["x"] = json!(0.125);
    home.ok(
        Method::PUT,
        &format!("/api/v1/scene/zones/{primary}/layout"),
        json!({ "placements": placements }),
    )
    .await;
    let before = home.zone(&primary).await;
    assert_eq!(members(&before), ["desk", "shelf"]);

    home.ok(
        Method::DELETE,
        &format!("/api/v1/scene/zones/{theater}"),
        Value::Null,
    )
    .await;

    let after = home.zone(&primary).await;
    assert_eq!(after["members"], before["members"]);
    assert_eq!(after["layout"], before["layout"]);
    let layout = home.get(&format!("/api/v1/layouts/{}", home.layout)).await;
    let held = layout["zones"]
        .as_array()
        .expect("a layout lists its outputs")
        .iter()
        .map(|output| (text(&output["id"]), output["position"]["x"].clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        held,
        [
            ("desk".to_owned(), json!(0.125)),
            ("shelf".to_owned(), json!(0.5)),
        ],
        "the layout the zone follows from now on is the zone"
    );

    home.apply_layout().await;
    let reapplied = home.zone(&primary).await;
    assert_eq!(reapplied["members"], before["members"]);
    assert_eq!(reapplied["layout"], before["layout"]);

    let exclusions =
        std::fs::read_to_string(home.tempdir.path().join("layout-auto-exclusions.json"))
            .expect("the couch is remembered as taken out");
    assert!(
        exclusions.contains("mock:couch") && !exclusions.contains("mock:desk"),
        "discovery puts back neither strip: {exclusions}"
    );
}
