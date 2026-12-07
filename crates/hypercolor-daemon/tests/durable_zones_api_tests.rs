//! Zones belong to the rig, over the REST API: a zone keeps its id and its
//! members under every scene, and a scene covers the zones it has looks for.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use hypercolor_core::bus::TimestampedEvent;
use hypercolor_core::effect::EffectEntry;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::AppState;
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource, EffectState,
};
use hypercolor_types::event::{HypercolorEvent, ZoneChangeKind};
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

impl Home {
    /// Install an effect with one control, `speed`.
    async fn effect(&self, name: &str) -> EffectId {
        let metadata = EffectMetadata {
            id: EffectId::new(uuid::Uuid::now_v7()),
            name: name.to_owned(),
            author: "test".to_owned(),
            version: "0.1.0".to_owned(),
            description: name.to_owned(),
            category: EffectCategory::Ambient,
            tags: Vec::new(),
            controls: vec![ControlDefinition {
                id: "speed".to_owned(),
                name: "Speed".to_owned(),
                kind: ControlKind::Number,
                control_type: ControlType::Slider,
                default_value: ControlValue::Float(0.25),
                min: Some(0.0),
                max: Some(1.0),
                step: None,
                labels: Vec::new(),
                group: None,
                tooltip: None,
                aspect_lock: None,
                preview_source: None,
                binding: None,
            }],
            presets: Vec::new(),
            audio_reactive: false,
            screen_reactive: false,
            input_reactive: false,
            source: EffectSource::Native {
                path: format!("builtin/{name}").into(),
            },
            license: None,
        };
        let id = metadata.id;
        let _ = self
            .state
            .domains
            .effects
            .register(EffectEntry {
                source_path: format!("/tmp/{name}").into(),
                metadata,
                modified: std::time::SystemTime::now(),
                state: EffectState::Loading,
            })
            .await;
        id
    }

    /// Put an effect in a zone, by the effect's name.
    async fn apply(&self, effect: &str, zone: &str) -> Value {
        self.post(
            &format!("/api/v1/effects/{effect}/apply"),
            json!({ "zone": zone }),
        )
        .await
    }

    /// What every zone of the rig shows, by zone name: the scene that owns
    /// it, and its effect.
    async fn shown(&self) -> Vec<(String, String, Option<String>)> {
        let zones = self.get("/api/v1/scene/zones").await;
        zones["items"]
            .as_array()
            .expect("zone items")
            .iter()
            .map(|zone| {
                (
                    text(&zone["name"]),
                    text(&zone["scene"]["name"]),
                    zone["effect"]["name"].as_str().map(ToOwned::to_owned),
                )
            })
            .collect()
    }

    /// A stored scene's document without the revision, which every commit
    /// moves.
    async fn saved(&self, scene: &str) -> Value {
        let mut document = self.get(&format!("/api/v1/scenes/{scene}")).await;
        document
            .as_object_mut()
            .expect("a scene document")
            .remove("revision");
        document
    }

    /// The scene store as it is on disk.
    fn scene_store(&self) -> Vec<u8> {
        std::fs::read(self.tempdir.path().join("scenes.json")).expect("the scene store is written")
    }
}

/// A scene event reduced to what a client of the live scene acts on.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Zone(String, ZoneChangeKind),
    Active(String),
}

/// The zone changes and scene switches published since `events` subscribed.
fn seen(events: &mut tokio::sync::broadcast::Receiver<TimestampedEvent>) -> Vec<Seen> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|timestamped| match timestamped.event {
            HypercolorEvent::ZoneChanged { zone_id, kind, .. } => {
                Some(Seen::Zone(zone_id.to_string(), kind))
            }
            HypercolorEvent::ActiveSceneChanged { current_name, .. } => {
                Some(Seen::Active(current_name))
            }
            _ => None,
        })
        .collect()
}

fn row(zone: &str, scene: &str, effect: Option<&str>) -> (String, String, Option<String>) {
    (
        zone.to_owned(),
        scene.to_owned(),
        effect.map(ToOwned::to_owned),
    )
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

/// A remote control keeps the id of the zone it drives, and nothing about
/// that zone's identity is a scene's business.
#[tokio::test]
async fn a_zone_id_read_before_a_switch_addresses_the_same_zone_after_it() {
    let (home, theater) = Home::with_theater().await;
    let aurora = home.effect("Aurora").await;
    home.apply("Aurora", &theater).await;
    let before = home.zone(&theater).await;
    assert_eq!(before["scene"]["name"], "Default");
    let work = home.post("/api/v1/scenes", json!({ "name": "Work" })).await;
    let mut events = home.state.event_bus.subscribe_all();

    let scene = format!("/api/v1/scenes/{}/activate", text(&work["id"]));
    home.post(&scene, json!({})).await;

    let after = home.zone(&theater).await;
    for field in ["id", "name", "role", "color", "members", "layout"] {
        assert_eq!(after[field], before[field], "{field}");
    }
    assert_eq!(after["layers"], json!([]), "the new scene shows nothing");
    assert_eq!(
        after["scene"],
        json!({ "id": work["id"], "name": "Work", "mutation_mode": "live" })
    );
    let primary = home.primary().await;
    assert_eq!(
        seen(&mut events),
        [
            Seen::Active("Work".to_owned()),
            Seen::Zone(primary, ZoneChangeKind::Updated),
            Seen::Zone(theater.clone(), ZoneChangeKind::Updated),
        ]
    );

    let patched = home
        .ok(
            Method::PATCH,
            &format!("/api/v1/scene/zones/{theater}"),
            json!({ "brightness": 0.5 }),
        )
        .await;
    assert_eq!(patched["id"], json!(theater));
    home.apply("Aurora", &theater).await;
    home.post("/api/v1/scene/deactivate", Value::Null).await;

    let back = home.zone(&theater).await;
    assert_eq!(back, before, "the edits went into the scene that was on");
    let work = home.saved(&text(&work["id"])).await;
    let look = work["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .find(|zone| zone["id"] == json!(theater))
        .expect("the scene covers the theater");
    assert_eq!(look["brightness"], json!(0.5));
    assert_eq!(
        look["layers"][0]["source"]["effect_id"],
        json!(aurora.to_string())
    );
    assert_eq!(look["scene"]["name"], "Work");
}
