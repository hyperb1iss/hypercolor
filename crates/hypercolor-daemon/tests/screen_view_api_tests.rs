//! A screen on the wire (Spec 95 §6.7): the `Display` view zone each
//! connected screen is listed as, the layer routes addressed to a view, and
//! the face routes, each mapped onto the screen's layers in the zone that
//! places it.

#[path = "support/rig.rs"]
mod test_rig;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use hypercolor_core::config::ConfigManager;
use hypercolor_core::effect::EffectEntry;
use hypercolor_core::scene::screens::screen_zone_id;
use hypercolor_core::spatial::DISPLAY_ZONE_NAME;
use hypercolor_daemon::api;
use hypercolor_daemon::app_state::AppState;
use hypercolor_daemon::domain::scene::commit_scene;
use hypercolor_daemon::simulators::{SimulatedDisplayExt, activate_simulated_displays};
use hypercolor_types::api::simulators::SimulatedDisplay;
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::{DeviceId, DeviceState};
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectCategory, EffectId, EffectMetadata,
    EffectSource, EffectState,
};
use hypercolor_types::event::{HypercolorEvent, ZoneChangeKind};
use hypercolor_types::layer::{BlendMode, LayerScope, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{DisplayFaceTarget, Scene, SceneId, Zone, ZoneId, ZoneRole};
use hypercolor_types::spatial::{LedTopology, NormalizedPosition, Output, SpatialLayout};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

static DATA_DIR_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

struct Rig {
    state: Arc<AppState>,
    app: axum::Router,
    _tempdir: tempfile::TempDir,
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

fn rig() -> Rig {
    let _lock = DATA_DIR_LOCK
        .lock()
        .expect("data dir lock should not be poisoned");
    let tempdir = tempfile::tempdir().expect("tempdir should be created");
    let data_dir = tempdir.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("temp data dir should be created");
    ConfigManager::set_data_dir_override(Some(data_dir));
    let state = Arc::new(AppState::new());
    ConfigManager::set_data_dir_override(None);
    let app = api::build_router(Arc::clone(&state), None);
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
    Rig {
        state,
        app,
        _tempdir: tempdir,
        _layouts: layouts,
    }
}

/// One connected screen: its device, its view's id, and its output.
#[derive(Clone)]
struct Screen {
    device: DeviceId,
    view: String,
    output: String,
    layout_id: String,
}

impl Rig {
    /// Connect a simulated display, and optionally make it an output of
    /// the primary zone.
    async fn screen(&self, name: &str, placed: bool) -> Screen {
        let config = SimulatedDisplay {
            id: DeviceId::from_uuid(Uuid::now_v7()),
            name: name.to_owned(),
            width: 480,
            height: 480,
            circular: true,
            enabled: true,
        }
        .normalized();
        self.state
            .simulated_displays
            .write()
            .await
            .upsert(config.clone());
        activate_simulated_displays(
            &self.state.driver_host().discovery_runtime(),
            &self.state.simulated_displays,
        )
        .await
        .expect("simulated display should activate");
        self.state.domains.display.sync_connected_surfaces().await;
        let layout_id = self
            .state
            .scene_manager
            .snapshot()
            .await
            .screen_surfaces()
            .iter()
            .find(|(_, surface)| surface.device_id == config.id)
            .map(|(layout_id, _)| layout_id.clone())
            .expect("a registered display is a known screen");
        let screen = Screen {
            device: config.id,
            view: screen_zone_id(config.id).to_string(),
            output: format!("{layout_id}-display"),
            layout_id,
        };
        if placed {
            self.place(&screen).await;
        }
        screen
    }

    /// Give the primary zone the screen's output through the member edit
    /// route, the way a client places a screen. Returns the edit's receipt.
    async fn place(&self, screen: &Screen) -> Value {
        let document = self.ok(Method::GET, "/api/v1/scene", None).await;
        let primary = document["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .find(|zone| zone["role"] == "primary")
            .expect("the scene has a primary zone");
        let changes = json!([{
            "before": null,
            "after": {
                "zone_id": primary["id"],
                "index": primary["members"].as_array().map_or(0, Vec::len),
                "output": screen_output(screen),
            },
        }]);
        self.edit_members(changes).await
    }

    /// Apply membership changes through the member edit route.
    async fn edit_members(&self, changes: Value) -> Value {
        let document = self.ok(Method::GET, "/api/v1/scene", None).await;
        let request = json!({ "scene_id": document["id"], "changes": changes });
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/scene/members/edit")
            .header(http::header::CONTENT_TYPE, "application/json")
            .header(
                http::header::IF_MATCH,
                format!("\"{}\"", document["revision"]),
            )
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
            .expect("failed to read response body");
        let value: Value = serde_json::from_slice(&bytes).expect("failed to parse JSON body");
        assert!(
            status.is_success(),
            "the member edit answered {status}: {value}"
        );
        value["data"].clone()
    }

    /// Undo or redo a member edit by replaying its receipt reversed.
    async fn reverse(&self, receipt: &Value) -> Value {
        let changes = receipt["changes"]
            .as_array()
            .expect("a receipt lists its changes")
            .iter()
            .map(|change| json!({ "before": change["after"], "after": change["before"] }))
            .collect::<Vec<_>>();
        self.edit_members(json!(changes)).await
    }

    /// Register a face effect with one numeric control, `speed`.
    async fn face(&self, name: &str) -> EffectId {
        self.effect(name, EffectCategory::Display).await
    }

    async fn effect(&self, name: &str, category: EffectCategory) -> EffectId {
        let metadata = EffectMetadata {
            id: EffectId::from(Uuid::now_v7()),
            name: name.to_owned(),
            author: "test".to_owned(),
            version: "0.1.0".to_owned(),
            description: format!("{name} effect"),
            category,
            tags: Vec::new(),
            controls: vec![ControlDefinition {
                id: "speed".to_owned(),
                name: "speed".to_owned(),
                kind: ControlKind::Number,
                control_type: ControlType::Slider,
                default_value: ControlValue::Float(0.5),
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
            source: EffectSource::Html {
                path: format!("/tmp/{name}.html").into(),
            },
            license: None,
        };
        let effect_id = metadata.id;
        let _ = self
            .state
            .domains
            .effects
            .register(EffectEntry {
                metadata,
                source_path: format!("/tmp/{name}.html").into(),
                modified: SystemTime::now(),
                state: EffectState::Loading,
            })
            .await;
        effect_id
    }

    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(uri);
        let request = match body {
            Some(body) => request
                .header(http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        }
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
            .expect("failed to read response body");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("failed to parse JSON body")
        };
        (status, value)
    }

    async fn ok(&self, method: Method, uri: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, uri, body).await;
        assert!(status.is_success(), "{uri} answered {status}: {value}");
        value["data"].clone()
    }

    async fn scene(&self) -> Scene {
        self.state
            .scene_manager
            .snapshot()
            .await
            .active_scene()
            .cloned()
            .expect("a scene is active")
    }

    async fn primary(&self) -> Zone {
        self.scene()
            .await
            .primary_zone()
            .cloned()
            .expect("the scene has a primary zone")
    }

    /// Rewrite the active scene directly, the way a newer client's writes
    /// would have left it.
    async fn rewrite(&self, edit: impl FnOnce(&mut Scene)) {
        let mut mutation = self.state.scene_manager.begin_mutation().await;
        let mut scene = mutation
            .scenes()
            .active_scene()
            .cloned()
            .expect("a scene is active");
        edit(&mut scene);
        mutation
            .update_scene(scene)
            .expect("the scene should update");
        commit_scene(&self.state.domains.scene, mutation)
            .await
            .expect("the rewrite should commit");
    }

    /// Put a layer in the primary zone scoped to `screens`, and return its id.
    async fn scoped_layer(&self, source: LayerSource, screens: &[&Screen]) -> String {
        let layer = SceneLayer {
            source,
            scope: Some(LayerScope {
                outputs: screens.iter().map(|screen| screen.output.clone()).collect(),
            }),
            ..SceneLayer::from_effect(
                SceneLayerId::new(),
                EffectId::from(Uuid::nil()),
                HashMap::new(),
                HashMap::new(),
                None,
            )
        };
        let id = layer.id.to_string();
        self.rewrite(|scene| {
            scene
                .primary_zone_mut()
                .expect("primary zone")
                .layers
                .push(layer.normalized());
        })
        .await;
        id
    }

    async fn view(&self, screen: &Screen) -> Value {
        self.ok(
            Method::GET,
            &format!("/api/v1/scene/zones/{}", screen.view),
            None,
        )
        .await
    }

    async fn put_face(&self, screen: &Screen, effect: EffectId, scope: &str) -> Value {
        self.ok(
            Method::PUT,
            &format!("/api/v1/displays/{}/face", screen.device),
            Some(json!({ "effect_id": effect.to_string(), "scope": scope })),
        )
        .await
    }

    async fn get_face(&self, screen: &Screen) -> Value {
        self.ok(
            Method::GET,
            &format!("/api/v1/displays/{}/face", screen.device),
            None,
        )
        .await
    }
}

fn screen_output(screen: &Screen) -> Output {
    Output {
        id: screen.output.clone(),
        name: "Screen".to_owned(),
        device_id: screen.layout_id.clone(),
        zone_name: Some(DISPLAY_ZONE_NAME.to_owned()),
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.2, 0.2),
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

fn face_layout(device: DeviceId) -> SpatialLayout {
    hypercolor_core::scene::screens::screen_face_layout(device, "Pump", 480, 480)
}

fn effect_source(effect: EffectId) -> LayerSource {
    LayerSource::Effect {
        effect_id: effect,
        controls: HashMap::new(),
        control_bindings: HashMap::new(),
        preset_id: None,
    }
}

fn fill_source() -> LayerSource {
    LayerSource::ColorFill {
        rgba: [1.0, 0.0, 0.0, 1.0],
    }
}

fn effect_body(effect: EffectId) -> Value {
    json!({ "source": { "type": "effect", "effect_id": effect.to_string(), "controls": {} } })
}

fn fill_body() -> Value {
    json!({ "source": { "type": "color_fill", "rgba": [0.0, 0.0, 1.0, 1.0] } })
}

fn layer_ids(zone: &Value) -> Vec<String> {
    zone["layers"]
        .as_array()
        .expect("a zone lists its layers")
        .iter()
        .map(|layer| layer["id"].as_str().expect("layer id").to_owned())
        .collect()
}

/// The ids and scopes of the primary zone's scoped layers, bottom to top.
fn scoped(zone: &Zone) -> Vec<(String, Vec<String>)> {
    zone.layers
        .iter()
        .filter_map(|layer| {
            layer
                .scope
                .as_ref()
                .map(|scope| (layer.id.to_string(), scope.outputs.clone()))
        })
        .collect()
}

/// The ids of the display zones whose removal was published since `events`
/// was subscribed.
fn removed_display_zones(
    events: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
) -> Vec<String> {
    let mut removed = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let HypercolorEvent::ZoneChanged {
            zone_id,
            role: ZoneRole::Display,
            kind: ZoneChangeKind::Removed,
            ..
        } = event.event
        {
            removed.push(zone_id.to_string());
        }
    }
    removed
}

fn display_zone_ids(document: &Value) -> Vec<String> {
    document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .filter(|zone| zone["role"] == "display")
        .map(|zone| zone["id"].as_str().expect("zone id").to_owned())
        .collect()
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

// ── The view zone ────────────────────────────────────────────────────────

#[tokio::test]
async fn the_scene_lists_one_display_zone_per_connected_screen() {
    let rig = rig();
    let face = rig.face("clock").await;
    let faced = rig.screen("Pump", true).await;
    let bare = rig.screen("Fan", false).await;
    rig.ok(
        Method::PUT,
        &format!("/api/v1/displays/{}/face", faced.device),
        Some(json!({
            "effect_id": face.to_string(),
            "scope": "scene",
            "blend_mode": "screen",
            "opacity": 0.4
        })),
    )
    .await;
    let primary = rig.primary().await;

    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    let zones = document["zones"].as_array().expect("zones");
    let displays = zones
        .iter()
        .filter(|zone| zone["role"] == "display")
        .collect::<Vec<_>>();
    assert_eq!(displays.len(), 2, "one per connected screen, faced or not");

    let view = displays
        .iter()
        .find(|zone| zone["id"] == faced.view)
        .expect("the faced screen's view has the derived id");
    assert_eq!(view["name"], "Pump");
    assert_eq!(view["enabled"], true);
    assert_eq!(
        view["display_target"]["device_id"],
        faced.device.to_string()
    );
    assert_eq!(view["display_target"]["blend_mode"], "screen");
    assert!((view["display_target"]["opacity"].as_f64().expect("opacity") - 0.4).abs() < 1e-6);
    assert_eq!(view["layers"].as_array().map(Vec::len), Some(1));
    assert!(
        view["layers"][0].get("scope").is_none(),
        "a view lists its layers with the scope omitted"
    );
    assert_eq!(view["layers"][0]["source"]["effect_id"], face.to_string());
    assert_eq!(view["members"].as_array().map(Vec::len), Some(0));
    assert!(view.get("layout").is_none_or(Value::is_null));
    assert_eq!(view["view_of"]["zone"], primary.id.to_string());
    assert_eq!(view["view_of"]["member"], faced.output);

    let empty = displays
        .iter()
        .find(|zone| zone["id"] == bare.view)
        .expect("a screen with no layers stays listed");
    assert_eq!(empty["name"], "Fan");
    assert_eq!(empty["enabled"], true);
    assert_eq!(empty["layers"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        empty["display_target"]["device_id"],
        bare.device.to_string()
    );
    assert!(
        empty["display_target"].get("blend_mode").is_none()
            && empty["display_target"].get("opacity").is_none(),
        "an empty stack reads as a fresh target: alpha at full opacity"
    );
    assert!(
        empty.get("view_of").is_none(),
        "no zone places the bare screen"
    );
}

#[tokio::test]
async fn a_stored_display_zone_is_listed_under_its_screens_id() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    // A first layer that is not opaque keeps the zone from converting.
    let mut layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        face,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    layer.opacity = 0.5;
    let stored = Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: "Pump Face".to_owned(),
        description: None,
        layers: vec![layer],
        layout: face_layout(screen.device),
        brightness: 1.0,
        enabled: false,
        color: None,
        display_target: Some(DisplayFaceTarget {
            device_id: screen.device,
            blend_mode: BlendMode::Add,
            opacity: 0.5,
        }),
        role: ZoneRole::Display,
        controls_version: 0,
        layers_version: 0,
    };
    rig.rewrite(|scene| scene.zones.push(stored)).await;

    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    let displays = document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .filter(|zone| zone["role"] == "display")
        .collect::<Vec<_>>();
    assert_eq!(displays.len(), 1, "the stored zone stands for the screen");
    assert_eq!(displays[0]["id"], screen.view);
    assert_eq!(displays[0]["enabled"], false, "its own flag");
    assert_eq!(displays[0]["display_target"]["blend_mode"], "add");
    assert!(displays[0].get("view_of").is_none());

    let read = rig
        .ok(
            Method::GET,
            &format!("/api/v1/scene/zones/{}", screen.view),
            None,
        )
        .await;
    assert_eq!(
        &read, displays[0],
        "a screen has one id, whether its stack is stored or a view"
    );
}

#[tokio::test]
async fn a_view_written_back_in_a_scene_replace_is_skipped() {
    let rig = rig();
    let face = rig.face("clock").await;
    let created = rig
        .ok(
            Method::POST,
            "/api/v1/scenes",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    let scene_id = created["id"].as_str().expect("scene id").to_owned();
    rig.ok(
        Method::POST,
        &format!("/api/v1/scenes/{scene_id}/activate"),
        Some(json!({})),
    )
    .await;
    let screen = rig.screen("Pump", true).await;
    rig.put_face(&screen, face, "scene").await;
    // A screen no zone places keeps its face in a stored display zone that
    // carries the view's id, and that zone is content, not an echo.
    let unplaced = rig.screen("Fan", false).await;
    rig.put_face(&unplaced, face, "scene").await;
    let stored_before = rig.scene().await;

    // A client that edits the live document and saves it as the scene
    // sends the screen's view along with the zones.
    let live = rig.ok(Method::GET, "/api/v1/scene", None).await;
    assert!(
        live["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .any(|zone| zone["role"] == "display" && zone.get("view_of").is_some()),
        "the live document lists the view"
    );
    let mut document = rig
        .ok(Method::GET, &format!("/api/v1/scenes/{scene_id}"), None)
        .await;
    assert_eq!(
        document["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .filter(|zone| zone["role"] == "display")
            .count(),
        1,
        "a stored scene lists its display zone and no views"
    );
    document["zones"] = live["zones"].clone();

    rig.ok(
        Method::PUT,
        &format!("/api/v1/scenes/{scene_id}"),
        Some(document),
    )
    .await;

    let stored = rig.scene().await;
    assert_eq!(
        stored
            .zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Display)
            .map(|zone| zone.id.to_string())
            .collect::<Vec<_>>(),
        vec![unplaced.view.clone()],
        "the view did not become a display zone, and the stored one was kept"
    );
    assert_eq!(
        stored
            .display_zone_for(unplaced.device)
            .map(|zone| &zone.layers),
        stored_before
            .display_zone_for(unplaced.device)
            .map(|zone| &zone.layers)
    );
    assert_eq!(
        scoped(stored.primary_zone().expect("primary zone")),
        scoped(stored_before.primary_zone().expect("primary zone")),
        "the screen's face is still one layer of the zone that places it"
    );
}

#[tokio::test]
async fn a_view_is_refused_where_a_display_zone_always_was() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    rig.put_face(&screen, face, "scene").await;
    let zone = format!("/api/v1/scene/zones/{}", screen.view);

    for (method, uri, body) in [
        (
            Method::POST,
            "/api/v1/scene/clear".to_owned(),
            Some(json!({ "zone": screen.view })),
        ),
        (Method::PATCH, zone.clone(), Some(json!({ "name": "Mine" }))),
        (Method::DELETE, zone, None),
    ] {
        let (status, body) = rig.call(method.clone(), &uri, body).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {uri} answered {body}"
        );
        assert_eq!(body["error"]["code"], "validation_error");
    }
    assert_eq!(layer_ids(&rig.view(&screen).await).len(), 1);

    // Clearing the scene's lighting leaves the screen's face, as it left
    // a display zone's.
    rig.ok(Method::POST, "/api/v1/scene/clear", Some(json!({})))
        .await;
    assert_eq!(layer_ids(&rig.view(&screen).await).len(), 1);
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        face.to_string()
    );
}

#[tokio::test]
async fn placing_a_screen_converts_its_stored_face_in_the_same_commit() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let written = rig
        .ok(
            Method::PUT,
            &format!("/api/v1/displays/{}/face", screen.device),
            Some(json!({
                "effect_id": face.to_string(),
                "scope": "scene",
                "blend_mode": "screen",
                "opacity": 0.5
            })),
        )
        .await;
    let stored_layers = layer_ids(&written["zone"]);
    assert!(rig.scene().await.display_zone_for(screen.device).is_some());
    let revision = rig.state.scene_manager.revision();

    rig.place(&screen).await;

    assert_eq!(
        rig.state.scene_manager.revision(),
        revision + 1,
        "the placement and the conversion are one commit"
    );
    let scene = rig.scene().await;
    assert!(
        scene.display_zone_for(screen.device).is_none(),
        "no stored zone is left to cover a layer written for the screen"
    );
    let primary = scene.primary_zone().expect("primary zone");
    assert_eq!(
        scoped(primary),
        vec![(stored_layers[0].clone(), vec![screen.output.clone()])]
    );
    let layer = primary.layers.last().expect("the face layer");
    assert_eq!(
        layer.blend,
        BlendMode::Screen,
        "the target moved onto the layer"
    );
    assert!((layer.opacity - 0.5).abs() < f32::EPSILON);

    // The zone id the client held goes on addressing the screen.
    let view = rig.view(&screen).await;
    assert_eq!(view["id"], screen.view);
    assert_eq!(layer_ids(&view), stored_layers);
    assert_eq!(view["view_of"]["member"], screen.output);
    let read = rig.get_face(&screen).await;
    assert_face(&read, face, &screen.view, "scene", (true, false), "scene");
}

impl Rig {
    /// Assign a device, or the named segments of it, to the primary zone
    /// through the member edit route, the way Studio's "+" does.
    async fn assign(&self, device_id: &str, segments: &[&str]) -> (StatusCode, Value) {
        let document = self.ok(Method::GET, "/api/v1/scene", None).await;
        let primary = document["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .find(|zone| zone["role"] == "primary")
            .expect("the scene has a primary zone");
        let request = json!({
            "scene_id": document["id"],
            "assignment": {
                "zone_id": primary["id"],
                "device_id": device_id,
                "segments": segments,
            },
        });
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/scene/members/edit")
            .header(http::header::CONTENT_TYPE, "application/json")
            .header(
                http::header::IF_MATCH,
                format!("\"{}\"", document["revision"]),
            )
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
            .expect("failed to read response body");
        (
            status,
            serde_json::from_slice(&bytes).expect("failed to parse JSON body"),
        )
    }

    /// The screen outputs the primary zone holds for a device.
    async fn placed_screens(&self, screen: &Screen) -> Vec<Output> {
        self.primary()
            .await
            .layout
            .zones
            .into_iter()
            .filter(|output| {
                output.device_id == screen.layout_id
                    && output.zone_name.as_deref() == Some(DISPLAY_ZONE_NAME)
            })
            .collect()
    }

    async fn put_scene_face(&self, screen: &Screen, face: EffectId) -> Vec<String> {
        let written = self
            .ok(
                Method::PUT,
                &format!("/api/v1/displays/{}/face", screen.device),
                Some(json!({ "effect_id": face.to_string(), "scope": "scene" })),
            )
            .await;
        layer_ids(&written["zone"])
    }
}

#[tokio::test]
async fn naming_a_screens_segment_places_it_with_its_face() {
    // An assignment that names no segment means a device's lights, and a
    // device that is only a screen has none: that answer has not changed.
    // Naming the screen's segment is someone placing it. It gets a box of
    // the panel's shape, and its stored face becomes a layer of the zone
    // in the same commit.
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let stored_layers = rig.put_scene_face(&screen, face).await;
    assert!(rig.placed_screens(&screen).await.is_empty());
    let revision = rig.state.scene_manager.revision();

    let (status, _) = rig.assign(&screen.layout_id, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(rig.placed_screens(&screen).await.is_empty());
    assert_eq!(rig.state.scene_manager.revision(), revision);

    let (status, answer) = rig.assign(&screen.layout_id, &[DISPLAY_ZONE_NAME]).await;

    assert!(
        status.is_success(),
        "the assignment answered {status}: {answer}"
    );
    assert_eq!(
        rig.state.scene_manager.revision(),
        revision + 1,
        "the placement and the conversion are one commit"
    );
    let placed = rig.placed_screens(&screen).await;
    assert_eq!(placed.len(), 1, "the screen has one box");
    let output = &placed[0];
    assert!(
        (output.size.x * 640.0 - output.size.y * 480.0).abs() < 0.5,
        "a square panel is square on the canvas: {:?}",
        output.size
    );
    let scene = rig.scene().await;
    assert!(scene.display_zone_for(screen.device).is_none());
    assert_eq!(
        scoped(scene.primary_zone().expect("primary zone")),
        vec![(stored_layers[0].clone(), vec![output.id.clone()])]
    );
    let read = rig.get_face(&screen).await;
    assert_face(&read, face, &screen.view, "scene", (true, false), "scene");

    // A second ask changes nothing.
    let (status, again) = rig.assign(&screen.layout_id, &[DISPLAY_ZONE_NAME]).await;
    assert!(
        status.is_success(),
        "naming the segment answered {status}: {again}"
    );
    assert_eq!(rig.placed_screens(&screen).await, placed);
}

#[tokio::test]
async fn a_screen_placed_in_a_zone_that_follows_a_layout_stays_placed_across_scenes() {
    // The shape of a rig whose stored layouts hold no screens: the scene
    // follows such a layout, and a screen is placed in it from Studio.
    // Leaving for another scene and coming back must find the screen
    // where it was put, with its face still its layer.
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let bare = rig.layout("Bare", Vec::new()).await;
    rig.apply_layout(&bare).await;
    let mut ids = Vec::new();
    for name in ["Desk", "Elsewhere"] {
        let mut scene = hypercolor_core::scene::make_scene(name);
        scene.layout_id = Some(bare.parse().expect("a layout id"));
        ids.push(scene.id);
        let mut mutation = rig.state.scene_manager.begin_mutation().await;
        scene.zones = test_rig::blank_looks(mutation.scenes().zone_records());
        mutation
            .create_scene(scene)
            .expect("scene should be created");
        commit_scene(&rig.state.domains.scene, mutation)
            .await
            .expect("the scene should commit");
    }
    let activate = async |scene_id| {
        rig.ok(
            Method::POST,
            &format!("/api/v1/scenes/{scene_id}/activate"),
            Some(json!({})),
        )
        .await;
    };
    activate(ids[0]).await;
    let stored_layers = rig.put_scene_face(&screen, face).await;

    let (status, answer) = rig.assign(&screen.layout_id, &[DISPLAY_ZONE_NAME]).await;
    assert!(
        status.is_success(),
        "the assignment answered {status}: {answer}"
    );
    let placed = rig.placed_screens(&screen).await;
    assert_eq!(placed.len(), 1);

    // The member edit is the only write: it carries an output the layout
    // has never held into it, stored and live.
    for round in 0..2 {
        activate(ids[1]).await;
        assert_eq!(rig.scene().await.id, ids[1]);
        activate(ids[0]).await;
        if round == 1 {
            rig.apply_layout(&bare).await;
        }
        let scene = rig.scene().await;
        assert_eq!(scene.id, ids[0]);
        let back = rig.placed_screens(&screen).await;
        assert_eq!(
            back.len(),
            1,
            "the screen is still placed after coming back"
        );
        assert_eq!(back[0].id, placed[0].id);
        assert_eq!(back[0].position, placed[0].position);
        assert!(scene.display_zone_for(screen.device).is_none());
        assert_eq!(
            scoped(scene.primary_zone().expect("primary zone")),
            vec![(stored_layers[0].clone(), vec![placed[0].id.clone()])],
            "its face is still its layer"
        );
        let read = rig.get_face(&screen).await;
        assert_face(
            &read,
            face,
            &screen_zone_id(screen.device).to_string(),
            "scene",
            (true, false),
            "scene",
        );
    }

    // Taking the screen out of the zone takes it out of the layout in
    // the same write, so no rebuild of the zone brings it back.
    rig.reverse(&answer["data"]).await;
    assert!(rig.placed_screens(&screen).await.is_empty());
    rig.apply_layout(&bare).await;
    assert!(
        rig.placed_screens(&screen).await.is_empty(),
        "a screen taken out of the zone stays out when its layout is applied again"
    );
    activate(ids[1]).await;
    activate(ids[0]).await;
    assert!(
        rig.placed_screens(&screen).await.is_empty(),
        "and after leaving for another scene and coming back"
    );
    let scene = rig.scene().await;
    assert!(
        scene.display_zone_for(screen.device).is_some(),
        "and goes on showing its face from a zone of its own"
    );
}

// ── A screen's output leaving and returning ──────────────────────────────

/// What a scene stores, with the counters a write moves set aside.
fn stored_content(scene: &Scene) -> Vec<Zone> {
    scene
        .zones
        .iter()
        .cloned()
        .map(|mut zone| {
            zone.layers_version = 0;
            zone.controls_version = 0;
            zone
        })
        .collect()
}

#[tokio::test]
async fn undoing_the_edit_that_placed_a_screen_returns_its_face_and_redoing_converts_it() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    rig.ok(
        Method::PUT,
        &format!("/api/v1/displays/{}/face", screen.device),
        Some(json!({
            "effect_id": face.to_string(),
            "scope": "scene",
            "blend_mode": "screen",
            "opacity": 0.5
        })),
    )
    .await;
    let unplaced = rig.scene().await;

    let placed_receipt = rig.place(&screen).await;
    let placed = rig.scene().await;
    assert!(placed.display_zone_for(screen.device).is_none());

    let undo_receipt = rig.reverse(&placed_receipt).await;
    let undone = rig.scene().await;
    assert_eq!(
        stored_content(&undone),
        stored_content(&unplaced),
        "the undo leaves the scene as it was before the screen was placed"
    );
    assert!(
        undo_receipt["document"]["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .any(|zone| zone["id"] == screen.view && zone.get("view_of").is_none()),
        "and answers with the stored zone, under the id the client holds"
    );
    let read = rig.get_face(&screen).await;
    assert_face(&read, face, &screen.view, "scene", (true, false), "scene");

    rig.reverse(&undo_receipt).await;
    assert_eq!(
        stored_content(&rig.scene().await),
        stored_content(&placed),
        "the redo converts it again"
    );
    let read = rig.get_face(&screen).await;
    assert_face(&read, face, &screen.view, "scene", (true, false), "scene");
}

impl Rig {
    /// Create a stored layout holding `outputs`, and return its id.
    async fn layout(&self, name: &str, outputs: Vec<Output>) -> String {
        let created = self
            .ok(
                Method::POST,
                "/api/v1/layouts",
                Some(json!({ "name": name })),
            )
            .await;
        let id = created["id"].as_str().expect("layout id").to_owned();
        self.ok(
            Method::PUT,
            &format!("/api/v1/layouts/{id}"),
            Some(json!({ "zones": outputs })),
        )
        .await;
        id
    }

    async fn apply_layout(&self, id: &str) {
        self.ok(
            Method::POST,
            &format!("/api/v1/layouts/{id}/apply"),
            Some(json!({})),
        )
        .await;
    }
}

#[tokio::test]
async fn applying_a_layout_moves_a_face_with_its_screen_and_announces_it() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let bare = rig.layout("Bare", Vec::new()).await;
    rig.put_face(&screen, face, "scene").await;
    let layer = layer_ids(&rig.view(&screen).await).remove(0);
    let stored = rig.scene().await.display_zone_for(screen.device).cloned();
    assert!(stored.is_some(), "no zone places the screen yet");

    for (layout, placed) in [(&desk, true), (&bare, false), (&desk, true), (&bare, false)] {
        let mut events = rig.state.event_bus.subscribe_all();

        rig.apply_layout(layout).await;

        let scene = rig.scene().await;
        assert_eq!(
            scene.display_zone_for(screen.device).is_none(),
            placed,
            "the face is screen layers exactly while a zone places the screen"
        );
        assert_eq!(
            scoped(scene.primary_zone().expect("primary zone")),
            if placed {
                vec![(layer.clone(), vec![screen.output.clone()])]
            } else {
                Vec::new()
            },
            "no layer scoped to the screen is left behind when it leaves"
        );
        let read = rig.get_face(&screen).await;
        assert_face(&read, face, &screen.view, "scene", (true, false), "scene");
        assert_eq!(layer_ids(&rig.view(&screen).await), vec![layer.clone()]);
        assert_eq!(
            changed_display_zones(&mut events),
            vec![(screen.view.clone(), ZoneChangeKind::Updated)],
            "the layout change is announced under the screen's zone id"
        );
        if !placed {
            assert_eq!(
                scene
                    .display_zone_for(screen.device)
                    .map(|zone| (&zone.layers, &zone.display_target)),
                stored
                    .as_ref()
                    .map(|zone| (&zone.layers, &zone.display_target)),
                "the stored zone is the one that was stored"
            );
        }
    }

    // A clear cannot delete the face because its screen is not placed.
    rig.ok(Method::POST, "/api/v1/scene/clear", Some(json!({})))
        .await;
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        face.to_string()
    );
}

#[tokio::test]
async fn activating_a_scene_decides_once_against_the_layout_it_follows() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let bare = rig.layout("Bare", Vec::new()).await;
    // Two scenes with the same stored face: one follows the layout that
    // holds the screen, the other the layout that does not.
    let mut ids = Vec::new();
    for (name, layout) in [("On Desk", &desk), ("On Bare", &bare)] {
        let mut scene = hypercolor_core::scene::make_scene(name);
        scene.layout_id = Some(layout.parse().expect("a layout id"));
        scene.zones =
            test_rig::blank_looks(rig.state.scene_manager.snapshot().await.zone_records());
        let mut stored = hypercolor_core::scene::screens::stored_display_zone(
            rig.state
                .scene_manager
                .snapshot()
                .await
                .screen_surfaces()
                .get(&screen.layout_id)
                .expect("the screen's surface"),
        );
        stored.layers.push(SceneLayer::from_effect(
            SceneLayerId::new(),
            face,
            HashMap::new(),
            HashMap::new(),
            None,
        ));
        scene.zones.push(stored);
        ids.push(scene.id);
        let mut mutation = rig.state.scene_manager.begin_mutation().await;
        mutation
            .create_scene(scene)
            .expect("scene should be created");
        commit_scene(&rig.state.domains.scene, mutation)
            .await
            .expect("the scene should commit");
    }

    // The live layout is the other one each time, so a decision taken
    // against it would be the wrong one.
    for (scene_id, live, converts) in [(ids[1], &desk, false), (ids[0], &bare, true)] {
        rig.apply_layout(live).await;
        let mut first = None;
        for _ in 0..2 {
            rig.ok(
                Method::POST,
                &format!("/api/v1/scenes/{scene_id}/activate"),
                Some(json!({})),
            )
            .await;
            let scene = rig.scene().await;
            assert_eq!(scene.id, scene_id);
            assert_eq!(
                scene.display_zone_for(screen.device).is_none(),
                converts,
                "the face is where the scene's own layout puts its screen"
            );
            let view = screen_zone_id(screen.device).to_string();
            let read = rig.get_face(&screen).await;
            assert_face(&read, face, &view, "scene", (true, false), "scene");
            match &first {
                None => first = Some(stored_content(&scene)),
                Some(first) => assert_eq!(
                    &stored_content(&scene),
                    first,
                    "activating it again changes nothing"
                ),
            }
            // Leave and come back, as a person switching scenes does.
            rig.ok(Method::POST, "/api/v1/scene/deactivate", Some(json!({})))
                .await;
        }
    }
}

#[tokio::test]
async fn deleting_the_scene_face_of_a_listed_screen_is_announced_as_a_change() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    rig.put_face(&screen, face, "scene").await;
    let mut events = rig.state.event_bus.subscribe_all();

    rig.ok(
        Method::DELETE,
        &format!("/api/v1/displays/{}/face?scope=scene", screen.device),
        None,
    )
    .await;

    assert_eq!(
        changed_display_zones(&mut events),
        vec![(screen.view.clone(), ZoneChangeKind::Updated)],
        "the screen is still listed, as an empty view under the same id"
    );
    assert_eq!(rig.view(&screen).await["id"], screen.view);
}

/// A layout publication rewrites a snapshot-locked scene's primary zone
/// like any other: the lock refuses authored edits, and following the
/// layout is not one. Following a rename and returning a face are part of
/// that rewrite. Only conversion waits for the lock to lift.
#[tokio::test]
async fn a_snapshot_locked_scene_keeps_its_face_through_layouts_that_rename_and_drop_its_screen() {
    let rig = rig();
    let face = rig.face("clock").await;
    let created = rig
        .ok(
            Method::POST,
            "/api/v1/scenes",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    let scene_id = created["id"].as_str().expect("scene id").to_owned();
    rig.ok(
        Method::POST,
        &format!("/api/v1/scenes/{scene_id}/activate"),
        Some(json!({})),
    )
    .await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let mut other_name = screen_output(&screen);
    other_name.id = "lcd-under-another-name".to_owned();
    let renamed = rig.layout("Renamed", vec![other_name]).await;
    let bare = rig.layout("Bare", Vec::new()).await;
    rig.apply_layout(&desk).await;
    rig.put_face(&screen, face, "scene").await;
    let layer = layer_ids(&rig.view(&screen).await).remove(0);
    rig.rewrite(|scene| scene.mutation_mode = hypercolor_types::scene::SceneMutationMode::Snapshot)
        .await;
    assert!(rig.scene().await.blocks_runtime_mutation());

    for (layout, outputs, stored) in [
        (&renamed, vec!["lcd-under-another-name"], false),
        (&bare, Vec::new(), true),
        (&renamed, vec!["lcd-under-another-name"], true),
    ] {
        rig.apply_layout(layout).await;

        let scene = rig.scene().await;
        let primary = scene.primary_zone().expect("primary zone");
        assert_eq!(
            primary
                .layout
                .zones
                .iter()
                .map(|output| output.id.as_str())
                .collect::<Vec<_>>(),
            outputs,
            "the locked scene's primary zone took the published layout"
        );
        let layers = scoped(primary);
        if stored {
            assert!(layers.is_empty(), "no layer is left behind in the zone");
            let zone = scene
                .display_zone_for(screen.device)
                .expect("a locked scene's face is returned, and not converted back");
            assert_eq!(zone.layers[0].id.to_string(), layer);
        } else {
            assert_eq!(
                layers,
                vec![(layer.clone(), vec![outputs[0].to_owned()])],
                "the face follows its screen to the id the layout gives it"
            );
            assert!(scene.display_zone_for(screen.device).is_none());
        }
        let manager = rig.state.scene_manager.snapshot().await;
        assert!(
            manager.resolved_zones().iter().any(|zone| zone
                .display_target
                .as_ref()
                .is_some_and(|target| target.device_id == screen.device)
                && zone.layers.iter().any(|held| held.id.to_string() == layer)),
            "the face reaches the render list"
        );
    }
}

#[tokio::test]
async fn a_screen_moved_away_from_a_layer_it_shares_keeps_its_face() {
    let rig = rig();
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;
    let desk = rig
        .ok(
            Method::POST,
            "/api/v1/scene/zones",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    let desk_id = desk["id"].as_str().expect("zone id").to_owned();
    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    let primary = document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .find(|zone| zone["role"] == "primary")
        .expect("primary zone");
    let index = primary["members"]
        .as_array()
        .expect("members")
        .iter()
        .position(|member| member["id"] == screen.output)
        .expect("the screen is a member");
    let placed = rig
        .scene()
        .await
        .primary_zone()
        .expect("primary zone")
        .layout
        .zones
        .iter()
        .find(|output| output.id == screen.output)
        .cloned()
        .expect("the screen's output");

    let receipt = rig
        .edit_members(json!([{
            "before": { "zone_id": primary["id"], "index": index, "output": placed },
            "after": { "zone_id": desk_id, "index": 0, "output": placed },
        }]))
        .await;

    let scene = rig.scene().await;
    assert_eq!(
        scoped(scene.primary_zone().expect("primary zone")),
        vec![(shared.clone(), vec![other.output.clone()])],
        "the screen that stayed keeps the layer under its id"
    );
    let desk_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id.to_string() == desk_id)
        .expect("the destination zone");
    let moved = scoped(desk_zone);
    assert_eq!(moved.len(), 1, "the moved screen arrives with its own copy");
    assert_ne!(moved[0].0, shared);
    assert_eq!(moved[0].1, vec![screen.output.clone()]);
    assert_eq!(
        layer_ids(&rig.view(&screen).await),
        vec![moved[0].0.clone()]
    );
    assert_eq!(layer_ids(&rig.view(&other).await), vec![shared.clone()]);

    // Undoing the move brings the copy back as a layer of its own.
    rig.reverse(&receipt).await;
    let scene = rig.scene().await;
    assert_eq!(
        sorted(
            scoped(scene.primary_zone().expect("primary zone"))
                .into_iter()
                .map(|(id, outputs)| format!("{id}:{}", outputs.join(",")))
                .collect()
        ),
        sorted(vec![
            format!("{shared}:{}", other.output),
            format!("{}:{}", moved[0].0, screen.output),
        ])
    );
}

/// The assign route moves a device by its layout device id. It plans its
/// carry in the same place the member edit does, so a screen that shares
/// a face with others takes its own copy along on this route too.
#[tokio::test]
async fn a_screen_assigned_away_from_a_layer_it_shares_keeps_its_face() {
    let rig = rig();
    let screen = rig.screen("Pump", true).await;
    let fan = rig.screen("Fan", true).await;
    let rear = rig.screen("Rear", true).await;
    let shared = rig
        .scoped_layer(fill_source(), &[&screen, &fan, &rear])
        .await;
    let desk = rig
        .ok(
            Method::POST,
            "/api/v1/scene/zones",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    let desk_id = desk["id"].as_str().expect("zone id").to_owned();

    rig.ok(
        Method::POST,
        &format!("/api/v1/scene/zones/{desk_id}/members"),
        Some(json!({ "device_id": screen.layout_id })),
    )
    .await;

    let scene = rig.scene().await;
    assert_eq!(
        scoped(scene.primary_zone().expect("primary zone")),
        vec![(
            shared.clone(),
            sorted(vec![fan.output.clone(), rear.output.clone()])
        )],
        "the screens that stayed keep the layer"
    );
    let desk_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id.to_string() == desk_id)
        .expect("the destination zone");
    let moved = scoped(desk_zone);
    assert_eq!(moved.len(), 1, "the moved screen arrives with its own copy");
    assert_ne!(moved[0].0, shared);
    assert_eq!(moved[0].1, vec![screen.output.clone()]);
    assert_eq!(
        layer_ids(&rig.view(&screen).await),
        vec![moved[0].0.clone()]
    );
    for stayed in [&fan, &rear] {
        assert_eq!(layer_ids(&rig.view(stayed).await), vec![shared.clone()]);
    }
    let manager = rig.state.scene_manager.snapshot().await;
    for panel in [&screen, &fan, &rear] {
        assert!(
            manager.resolved_zones().iter().any(|zone| zone
                .display_target
                .as_ref()
                .is_some_and(|target| target.device_id == panel.device)
                && !zone.layers.is_empty()),
            "all three panels show a face"
        );
    }
}

/// A layout that names one panel twice. The face sits on the second
/// output, and the view, the kept face's coverage, a face write, and the
/// render list all have to mean that one.
#[tokio::test]
async fn a_screen_a_layout_names_twice_has_one_face_everywhere() {
    let rig = rig();
    let face = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let next = rig.face("next").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let mut again = screen_output(&screen);
    again.id = "the-same-lcd-again".to_owned();
    let twice = rig
        .layout("Twice", vec![again, screen_output(&screen)])
        .await;
    rig.put_face(&screen, kept, "default").await;
    rig.apply_layout(&desk).await;
    rig.put_face(&screen, face, "scene").await;
    let layer = layer_ids(&rig.view(&screen).await).remove(0);

    rig.apply_layout(&twice).await;

    let panel_zones = || async {
        rig.state
            .scene_manager
            .snapshot()
            .await
            .resolved_zones()
            .iter()
            .filter(|zone| {
                zone.display_target
                    .as_ref()
                    .is_some_and(|target| target.device_id == screen.device)
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        scoped(&rig.primary().await),
        vec![(layer.clone(), vec![screen.output.clone()])]
    );
    assert_eq!(
        layer_ids(&rig.view(&screen).await),
        vec![layer.clone()],
        "the view lists the face"
    );
    let lowered = panel_zones().await;
    assert_eq!(lowered.len(), 1, "one display zone, not the kept face too");
    assert_eq!(lowered[0].layers[0].id.to_string(), layer);

    // A face write replaces the face where it is.
    rig.put_face(&screen, next, "scene").await;
    let layers = scoped(&rig.primary().await);
    assert_eq!(layers.len(), 1, "no layer is orphaned on the other output");
    assert_eq!(layers[0].1, vec![screen.output.clone()]);
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        next.to_string()
    );
    let lowered = panel_zones().await;
    assert_eq!(lowered.len(), 1);
    assert_eq!(lowered[0].layers.len(), 1);
}

/// An ordinary, unlocked scene whose layout is swapped over REST for one
/// that names the same panel differently.
#[tokio::test]
async fn applying_a_layout_that_renames_a_screen_takes_its_face_along() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let mut other_name = screen_output(&screen);
    other_name.id = "lcd-under-another-name".to_owned();
    let renamed = rig.layout("Renamed", vec![other_name]).await;
    rig.apply_layout(&desk).await;
    rig.put_face(&screen, face, "scene").await;
    let layer = layer_ids(&rig.view(&screen).await).remove(0);

    for (layout, output_id) in [
        (&renamed, "lcd-under-another-name"),
        (&desk, screen.output.as_str()),
        (&renamed, "lcd-under-another-name"),
    ] {
        rig.apply_layout(layout).await;

        let scene = rig.scene().await;
        assert_eq!(
            scoped(scene.primary_zone().expect("primary zone")),
            vec![(layer.clone(), vec![output_id.to_owned()])],
            "the face is scoped to the id this layout gives the screen"
        );
        assert!(
            scene.display_zone_for(screen.device).is_none(),
            "the screen never left, so nothing is stored for it"
        );
        assert_eq!(layer_ids(&rig.view(&screen).await), vec![layer.clone()]);
        let read = rig.get_face(&screen).await;
        assert_face(&read, face, &screen.view, "scene", (true, false), "scene");
        let manager = rig.state.scene_manager.snapshot().await;
        assert!(
            manager.resolved_zones().iter().any(|zone| zone
                .display_target
                .as_ref()
                .is_some_and(|target| target.device_id == screen.device)
                && zone.layers.iter().any(|held| held.id.to_string() == layer)),
            "the face reaches the render list"
        );
    }
}

/// Two scenes, each following a layout that names the same panel its own
/// way. A scene saved under one id and activated under a layout that uses
/// the other keeps its face on the panel.
#[tokio::test]
async fn activating_a_scene_whose_layout_renames_its_screen_keeps_the_face() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig.layout("Desk", vec![screen_output(&screen)]).await;
    let mut other_name = screen_output(&screen);
    other_name.id = "lcd-under-another-name".to_owned();
    let renamed = rig.layout("Renamed", vec![other_name]).await;
    // Both scenes hold the screen under the one id the rig has for it, and
    // each follows a layout with its own.
    rig.apply_layout(&desk).await;
    let mut scenes = Vec::new();
    for (name, follows, now) in [
        ("Follows Renamed", &renamed, "lcd-under-another-name"),
        ("Follows Desk", &desk, screen.output.as_str()),
    ] {
        let mut scene = hypercolor_core::scene::make_scene(name);
        scene.layout_id = Some(follows.parse().expect("a layout id"));
        scene.zones =
            test_rig::blank_looks(rig.state.scene_manager.snapshot().await.zone_records());
        let mut layer = SceneLayer::from_effect(
            SceneLayerId::new(),
            face,
            HashMap::new(),
            HashMap::new(),
            None,
        );
        layer.scope = Some(LayerScope {
            outputs: vec![screen.output.clone()],
        });
        scene
            .primary_zone_mut()
            .expect("primary zone")
            .layers
            .push(layer.clone());
        scenes.push((scene.id, layer.id.to_string(), now.to_owned()));
        let mut mutation = rig.state.scene_manager.begin_mutation().await;
        mutation
            .create_scene(scene)
            .expect("scene should be created");
        commit_scene(&rig.state.domains.scene, mutation)
            .await
            .expect("the scene should commit");
    }

    for _ in 0..2 {
        for (scene_id, layer, output_id) in &scenes {
            rig.ok(
                Method::POST,
                &format!("/api/v1/scenes/{scene_id}/activate"),
                Some(json!({})),
            )
            .await;

            let scene = rig.scene().await;
            assert_eq!(scene.id, *scene_id);
            assert_eq!(
                scoped(scene.primary_zone().expect("primary zone")),
                vec![(layer.clone(), vec![output_id.clone()])],
                "the face follows the screen to the id the scene's layout uses"
            );
            assert!(scene.display_zone_for(screen.device).is_none());
            let manager = rig.state.scene_manager.snapshot().await;
            assert!(
                manager.resolved_zones().iter().any(|zone| zone
                    .display_target
                    .as_ref()
                    .is_some_and(|target| target.device_id == screen.device)
                    && zone.layers.iter().any(|held| held.id.to_string() == *layer)),
                "the face reaches the render list"
            );
        }
    }
}

#[tokio::test]
async fn a_layer_write_that_makes_a_stored_zone_convertible_answers_with_the_view() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    // A stored zone that cannot convert while its first layer is
    // translucent.
    let mut layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        face,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    layer.opacity = 0.5;
    let layer_id = layer.id;
    let stored_id = screen_zone_id(screen.device);
    rig.rewrite(|scene| {
        scene.zones.push(Zone {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id: stored_id,
            name: "Pump Face".to_owned(),
            description: None,
            layers: vec![layer],
            layout: face_layout(screen.device),
            brightness: 1.0,
            enabled: true,
            color: None,
            display_target: Some(DisplayFaceTarget::new(screen.device)),
            role: ZoneRole::Display,
            controls_version: 0,
            layers_version: 0,
        });
    })
    .await;
    assert!(rig.scene().await.display_zone_for(screen.device).is_some());

    let mut opaque = effect_body(face);
    opaque["opacity"] = json!(1.0);
    let answered = rig
        .ok(
            Method::PUT,
            &format!("/api/v1/scene/zones/{stored_id}/layers/{layer_id}"),
            Some(opaque),
        )
        .await;

    assert!(
        rig.scene().await.display_zone_for(screen.device).is_none(),
        "the write made the zone convertible, and the commit converted it"
    );
    assert_eq!(
        answered["id"], screen.view,
        "the answer is the zone the commit left, not the one it removed"
    );
    assert_eq!(answered["view_of"]["member"], screen.output);
    assert_eq!(layer_ids(&answered), layer_ids(&rig.view(&screen).await));
}

// ── Screens that leave ───────────────────────────────────────────────────

#[tokio::test]
async fn deleting_a_display_removes_its_view_and_leaves_its_layers_waiting() {
    let rig = rig();
    let face = rig.face("clock").await;
    // A scene with a zone of its own keeps its placements itself, so no
    // layout holds the screen's box and nothing takes it out of the zone.
    rig.ok(
        Method::POST,
        "/api/v1/scene/zones",
        Some(json!({ "name": "Desk" })),
    )
    .await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    rig.put_face(&screen, face, "scene").await;
    let face_layer = scoped(&rig.primary().await).remove(0).0;
    let mut events = rig.state.event_bus.subscribe_all();

    rig.ok(
        Method::DELETE,
        &format!("/api/v1/simulators/displays/{}", screen.device),
        None,
    )
    .await;

    assert_eq!(
        removed_display_zones(&mut events),
        vec![screen.view.clone()],
        "the view's removal is published under its id"
    );
    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    assert_eq!(
        display_zone_ids(&document),
        vec![other.view.clone()],
        "a deleted display is no longer listed"
    );
    let layers = format!("/api/v1/scene/zones/{}/layers", screen.view);
    let (status, _) = rig
        .call(Method::POST, &layers, Some(effect_body(face)))
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "nothing can be written for a screen that is gone"
    );
    let manager = rig.state.scene_manager.snapshot().await;
    assert!(
        manager
            .active_scene()
            .expect("a scene is active")
            .zones
            .iter()
            .flat_map(|zone| zone.layers.iter())
            .any(|layer| layer.id.to_string() == face_layer),
        "the face layer stays in the scene, waiting for its output"
    );
    assert!(
        manager.resolved_zones().iter().all(|zone| zone
            .display_target
            .as_ref()
            .is_none_or(|target| target.device_id != screen.device)),
        "and nothing renders for the deleted device"
    );
}

#[tokio::test]
async fn deleting_a_display_placed_in_a_followed_zone_takes_its_box_out_for_good() {
    // The zone follows the active layout, so placing the screen wrote its
    // box there too. Deleting the display prunes the layout, the zone
    // follows, and nothing is left to bring the display back.
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    rig.put_face(&screen, face, "scene").await;
    let layout_id = rig.ok(Method::GET, "/api/v1/layouts/active", None).await["id"]
        .as_str()
        .expect("layout id")
        .to_owned();
    assert!(
        rig.state
            .domains
            .layout
            .current()
            .zones
            .iter()
            .any(|output| output.id == screen.output),
        "the layout the zone follows holds the placed screen"
    );
    let mut events = rig.state.event_bus.subscribe_all();

    rig.ok(
        Method::DELETE,
        &format!("/api/v1/simulators/displays/{}", screen.device),
        None,
    )
    .await;

    assert!(
        removed_display_zones(&mut events).contains(&screen.view),
        "the view's removal is published under its id"
    );
    for realign in 0..3 {
        if realign == 1 {
            rig.apply_layout(&layout_id).await;
        }
        if realign == 2 {
            rig.ok(Method::POST, "/api/v1/scene/deactivate", Some(json!({})))
                .await;
        }
        let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
        assert_eq!(
            display_zone_ids(&document),
            vec![other.view.clone()],
            "a deleted display is not listed, and no rebuild of the zone lists it again"
        );
        assert!(rig.placed_screens(&screen).await.is_empty());
        assert_eq!(rig.placed_screens(&other).await.len(), 1);
        assert!(
            rig.state
                .domains
                .layout
                .current()
                .zones
                .iter()
                .all(|output| output.device_id != screen.layout_id),
            "the layout no longer holds its box"
        );
    }
    let manager = rig.state.scene_manager.snapshot().await;
    let scene = manager.active_scene().expect("a scene is active");
    assert!(
        scene.display_zone_for(screen.device).is_none(),
        "no zone is stored for a display that is gone"
    );
    assert!(
        scene
            .zones
            .iter()
            .flat_map(|zone| zone.layers.iter())
            .filter_map(|layer| layer.scope.as_ref())
            .all(|scope| !scope.contains(&screen.output)),
        "and its face went with it, as the face of an unplaced display does"
    );
    assert!(
        manager.resolved_zones().iter().all(|zone| zone
            .display_target
            .as_ref()
            .is_none_or(|target| target.device_id != screen.device)),
        "nothing renders for the deleted device"
    );
}

#[tokio::test]
async fn a_screen_that_goes_away_is_listed_only_while_it_has_a_stack() {
    let rig = rig();
    let face = rig.face("clock").await;
    let faced = rig.screen("Pump", true).await;
    let bare = rig.screen("Fan", true).await;
    rig.put_face(&faced, face, "scene").await;
    for screen in [&faced, &bare] {
        assert!(
            rig.state
                .device_registry
                .set_state(&screen.device, DeviceState::Disabled)
                .await
        );
    }
    let mut events = rig.state.event_bus.subscribe_all();

    // What the daemon does when a display disconnects.
    rig.state.domains.display.sync_connected_surfaces().await;

    assert_eq!(removed_display_zones(&mut events), vec![bare.view.clone()]);
    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    assert_eq!(
        display_zone_ids(&document),
        vec![faced.view.clone()],
        "a screen with a stack stays listed, as its stored zone did"
    );
    assert_eq!(rig.get_face(&faced).await["effect"]["id"], face.to_string());
}

#[tokio::test]
async fn deleting_a_zone_answers_with_the_views_it_committed() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    rig.put_face(&screen, face, "scene").await;
    let desk = rig
        .ok(
            Method::POST,
            "/api/v1/scene/zones",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    let desk_id = desk["id"].as_str().expect("zone id").to_owned();

    let document = rig
        .ok(
            Method::DELETE,
            &format!("/api/v1/scene/zones/{desk_id}"),
            None,
        )
        .await;

    assert_eq!(
        display_zone_ids(&document),
        vec![screen.view.clone()],
        "the answer lists the screen's view beside the zones that remain"
    );
    let view = document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .find(|zone| zone["id"] == screen.view)
        .expect("the view");
    assert_eq!(view["layers"][0]["source"]["effect_id"], face.to_string());
}

/// A panel that has not been seen since the daemon started is still the
/// panel its output names, so deleting its zone keeps the face every scene
/// has for it, and the face is there once the panel is.
#[tokio::test]
async fn deleting_a_zone_keeps_the_faces_of_a_panel_that_was_never_plugged_in() {
    let rig = rig();
    let live_face = rig.face("clock").await;
    let saved_face = rig.face("gauge").await;
    let screen = rig.screen("Pump", false).await;
    let desk = rig
        .ok(
            Method::POST,
            "/api/v1/scene/zones",
            Some(json!({ "name": "Desk" })),
        )
        .await;
    rig.edit_members(json!([{
        "before": null,
        "after": { "zone_id": desk["id"], "index": 0, "output": screen_output(&screen) },
    }]))
    .await;
    rig.put_face(&screen, saved_face, "scene").await;
    let saved = rig
        .ok(
            Method::POST,
            "/api/v1/scenes/snapshot",
            Some(json!({ "name": "Saved" })),
        )
        .await;
    rig.put_face(&screen, live_face, "scene").await;

    let registry = &rig.state.device_registry;
    registry
        .remove(&screen.device)
        .await
        .expect("the panel was registered");
    rig.state.domains.display.sync_connected_surfaces().await;
    rig.ok(
        Method::DELETE,
        &format!("/api/v1/scene/zones/{}", desk["id"].as_str().expect("id")),
        None,
    )
    .await;

    activate_simulated_displays(
        &rig.state.driver_host().discovery_runtime(),
        &rig.state.simulated_displays,
    )
    .await
    .expect("the panel comes back");
    rig.state.domains.display.sync_connected_surfaces().await;
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        live_face.to_string()
    );
    let saved_id = saved["id"].as_str().expect("scene id");
    rig.ok(
        Method::POST,
        &format!("/api/v1/scenes/{saved_id}/activate"),
        None,
    )
    .await;
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        saved_face.to_string()
    );
}

/// The scene that says what a screen shows can be one that has nothing to do
/// with the zone that places the screen. Its face is replaced and cleared
/// there, and the locked scene beneath keeps its own.
#[tokio::test]
async fn a_face_is_written_in_the_scene_that_shows_it_and_nowhere_else() {
    let rig = rig();
    let studio_face = rig.face("clock").await;
    let movie_face = rig.face("gauge").await;
    let next_face = rig.face("dial").await;
    let screen = rig.screen("Pump", false).await;
    for name in ["Desk", "Theater"] {
        let zone = json!({ "name": name });
        rig.ok(Method::POST, "/api/v1/scene/zones", Some(zone))
            .await;
    }
    let desk = rig.ok(Method::GET, "/api/v1/scene/zones/Desk", None).await;
    rig.edit_members(json!([{
        "before": null,
        "after": { "zone_id": desk["id"], "index": 0, "output": screen_output(&screen) },
    }]))
    .await;
    rig.put_face(&screen, studio_face, "scene").await;
    let studio = rig
        .ok(
            Method::POST,
            "/api/v1/scenes/snapshot",
            Some(json!({ "name": "Studio", "zones": ["Desk"] })),
        )
        .await;
    let studio = format!("/api/v1/scenes/{}", studio["id"].as_str().expect("id"));
    let movie = rig
        .ok(
            Method::POST,
            "/api/v1/scenes",
            Some(json!({ "name": "Movie", "zones": ["Theater"] })),
        )
        .await;
    let movie = format!("/api/v1/scenes/{}", movie["id"].as_str().expect("id"));
    let mut document = rig.ok(Method::GET, &movie, None).await;
    document["zones"]
        .as_array_mut()
        .expect("zones")
        .push(json!({
            "name": "Pump",
            "role": "display",
            "enabled": true,
            "brightness": 1.0,
            "display_target": { "device_id": screen.device },
            "layers": [{ "source": { "type": "effect", "effect_id": movie_face.to_string() } }],
        }));
    rig.ok(Method::PUT, &movie, Some(document)).await;
    for scene in [&studio, &movie] {
        rig.ok(Method::POST, &format!("{scene}/activate"), None)
            .await;
    }
    let shown = async || rig.get_face(&screen).await["effect"]["id"].clone();
    let saved = async || rig.ok(Method::GET, &studio, None).await["zones"].clone();
    let studio_zones = saved().await;
    assert_eq!(shown().await, movie_face.to_string());

    rig.put_face(&screen, next_face, "scene").await;
    assert_eq!(shown().await, next_face.to_string());
    assert_eq!(saved().await, studio_zones, "replacing the face");

    let face = format!("/api/v1/displays/{}/face?scope=scene", screen.device);
    rig.ok(Method::DELETE, &face, None).await;
    assert_eq!(shown().await, studio_face.to_string(), "it was beneath");
    assert_eq!(saved().await, studio_zones, "clearing the face");

    let (status, _) = rig.call(Method::DELETE, &face, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "now Studio's would go");
    assert_eq!(saved().await, studio_zones);
}

// ── Events for a view ────────────────────────────────────────────────────

/// The display zones a commit published a change for, with the kind.
fn changed_display_zones(
    events: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
) -> Vec<(String, ZoneChangeKind)> {
    let mut changed = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let HypercolorEvent::ZoneChanged {
            zone_id,
            role: ZoneRole::Display,
            kind,
            ..
        } = event.event
        {
            changed.push((zone_id.to_string(), kind));
        }
    }
    changed
}

#[tokio::test]
async fn a_view_changed_through_its_owning_zone_is_published_under_its_own_id() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let primary = rig.primary().await.id;
    let mut events = rig.state.event_bus.subscribe_all();

    // A layer scoped to the screen, written to the zone that places it.
    let mut body = effect_body(face);
    body["scope"] = json!({ "outputs": [screen.output] });
    rig.ok(
        Method::POST,
        &format!("/api/v1/scene/zones/{primary}/layers"),
        Some(body),
    )
    .await;
    assert_eq!(
        changed_display_zones(&mut events),
        vec![(screen.view.clone(), ZoneChangeKind::Updated)],
        "the screen's view changed, and only that screen's"
    );

    // Pausing the owning zone stops the face without touching the view.
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").enabled = false)
        .await;
    assert_eq!(
        changed_display_zones(&mut events),
        vec![(screen.view.clone(), ZoneChangeKind::Updated)]
    );

    // A write that changes no screen publishes nothing for any view.
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").name = "Main".to_owned())
        .await;
    assert_eq!(changed_display_zones(&mut events), Vec::new());
    assert_eq!(layer_ids(&rig.view(&other).await).len(), 0);
}

/// Two snapshots hold the same face for a screen. Taking off the one it shows
/// changes no pixel, but its lock and its name are another scene's from then
/// on.
#[tokio::test]
async fn a_screen_is_announced_when_only_its_scene_changes() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    rig.put_face(&screen, face, "scene").await;
    for name in ["Theater", "Hall"] {
        let zone = json!({ "name": name });
        rig.ok(Method::POST, "/api/v1/scene/zones", Some(zone))
            .await;
    }
    for name in ["First", "Second"] {
        let snapshot = json!({ "name": name });
        rig.ok(Method::POST, "/api/v1/scenes/snapshot", Some(snapshot))
            .await;
    }
    let cover = json!({ "name": "Cover", "zones": ["Theater"] });
    rig.ok(Method::POST, "/api/v1/scenes", Some(cover)).await;
    for name in ["First", "Second", "Cover"] {
        rig.ok(
            Method::POST,
            &format!("/api/v1/scenes/{name}/activate"),
            None,
        )
        .await;
    }
    let shows = async || {
        let zone = format!("/api/v1/scene/zones/{}", screen.view);
        rig.ok(Method::GET, &zone, None).await["scene"]["name"].clone()
    };
    assert_eq!(shows().await, "Second");

    let mut events = rig.state.event_bus.subscribe_all();
    rig.ok(
        Method::POST,
        "/api/v1/scene/deactivate",
        Some(json!({ "scene": "Second" })),
    )
    .await;
    assert_eq!(shows().await, "First");
    assert_eq!(
        changed_display_zones(&mut events),
        vec![(screen.view.clone(), ZoneChangeKind::Updated)]
    );
}

// ── The zone's own effect ────────────────────────────────────────────────

#[tokio::test]
async fn the_active_effect_is_never_a_face_or_a_scoped_overlay() {
    let rig = rig();
    let aurora = rig.effect("aurora", EffectCategory::Ambient).await;
    let ripple = rig.effect("ripple", EffectCategory::Ambient).await;
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let active = || async {
        rig.state
            .domains
            .effects
            .active_primary_effect()
            .await
            .map(|(_, effect)| effect.id)
    };
    let layer = |effect: EffectId, scope: Option<&str>| {
        let mut layer = SceneLayer::from_effect(
            SceneLayerId::new(),
            effect,
            HashMap::new(),
            HashMap::new(),
            None,
        );
        layer.scope = scope.map(|output| LayerScope {
            outputs: vec![output.to_owned()],
        });
        layer
    };

    // A screen's face on top of the lighting.
    let stack = vec![layer(aurora, None), layer(face, Some(&screen.output))];
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").layers = stack)
        .await;
    assert_eq!(active().await, Some(aurora));

    // An overlay scoped to one output on top of the lighting.
    let stack = vec![layer(aurora, None), layer(ripple, Some(&screen.output))];
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").layers = stack)
        .await;
    assert_eq!(active().await, Some(aurora));

    // Only scoped layers: the zone runs no effect of its own, which is what
    // clearing the lighting under a face leaves behind.
    let stack = vec![layer(face, Some(&screen.output))];
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").layers = stack)
        .await;
    assert_eq!(active().await, None);
}

// ── Layer routes addressed to a view ─────────────────────────────────────

#[tokio::test]
async fn listing_a_views_layers_answers_the_screens_stack_bottom_to_top() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let first = rig.scoped_layer(effect_source(face), &[&screen]).await;
    rig.scoped_layer(fill_source(), &[&other]).await;
    let second = rig.scoped_layer(fill_source(), &[&screen, &other]).await;

    let listed = rig
        .ok(
            Method::GET,
            &format!("/api/v1/scene/zones/{}/layers", screen.view),
            None,
        )
        .await;

    assert_eq!(listed["total"], 2);
    let items = listed["items"].as_array().expect("items");
    assert_eq!(items[0]["id"], first);
    assert_eq!(items[1]["id"], second);
    assert!(items.iter().all(|layer| layer.get("scope").is_none()));
}

#[tokio::test]
async fn creating_a_layer_on_a_view_scopes_it_to_the_screen() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;

    let (status, created) = rig
        .call(
            Method::POST,
            &format!("/api/v1/scene/zones/{}/layers", screen.view),
            Some(effect_body(face)),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED);
    let view = &created["data"];
    assert_eq!(view["id"], screen.view, "the answer is the view");
    assert_eq!(view["role"], "display");
    let ids = layer_ids(view);
    assert_eq!(ids.len(), 1);
    let primary = rig.primary().await;
    assert_eq!(view["view_of"]["zone"], primary.id.to_string());
    assert_eq!(
        scoped(&primary),
        vec![(ids[0].clone(), vec![screen.output.clone()])]
    );
    assert_eq!(
        primary.layers.last().map(|layer| layer.id.to_string()),
        Some(ids[0].clone()),
        "the layer lands at the top of the owning stack"
    );

    let (status, refused) = rig
        .call(
            Method::POST,
            &format!("/api/v1/scene/zones/{}/layers", screen.view),
            Some(json!({
                "source": { "type": "color_fill", "rgba": [0.0, 0.0, 1.0, 1.0] },
                "scope": { "outputs": [screen.output] }
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["error"]["code"], "validation_error");
    assert_eq!(layer_ids(&rig.view(&screen).await).len(), 1);
}

#[tokio::test]
async fn creating_a_layer_for_a_screen_no_zone_places_stores_a_display_zone() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let zones_before = rig.scene().await.zones;

    let (status, created) = rig
        .call(
            Method::POST,
            &format!("/api/v1/scene/zones/{}/layers", screen.view),
            Some(effect_body(face)),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED);
    let zone = &created["data"];
    assert_eq!(
        zone["id"], screen.view,
        "the stored zone answers to the id the client addressed"
    );
    assert_eq!(zone["role"], "display");
    assert!(zone.get("view_of").is_none(), "no zone places the screen");
    assert_eq!(layer_ids(zone).len(), 1);
    let scene = rig.scene().await;
    let stored = scene
        .display_zone_for(screen.device)
        .expect("the layer is stored in a display zone");
    assert_eq!(stored.id.to_string(), screen.view);
    assert_eq!(stored.layers.len(), 1);
    assert_eq!(
        scene
            .zones
            .iter()
            .filter(|zone| zone.role != ZoneRole::Display)
            .cloned()
            .collect::<Vec<_>>(),
        zones_before,
        "no zone gains an output or a layer on the screen's behalf"
    );
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        face.to_string()
    );
    assert_eq!(rig.get_face(&screen).await["rendering"], "scene");
}

#[tokio::test]
async fn replacing_a_sole_layer_keeps_it_on_the_screen_whatever_the_request_says() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let below = rig.scoped_layer(fill_source(), &[&other]).await;
    let sole = rig.scoped_layer(fill_source(), &[&screen]).await;
    let above = rig.scoped_layer(fill_source(), &[&other]).await;

    let mut current = sole;
    for scope in [
        None,
        Some(Value::Null),
        Some(json!({ "outputs": [other.output] })),
    ] {
        let mut body = effect_body(face);
        if let Some(scope) = scope {
            body["scope"] = scope;
        }
        let view = rig
            .ok(
                Method::PUT,
                &format!("/api/v1/scene/zones/{}/layers/{current}", screen.view),
                Some(body),
            )
            .await;

        assert_eq!(view["id"], screen.view);
        let ids = layer_ids(&view);
        assert_eq!(ids.len(), 1);
        assert_eq!(view["layers"][0]["source"]["effect_id"], face.to_string());
        current.clone_from(&ids[0]);
        assert_eq!(
            scoped(&rig.primary().await),
            vec![
                (below.clone(), vec![other.output.clone()]),
                (current.clone(), vec![screen.output.clone()]),
                (above.clone(), vec![other.output.clone()]),
            ],
            "replaced in place, still on this screen alone"
        );
    }
}

#[tokio::test]
async fn replacing_a_shared_layer_splits_it_and_leaves_the_other_screen_alone() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;
    let other_before = rig.view(&other).await;

    let view = rig
        .ok(
            Method::PUT,
            &format!("/api/v1/scene/zones/{}/layers/{shared}", screen.view),
            Some(effect_body(face)),
        )
        .await;

    let ids = layer_ids(&view);
    assert_eq!(ids.len(), 1);
    assert_ne!(ids[0], shared, "this screen's copy has an id of its own");
    assert_eq!(view["layers"][0]["source"]["effect_id"], face.to_string());
    assert_eq!(
        scoped(&rig.primary().await),
        vec![
            (shared.clone(), vec![other.output.clone()]),
            (ids[0].clone(), vec![screen.output.clone()]),
        ],
        "the replacement sits directly above the layer it split from"
    );
    assert_eq!(
        rig.view(&other).await["layers"],
        other_before["layers"],
        "the other screen keeps the original"
    );
}

#[tokio::test]
async fn deleting_a_layer_removes_a_sole_one_and_narrows_a_shared_one() {
    let rig = rig();
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let sole = rig.scoped_layer(fill_source(), &[&screen]).await;
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;
    let other_before = rig.view(&other).await;

    let view = rig
        .ok(
            Method::DELETE,
            &format!("/api/v1/scene/zones/{}/layers/{sole}", screen.view),
            None,
        )
        .await;
    assert_eq!(view["id"], screen.view);
    assert_eq!(layer_ids(&view), vec![shared.clone()]);

    let view = rig
        .ok(
            Method::DELETE,
            &format!("/api/v1/scene/zones/{}/layers/{shared}", screen.view),
            None,
        )
        .await;
    assert!(
        layer_ids(&view).is_empty(),
        "the view is empty and still listed"
    );
    assert_eq!(
        scoped(&rig.primary().await),
        vec![(shared.clone(), vec![other.output.clone()])]
    );
    assert_eq!(rig.view(&other).await["layers"], other_before["layers"]);

    let (status, _) = rig
        .call(
            Method::DELETE,
            &format!("/api/v1/scene/zones/{}/layers/{shared}", screen.view),
            None,
        )
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a layer that is no longer this screen's is not found"
    );
}

#[tokio::test]
async fn reordering_a_view_moves_only_its_layers_and_splits_shared_ones() {
    let rig = rig();
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let theirs_low = rig.scoped_layer(fill_source(), &[&other]).await;
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;
    let theirs_high = rig.scoped_layer(fill_source(), &[&other]).await;
    let sole = rig.scoped_layer(fill_source(), &[&screen]).await;
    let other_before = layer_ids(&rig.view(&other).await);
    let uri = format!("/api/v1/scene/zones/{}/layers/order", screen.view);

    let same = rig
        .ok(
            Method::PATCH,
            &uri,
            Some(json!({ "order": [shared, sole] })),
        )
        .await;
    assert_eq!(layer_ids(&same), vec![shared.clone(), sole.clone()]);
    assert_eq!(
        scoped(&rig.primary().await).len(),
        4,
        "an order that changes nothing splits nothing"
    );

    let (status, _) = rig
        .call(Method::PATCH, &uri, Some(json!({ "order": [sole] })))
        .await;
    assert!(
        status.is_client_error(),
        "an order must name every layer of the view once"
    );

    let view = rig
        .ok(
            Method::PATCH,
            &uri,
            Some(json!({ "order": [sole, shared] })),
        )
        .await;

    assert_eq!(view["id"], screen.view);
    let ids = layer_ids(&view);
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], sole);
    assert_ne!(ids[1], shared, "the shared layer was split first");
    let stack = scoped(&rig.primary().await);
    assert_eq!(
        stack,
        vec![
            (theirs_low, vec![other.output.clone()]),
            (shared, vec![other.output.clone()]),
            (sole, vec![screen.output.clone()]),
            (theirs_high, vec![other.output.clone()]),
            (ids[1].clone(), vec![screen.output.clone()]),
        ],
        "this screen's layers trade the positions they held; no other layer moves"
    );
    assert_eq!(
        layer_ids(&rig.view(&other).await),
        other_before,
        "the other screen keeps its order"
    );
}

#[tokio::test]
async fn patching_controls_through_a_view_patches_this_screens_layer_alone() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let sole = rig.scoped_layer(effect_source(face), &[&screen]).await;
    let shared = rig
        .scoped_layer(effect_source(face), &[&screen, &other])
        .await;
    let patch = json!({ "values": { "speed": { "kind": "float", "value": 0.75 } } });
    let speed_of = |zone: &Value, id: &str| {
        zone["layers"]
            .as_array()
            .expect("layers")
            .iter()
            .find(|layer| layer["id"] == id)
            .map(|layer| layer["source"]["controls"]["speed"]["value"].clone())
    };

    let patched = rig
        .ok(
            Method::PATCH,
            &format!("/api/v1/scene/zones/{}/layers/{sole}/controls", screen.view),
            Some(patch.clone()),
        )
        .await;
    assert_eq!(patched["id"], screen.view);
    assert_eq!(speed_of(&patched, &sole), Some(json!(0.75)));
    assert_eq!(
        scoped(&rig.primary().await).len(),
        2,
        "a sole layer is patched in place"
    );

    let patched = rig
        .ok(
            Method::PATCH,
            &format!(
                "/api/v1/scene/zones/{}/layers/{shared}/controls",
                screen.view
            ),
            Some(patch),
        )
        .await;
    let ids = layer_ids(&patched);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[1], shared, "the shared layer was split first");
    assert_eq!(speed_of(&patched, &ids[1]), Some(json!(0.75)));
    let theirs = rig.view(&other).await;
    assert_eq!(layer_ids(&theirs), vec![shared.clone()]);
    assert_ne!(
        speed_of(&theirs, &shared),
        Some(json!(0.75)),
        "the other screen's controls are untouched"
    );
}

// ── The unchanged Studio path ────────────────────────────────────────────

#[tokio::test]
async fn a_client_that_only_knows_display_zones_can_add_remove_and_replace_a_face() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let weather = rig.face("weather").await;
    let screen = rig.screen("Pump", true).await;
    let layers = format!("/api/v1/scene/zones/{}/layers", screen.view);

    // The first face on a screen that has no layers.
    let document = rig.ok(Method::GET, "/api/v1/scene", None).await;
    let listed = document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .find(|zone| zone["role"] == "display")
        .cloned()
        .expect("the empty screen is listed, or its first face has nowhere to go");
    assert_eq!(listed["id"], screen.view);
    let view = rig
        .ok(Method::POST, &layers, Some(effect_body(clock)))
        .await;
    let first = layer_ids(&view).remove(0);
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        clock.to_string()
    );

    // Delete the screen's last layer, then add one again.
    let view = rig
        .ok(Method::DELETE, &format!("{layers}/{first}"), None)
        .await;
    assert!(layer_ids(&view).is_empty());
    assert!(rig.get_face(&screen).await.is_null());
    assert_eq!(
        rig.view(&screen).await["id"],
        screen.view,
        "the emptied screen keeps its view"
    );
    let view = rig
        .ok(Method::POST, &layers, Some(effect_body(clock)))
        .await;
    let second = layer_ids(&view).remove(0);

    // Replace the face with a request that carries no scope.
    let view = rig
        .ok(
            Method::PUT,
            &format!("{layers}/{second}"),
            Some(effect_body(weather)),
        )
        .await;
    let replaced = layer_ids(&view).remove(0);
    assert_eq!(
        view["layers"][0]["source"]["effect_id"],
        weather.to_string()
    );
    assert_eq!(
        scoped(&rig.primary().await),
        vec![(replaced, vec![screen.output.clone()])],
        "it stays on that screen"
    );
    assert_eq!(
        rig.get_face(&screen).await["effect"]["id"],
        weather.to_string()
    );
}

// ── The face routes ──────────────────────────────────────────────────────

/// Assert the fields `GET /displays/{id}/face` answers with.
fn assert_face(
    payload: &Value,
    effect: EffectId,
    zone: &str,
    live_scope: &str,
    assigned: (bool, bool),
    rendering: &str,
) {
    assert_eq!(payload["effect"]["id"], effect.to_string(), "effect");
    assert_eq!(payload["zone"]["id"], zone, "zone");
    assert_eq!(payload["live_scope"], live_scope, "live_scope");
    assert_eq!(payload["scene_assigned"], assigned.0, "scene_assigned");
    assert_eq!(payload["default_assigned"], assigned.1, "default_assigned");
    assert_eq!(payload["rendering"], rendering, "rendering");
}

#[tokio::test]
async fn reading_a_face_answers_row_by_row() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let screen = rig.screen("Pump", true).await;
    let layers = format!("/api/v1/scene/zones/{}/layers", screen.view);

    // No screen layers, no kept face.
    assert!(rig.get_face(&screen).await.is_null());

    // Other layers only, enabled, no kept face.
    let fill = layer_ids(&rig.ok(Method::POST, &layers, Some(fill_body())).await).remove(0);
    assert!(rig.get_face(&screen).await.is_null());

    // Other layers only, enabled, kept face stored: the changed row.
    let stored = rig.put_face(&screen, kept, "default").await;
    let kept_zone = stored["zone"]["id"].as_str().expect("kept zone").to_owned();
    assert_face(
        &rig.get_face(&screen).await,
        kept,
        &kept_zone,
        "default",
        (false, true),
        "scene",
    );

    // Other layers only, disabled, kept face stored.
    let mut disabled = fill_body();
    disabled["enabled"] = json!(false);
    let fill = layer_ids(
        &rig.ok(Method::PUT, &format!("{layers}/{fill}"), Some(disabled))
            .await,
    )
    .remove(0);
    assert_face(
        &rig.get_face(&screen).await,
        kept,
        &kept_zone,
        "default",
        (false, true),
        "default",
    );

    // No screen layers, kept face stored.
    rig.ok(Method::DELETE, &format!("{layers}/{fill}"), None)
        .await;
    assert_face(
        &rig.get_face(&screen).await,
        kept,
        &kept_zone,
        "default",
        (false, true),
        "default",
    );

    // No screen layers in a paused zone, kept face stored.
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").enabled = false)
        .await;
    assert_face(
        &rig.get_face(&screen).await,
        kept,
        &kept_zone,
        "default",
        (false, true),
        "none",
    );
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").enabled = true)
        .await;

    // Face layer, enabled.
    let face = layer_ids(
        &rig.ok(Method::POST, &layers, Some(effect_body(clock)))
            .await,
    )
    .remove(0);
    assert_face(
        &rig.get_face(&screen).await,
        clock,
        &screen.view,
        "scene",
        (true, true),
        "scene",
    );

    // Face layer in a paused zone.
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").enabled = false)
        .await;
    assert_face(
        &rig.get_face(&screen).await,
        clock,
        &screen.view,
        "scene",
        (true, true),
        "none",
    );
    rig.rewrite(|scene| scene.primary_zone_mut().expect("primary").enabled = true)
        .await;

    // Face layer, disabled.
    let mut disabled = effect_body(clock);
    disabled["enabled"] = json!(false);
    rig.ok(Method::PUT, &format!("{layers}/{face}"), Some(disabled))
        .await;
    assert_face(
        &rig.get_face(&screen).await,
        clock,
        &screen.view,
        "scene",
        (true, true),
        "none",
    );
}

#[tokio::test]
async fn reading_a_face_whose_effect_is_not_installed_is_not_found() {
    let rig = rig();
    let screen = rig.screen("Pump", true).await;
    rig.scoped_layer(effect_source(EffectId::from(Uuid::now_v7())), &[&screen])
        .await;

    let (status, body) = rig
        .call(
            Method::GET,
            &format!("/api/v1/displays/{}/face", screen.device),
            None,
        )
        .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "effect_not_found");
}

#[tokio::test]
async fn putting_a_scene_face_makes_it_the_screens_whole_stack() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let uri = format!("/api/v1/displays/{}/face", screen.device);

    let written = rig.put_face(&screen, clock, "scene").await;
    assert_face(
        &written,
        clock,
        &screen.view,
        "scene",
        (true, false),
        "scene",
    );
    assert_eq!(written["scene_id"], SceneId::DEFAULT.to_string());
    assert_eq!(written["device_id"], screen.device.to_string());
    let primary = rig.primary().await;
    let stack = scoped(&primary);
    assert_eq!(stack.len(), 1);
    assert_eq!(stack[0].1, vec![screen.output.clone()]);
    let layer = primary.layers.last().expect("the face layer");
    assert_eq!(
        layer.blend,
        BlendMode::Alpha,
        "an omitted blend means alpha"
    );
    assert!((layer.opacity - 1.0).abs() < f32::EPSILON);
    assert!(layer.enabled);

    // Sole layers are removed; the screen leaves shared ones.
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;
    let written = rig
        .ok(
            Method::PUT,
            &uri,
            Some(json!({
                "effect_id": clock.to_string(),
                "scope": "scene",
                "blend_mode": "replace",
                "opacity": 0.3,
                "controls": { "speed": { "kind": "float", "value": 0.25 } }
            })),
        )
        .await;
    assert_face(
        &written,
        clock,
        &screen.view,
        "scene",
        (true, false),
        "scene",
    );
    let ids = layer_ids(&written["zone"]);
    assert_eq!(ids.len(), 1, "the stack becomes one layer");
    assert_eq!(
        written["zone"]["layers"][0]["source"]["controls"]["speed"]["value"],
        json!(0.25)
    );
    assert_eq!(written["zone"]["display_target"]["blend_mode"], "replace");
    assert!(
        written["zone"]["display_target"].get("opacity").is_none(),
        "a replacing face is forced to full opacity"
    );
    assert_eq!(
        sorted(
            scoped(&rig.primary().await)
                .into_iter()
                .map(|(id, outputs)| format!("{id}:{}", outputs.join(",")))
                .collect()
        ),
        sorted(vec![
            format!("{shared}:{}", other.output),
            format!("{}:{}", ids[0], screen.output),
        ])
    );

    // The requests the route has always refused.
    let (status, _) = rig
        .call(
            Method::PUT,
            &uri,
            Some(json!({ "effect_id": Uuid::now_v7().to_string(), "scope": "scene" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let lighting = rig.effect("aurora", EffectCategory::Ambient).await;
    let (status, body) = rig
        .call(
            Method::PUT,
            &uri,
            Some(json!({ "effect_id": lighting.to_string(), "scope": "scene" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "validation_error");
    let (status, _) = rig
        .call(
            Method::PUT,
            &format!("/api/v1/displays/{}/face", DeviceId::new()),
            Some(json!({ "effect_id": clock.to_string(), "scope": "scene" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an unknown device");
}

#[tokio::test]
async fn putting_a_scene_face_for_a_screen_no_zone_places_stores_a_display_zone() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let screen = rig.screen("Pump", false).await;
    let zones_before = rig.scene().await.zones;

    let written = rig
        .ok(
            Method::PUT,
            &format!("/api/v1/displays/{}/face", screen.device),
            Some(json!({
                "effect_id": clock.to_string(),
                "scope": "scene",
                "blend_mode": "screen",
                "opacity": 0.5
            })),
        )
        .await;

    assert_face(
        &written,
        clock,
        &screen.view,
        "scene",
        (true, false),
        "scene",
    );
    assert_eq!(written["zone"]["display_target"]["blend_mode"], "screen");
    assert!(written["zone"].get("view_of").is_none());
    let scene = rig.scene().await;
    let stored = scene
        .display_zone_for(screen.device)
        .expect("the face is stored as a display zone");
    assert_eq!(stored.id.to_string(), screen.view);
    assert_eq!(
        scene
            .zones
            .iter()
            .filter(|zone| zone.role != ZoneRole::Display)
            .cloned()
            .collect::<Vec<_>>(),
        zones_before,
        "no zone gains an output or a layer on the screen's behalf"
    );

    let deleted = rig
        .ok(
            Method::DELETE,
            &format!("/api/v1/displays/{}/face?scope=scene", screen.device),
            None,
        )
        .await;
    assert_eq!(deleted["deleted"], true);
    assert!(rig.scene().await.display_zone_for(screen.device).is_none());
    assert!(layer_ids(&rig.view(&screen).await).is_empty());
}

#[tokio::test]
async fn putting_a_kept_face_leaves_the_scene_alone() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let screen = rig.screen("Pump", true).await;
    let before = rig.scene().await;

    // An omitted scope means the kept face.
    let written = rig
        .ok(
            Method::PUT,
            &format!("/api/v1/displays/{}/face", screen.device),
            Some(json!({ "effect_id": kept.to_string() })),
        )
        .await;
    let kept_zone = written["zone"]["id"].as_str().expect("zone").to_owned();
    assert_ne!(
        kept_zone, screen.view,
        "the kept face has a zone of its own"
    );
    assert_face(
        &written,
        kept,
        &kept_zone,
        "default",
        (false, true),
        "default",
    );
    assert_eq!(rig.scene().await.zones, before.zones);

    // Under a scene face the kept one is stored and stays hidden.
    rig.put_face(&screen, clock, "scene").await;
    let written = rig.put_face(&screen, kept, "default").await;
    assert_face(&written, kept, &kept_zone, "scene", (true, true), "scene");
}

#[tokio::test]
async fn deleting_a_face_clears_the_scene_stack_or_the_kept_face() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let uri = format!("/api/v1/displays/{}/face", screen.device);
    rig.put_face(&screen, kept, "default").await;
    rig.put_face(&screen, clock, "scene").await;
    let shared = rig.scoped_layer(fill_source(), &[&screen, &other]).await;

    let deleted = rig
        .ok(Method::DELETE, &format!("{uri}?scope=scene"), None)
        .await;
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["scope"], "scene");
    assert_eq!(deleted["scene_id"], SceneId::DEFAULT.to_string());
    assert_eq!(deleted["device_id"], screen.device.to_string());
    assert_eq!(
        scoped(&rig.primary().await),
        vec![(shared, vec![other.output.clone()])],
        "sole layers go, and the screen leaves the shared one"
    );
    assert_eq!(rig.get_face(&screen).await["live_scope"], "default");

    // The scope defaults to the kept face.
    let deleted = rig.ok(Method::DELETE, &uri, None).await;
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["scope"], "default");
    assert!(deleted.get("scene_id").is_none_or(Value::is_null));
    assert!(rig.get_face(&screen).await.is_null());
    let deleted = rig.ok(Method::DELETE, &uri, None).await;
    assert_eq!(deleted["deleted"], false, "nothing was stored any more");
}

#[tokio::test]
async fn deleting_a_scene_face_removes_a_stored_display_zone() {
    let rig = rig();
    let face = rig.face("clock").await;
    let screen = rig.screen("Pump", true).await;
    let mut layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        face,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    layer.opacity = 0.5;
    let layout = face_layout(screen.device);
    rig.rewrite(|scene| {
        scene.zones.push(Zone {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id: ZoneId::new(),
            name: "Pump Face".to_owned(),
            description: None,
            layers: vec![layer],
            layout,
            brightness: 1.0,
            enabled: true,
            color: None,
            display_target: Some(DisplayFaceTarget::new(screen.device)),
            role: ZoneRole::Display,
            controls_version: 0,
            layers_version: 0,
        });
    })
    .await;

    let deleted = rig
        .ok(
            Method::DELETE,
            &format!("/api/v1/displays/{}/face?scope=scene", screen.device),
            None,
        )
        .await;

    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["scope"], "scene");
    assert!(rig.scene().await.display_zone_for(screen.device).is_none());
    assert!(layer_ids(&rig.view(&screen).await).is_empty());
}

#[tokio::test]
async fn patching_composition_answers_row_by_row() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let uri = format!("/api/v1/displays/{}/face/composition", screen.device);
    let patch = json!({ "blend_mode": "screen", "opacity": 0.6 });

    // An empty body is a validation error.
    let (status, _) = rig.call(Method::PATCH, &uri, Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Neither assigned nor kept.
    let (status, _) = rig.call(Method::PATCH, &uri, Some(patch.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Not assigned, kept face stored: the kept face is patched.
    rig.put_face(&screen, kept, "default").await;
    let patched = rig.ok(Method::PATCH, &uri, Some(patch.clone())).await;
    assert_eq!(patched["effect"]["id"], kept.to_string());
    assert_eq!(patched["live_scope"], "default");
    assert_eq!(patched["zone"]["display_target"]["blend_mode"], "screen");
    assert!(scoped(&rig.primary().await).is_empty());

    // Assigned: the bottom enabled screen layer is patched, split if shared.
    let shared = rig
        .scoped_layer(effect_source(clock), &[&screen, &other])
        .await;
    let patched = rig.ok(Method::PATCH, &uri, Some(patch)).await;
    assert_eq!(patched["effect"]["id"], clock.to_string());
    assert_eq!(patched["zone"]["id"], screen.view);
    assert_eq!(patched["live_scope"], "scene");
    assert_eq!(patched["scene_assigned"], true);
    assert_eq!(patched["rendering"], "scene");
    assert_eq!(patched["zone"]["display_target"]["blend_mode"], "screen");
    let ids = layer_ids(&patched["zone"]);
    assert_ne!(ids[0], shared, "the shared layer was split first");
    let primary = rig.primary().await;
    let mine = primary
        .layers
        .iter()
        .find(|layer| layer.id.to_string() == ids[0])
        .expect("this screen's copy");
    assert_eq!(mine.blend, BlendMode::Screen);
    assert!((mine.opacity - 0.6).abs() < 1e-6);
    let theirs = primary
        .layers
        .iter()
        .find(|layer| layer.id.to_string() == shared)
        .expect("the original");
    assert_ne!(
        theirs.blend,
        BlendMode::Screen,
        "the other screen is untouched"
    );
}

#[tokio::test]
async fn patching_face_controls_answers_row_by_row() {
    let rig = rig();
    let clock = rig.face("clock").await;
    let kept = rig.face("kept").await;
    let screen = rig.screen("Pump", true).await;
    let other = rig.screen("Fan", true).await;
    let uri = format!("/api/v1/displays/{}/face/controls", screen.device);
    let patch = json!({ "values": { "speed": { "kind": "float", "value": 0.75 } } });

    // The requests the route has always refused.
    let (status, _) = rig
        .call(Method::PATCH, &uri, Some(json!({ "values": {} })))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = rig
        .call(
            Method::PATCH,
            &uri,
            Some(json!({
                "values": { "speed": { "kind": "float", "value": 0.75 } },
                "clear_bindings": ["speed"]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Neither assigned nor kept.
    let (status, _) = rig.call(Method::PATCH, &uri, Some(patch.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Not assigned, kept face stored: merged into the kept face.
    rig.put_face(&screen, kept, "default").await;
    let patched = rig.ok(Method::PATCH, &uri, Some(patch.clone())).await;
    assert_eq!(patched["effect"]["id"], kept.to_string());
    assert_eq!(patched["live_scope"], "default");
    assert_eq!(
        patched["zone"]["layers"][0]["source"]["controls"]["speed"]["value"],
        json!(0.75)
    );

    // Assigned, exactly one face layer: patched, split if shared.
    let shared = rig
        .scoped_layer(effect_source(clock), &[&screen, &other])
        .await;
    let patched = rig.ok(Method::PATCH, &uri, Some(patch.clone())).await;
    assert_eq!(patched["effect"]["id"], clock.to_string());
    assert_eq!(patched["zone"]["id"], screen.view);
    assert_eq!(patched["live_scope"], "scene");
    assert_eq!(patched["rendering"], "scene");
    let ids = layer_ids(&patched["zone"]);
    assert_ne!(ids[0], shared, "the shared layer was split first");
    assert_eq!(
        patched["zone"]["layers"][0]["source"]["controls"]["speed"]["value"],
        json!(0.75)
    );
    assert!(
        rig.view(&other).await["layers"][0]["source"]["controls"]
            .get("speed")
            .is_none_or(|speed| speed["value"] != json!(0.75)),
        "the other screen's controls are untouched"
    );

    // Assigned, more than one face layer.
    rig.scoped_layer(effect_source(clock), &[&screen]).await;
    let (status, _) = rig.call(Method::PATCH, &uri, Some(patch)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_daemon_advertises_screen_layers() {
    let rig = rig();

    let system = rig.ok(Method::GET, "/api/v1/system", None).await;

    let capabilities = system["status"]["capabilities"]
        .as_array()
        .expect("the server lists its capabilities");
    assert!(capabilities.contains(&json!("layer-scope")));
    assert!(capabilities.contains(&json!("screen-layers")));
}
