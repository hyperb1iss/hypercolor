//! Zones belong to the rig, over the REST API: a zone keeps its id and its
//! members under every scene, and a scene covers the zones it has looks for.

use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use hypercolor_core::bus::TimestampedEvent;
use hypercolor_core::effect::EffectEntry;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::AppState;
use hypercolor_daemon::zone_layout_preview::ZoneLayoutPreviewOwner;
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource, EffectState,
};
use hypercolor_types::event::{HypercolorEvent, ZoneChangeKind};
use hypercolor_types::scene::ZoneId;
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
            network: hypercolor_types::effect_network::EffectNetwork::default(),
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

impl Home {
    /// Move members with the edit route, replaying `layer_moves` when given.
    async fn edit_members(&self, changes: Value, layer_moves: Option<Value>) -> Value {
        let live = self.get("/api/v1/scene").await;
        let mut request = json!({ "scene_id": live["id"], "changes": changes });
        if let Some(layer_moves) = layer_moves {
            request["layer_moves"] = layer_moves;
        }
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/scene/members/edit")
            .header(http::header::CONTENT_TYPE, "application/json")
            .header(http::header::IF_MATCH, format!("\"{}\"", live["revision"]))
            .body(Body::from(request.to_string()))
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
        let value: Value = serde_json::from_slice(&bytes).expect("a JSON body");
        assert!(status.is_success(), "the edit answered {status}: {value}");
        value["data"].clone()
    }
}

/// A receipt's layer moves, the other way around.
fn reversed(layer_moves: &Value) -> Value {
    layer_moves
        .as_array()
        .expect("a receipt lists its layer moves")
        .iter()
        .rev()
        .map(|moved| {
            json!({
                "layer_id": moved["layer_id"],
                "from": moved["to"],
                "to": moved["from"],
                "scope_before": moved["scope_after"],
                "scope_after": moved["scope_before"],
            })
        })
        .collect()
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

/// Save what the theater shows, put it on by name, and drive the theater
/// while the saved scene is locked. The saved scene never changes, and the
/// rest of the rig never notices.
#[tokio::test]
async fn a_theater_look_is_driven_while_it_is_locked_and_never_rewritten() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for effect in ["Aurora", "Ember", "Tide"] {
        home.effect(effect).await;
    }
    home.apply("Ember", &primary).await;
    home.apply("Aurora", &theater).await;
    let movie = home
        .post(
            "/api/v1/scenes/snapshot",
            json!({ "name": "Movie Night", "zones": [" theater "] }),
        )
        .await;
    assert_eq!(movie["covers"], json!([theater]));
    assert_eq!(movie["active_zones"], json!([]));
    assert_eq!(movie["mutation_mode"], "snapshot");
    assert!(
        movie.get("layout_id").is_none(),
        "a look without the primary zone says nothing about the layout"
    );
    home.apply("Tide", &theater).await;
    let movie_id = text(&movie["id"]);
    let saved = home.saved(&movie_id).await;
    let store = home.scene_store();
    let unchanged = async |step: &str| {
        assert_eq!(home.saved(&movie_id).await, saved, "{step}");
        assert_eq!(home.scene_store(), store, "{step}: the store's bytes");
    };
    let desk = home.zone(&primary).await;
    let mut events = home.state.event_bus.subscribe_all();

    let activated = home
        .post("/api/v1/scenes/Movie%20Night/activate", json!({}))
        .await;
    assert_eq!(activated["layout"]["applied"], false);
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Default", Some("Ember")),
            row("Theater", "Movie Night", Some("Aurora")),
        ]
    );
    assert_eq!(home.zone(&primary).await, desk);
    assert_eq!(
        home.zone(&theater).await["scene"]["mutation_mode"],
        "snapshot"
    );
    let listed = home.get("/api/v1/scenes").await;
    assert_eq!(listed["items"][0]["active_zones"], json!([theater]));
    assert_eq!(
        seen(&mut events),
        [
            Seen::Active("Movie Night".to_owned()),
            Seen::Zone(theater.clone(), ZoneChangeKind::Updated),
        ],
        "only the theater changed hands"
    );
    unchanged("activation").await;

    for (patch, field) in [
        (json!({ "enabled": false }), "enabled"),
        (json!({ "enabled": true, "brightness": 0.25 }), "brightness"),
    ] {
        let uri = format!("/api/v1/scene/zones/{theater}");
        let patched = home.ok(Method::PATCH, &uri, patch.clone()).await;
        assert_eq!(patched[field], patch[field]);
        assert_eq!(home.zone(&theater).await[field], patch[field]);
        assert_eq!(
            seen(&mut events),
            [Seen::Zone(theater.clone(), ZoneChangeKind::Updated)]
        );
        unchanged(field).await;
    }

    let layer = text(&home.zone(&theater).await["layers"][0]["id"]);
    for (method, path, body) in [
        (
            Method::PATCH,
            format!("layers/{layer}/controls"),
            json!({ "values": { "speed": { "kind": "float", "value": 0.75 } } }),
        ),
        (
            Method::POST,
            "layers".to_owned(),
            json!({ "source": { "type": "color_fill", "rgba": [1.0, 0.0, 0.0, 1.0] } }),
        ),
    ] {
        let uri = format!("/api/v1/scene/zones/{theater}/{path}");
        let (status, refused) = home.call(method, &uri, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {refused}");
    }
    let clear = json!({ "zone": theater });
    let (status, _) = home.call(Method::POST, "/api/v1/scene/clear", clear).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(seen(&mut events), []);

    let applied = home.apply("Ember", &theater).await;
    assert_eq!(applied["zone"]["scene"]["name"], "Default");
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Default", Some("Ember")),
            row("Theater", "Default", Some("Ember")),
        ],
        "the locked scene let go of the zone"
    );
    assert_eq!(
        seen(&mut events),
        [
            Seen::Active("Default".to_owned()),
            Seen::Zone(theater.clone(), ZoneChangeKind::Updated),
        ],
        "one switch and one change, although the zone changed hands first"
    );
    assert_eq!(home.zone(&primary).await, desk);
    unchanged("an effect").await;
}

/// Zones are handed back one by one, each to the scene beneath the one that
/// owns it, whichever scene is on top.
#[tokio::test]
async fn one_zone_is_deactivated_and_the_rest_stay() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for effect in ["Aurora", "Ember"] {
        home.effect(effect).await;
    }
    for zone in [&primary, &theater] {
        home.apply("Aurora", zone).await;
    }
    let whole = home
        .post("/api/v1/scenes/snapshot", json!({ "name": "Everything" }))
        .await;
    assert_eq!(whole["covers"], json!([primary, theater]));
    assert!(whole["layout_id"].is_string(), "it has the primary zone");
    for zone in [&primary, &theater] {
        home.apply("Ember", zone).await;
    }
    home.post("/api/v1/scenes/Everything/activate", json!({}))
        .await;
    let mut events = home.state.event_bus.subscribe_all();

    let document = home
        .post("/api/v1/scene/deactivate", json!({ "zones": ["Theater"] }))
        .await;
    assert_eq!(document["name"], "Everything", "it is still on");
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Everything", Some("Aurora")),
            row("Theater", "Default", Some("Ember")),
        ]
    );
    assert_eq!(
        seen(&mut events),
        [Seen::Zone(theater.clone(), ZoneChangeKind::Updated)]
    );
    home.post("/api/v1/scene/deactivate", json!({ "zones": [theater] }))
        .await;
    assert_eq!(seen(&mut events), [], "it is back already");

    // A scene on for the theater alone goes back on from under another one.
    home.post(
        "/api/v1/scenes/Everything/activate",
        json!({ "zones": ["theater"] }),
    )
    .await;
    home.post(
        "/api/v1/scenes",
        json!({ "name": "Work", "zones": [primary] }),
    )
    .await;
    home.post("/api/v1/scenes/Work/activate", json!({})).await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Work", None),
            row("Theater", "Everything", Some("Aurora")),
        ]
    );
    home.post("/api/v1/scene/deactivate", json!({ "zones": ["Theater"] }))
        .await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Work", None),
            row("Theater", "Default", Some("Ember")),
        ]
    );
}

/// Dimming a zone and then picking an effect is two requests, and the first
/// may land on a locked scene that the second takes the zone off.
#[tokio::test]
async fn an_effect_keeps_the_brightness_of_the_zone_it_takes_off_a_locked_scene() {
    let (home, theater) = Home::with_theater().await;
    for effect in ["Aurora", "Ember"] {
        home.effect(effect).await;
    }
    home.apply("Aurora", &theater).await;
    home.post(
        "/api/v1/scenes/snapshot",
        json!({ "name": "Movie Night", "zones": ["Theater"] }),
    )
    .await;
    home.post("/api/v1/scenes/Movie%20Night/activate", json!({}))
        .await;
    home.ok(
        Method::PATCH,
        &format!("/api/v1/scene/zones/{theater}"),
        json!({ "brightness": 0.25 }),
    )
    .await;

    home.apply("Ember", &theater).await;
    let zone = home.zone(&theater).await;
    assert_eq!(zone["scene"]["name"], "Default");
    assert_eq!(zone["brightness"], json!(0.25));
    let saved = home.saved("Movie%20Night").await;
    assert_eq!(saved["zones"][0]["brightness"], json!(1.0));
}

/// Two saved scenes are on, one over the other. Deactivating shows the one
/// beneath, and putting the Default scene on takes off both.
#[tokio::test]
async fn returning_to_default_takes_off_every_saved_scene() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for effect in ["Aurora", "Ember"] {
        home.effect(effect).await;
    }
    for zone in [&primary, &theater] {
        home.apply("Aurora", zone).await;
    }
    for name in ["First", "Second"] {
        home.post("/api/v1/scenes/snapshot", json!({ "name": name }))
            .await;
    }
    for zone in [&primary, &theater] {
        home.apply("Ember", zone).await;
    }
    let both_on = async || {
        for name in ["First", "Second"] {
            home.post(&format!("/api/v1/scenes/{name}/activate"), json!({}))
                .await;
        }
    };

    both_on().await;
    let beneath = home.post("/api/v1/scene/deactivate", Value::Null).await;
    assert_eq!(beneath["name"], "First");

    both_on().await;
    home.post(
        "/api/v1/scenes/default/activate",
        json!({ "zones": ["Theater"] }),
    )
    .await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Second", Some("Aurora")),
            row("Theater", "Default", Some("Ember")),
        ]
    );

    home.post("/api/v1/scenes/default/activate", json!({}))
        .await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Default", Some("Ember")),
            row("Theater", "Default", Some("Ember")),
        ]
    );
    let live = home.get("/api/v1/scene").await;
    assert_eq!(live["name"], "Default");
}

/// `zones` takes ids and exact names, and a request that names a zone the
/// rig or the scene does not have changes nothing.
#[tokio::test]
async fn zones_are_named_exactly_or_refused() {
    let (home, theater) = Home::with_theater().await;
    let look = json!({ "name": "Theater Look", "zones": [theater] });
    home.post("/api/v1/scenes", look).await;
    let revision = home.state.scene_manager.revision();
    let activate = "/api/v1/scenes/Theater%20Look/activate";

    for (uri, body, says) in [
        (
            activate,
            json!({ "zones": ["theat"] }),
            "no zone matches 'theat' (did you mean 'Theater'?); zones: Main, Theater",
        ),
        (activate, json!({ "zones": [] }), "name at least one zone"),
        (activate, json!({ "zones": ["Main"] }), "does not cover"),
        (
            "/api/v1/scene/deactivate",
            json!({ "zones": ["Hallway"] }),
            "no zone matches 'Hallway'; zones: Main, Theater",
        ),
        (
            "/api/v1/scenes/snapshot",
            json!({ "name": "Nothing", "zones": [] }),
            "name at least one zone",
        ),
        (
            "/api/v1/scenes",
            json!({ "name": "Nowhere", "zones": [uuid::Uuid::now_v7()] }),
            "no zone matches",
        ),
    ] {
        let (status, refused) = home.call(Method::POST, uri, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["error"]["details"]["field"], "zones", "{refused}");
        let message = text(&refused["error"]["message"]);
        assert!(message.contains(says), "{message}");
    }
    assert_eq!(home.state.scene_manager.revision(), revision);
}

/// What a zone is stays editable under a locked scene, is the same in every
/// scene, and changes nothing a saved scene shows.
#[tokio::test]
async fn zones_are_renamed_and_members_move_while_a_locked_scene_is_active() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    home.effect("Aurora").await;
    home.apply("Aurora", &theater).await;
    let locked = home
        .post("/api/v1/scenes/snapshot", json!({ "name": "Locked" }))
        .await;
    let locked_id = text(&locked["id"]);
    home.post("/api/v1/scenes/Locked/activate", json!({})).await;
    let looks = async || {
        home.saved(&locked_id).await["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .map(|zone| {
                [
                    zone["id"].clone(),
                    zone["layers"].clone(),
                    zone["brightness"].clone(),
                    zone["enabled"].clone(),
                ]
            })
            .collect::<Vec<_>>()
    };
    let before = looks().await;
    let mut events = home.state.event_bus.subscribe_all();

    home.ok(
        Method::PATCH,
        &format!("/api/v1/scene/zones/{theater}"),
        json!({ "name": "Cinema" }),
    )
    .await;
    assert_eq!(
        seen(&mut events),
        [Seen::Zone(theater.clone(), ZoneChangeKind::Updated)]
    );
    home.post(
        &format!("/api/v1/scene/zones/{theater}/members"),
        json!({ "device_id": "mock:shelf", "segments": [] }),
    )
    .await;
    let changed = seen(&mut events);
    assert!(
        changed.contains(&Seen::Zone(theater.clone(), ZoneChangeKind::Updated)),
        "{changed:?}"
    );
    assert_eq!(members(&home.zone(&primary).await), ["desk"]);
    assert_eq!(members(&home.zone(&theater).await), ["couch", "shelf"]);
    let member = home.zone(&theater).await["members"]
        .as_array()
        .expect("members")
        .iter()
        .find(|member| member["name"] == "shelf")
        .map(|member| text(&member["id"]))
        .expect("the shelf is in the zone");
    home.ok(
        Method::DELETE,
        &format!("/api/v1/scene/zones/{theater}/members/{member}"),
        Value::Null,
    )
    .await;
    assert_eq!(looks().await, before, "the saved scene shows what it did");

    let stored = home.saved(&locked_id).await;
    assert_eq!(stored["zones"][1]["name"], "Cinema", "in every scene");
    home.post("/api/v1/scene/deactivate", Value::Null).await;
    let after = home.zone(&theater).await;
    assert_eq!(after["name"], "Cinema");
    assert_eq!(members(&after), ["couch"]);
}

/// A scene document is replaced for what it shows. The zone fields in it are
/// the rig's, and a client that rewrites them changes nothing.
#[tokio::test]
async fn replacing_a_scene_writes_looks_and_leaves_the_rig_alone() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    let scene = home.post("/api/v1/scenes", json!({ "name": "Work" })).await;
    let uri = format!("/api/v1/scenes/{}", text(&scene["id"]));
    let rig = [home.zone(&primary).await, home.zone(&theater).await];

    let mut document = home.get(&uri).await;
    document["zones"][0]["name"] = json!("Renamed");
    document["zones"][0]["color"] = json!("#ff00ff");
    document["zones"][0]["members"] = json!([]);
    document["zones"][0]["layout"] = Value::Null;
    document["zones"][0]["role"] = json!("custom");
    document["zones"][0]["brightness"] = json!(0.5);
    let by_name = json!({
        "name": "THEATER",
        "enabled": false,
        "brightness": 1.0,
        "layers": [{ "source": { "type": "color_fill", "rgba": [0.0, 0.0, 1.0, 1.0] } }]
    });
    document["zones"][1] = by_name;
    let replaced = home.ok(Method::PUT, &uri, document.clone()).await;

    assert_eq!(replaced["zones"][0]["name"], "Main");
    assert_eq!(replaced["zones"][0]["members"], rig[0]["members"]);
    assert_eq!(replaced["zones"][0]["role"], "primary");
    assert_eq!(replaced["zones"][0]["brightness"], json!(0.5));
    assert_eq!(replaced["zones"][1]["id"], json!(theater));
    assert_eq!(replaced["zones"][1]["enabled"], false);
    assert_eq!(
        [home.zone(&primary).await, home.zone(&theater).await],
        rig,
        "neither the rig nor the live scene changed"
    );

    let mut partial = home.get(&uri).await;
    partial["zones"].as_array_mut().expect("zones").remove(0);
    home.ok(Method::PUT, &uri, partial).await;
    let listed = home.get("/api/v1/scenes").await;
    assert_eq!(
        listed["items"][0]["covers"],
        json!([theater]),
        "a zone left out is one the scene stops covering"
    );

    let mut unknown = home.get(&uri).await;
    unknown["zones"][0]["name"] = json!("Hallway");
    unknown["zones"][0]
        .as_object_mut()
        .expect("a zone")
        .remove("id");
    let (status, refused) = home.call(Method::PUT, &uri, unknown).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let message = text(&refused["error"]["message"]);
    assert!(
        message.contains("Hallway") && message.contains("POST /api/v1/scene/zones"),
        "{message}"
    );
}

/// Every `{zone}` path segment takes a lighting zone's exact name as well as
/// its id, so a script can say which zone it means.
#[tokio::test]
async fn a_zone_is_addressed_by_name_in_a_path() {
    let (home, theater) = Home::with_theater().await;
    home.ok(
        Method::PATCH,
        &format!("/api/v1/scene/zones/{theater}"),
        json!({ "name": "Home Theater" }),
    )
    .await;

    let uri = "/api/v1/scene/zones/home%20theater";
    assert_eq!(home.get(uri).await["id"], json!(theater));
    let patched = home
        .ok(Method::PATCH, uri, json!({ "enabled": false }))
        .await;
    assert_eq!(patched["id"], json!(theater));
    let layers = home
        .post(
            &format!("{uri}/layers"),
            json!({ "source": { "type": "color_fill", "rgba": [1.0, 0.0, 0.0, 1.0] } }),
        )
        .await;
    assert_eq!(layers["id"], json!(theater));
    let (status, missing) = home
        .call(Method::GET, "/api/v1/scene/zones/Theater", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a part of a name: {missing}");
    assert_eq!(missing["error"]["code"], "zone_not_found");
}

/// A playlist moves on by itself, so it waits for a zone a locked scene was
/// given after the playlist started.
#[tokio::test]
async fn a_running_playlist_leaves_a_locked_scene_alone() {
    let home = Home::new().await;
    for effect in ["Aurora", "Ember", "Tide"] {
        home.effect(effect).await;
    }
    let primary = home.primary().await;
    home.apply("Tide", &primary).await;
    home.post("/api/v1/scenes/snapshot", json!({ "name": "Movie Night" }))
        .await;
    let item = |effect: &str| json!({ "target": { "type": "effect", "effect": effect }, "duration_ms": 20 });
    let playlist = home
        .post(
            "/api/v1/library/playlists",
            json!({
                "name": "Cycle",
                "loop_enabled": true,
                "items": [item("Aurora"), item("Ember")]
            }),
        )
        .await;
    let playlist = format!("/api/v1/library/playlists/{}", text(&playlist["id"]));
    home.post(&format!("{playlist}/activate"), Value::Null)
        .await;

    home.post("/api/v1/scenes/Movie%20Night/activate", json!({}))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(
        home.shown().await,
        [row("Main", "Movie Night", Some("Tide"))],
        "ten turns of the playlist later"
    );

    home.post("/api/v1/scene/deactivate", Value::Null).await;
    let mut played = std::collections::BTreeSet::new();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while played.len() < 2 {
            played.extend(home.shown().await.into_iter().filter_map(|row| row.2));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the playlist goes on where it was");
    home.post("/api/v1/scenes/Movie%20Night/activate", json!({}))
        .await;
    home.post(&format!("{playlist}/activate"), Value::Null)
        .await;
    assert_eq!(
        home.shown().await[0].1,
        "Default",
        "starting it is a request, and takes the zone"
    );
}

/// Two layers of a saved scene share the desk and the shelf. The shelf goes
/// to the theater and comes back, by the receipt or by hand, and the saved
/// scene is what it was, whether or not anybody was looking at it.
#[tokio::test]
async fn a_strip_that_goes_and_comes_back_leaves_saved_scenes_as_they_were() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for scope in [json!(["desk", "shelf"]), json!(["shelf"]), json!(["desk"])] {
        home.post(
            &format!("/api/v1/scene/zones/{primary}/layers"),
            json!({
                "source": { "type": "color_fill", "rgba": [1.0, 0.0, 0.0, 1.0] },
                "scope": { "outputs": scope },
            }),
        )
        .await;
    }
    let saved = home
        .post("/api/v1/scenes/snapshot", json!({ "name": "Saved" }))
        .await;
    let saved_id = text(&saved["id"]);
    let looks = async || {
        home.saved(&saved_id).await["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .map(|zone| zone["layers"].clone())
            .collect::<Vec<_>>()
    };
    let before = looks().await;

    for (scene, replays_nothing) in [("default", false), ("Saved", false), ("Saved", true)] {
        home.post(&format!("/api/v1/scenes/{scene}/activate"), json!({}))
            .await;
        let held = members(&home.zone(&primary).await)
            .iter()
            .position(|member| member == "shelf")
            .expect("the shelf is in the primary zone");
        let there = json!([{
            "before": { "zone_id": primary, "index": held, "output": strip("shelf", 0.5) },
            "after": { "zone_id": theater, "index": 1, "output": strip("shelf", 0.5) },
        }]);
        let moved = home.edit_members(there, None).await;
        let mut events = home.state.event_bus.subscribe_all();
        let back = json!([{
            "before": moved["changes"][0]["after"],
            "after": moved["changes"][0]["before"],
        }]);
        let receipt = if replays_nothing {
            json!([])
        } else {
            reversed(&moved["layer_moves"])
        };
        home.edit_members(back, Some(receipt)).await;
        assert_eq!(looks().await, before, "{scene}, {replays_nothing}");

        let mut restacked = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|timestamped| match timestamped.event {
                HypercolorEvent::LayerStackChanged { zone_id, .. } => Some(zone_id.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();
        restacked.sort();
        let mut both = vec![primary.clone(), theater.clone()];
        both.sort();
        assert_eq!(restacked, both, "{scene}, {replays_nothing}");
    }
}

/// The live document can show several scenes at once. Sent to one of them it
/// is refused whole, with the address of the document that can be sent back,
/// and while every zone in it shows that scene it replaces the scene.
#[tokio::test]
async fn the_live_document_is_refused_while_it_shows_other_scenes() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for effect in ["Aurora", "Ember"] {
        home.effect(effect).await;
    }
    for zone in [&primary, &theater] {
        home.apply("Aurora", zone).await;
    }
    let movie = home
        .post("/api/v1/scenes/snapshot", json!({ "name": "Movie" }))
        .await;
    let movie_id = text(&movie["id"]);
    assert!(movie["layout_id"].is_string(), "it recalls the layout");
    let uri = format!("/api/v1/scenes/{movie_id}");
    home.apply("Ember", &primary).await;
    home.post(
        "/api/v1/scenes/Movie/activate",
        json!({ "zones": ["Theater"] }),
    )
    .await;
    let saved = home.saved(&movie_id).await;
    let store = home.scene_store();
    let live = home.get("/api/v1/scene").await;
    assert_eq!(live["id"], json!(movie_id), "it goes by the scene on top");

    let mut by_name = live.clone();
    by_name["zones"][0]["name"] = json!("main");
    by_name["zones"][0]
        .as_object_mut()
        .expect("a zone")
        .remove("id");
    for document in [live, by_name] {
        let (status, refused) = home.call(Method::PUT, &uri, document).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["error"]["details"]["field"], "zones");
        let message = text(&refused["error"]["message"]);
        assert!(
            message.contains("live document") && message.contains(&format!("GET {uri}")),
            "{message}"
        );
        assert_eq!(home.saved(&movie_id).await, saved);
        assert_eq!(home.scene_store(), store, "the store's bytes");
    }

    home.post("/api/v1/scenes/Movie/activate", json!({})).await;
    let mut whole = home.get("/api/v1/scene").await;
    whole["description"] = json!("Lights down");
    home.ok(Method::PUT, &uri, whole).await;
    let mut replaced = home.saved(&movie_id).await;
    assert_eq!(replaced["description"], "Lights down");
    replaced["description"] = saved["description"].clone();
    assert_eq!(replaced, saved, "and nothing else");
}

/// Deactivating took no body before it took `zones`, so whatever sent none
/// still may, with any content type. Clearing always read its body, and a
/// JSON request that lost it is no request to clear every zone.
#[tokio::test]
async fn an_empty_body_is_absent_only_where_there_never_was_one() {
    let (home, theater) = Home::with_theater().await;
    home.effect("Aurora").await;
    home.apply("Aurora", &theater).await;
    home.post("/api/v1/scenes", json!({ "name": "Work" })).await;
    let send = async |route: &str, content_type: Option<&str>, body: &'static str| {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/scene/{route}"));
        if let Some(content_type) = content_type {
            request = request.header(http::header::CONTENT_TYPE, content_type);
        }
        home.app
            .clone()
            .oneshot(request.body(Body::from(body)).expect("a request"))
            .await
            .expect("request should run")
            .status()
    };
    let shows = async || {
        let zone = home.zone(&theater).await;
        (
            text(&zone["scene"]["name"]),
            zone["layers"].as_array().map_or(0, Vec::len),
        )
    };
    let json = Some("application/json");

    for (content_type, body, status) in [
        (json, "", StatusCode::BAD_REQUEST),
        (Some("text/plain"), "", StatusCode::UNSUPPORTED_MEDIA_TYPE),
    ] {
        assert_eq!(send("clear", content_type, body).await, status);
        assert_eq!(shows().await, ("Default".to_owned(), 1));
    }

    for (content_type, body, status) in [
        (None, "", StatusCode::OK),
        (json, "", StatusCode::OK),
        (
            Some("application/x-www-form-urlencoded"),
            "",
            StatusCode::OK,
        ),
        (json, r#"{ "zones": ["Theater"] }"#, StatusCode::OK),
        (json, r#"{ "zones": ["#, StatusCode::BAD_REQUEST),
        (
            Some("text/plain"),
            r#"{ "zones": ["Theater"] }"#,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            None,
            r#"{ "zones": ["Theater"] }"#,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
    ] {
        home.post("/api/v1/scenes/Work/activate", json!({})).await;
        assert_eq!(
            send("deactivate", content_type, body).await,
            status,
            "{content_type:?} {body}"
        );
        let left = if status == StatusCode::OK {
            ("Default".to_owned(), 1)
        } else {
            ("Work".to_owned(), 0)
        };
        assert_eq!(shows().await, left, "{content_type:?} {body}");
    }

    assert_eq!(send("clear", None, "").await, StatusCode::OK);
}

/// The Default scene is beneath every other. What is saved from it is not.
#[tokio::test]
async fn a_scene_saved_from_default_goes_on_over_one_that_was_created() {
    let (home, theater) = Home::with_theater().await;
    home.effect("Aurora").await;
    home.apply("Aurora", &theater).await;
    home.post("/api/v1/scenes/snapshot", json!({ "name": "Saved" }))
        .await;
    home.post("/api/v1/scenes", json!({ "name": "Created" }))
        .await;

    for name in ["Created", "Saved", "Created"] {
        home.post(&format!("/api/v1/scenes/{name}/activate"), json!({}))
            .await;
        assert_eq!(home.zone(&theater).await["scene"]["name"], name);
    }
}

/// Two scenes may differ in nothing but the case of their names. Each answers
/// to its own spelling, and neither to a third.
#[tokio::test]
async fn a_scene_is_meant_by_its_exact_spelling_first() {
    let (home, theater) = Home::with_theater().await;
    for name in ["Movie", "movie"] {
        home.post("/api/v1/scenes", json!({ "name": name })).await;
    }
    let on = async || text(&home.zone(&theater).await["scene"]["name"]);

    for (under, over) in [("Movie", "movie"), ("movie", "Movie")] {
        for name in [under, over] {
            home.post(&format!("/api/v1/scenes/{name}/activate"), json!({}))
                .await;
            assert_eq!(on().await, name);
        }
        home.post("/api/v1/scene/deactivate", json!({ "scene": under }))
            .await;
        assert_eq!(on().await, over, "the other one was named");
        let (status, _) = home
            .call(
                Method::POST,
                "/api/v1/scene/deactivate",
                json!({ "scene": "MOVIE" }),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(on().await, over);
        home.post("/api/v1/scene/deactivate", json!({ "scene": over }))
            .await;
        assert_eq!(on().await, "Default");
    }
}

/// A zone can be named by id and by name in one request, and it is still one
/// zone.
#[tokio::test]
async fn a_zone_named_twice_is_released_once() {
    let (home, theater) = Home::with_theater().await;
    for name in ["First", "Second"] {
        home.post(
            "/api/v1/scenes",
            json!({ "name": name, "zones": ["Theater", theater] }),
        )
        .await;
        home.post(
            &format!("/api/v1/scenes/{name}/activate"),
            json!({ "zones": [theater, "theater"] }),
        )
        .await;
    }

    home.post(
        "/api/v1/scene/deactivate",
        json!({ "zones": ["Theater", theater] }),
    )
    .await;
    assert_eq!(home.zone(&theater).await["scene"]["name"], "First");
}

/// A zone named after another zone's id, in capitals, is still addressed by
/// its own: the same string means the same zone in a path and in a body.
#[tokio::test]
async fn an_id_means_the_same_zone_in_a_path_and_in_a_body() {
    let (home, theater) = Home::with_theater().await;
    let shouted = theater.to_uppercase();
    home.create_zone(&shouted).await;

    let path = home.zone(&shouted).await;
    assert_eq!(path["id"], json!(theater));
    let scene = home
        .post(
            "/api/v1/scenes",
            json!({ "name": "Theater Look", "zones": [shouted] }),
        )
        .await;
    assert_eq!(scene["covers"], json!([theater]));
}

/// Putting a saved scene on again takes it back to what was saved, and
/// whoever dimmed or darkened a zone by hand hears about it.
#[tokio::test]
async fn putting_a_scene_on_again_announces_the_dials_it_resets() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    home.post("/api/v1/scenes/snapshot", json!({ "name": "Saved" }))
        .await;
    home.post("/api/v1/scenes/Saved/activate", json!({})).await;
    for (zone, patch) in [
        (&theater, json!({ "enabled": false })),
        (&primary, json!({ "brightness": 0.25 })),
    ] {
        home.ok(Method::PATCH, &format!("/api/v1/scene/zones/{zone}"), patch)
            .await;
        let mut events = home.state.event_bus.subscribe_all();
        home.post("/api/v1/scenes/Saved/activate", json!({})).await;
        let now = home.zone(zone).await;
        assert_eq!(
            (&now["enabled"], &now["brightness"]),
            (&json!(true), &json!(1.0))
        );
        assert_eq!(
            seen(&mut events),
            [Seen::Zone(zone.clone(), ZoneChangeKind::Updated)]
        );
    }
}

/// A layout someone is trying out was made for the outputs the zone had. A
/// layout applied to the rig ends it, unless the zone stays as it was.
#[tokio::test]
async fn applying_another_layout_ends_a_preview() {
    let home = Home::new().await;
    let primary = home.primary().await;
    let zone_id = primary.parse().map(ZoneId).expect("a zone id");
    let layout = home
        .state
        .spatial_engine
        .snapshot()
        .layout()
        .as_ref()
        .clone();
    home.state
        .zone_layout_previews
        .set(ZoneLayoutPreviewOwner::new(), zone_id, layout)
        .await;

    home.apply_layout().await;
    assert_eq!(home.state.zone_layout_previews.overrides().await.len(), 1);

    let other = home
        .post("/api/v1/layouts", json!({ "name": "Other" }))
        .await;
    let other = format!("/api/v1/layouts/{}", text(&other["id"]));
    let outputs = json!({ "zones": [strip("lamp", 0.5)] });
    home.ok(Method::PUT, &other, outputs).await;
    home.post(&format!("{other}/apply"), json!({})).await;
    assert_eq!(members(&home.zone(&primary).await), ["lamp"]);
    assert!(home.state.zone_layout_previews.overrides().await.is_empty());
}

/// The effect a takeover replaced is the one that was showing, which was the
/// locked scene's and not the one beneath it.
#[tokio::test]
async fn an_effect_over_a_locked_scene_replaced_what_was_showing() {
    let (home, theater) = Home::with_theater().await;
    for effect in ["Aurora", "Ember", "Tide"] {
        home.effect(effect).await;
    }
    home.apply("Aurora", &theater).await;
    home.post("/api/v1/scenes/snapshot", json!({ "name": "Saved" }))
        .await;
    home.apply("Ember", &theater).await;
    home.post("/api/v1/scenes/Saved/activate", json!({})).await;
    let mut events = home.state.event_bus.subscribe_all();

    home.apply("Tide", &theater).await;
    let replaced = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|timestamped| match timestamped.event {
            HypercolorEvent::EffectStarted { previous, .. } => previous,
            _ => None,
        })
        .expect("an effect was replaced");
    assert_eq!(replaced.name, "Aurora");
}

/// A layout can be saved without being applied. Deleting an empty zone hands
/// the layout back to the zone that is left, and what was only saved stays
/// saved.
#[tokio::test]
async fn deleting_a_zone_keeps_a_layout_edit_that_is_only_saved() {
    let home = Home::new().await;
    let primary = home.primary().await;
    let attic = home.create_zone("Attic").await;
    let uri = format!("/api/v1/layouts/{}", home.layout);
    let saved = [strip("desk", 0.9), strip("shelf", 0.5), strip("lamp", 0.1)];
    home.ok(Method::PUT, &uri, json!({ "zones": saved })).await;
    let mut placements = home.zone(&primary).await["layout"]["placements"].clone();
    for placement in placements.as_array_mut().expect("placements") {
        placement["position"]["y"] = json!(0.25);
    }
    home.ok(
        Method::PUT,
        &format!("/api/v1/scene/zones/{primary}/layout"),
        json!({ "placements": placements }),
    )
    .await;
    let shown = home.zone(&primary).await;

    home.ok(
        Method::DELETE,
        &format!("/api/v1/scene/zones/{attic}"),
        Value::Null,
    )
    .await;
    let after = home.zone(&primary).await;
    assert_eq!(after["layout"], shown["layout"], "the zone is as it was");
    let mut held = home.get(&uri).await["zones"]
        .as_array()
        .expect("a layout lists its outputs")
        .iter()
        .map(|output| {
            let at = &output["position"];
            (text(&output["id"]), at["x"].clone(), at["y"].clone())
        })
        .collect::<Vec<_>>();
    held.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        held,
        [
            ("desk".to_owned(), json!(0.9), json!(0.5)),
            ("lamp".to_owned(), json!(0.1), json!(0.5)),
            ("shelf".to_owned(), json!(0.5), json!(0.25)),
        ],
        "the desk was moved, the couch taken out and the lamp put in, only \
         in the saved layout; the shelf follows the zone"
    );
}

/// A scene that is on in both zones is put on again in one, over a scene that
/// took that zone. The other zone, its dials, and what is about the whole rig
/// are nobody's business.
#[tokio::test]
async fn putting_a_scene_on_in_one_zone_leaves_it_on_in_the_others() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    for effect in ["Aurora", "Ember"] {
        home.effect(effect).await;
    }
    for zone in [&primary, &theater] {
        home.apply("Aurora", zone).await;
    }
    let studio = home
        .post("/api/v1/scenes/snapshot", json!({ "name": "Studio" }))
        .await;
    let uri = format!("/api/v1/scenes/{}", text(&studio["id"]));
    let mut document = home.get(&uri).await;
    assert!(document["layout_id"].is_string(), "it names a layout");
    document["activation_brightness"] = json!(0.5);
    home.ok(Method::PUT, &uri, document).await;
    home.apply("Ember", &theater).await;
    home.post(
        "/api/v1/scenes/snapshot",
        json!({ "name": "Movie", "zones": ["Theater"] }),
    )
    .await;
    for name in ["Studio", "Movie"] {
        home.post(&format!("/api/v1/scenes/{name}/activate"), json!({}))
            .await;
    }
    home.ok(
        Method::PATCH,
        &format!("/api/v1/scene/zones/{primary}"),
        json!({ "brightness": 0.25 }),
    )
    .await;
    home.ok(
        Method::PATCH,
        "/api/v1/output",
        json!({ "brightness": 0.75 }),
    )
    .await;
    let desk = home.zone(&primary).await;
    let mut events = home.state.event_bus.subscribe_all();

    let activated = home
        .post(
            "/api/v1/scenes/Studio/activate",
            json!({ "zones": ["Theater"] }),
        )
        .await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Studio", Some("Aurora")),
            row("Theater", "Studio", Some("Aurora")),
        ]
    );
    assert_eq!(home.zone(&primary).await, desk);
    assert_eq!(activated["layout"]["applied"], false);
    assert_eq!(activated["brightness"]["applied"], false);
    assert_eq!(home.get("/api/v1/output").await["brightness"], json!(0.75));
    assert_eq!(
        seen(&mut events),
        [
            Seen::Active("Studio".to_owned()),
            Seen::Zone(theater.clone(), ZoneChangeKind::Updated),
        ]
    );
    // The output's brightness dims every zone, so not even the primary one
    // brings the scene's along.
    home.post(
        "/api/v1/scenes/Studio/activate",
        json!({ "zones": [primary] }),
    )
    .await;
    assert_eq!(home.get("/api/v1/output").await["brightness"], json!(0.75));
    home.post(
        "/api/v1/scenes/Studio/activate",
        json!({ "zones": [primary, theater] }),
    )
    .await;
    assert_eq!(home.get("/api/v1/output").await["brightness"], json!(0.5));
    let listed = home.get("/api/v1/scenes").await;
    let active = listed["items"]
        .as_array()
        .expect("scenes")
        .iter()
        .find(|scene| scene["name"] == "Studio")
        .expect("the scene is stored")["active_zones"]
        .clone();
    assert_eq!(active, json!([primary, theater]));

    // Deactivating takes it off whole, and Movie still has the theater.
    home.post("/api/v1/scene/deactivate", Value::Null).await;
    assert_eq!(
        home.shown().await,
        [
            row("Main", "Default", Some("Aurora")),
            row("Theater", "Movie", Some("Ember")),
        ]
    );
}

/// A controller takes off the scene it means. One that somebody put on since
/// stays, in front of it or not.
#[tokio::test]
async fn a_scene_is_taken_off_by_name_and_no_other_is() {
    let (home, theater) = Home::with_theater().await;
    let whole = ["Studio", "Work"];
    for name in whole {
        home.post("/api/v1/scenes", json!({ "name": name })).await;
    }
    let movie = home
        .post(
            "/api/v1/scenes",
            json!({ "name": "Movie", "zones": [theater] }),
        )
        .await;
    let put_on = async |names: &[&str]| {
        home.post("/api/v1/scenes/default/activate", json!({}))
            .await;
        for name in names {
            home.post(&format!("/api/v1/scenes/{name}/activate"), json!({}))
                .await;
        }
    };
    let shows = async || {
        let shown = home.shown().await;
        shown.into_iter().map(|zone| zone.1).collect::<Vec<_>>()
    };
    let take_off = async |body: Value| {
        home.post("/api/v1/scene/deactivate", body).await;
        shows().await
    };

    // Work took the theater between the look and the touch.
    put_on(&["Studio", "Movie", "Work"]).await;
    let body = json!({ "scene": "movie", "zones": ["Theater"] });
    assert_eq!(take_off(body.clone()).await, ["Work", "Work"]);
    assert_eq!(
        take_off(json!({ "scene": "Work", "zones": ["Theater"] })).await,
        ["Work", "Studio"],
        "Movie is gone from beneath"
    );
    assert_eq!(
        take_off(body).await,
        ["Work", "Studio"],
        "it is off already"
    );
    assert_eq!(
        take_off(json!({ "scene": movie["id"], "zones": ["Main"] })).await,
        ["Work", "Studio"],
        "and was never on there"
    );

    // Everywhere, from beneath another scene.
    put_on(&["Studio", "Work", "Movie"]).await;
    assert_eq!(
        take_off(json!({ "scene": "Work" })).await,
        ["Studio", "Movie"]
    );

    for (body, status, code) in [
        (
            json!({ "scene": "Nowhere" }),
            StatusCode::NOT_FOUND,
            "scene_not_found",
        ),
        (
            json!({ "scene": uuid::Uuid::now_v7(), "zones": ["Theater"] }),
            StatusCode::NOT_FOUND,
            "scene_not_found",
        ),
        (
            json!({ "scene": "default" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        ),
        (
            json!({ "scene": "Movie", "zones": ["Hallway"] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        ),
    ] {
        let (answered, refused) = home
            .call(Method::POST, "/api/v1/scene/deactivate", body)
            .await;
        assert_eq!(answered, status, "{refused}");
        assert_eq!(refused["error"]["code"], code, "{refused}");
    }
    assert_eq!(shows().await, ["Studio", "Movie"]);
}

#[tokio::test]
async fn a_zone_apply_commits_one_level_power_and_effect_without_waking_other_zones() {
    let (home, theater) = Home::with_theater().await;
    home.effect("Aurora").await;
    home.ok(Method::PATCH, "/api/v1/output", json!({"power": "paused"}))
        .await;
    let primary = home.primary().await;
    let before = home.zone(&primary).await;
    let mut events = home.state.event_bus.subscribe_all();
    let applied = home
        .post(
            "/api/v1/effects/Aurora/apply",
            json!({
                "zone": theater, "brightness": 0.25, "enabled": false,
            }),
        )
        .await;
    assert_eq!(applied["zone"]["enabled"], false);
    assert_eq!(applied["zone"]["brightness"], 0.25);
    assert_eq!(applied["zone"]["layers"][0]["source"]["type"], "effect");
    assert_eq!(home.zone(&theater).await, applied["zone"]);
    assert_eq!(
        seen(&mut events),
        [Seen::Zone(theater.clone(), ZoneChangeKind::Updated)]
    );
    let (status, _) = home
        .call(
            Method::POST,
            "/api/v1/effects/Aurora/apply",
            json!({"zone": theater, "brightness": 1.1, "enabled": true}),
        )
        .await;
    assert!(status.is_client_error());
    assert_eq!(home.zone(&theater).await, applied["zone"]);
    assert!(seen(&mut events).is_empty());
    home.apply("Aurora", &theater).await;
    assert_eq!(home.zone(&theater).await["enabled"], true);
    assert_eq!(home.zone(&primary).await, before);
    assert_eq!(home.get("/api/v1/output").await["power"], "paused");
    home.post("/api/v1/effects/Aurora/apply", json!({})).await;
    assert_eq!(home.get("/api/v1/output").await["power"], "running");
}

#[tokio::test]
async fn compose_previews_a_palette_and_effect_then_saves_without_switching() {
    let (home, theater) = Home::with_theater().await;
    let primary = home.primary().await;
    let effect = home.effect("Aurora").await;
    let before = home.get("/api/v1/scene").await;
    let mut recipe = json!({
        "name": "Dusk", "palette": {"fill": "#4400cc"},
        "zones": [{"zone": primary, "role": "fill", "brightness": 50},
                  {"zone": "Theater", "effect": "Aurora", "enabled": true}]
    });
    let plan = hypercolor_daemon::mcp::tools::execute_tool_with_state(
        "compose_scene",
        &recipe,
        &home.state,
    )
    .await
    .expect("agent preview");
    assert_eq!(plan["preview"], true);
    assert!(plan.get("scene_id").is_none());
    assert_eq!(plan["zones"][0]["color"], "#4400cc");
    assert_eq!(plan["zones"][1]["id"], theater);
    assert_eq!(plan["zones"][1]["effect"], "Aurora");
    assert_eq!(home.get("/api/v1/scene").await, before);
    assert_eq!(home.get("/api/v1/scenes").await["total"], 0);

    recipe["preview"] = json!(false);
    recipe["revision"] = plan["revision"].clone();
    recipe["run_epoch"] = plan["run_epoch"].clone();
    let saved = home.post("/api/v1/scenes/compose", recipe).await;
    assert_eq!(saved["zones"], plan["zones"]);
    assert_eq!(home.get("/api/v1/scene").await["zones"], before["zones"]);
    let id = text(&saved["scene_id"]);
    home.post(&format!("/api/v1/scenes/{id}/activate"), json!({}))
        .await;
    let key = home.zone(&primary).await;
    assert_eq!(key["brightness"], 0.5);
    assert_eq!(key["layers"][0]["source"]["type"], "color_fill");
    assert_eq!(
        home.zone(&theater).await["layers"][0]["source"]["effect_id"],
        effect.to_string()
    );
    home.post("/api/v1/scene/deactivate", json!({"scene": id}))
        .await;
    assert_eq!(home.get("/api/v1/scene").await["zones"], before["zones"]);
}

#[tokio::test]
async fn compose_rejects_stale_or_invalid_targets_without_partial_scenes() {
    let (home, theater) = Home::with_theater().await;
    let uri = "/api/v1/scenes/compose";
    let mut recipe = json!({"name": "Dusk", "zones": [{"zone":"Theater", "color":"#ff5500"}]});
    let plan = home.post(uri, recipe.clone()).await;
    home.create_zone("Hall").await;
    recipe["preview"] = json!(false);
    recipe["revision"] = plan["revision"].clone();
    recipe["run_epoch"] = plan["run_epoch"].clone();
    let (status, _) = home.call(Method::POST, uri, recipe).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    let before = home.get("/api/v1/scene").await;
    for zones in [
        json!([]),
        json!([{"zone":"Theater"}, {"zone":theater}]),
        json!([{"zone":"Theater"}, {"zone":"Ha"}]),
        json!([{"zone":"Theater"}, {"zone":"Hall", "role":"missing"}]),
        json!([{"zone":"Hall", "brightness":101}]),
        json!([{"zone":"Theater", "color":"#feeffee"}]),
        json!([{"zone":"Theater", "effect":"Missing"}]),
        json!([{"zone":"Theater", "effect":"Missing", "color":"#abc"}]),
    ] {
        let (status, _) = home
            .call(
                Method::POST,
                uri,
                json!({"name":"Oops","preview":false,"zones":zones}),
            )
            .await;
        assert!(status.is_client_error(), "{zones} answered {status}");
    }
    assert_eq!(home.get("/api/v1/scene").await, before);
    assert_eq!(home.get("/api/v1/scenes").await["total"], 0);
}

#[tokio::test]
async fn scene_lifecycle_honors_the_live_fence_and_leaves_rig_settings_under_a_look() {
    let (home, _) = Home::with_theater().await;
    let primary = home.primary().await;
    let saved = home
        .post(
            "/api/v1/scenes/compose",
            json!({
                "name": "Dinner", "preview": false,
                "zones": [{"zone":primary, "color":"#e35"}]
            }),
        )
        .await;
    let id = text(&saved["scene_id"]);
    let scene_uri = format!("/api/v1/scenes/{id}");
    let activate_uri = format!("{scene_uri}/activate");
    assert!(home.get(&scene_uri).await["layout_id"].is_null());
    home.ok(
        Method::PATCH,
        "/api/v1/scene",
        json!({"unassigned_behavior":"hold"}),
    )
    .await;
    let before = home.get("/api/v1/scene").await;
    for (method, uri, body) in [
        (Method::POST, &*activate_uri, json!({})),
        (
            Method::POST,
            "/api/v1/scene/deactivate",
            json!({"scene": id}),
        ),
        (Method::DELETE, &*scene_uri, Value::Null),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(http::header::CONTENT_TYPE, "application/json")
            .header(
                http::header::IF_MATCH,
                format!("\"{}:{}\"", text(&saved["run_epoch"]), saved["revision"]),
            )
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .expect("request");
        assert_eq!(
            home.app
                .clone()
                .oneshot(request)
                .await
                .expect("response")
                .status(),
            StatusCode::PRECONDITION_FAILED,
            "{uri}"
        );
        assert_eq!(home.get("/api/v1/scene").await, before);
    }
    home.post(&activate_uri, json!({})).await;
    let live = home.get("/api/v1/scene").await;
    assert_eq!(live["unassigned_behavior"], "hold");
    assert_eq!(live["layout_id"], before["layout_id"]);
    assert_eq!(live["id"], id);
    home.ok(
        Method::PATCH,
        "/api/v1/scene",
        json!({"unassigned_behavior":"off"}),
    )
    .await;
    home.ok(Method::DELETE, &scene_uri, Value::Null).await;
    let restored = home.get("/api/v1/scene").await;
    assert_eq!(restored["zones"], before["zones"]);
    assert_eq!(restored["unassigned_behavior"], "off");
}
