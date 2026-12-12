use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use hypercolor_tui::action::Action;
use hypercolor_tui::bridge::spawn_data_bridge;
use hypercolor_tui::state::PreviewTarget;
use hypercolor_types::api::system::{RenderLoopStatus, ServerInfo, SystemResource, SystemStatus};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct TestState {
    status: Arc<AtomicUsize>,
    scene: Arc<AtomicUsize>,
    control_surface: Arc<AtomicUsize>,
}

fn canonical_json(mut envelope: serde_json::Value) -> Json<serde_json::Value> {
    envelope["meta"] = serde_json::json!({
        "api_version": "v1",
        "request_id": "req_bridge",
        "timestamp": "2026-08-20T00:00:00Z"
    });
    Json(envelope)
}

async fn assert_canonical_subscription(socket: &mut WebSocket) {
    let Some(Ok(Message::Text(message))) = socket.recv().await else {
        panic!("expected a text subscription request");
    };
    let subscription: serde_json::Value =
        serde_json::from_str(&message).expect("subscription request should be JSON");
    assert_eq!(
        subscription.get("type").and_then(serde_json::Value::as_str),
        Some("subscribe")
    );
    assert!(subscription.get("preview_transport").is_none());
}

#[tokio::test]
async fn active_scene_event_refreshes_the_canonical_document() {
    let status_calls = Arc::new(AtomicUsize::new(0));
    let scene_calls = Arc::new(AtomicUsize::new(0));
    let state = TestState {
        status: Arc::clone(&status_calls),
        scene: Arc::clone(&scene_calls),
        control_surface: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route("/api/v1/system", get(status_handler))
        .route("/api/v1/effects", get(effects_handler))
        .route("/api/v1/devices", get(devices_handler))
        .route("/api/v1/library/favorites", get(favorites_handler))
        .route("/api/v1/scene", get(scene_handler))
        .route("/api/v1/ws", get(ws_handler))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let addr = listener.local_addr().expect("listener addr");
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve test router");
    });

    let cancel = CancellationToken::new();
    let (action_tx, mut action_rx) = mpsc::unbounded_channel();
    let bridge_cancel = cancel.clone();
    let (_preview_target_tx, preview_target) = watch::channel(PreviewTarget::SceneCanvas);
    let bridge = tokio::spawn(async move {
        spawn_data_bridge(
            "127.0.0.1".to_string(),
            addr.port(),
            None,
            action_tx,
            preview_target,
            bridge_cancel,
        )
        .await;
    });

    let updated = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Action::ActiveSceneUpdated(scene)) = action_rx.recv().await
                && scene.name == "Movie Night"
            {
                break (scene.name.clone(), scene.mutation_mode);
            }
        }
    })
    .await
    .expect("timed out waiting for scene status refresh");

    assert_eq!(updated.0, "Movie Night");
    assert_eq!(
        updated.1,
        hypercolor_types::scene::SceneMutationMode::Snapshot
    );
    assert_eq!(status_calls.load(Ordering::SeqCst), 2);
    assert_eq!(scene_calls.load(Ordering::SeqCst), 3);

    cancel.cancel();
    bridge.await.expect("bridge task should join");
    server.abort();
}

#[tokio::test]
async fn control_surface_event_refreshes_device_surface() {
    let control_surface_calls = Arc::new(AtomicUsize::new(0));
    let state = TestState {
        status: Arc::new(AtomicUsize::new(0)),
        scene: Arc::new(AtomicUsize::new(0)),
        control_surface: Arc::clone(&control_surface_calls),
    };

    let router = Router::new()
        .route("/api/v1/system", get(status_handler))
        .route("/api/v1/effects", get(effects_handler))
        .route("/api/v1/devices", get(devices_handler))
        .route("/api/v1/library/favorites", get(favorites_handler))
        .route(
            "/api/v1/control-surfaces/{id}",
            get(control_surface_handler),
        )
        .route("/api/v1/ws", get(control_surface_ws_handler))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let addr = listener.local_addr().expect("listener addr");
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve test router");
    });

    let cancel = CancellationToken::new();
    let (action_tx, mut action_rx) = mpsc::unbounded_channel();
    let bridge_cancel = cancel.clone();
    let (_preview_target_tx, preview_target) = watch::channel(PreviewTarget::SceneCanvas);
    let bridge = tokio::spawn(async move {
        spawn_data_bridge(
            "127.0.0.1".to_string(),
            addr.port(),
            None,
            action_tx,
            preview_target,
            bridge_cancel,
        )
        .await;
    });

    let refreshed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Action::DeviceControlSurfaceRefreshed { device_id, surface }) =
                action_rx.recv().await
            {
                break (device_id, surface.surface_id.clone(), surface.revision);
            }
        }
    })
    .await
    .expect("timed out waiting for control surface refresh");

    assert_eq!(refreshed.0, test_device_id());
    assert_eq!(refreshed.1, test_surface_id());
    assert_eq!(refreshed.2, 8);
    assert_eq!(control_surface_calls.load(Ordering::SeqCst), 1);

    cancel.cancel();
    bridge.await.expect("bridge task should join");
    server.abort();
}

async fn status_handler(State(state): State<TestState>) -> Json<serde_json::Value> {
    state.status.fetch_add(1, Ordering::SeqCst);

    canonical_json(serde_json::json!({
        "data": SystemResource {
          identity: ServerInfo::default(),
          status: Some(SystemStatus {
            running: true,
            global_brightness: 42,
            device_count: 3,
            render_loop: RenderLoopStatus {
                target_fps: 60,
                actual_fps: 59.8,
                ..RenderLoopStatus::default()
            },
            ..SystemStatus::default()
          })
        }
    }))
}

async fn scene_handler(State(state): State<TestState>) -> Json<serde_json::Value> {
    let call = state.scene.fetch_add(1, Ordering::SeqCst);
    let (name, mutation_mode) = if call <= 1 {
        ("Default", "live")
    } else {
        ("Movie Night", "snapshot")
    };
    canonical_json(serde_json::json!({
        "data": {
            "id": "0198c5b6-1111-7000-8000-000000000001",
            "name": name,
            "kind": "named",
            "is_default": false,
            "mutation_mode": mutation_mode,
            "revision": call + 1,
            "zones": []
        }
    }))
}

async fn effects_handler() -> Json<serde_json::Value> {
    canonical_json(serde_json::json!({
        "data": {
            "items": [],
            "total": 0,
            "page": {
                "offset": 0,
                "limit": 50,
                "has_more": false
            }
        }
    }))
}

async fn devices_handler() -> Json<serde_json::Value> {
    canonical_json(serde_json::json!({
        "data": {
            "items": [],
            "total": 0,
            "page": {
                "offset": 0,
                "limit": 50,
                "has_more": false
            }
        }
    }))
}

async fn favorites_handler() -> Json<serde_json::Value> {
    canonical_json(serde_json::json!({
        "data": {
            "items": [],
            "total": 0
        }
    }))
}

async fn control_surface_handler(
    Path(surface_id): Path<String>,
    State(state): State<TestState>,
) -> Json<serde_json::Value> {
    assert_eq!(surface_id, test_surface_id());
    state.control_surface.fetch_add(1, Ordering::SeqCst);

    canonical_json(serde_json::json!({
        "data": {
            "surface_id": test_surface_id(),
            "scope": {
                "device": {
                    "device_id": test_device_id(),
                    "driver_id": "wled"
                }
            },
            "schema_version": 1,
            "revision": 8,
            "groups": [],
            "fields": [],
            "actions": [],
            "values": {},
            "availability": {},
            "action_availability": {}
        }
    }))
}

async fn ws_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|mut socket| async move {
        let hello = serde_json::json!({
            "type": "hello",
            "state": {
                "running": true,
                "paused": false,
                "brightness": 42,
                "fps": {
                    "target": 60,
                    "delivered": 59.8
                },
                "device_count": 3,
                "total_leds": 120
            }
        });
        socket
            .send(Message::Text(hello.to_string().into()))
            .await
            .expect("send hello");

        assert_canonical_subscription(&mut socket).await;
        let subscribed = serde_json::json!({
            "type": "subscribed",
            "topics": []
        });
        socket
            .send(Message::Text(subscribed.to_string().into()))
            .await
            .expect("send subscription acknowledgment");

        let event = serde_json::json!({
            "type": "event",
            "event": "active_scene_changed",
            "data": {
                "previous": "default",
                "current": "scene_movie_night",
                "reason": "user_activate"
            }
        });
        socket
            .send(Message::Text(event.to_string().into()))
            .await
            .expect("send scene event");
    })
}

async fn control_surface_ws_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|mut socket| async move {
        let hello = serde_json::json!({
            "type": "hello",
            "state": {
                "running": true,
                "paused": false,
                "brightness": 42,
                "fps": {
                    "target": 60,
                    "delivered": 59.8
                },
                "device_count": 1,
                "total_leds": 225
            }
        });
        socket
            .send(Message::Text(hello.to_string().into()))
            .await
            .expect("send hello");

        assert_canonical_subscription(&mut socket).await;
        let subscribed = serde_json::json!({
            "type": "subscribed",
            "topics": []
        });
        socket
            .send(Message::Text(subscribed.to_string().into()))
            .await
            .expect("send subscription acknowledgment");

        let event = serde_json::json!({
            "type": "event",
            "event": "control_surface_changed",
            "data": {
                "kind": "values_changed",
                "surface_id": test_surface_id(),
                "revision": 8
            }
        });
        socket
            .send(Message::Text(event.to_string().into()))
            .await
            .expect("send control surface event");
    })
}

fn test_device_id() -> &'static str {
    "00000000-0000-0000-0000-000000000001"
}

fn test_surface_id() -> &'static str {
    "driver:wled:device:00000000-0000-0000-0000-000000000001"
}

const ZONE_THEATER: &str = "0198c5b6-1111-7000-8000-00000000000b";

/// Answers `/scene` with the Theater zone at 50% for the two bootstrap
/// reads, then at 80% once the zone events have landed.
async fn zone_scene_handler(State(state): State<TestState>) -> Json<serde_json::Value> {
    let call = state.scene.fetch_add(1, Ordering::SeqCst);
    let brightness = if call <= 1 { 0.5 } else { 0.8 };
    canonical_json(serde_json::json!({
        "data": {
            "id": "0198c5b6-1111-7000-8000-000000000001",
            "name": "Home",
            "kind": "named",
            "is_default": false,
            "revision": call + 1,
            "zones": [{
                "id": ZONE_THEATER,
                "name": "Theater",
                "role": "custom",
                "enabled": true,
                "brightness": brightness,
                "members": [],
                "layers": []
            }]
        }
    }))
}

async fn zone_burst_ws_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|mut socket| async move {
        let hello = serde_json::json!({
            "type": "hello",
            "state": {
                "running": true,
                "paused": false,
                "brightness": 42,
                "fps": { "target": 60, "delivered": 60.0 },
                "device_count": 1,
                "total_leds": 60
            }
        });
        socket
            .send(Message::Text(hello.to_string().into()))
            .await
            .expect("send hello");
        assert_canonical_subscription(&mut socket).await;
        let subscribed = serde_json::json!({ "type": "subscribed", "topics": [] });
        socket
            .send(Message::Text(subscribed.to_string().into()))
            .await
            .expect("send subscription acknowledgment");

        // A held brightness key elsewhere: one event per write.
        for _ in 0..5 {
            let event = serde_json::json!({
                "type": "event",
                "event": "zone_changed",
                "data": {
                    "scene_id": "0198c5b6-1111-7000-8000-000000000001",
                    "zone_id": ZONE_THEATER,
                    "role": "custom",
                    "kind": "updated"
                }
            });
            socket
                .send(Message::Text(event.to_string().into()))
                .await
                .expect("send zone event");
        }
        // Hold the socket open so the bridge does not reconnect.
        while socket.recv().await.is_some() {}
    })
}

#[tokio::test]
async fn zone_changed_bursts_refetch_the_scene_once() {
    let scene_calls = Arc::new(AtomicUsize::new(0));
    let state = TestState {
        status: Arc::new(AtomicUsize::new(0)),
        scene: Arc::clone(&scene_calls),
        control_surface: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route("/api/v1/system", get(status_handler))
        .route("/api/v1/effects", get(effects_handler))
        .route("/api/v1/devices", get(devices_handler))
        .route("/api/v1/library/favorites", get(favorites_handler))
        .route("/api/v1/scene", get(zone_scene_handler))
        .route("/api/v1/ws", get(zone_burst_ws_handler))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let addr = listener.local_addr().expect("listener addr");
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve test router");
    });

    let cancel = CancellationToken::new();
    let (action_tx, mut action_rx) = mpsc::unbounded_channel();
    let bridge_cancel = cancel.clone();
    let (_preview_target_tx, preview_target) = watch::channel(PreviewTarget::SceneCanvas);
    let bridge = tokio::spawn(async move {
        spawn_data_bridge(
            "127.0.0.1".to_string(),
            addr.port(),
            None,
            action_tx,
            preview_target,
            bridge_cancel,
        )
        .await;
    });

    let brightness = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Action::ActiveSceneUpdated(scene)) = action_rx.recv().await
                && let Some(zone) = scene.zones.first()
                && zone.brightness > 0.6
            {
                break zone.brightness;
            }
        }
    })
    .await
    .expect("timed out waiting for the zone refetch");
    assert!((brightness - 0.8).abs() < f32::EPSILON);

    // Five events, one refetch, after the two bootstrap reads.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(scene_calls.load(Ordering::SeqCst), 3);

    cancel.cancel();
    bridge.await.expect("bridge task should join");
    server.abort();
}
