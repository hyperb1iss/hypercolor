//! Scene zone brightness in the router: a zone's factor reaches the outputs
//! it owns, on the same curve as the master brightness, and nothing else.

use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{BackendManager, SceneZoneBrightness, SegmentRange};
use hypercolor_driver_api::DeviceBackend;
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::ZoneColors;
use hypercolor_types::scene::{DisplayFaceTarget, UnassignedBehavior, Zone, ZoneId, ZoneRole};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};

const WARM: [u8; 3] = [200, 120, 60];
const COOL: [u8; 3] = [60, 120, 200];

fn layout(outputs: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "zone-brightness".into(),
        name: "Zone Brightness".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: outputs,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn strip(id: &str, device_id: &str, led_count: u32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: device_id.into(),
        zone_name: None,
        position: NormalizedPosition { x: 0.5, y: 0.5 },
        size: NormalizedPosition { x: 1.0, y: 1.0 },
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        display_order: 0,
        attachment: None,
        brightness: None,
    }
}

fn zone(name: &str, brightness: f32, outputs: Vec<Output>) -> Zone {
    Zone {
        id: ZoneId::new(),
        name: name.into(),
        description: None,
        layers: Vec::new(),
        layout: layout(outputs),
        brightness,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Custom,
        controls_version: 0,
        layers_version: 0,
    }
}

fn colors(output_id: &str, color: [u8; 3], count: usize) -> ZoneColors {
    ZoneColors {
        zone_id: output_id.into(),
        colors: vec![color; count],
    }
}

fn mock_device(id: DeviceId, led_count: u32) -> MockDeviceConfig {
    MockDeviceConfig {
        name: format!("Strip {id}"),
        led_count,
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        id: Some(id),
    }
}

/// How a frame reaches the router.
#[derive(Clone, Copy)]
enum Path {
    /// The live path, scaled by the master brightness.
    Live(f32),
    /// The static path that carries the off color.
    Static,
}

/// Two outputs, `out_a` and `out_b`, each on its own four-LED device.
struct TwoDevices {
    a: DeviceId,
    b: DeviceId,
}

impl TwoDevices {
    fn new() -> Self {
        Self {
            a: DeviceId::new(),
            b: DeviceId::new(),
        }
    }

    fn layout() -> SpatialLayout {
        layout(vec![
            strip("out_a", "mock:a", 4),
            strip("out_b", "mock:b", 4),
        ])
    }

    fn zones(a: f32, b: f32) -> Vec<Zone> {
        vec![
            zone("A", a, vec![strip("out_a", "mock:a", 4)]),
            zone("B", b, vec![strip("out_b", "mock:b", 4)]),
        ]
    }

    /// Route one frame through a fresh router and return what each device
    /// received.
    async fn route(&self, zones: Option<&[Zone]>, path: Path) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
        let backend = Arc::new(
            MockDeviceBackend::new()
                .with_device(&mock_device(self.a, 4))
                .with_device(&mock_device(self.b, 4)),
        );
        backend.connect(&self.a).await.expect("connect a");
        backend.connect(&self.b).await.expect("connect b");
        let mut manager = BackendManager::new();
        manager.register_backend(backend.clone());
        manager.map_device("mock:a", "mock", self.a);
        manager.map_device("mock:b", "mock", self.b);
        if let Some(zones) = zones {
            manager.set_scene_zone_brightness(&Arc::new(SceneZoneBrightness::from_zones(
                zones,
                &UnassignedBehavior::Off,
            )));
        }

        let frame = [colors("out_a", WARM, 4), colors("out_b", COOL, 4)];
        write(&mut manager, &frame, &Self::layout(), path);
        (
            delivered(&backend, self.a).await,
            delivered(&backend, self.b).await,
        )
    }
}

fn write(manager: &mut BackendManager, frame: &[ZoneColors], layout: &SpatialLayout, path: Path) {
    let stats = match path {
        Path::Live(master) => manager.write_frame_with_brightness(frame, layout, master, None),
        Path::Static => manager.write_frame(frame, layout),
    };
    assert!(
        stats.errors.is_empty(),
        "routing failed: {:?}",
        stats.errors
    );
}

async fn delivered(backend: &MockDeviceBackend, device: DeviceId) -> Vec<[u8; 3]> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(colors) = backend.last_colors(&device) {
                break colors;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the device should receive the routed frame")
}

#[tokio::test]
async fn a_dimmed_zone_scales_its_own_outputs_on_the_master_curve() {
    let rig = TwoDevices::new();
    let zones = TwoDevices::zones(0.5, 1.0);

    let (zone_a, zone_b) = rig.route(Some(&zones), Path::Live(1.0)).await;
    let (master_a, _) = rig.route(None, Path::Live(0.5)).await;
    let (full_a, full_b) = rig.route(None, Path::Live(1.0)).await;

    assert_ne!(zone_a, full_a, "the dimmed zone's device should change");
    assert_eq!(
        zone_a, master_a,
        "a zone at 0.5 should show what a master brightness of 0.5 shows"
    );
    assert_eq!(zone_b, full_b, "the other zone's device keeps its bytes");
}

#[tokio::test]
async fn zone_brightness_multiplies_with_the_master_brightness() {
    let rig = TwoDevices::new();
    let zones = TwoDevices::zones(0.5, 1.0);

    let (zone_a, zone_b) = rig.route(Some(&zones), Path::Live(0.5)).await;
    let (quarter_a, _) = rig.route(None, Path::Live(0.25)).await;
    let (_, half_b) = rig.route(None, Path::Live(0.5)).await;

    assert_eq!(zone_a, quarter_a, "zone 0.5 under master 0.5 is 0.25");
    assert_eq!(zone_b, half_b);
}

#[tokio::test]
async fn zones_at_full_brightness_route_byte_identical() {
    let rig = TwoDevices::new();
    let zones = TwoDevices::zones(1.0, 1.0);
    assert!(SceneZoneBrightness::from_zones(&zones, &UnassignedBehavior::Off).is_full_brightness());

    for master in [1.0, 0.7] {
        assert_eq!(
            rig.route(Some(&zones), Path::Live(master)).await,
            rig.route(None, Path::Live(master)).await,
            "zones at 1.0 must not change a byte at master {master}"
        );
    }
}

#[tokio::test]
async fn a_dark_zone_routes_black() {
    let rig = TwoDevices::new();
    let zones = TwoDevices::zones(0.0, 1.0);

    let (zone_a, zone_b) = rig.route(Some(&zones), Path::Live(1.0)).await;
    let (_, full_b) = rig.route(None, Path::Live(1.0)).await;

    assert_eq!(zone_a, vec![[0, 0, 0]; 4]);
    assert_eq!(zone_b, full_b);
}

#[tokio::test]
async fn static_frames_ignore_zone_brightness() {
    let rig = TwoDevices::new();
    let zones = TwoDevices::zones(0.25, 0.5);

    assert_eq!(
        rig.route(Some(&zones), Path::Static).await,
        rig.route(None, Path::Static).await,
        "the off color is not scaled by any brightness"
    );
}

/// One device whose two segments belong to different zones: the dimming
/// stops at the segment boundary.
#[tokio::test]
async fn a_device_split_across_zones_dims_only_the_dimmed_zones_leds() {
    let device = DeviceId::new();
    let left = strip("out_left", "mock:left", 2);
    let right = strip("out_right", "mock:right", 2);
    let routing_layout = layout(vec![left.clone(), right.clone()]);
    let frame = [colors("out_left", WARM, 2), colors("out_right", COOL, 2)];
    let route = |zones: Option<Vec<Zone>>, master: f32| {
        let routing_layout = routing_layout.clone();
        let frame = frame.clone();
        async move {
            let backend = Arc::new(MockDeviceBackend::new().with_device(&mock_device(device, 4)));
            backend.connect(&device).await.expect("connect");
            let mut manager = BackendManager::new();
            manager.register_backend(backend.clone());
            manager.map_device_with_segment(
                "mock:left",
                "mock",
                device,
                Some(SegmentRange::new(0, 2)),
            );
            manager.map_device_with_segment(
                "mock:right",
                "mock",
                device,
                Some(SegmentRange::new(2, 2)),
            );
            if let Some(zones) = zones {
                manager.set_scene_zone_brightness(&Arc::new(SceneZoneBrightness::from_zones(
                    &zones,
                    &UnassignedBehavior::Off,
                )));
            }
            write(&mut manager, &frame, &routing_layout, Path::Live(master));
            delivered(&backend, device).await
        }
    };

    let split = route(
        Some(vec![
            zone("Left", 0.5, vec![left.clone()]),
            zone("Right", 1.0, vec![right.clone()]),
        ]),
        1.0,
    )
    .await;
    let full = route(None, 1.0).await;
    let half = route(None, 0.5).await;

    assert_eq!(split[..2], half[..2], "the dimmed zone's LEDs take 0.5");
    assert_eq!(split[2..], full[2..], "the other zone's LEDs keep full");
}

/// Output ids are the client's to choose, so an authored one can look like
/// the transient ids the router gives outputs no zone holds. The zone that
/// holds it still decides its brightness.
#[tokio::test]
async fn a_zone_dims_every_output_it_holds_whatever_the_output_is_called() {
    let device = DeviceId::new();
    let output = strip("__unassigned:custom", "mock:a", 4);
    let route = |zones: Option<Vec<Zone>>, master: f32| {
        let output = output.clone();
        async move {
            let backend = Arc::new(MockDeviceBackend::new().with_device(&mock_device(device, 4)));
            backend.connect(&device).await.expect("connect");
            let mut manager = BackendManager::new();
            manager.register_backend(backend.clone());
            manager.map_device("mock:a", "mock", device);
            if let Some(zones) = zones {
                manager.set_scene_zone_brightness(&Arc::new(SceneZoneBrightness::from_zones(
                    &zones,
                    &UnassignedBehavior::Off,
                )));
            }
            let frame = [colors(&output.id, WARM, 4)];
            write(
                &mut manager,
                &frame,
                &layout(vec![output]),
                Path::Live(master),
            );
            delivered(&backend, device).await
        }
    };

    let dimmed = route(Some(vec![zone("Desk", 0.5, vec![output.clone()])]), 1.0).await;
    assert_eq!(dimmed, route(None, 0.5).await);
}

/// Releasing such an output from its zone leaves it on the fallback zone's
/// factor, so the two tables route it differently and the router has to
/// hear about it, even though the zone held it at full brightness.
#[test]
fn releasing_an_output_to_a_dimmed_fallback_zone_changes_its_route() {
    let output = strip("__unassigned:custom", "mock:a", 4);
    let fallback = zone("Shelf", 0.5, vec![strip("shelf", "mock:b", 4)]);
    let behavior = UnassignedBehavior::Fallback(fallback.id);
    let held = SceneZoneBrightness::from_zones(
        &[fallback.clone(), zone("Desk", 1.0, vec![output.clone()])],
        &behavior,
    );
    let released = SceneZoneBrightness::from_zones(&[fallback], &behavior);

    assert!((held.get(&output.id) - 1.0).abs() < f32::EPSILON);
    assert!((released.get(&output.id) - 0.5).abs() < f32::EPSILON);
    assert!(!held.routes_like(&released));
    assert!(SceneZoneBrightness::crossfade_differs(&held, &released));
}

#[test]
fn display_zones_never_enter_the_table() {
    let mut display = zone("Screen", 0.25, vec![strip("lcd", "mock:lcd", 1)]);
    display.role = ZoneRole::Display;
    display.display_target = Some(DisplayFaceTarget::new(DeviceId::new()));

    let display_id = display.id;
    let table =
        SceneZoneBrightness::from_zones(&[display], &UnassignedBehavior::Fallback(display_id));

    assert!(table.is_full_brightness());
    assert!((table.get("lcd") - 1.0).abs() < f32::EPSILON);
}

#[test]
fn the_routing_plan_rebuilds_only_when_a_factor_changes() {
    let mut manager = BackendManager::new();
    manager.map_device("mock:a", "mock", DeviceId::new());
    manager.map_device("mock:b", "mock", DeviceId::new());
    let routing_layout = TwoDevices::layout();
    let table = |a: f32| {
        Arc::new(SceneZoneBrightness::from_zones(
            &TwoDevices::zones(a, 1.0),
            &UnassignedBehavior::Off,
        ))
    };

    let full = manager.routed_output_signature(&routing_layout);
    let rebuilds = manager.routing_plan_rebuild_count();

    manager.set_scene_zone_brightness(&table(1.0));
    assert_eq!(manager.routed_output_signature(&routing_layout), full);
    assert_eq!(manager.routing_plan_rebuild_count(), rebuilds);

    manager.set_scene_zone_brightness(&table(0.5));
    let dimmed = manager.routed_output_signature(&routing_layout);
    assert_ne!(dimmed, full, "a new factor must change the routed output");
    assert_eq!(manager.routing_plan_rebuild_count(), rebuilds + 1);

    // The same factors in a new table, as a scene edit elsewhere produces.
    manager.set_scene_zone_brightness(&table(0.5));
    assert_eq!(manager.routed_output_signature(&routing_layout), dimmed);
    assert_eq!(manager.routing_plan_rebuild_count(), rebuilds + 1);

    manager.set_scene_zone_brightness(&table(1.0));
    assert_ne!(manager.routed_output_signature(&routing_layout), dimmed);
    assert_eq!(manager.routing_plan_rebuild_count(), rebuilds + 2);
}

/// A device no zone holds, painted with the fallback zone's picture, takes
/// that zone's brightness: it never outshines the zone it copies.
#[tokio::test]
async fn unassigned_outputs_take_the_fallback_zones_brightness() {
    let zoned = DeviceId::new();
    let unplaced = DeviceId::new();
    let routing_layout = layout(vec![strip("out_a", "mock:a", 4)]);
    let route = |table: Option<SceneZoneBrightness>, master: f32| {
        let routing_layout = routing_layout.clone();
        async move {
            let backend = Arc::new(
                MockDeviceBackend::new()
                    .with_device(&mock_device(zoned, 4))
                    .with_device(&mock_device(unplaced, 4)),
            );
            backend.connect(&zoned).await.expect("connect zoned");
            backend.connect(&unplaced).await.expect("connect unplaced");
            let mut manager = BackendManager::new();
            manager.register_backend(backend.clone());
            manager.map_device("mock:a", "mock", zoned);
            manager.map_device_with_segment(
                "mock:unplaced",
                "mock",
                unplaced,
                Some(SegmentRange::new(0, 4)),
            );
            if let Some(table) = table {
                manager.set_scene_zone_brightness(&Arc::new(table));
            }
            let unassigned = manager.unassigned_output_zones(&routing_layout);
            assert_eq!(unassigned.len(), 1, "the unplaced device gets one output");
            let mut full_layout = routing_layout.clone();
            full_layout.zones.extend(unassigned.iter().cloned());
            let frame = [colors("out_a", WARM, 4), colors(&unassigned[0].id, WARM, 4)];
            write(&mut manager, &frame, &full_layout, Path::Live(master));
            delivered(&backend, unplaced).await
        }
    };
    let fallback = zone("A", 0.5, vec![strip("out_a", "mock:a", 4)]);
    let fallback_id = fallback.id;
    let zones = [fallback];

    let painted = route(
        Some(SceneZoneBrightness::from_zones(
            &zones,
            &UnassignedBehavior::Fallback(fallback_id),
        )),
        1.0,
    )
    .await;
    let half = route(None, 0.5).await;
    let off = route(
        Some(SceneZoneBrightness::from_zones(
            &zones,
            &UnassignedBehavior::Off,
        )),
        1.0,
    )
    .await;
    let full = route(None, 1.0).await;

    assert_eq!(
        painted, half,
        "the fallback zone's 0.5 reaches the unplaced device"
    );
    assert_eq!(
        off, full,
        "without a fallback zone no zone brightness applies"
    );
}

#[test]
fn a_crossfade_moves_shared_outputs_and_holds_the_rest() {
    let from_zone = zone(
        "Old",
        0.4,
        vec![strip("shared", "mock:a", 1), strip("old", "mock:b", 1)],
    );
    let to_zone = zone(
        "New",
        0.2,
        vec![strip("shared", "mock:a", 1), strip("new", "mock:c", 1)],
    );
    let to_id = to_zone.id;
    let from = SceneZoneBrightness::from_zones(&[from_zone], &UnassignedBehavior::Off);
    let to = SceneZoneBrightness::from_zones(&[to_zone], &UnassignedBehavior::Fallback(to_id));
    let close = |actual: f32, expected: f32| (actual - expected).abs() < 1e-6;

    assert!(SceneZoneBrightness::crossfade_differs(&from, &to));
    for (progress, shared, unassigned) in [(0.0, 0.4, 1.0), (0.5, 0.3, 0.6), (1.0, 0.2, 0.2)] {
        let fade = SceneZoneBrightness::crossfade(&from, &to, progress);
        assert!(close(fade.get("shared"), shared), "shared at {progress}");
        assert!(
            close(fade.get("old"), 0.4),
            "old-only keeps 0.4 at {progress}"
        );
        assert!(
            close(fade.get("new"), 0.2),
            "new-only takes 0.2 at {progress}"
        );
        assert!(
            close(fade.unassigned(), unassigned),
            "unassigned at {progress}"
        );
    }
    assert!(!SceneZoneBrightness::crossfade_differs(&to, &to));
}
