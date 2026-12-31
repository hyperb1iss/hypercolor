//! Capture through the MCP dispatcher with isolated preview and output lanes.

use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::bus::{CanvasFrame, ZonePreviewFrame};
use hypercolor_core::device::SegmentRange;
use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_daemon::app_state::AppState;
use hypercolor_daemon::mcp::tools::{execute_tool_response_with_state, execute_tool_with_state};
use hypercolor_daemon::preview_runtime::ZonePreviewSelection;
use hypercolor_driver_api::DeviceBackend;
use hypercolor_types::canvas::Canvas;
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::ZoneColors;
use hypercolor_types::scene::ZoneId;
use hypercolor_types::spatial::{LedTopology, SpatialLayout};
use serde_json::json;

#[tokio::test]
async fn capture_canvas_zone_burst_waits_for_only_the_requested_zone() {
    let state = AppState::new();
    let snapshot = state.scene_manager.snapshot().await;
    let scene = snapshot.active_scene().expect("default scene");
    let zone = &scene.zones[0];
    let other = ZoneId::new();
    let canvas = Canvas::new(zone.layout.canvas_width, zone.layout.canvas_height);
    let publish = |number| {
        state.event_bus.zone_preview_lane().send_replace(
            [(other, number + 10), (zone.id, number)]
                .map(|(zone_id, frame_number)| ZonePreviewFrame {
                    scene_id: scene.id,
                    zone_id,
                    frame: CanvasFrame::from_canvas(&canvas, frame_number, frame_number * 16),
                })
                .to_vec()
                .into(),
        );
    };
    publish(1);
    let args =
        json!({"zone": zone.name, "frames": 2, "interval_ms": 0, "width": 16, "format": "png"});
    let capture = execute_tool_response_with_state("capture_canvas", &args, &state);
    tokio::pin!(capture);
    tokio::select! {
        biased;
        result = &mut capture => panic!("returned a cached preview: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    assert_eq!(
        state.preview_runtime.zone_preview_selection(),
        ZonePreviewSelection::from_zone_ids([zone.id])
    );
    publish(2);
    // The first poll starts encoding. Publishing during encoding must
    // still count as a new frame on the second wait.
    tokio::select! {
        biased;
        result = &mut capture => panic!("returned before the second publication: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    publish(3);
    let result = capture.await.expect("zone burst");
    assert_eq!(result.images.len(), 2);
    for (index, expected) in [2, 3].into_iter().enumerate() {
        assert_eq!(result.payload["frames"][index]["frame_number"], expected);
        assert_eq!(result.payload["frames"][index]["fresh"], true);
        assert_eq!(result.images[index].mime_type, "image/png");
    }
    assert_eq!(state.preview_runtime.zone_preview_receiver_count(), 0);
    assert_eq!(state.preview_runtime.canvas_receiver_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn capture_canvas_rejects_unknown_zone_and_stops_after_a_stale_preview() {
    let state = AppState::new();
    let snapshot = state.scene_manager.snapshot().await;
    let scene = snapshot.active_scene().expect("default scene");
    let zone = &scene.zones[0];
    assert!(
        execute_tool_with_state("capture_canvas", &json!({"zone": "no such zone"}), &state)
            .await
            .is_err()
    );
    state.event_bus.zone_preview_lane().send_replace(
        vec![ZonePreviewFrame {
            scene_id: scene.id,
            zone_id: zone.id,
            frame: CanvasFrame::from_canvas(&Canvas::new(16, 16), 1, 16),
        }]
        .into(),
    );
    let result = execute_tool_response_with_state(
        "capture_canvas",
        &json!({"zone": zone.id, "frames": 3}),
        &state,
    )
    .await
    .expect("cached zone");
    assert_eq!(result.images.len(), 1);
    assert_eq!(result.payload["frames"][0]["fresh"], false);
    assert_eq!(state.preview_runtime.zone_preview_receiver_count(), 0);
}

async fn mock_strip(state: &AppState) -> DeviceId {
    let backend = Arc::new(MockDeviceBackend::new().with_device(&MockDeviceConfig {
        name: "Test Strip".into(),
        led_count: 2,
        topology: LedTopology::Point,
        id: None,
    }));
    let mut info = backend.device_infos()[0].clone();
    info.segments = ["Output 1", "Output 2"]
        .map(|name| {
            let mut segment = info.segments[0].clone();
            segment.name = name.into();
            segment.led_count = 1;
            segment
        })
        .to_vec();
    let id = state.device_registry.add(info.clone()).await;
    backend.connect(&id).await.expect("connect mock strip");
    let mut manager = state.backend_manager.lock().await;
    manager.register_backend(backend);
    manager.map_device_with_segment("mock:strip", "mock", id, Some(SegmentRange::new(0, 2)));
    assert!(manager.set_device_zone_segments("mock:strip", &info));
    id
}

fn strip_layout() -> SpatialLayout {
    let zones = ["main", "Output 1", "Output 2"].map(|name| {
        json!({
            "id": name, "name": name, "zone_name": name, "device_id": "mock:strip",
            "position": {"x": 0.5, "y": 0.5}, "size": {"x": 1.0, "y": 1.0},
            "rotation": 0.0, "topology": {"type": "point"}
        })
    });
    serde_json::from_value(json!({"id": "test", "name": "Test", "zones": zones, "version": 1}))
        .expect("strip layout")
}

#[tokio::test]
async fn capture_leds_observes_final_segment_writes_and_brightness_without_holding_the_manager() {
    let state = AppState::new();
    let id = mock_strip(&state).await;
    let layout = strip_layout();
    let mut colors = [
        ("main", [255, 0, 0]),
        ("Output 1", [0, 0, 0]),
        ("Output 2", [0, 0, 255]),
    ]
    .map(|(zone_id, color)| ZoneColors {
        zone_id: zone_id.into(),
        colors: vec![color],
    });
    // An unknown segment falls back to the base range, overlapping both
    // named segments. In this order, the two named segments win.
    state
        .backend_manager
        .lock()
        .await
        .write_frame(&colors, &layout);
    let args = json!({"device": "strip", "frames": 3});
    let capture = execute_tool_with_state("capture_leds", &args, &state);
    tokio::pin!(capture);
    colors.reverse();
    for brightness in [1.0, 0.0] {
        tokio::select! {
            biased;
            result = &mut capture => panic!("burst ended early: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        let mut manager = state
            .backend_manager
            .try_lock()
            .expect("reader released the manager");
        manager.write_frame_with_brightness(&colors, &layout, brightness, None);
    }
    let result = tokio::time::timeout(Duration::from_secs(3), capture)
        .await
        .expect("burst terminates")
        .expect("captured queue");
    assert_eq!(result["device_id"], id.to_string());
    assert_eq!(result["frames"][0]["rgb"], json!([[0, 0, 0], [0, 0, 255]]));
    assert_eq!(
        result["frames"][1]["rgb"],
        json!([[255, 0, 0], [255, 0, 0]])
    );
    assert_eq!(result["frames"][2]["rgb"], json!([[0, 0, 0], [0, 0, 0]]));
    assert_eq!(result["min_rgb"], json!([[0, 0, 0], [0, 0, 0]]));
    assert_eq!(result["max_rgb"], json!([[255, 0, 0], [255, 0, 255]]));
    assert_eq!(result["toggles"], json!([2, 1]));
}

#[tokio::test(start_paused = true)]
async fn capture_leds_refuses_inactive_queue_and_does_not_invent_samples() {
    let state = AppState::new();
    let id = mock_strip(&state).await;
    let args = json!({"device": id, "frames": 2});
    assert!(
        execute_tool_with_state("capture_leds", &args, &state)
            .await
            .is_err()
    );
    let colors = [ZoneColors {
        zone_id: "main".into(),
        colors: vec![[255, 255, 255]],
    }];
    state
        .backend_manager
        .lock()
        .await
        .write_frame(&colors, &strip_layout());
    let result = execute_tool_with_state("capture_leds", &args, &state)
        .await
        .expect("quiet queue");
    assert_eq!(result["frames"].as_array().expect("frames").len(), 1);
    assert_eq!(result["toggles"], json!([0, 0]));
}
