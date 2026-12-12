//! Scene transitions that move part of the rig: the router fades the LEDs of
//! the zones that change owner and sends every other LED exactly what it
//! would with no transition running.
//!
//! Each case routes the same frames through two rigs, one with the
//! transition and a control without, and compares what the devices got.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{BackendManager, SceneFade, SceneZoneBrightness, SegmentRange};
use hypercolor_core::scene::{TransitionIdentity, TransitionScope};
use hypercolor_driver_api::DeviceBackend;
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::ZoneColors;
use hypercolor_types::scene::{
    ColorInterpolation, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneRole,
};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, OutputComponent, SamplingMode,
    SpatialLayout, StripDirection,
};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const BLACK: [u8; 3] = [0, 0, 0];

/// A transition from its first frame to the one after it: three frames of
/// waiting for the incoming look, then the fade.
const FADE: [Option<f32>; 10] = [
    Some(0.0),
    Some(0.0),
    Some(0.0),
    Some(0.1),
    Some(0.35),
    Some(0.5),
    Some(0.75),
    Some(0.95),
    None,
    None,
];

/// An output that drives all of `device`.
fn output(id: &str, device: &str, count: u32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: format!("mock:{device}"),
        zone_name: None,
        position: NormalizedPosition { x: 0.5, y: 0.5 },
        size: NormalizedPosition { x: 1.0, y: 1.0 },
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Strip {
            count,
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

/// An output that drives LEDs `start..start + count` of `device`.
fn part(id: &str, device: &str, start: u32, count: u32) -> Output {
    let mut output = output(id, device, count);
    output.attachment = Some(OutputComponent {
        template_id: "strip".into(),
        slot_id: "strip".into(),
        instance: 0,
        led_start: Some(start),
        led_count: Some(count),
        led_mapping: None,
    });
    output
}

fn layout(outputs: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "scene-fade-scope".into(),
        name: "Scene Fade Scope".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: outputs,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

/// A zone of the rig. One that is not enabled renders nothing.
fn zone(name: &str, brightness: f32, outputs: Vec<Output>) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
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

/// What one frame of the rig shows.
#[derive(Clone)]
struct Frame {
    zones: Arc<[Zone]>,
    /// The color of each zone by name.
    colors: HashMap<String, [u8; 3]>,
    unassigned: UnassignedBehavior,
}

impl Frame {
    fn new(zones: &[(&Zone, [u8; 3])]) -> Self {
        Self {
            zones: zones.iter().map(|(zone, _)| (*zone).clone()).collect(),
            colors: zones
                .iter()
                .map(|(zone, color)| (zone.name.clone(), *color))
                .collect(),
            unassigned: UnassignedBehavior::Off,
        }
    }

    fn unassigned(mut self, behavior: UnassignedBehavior) -> Self {
        self.unassigned = behavior;
        self
    }

    /// The LEDs an output shows: `color` with a little of each LED's index in
    /// it, so no two LEDs of an output are alike.
    fn leds(color: [u8; 3], output: &Output) -> ZoneColors {
        let shade = |index: u32| {
            let step = u8::try_from(index).expect("a short strip");
            color.map(|channel| channel.saturating_sub(step * 3))
        };
        ZoneColors {
            zone_id: output.id.clone(),
            colors: (0..output.topology.led_count()).map(shade).collect(),
        }
    }
}

/// A color that is new on every frame, as an animating effect's is.
fn animated(frame: usize) -> [u8; 3] {
    let frame = u8::try_from(frame).expect("a short case");
    [40 + frame * 19, 250 - frame * 17, 90 + frame * 3]
}

/// How a device's LEDs are mapped.
#[derive(Clone, Copy, Debug)]
enum Wiring {
    /// The device as discovery maps it, with its hardware segments known.
    Segments,
    /// Two layout devices, each with half of the LEDs.
    Halves,
}

/// A device's name, its LED count, and its wiring.
type Device = (&'static str, u32, Wiring);

struct Rig {
    backend: Arc<MockDeviceBackend>,
    devices: HashMap<String, DeviceId>,
    manager: BackendManager,
}

impl Rig {
    async fn new(devices: &[Device]) -> Self {
        let ids = devices
            .iter()
            .map(|(name, ..)| ((*name).to_owned(), DeviceId::new()))
            .collect::<HashMap<_, _>>();
        let mut backend = MockDeviceBackend::new();
        for (name, leds, _) in devices {
            backend = backend.with_device(&MockDeviceConfig {
                name: (*name).into(),
                led_count: *leds,
                topology: LedTopology::Strip {
                    count: *leds,
                    direction: StripDirection::LeftToRight,
                },
                id: Some(ids[*name]),
            });
        }
        let backend = Arc::new(backend);
        let mut manager = BackendManager::new();
        manager.register_backend(backend.clone());
        for (name, leds, wiring) in devices {
            let id = ids[*name];
            backend.connect(&id).await.expect("connect the device");
            match wiring {
                Wiring::Segments => {
                    let layout_id = format!("mock:{name}");
                    manager.map_device(&layout_id, "mock", id);
                    let infos = backend.device_infos();
                    let info = infos
                        .iter()
                        .find(|info| info.id == id)
                        .expect("a connected device has its info");
                    assert!(manager.set_device_zone_segments(&layout_id, info));
                }
                Wiring::Halves => {
                    let half = usize::try_from(*leds / 2).expect("LED count fits usize");
                    for (side, start) in [("left", 0), ("right", half)] {
                        manager.map_device_with_segment(
                            format!("mock:{name}-{side}"),
                            "mock",
                            id,
                            Some(SegmentRange::new(start, half)),
                        );
                    }
                }
            }
        }
        Self {
            backend,
            devices: ids,
            manager,
        }
    }

    /// Route one frame the way the render thread does and return what each
    /// device was sent last.
    async fn show(
        &mut self,
        frame: &Frame,
        fade: Option<(u64, f32, &TransitionScope)>,
    ) -> HashMap<String, Vec<[u8; 3]>> {
        let lit = frame.zones.iter().filter(|zone| zone.enabled);
        let mut colors = lit
            .clone()
            .flat_map(|zone| {
                zone.layout
                    .zones
                    .iter()
                    .map(|output| Frame::leds(frame.colors[&zone.name], output))
            })
            .collect::<Vec<_>>();
        let mut routed = layout(
            lit.flat_map(|zone| zone.layout.zones.iter().cloned())
                .collect(),
        );
        if !matches!(frame.unassigned, UnassignedBehavior::Hold) {
            let followed = match &frame.unassigned {
                UnassignedBehavior::Fallback(zone_id) => frame
                    .zones
                    .iter()
                    .find(|zone| zone.id == *zone_id && zone.enabled)
                    .map(|zone| frame.colors[&zone.name]),
                _ => None,
            };
            let unassigned = self.manager.unassigned_output_zones(&routed);
            colors.extend(
                unassigned
                    .iter()
                    .map(|output| Frame::leds(followed.unwrap_or(BLACK), output)),
            );
            routed.zones.extend(unassigned);
        }
        self.manager
            .set_scene_zone_brightness(&Arc::new(SceneZoneBrightness::from_zones(
                &frame.zones,
                &frame.unassigned,
            )));
        self.manager.set_scene_fade(
            fade.map(|(epoch, progress, scope)| SceneFade {
                transition: TransitionIdentity {
                    epoch,
                    from_scene: SceneId(uuid::Uuid::from_u128(1)),
                    to_scene: SceneId(uuid::Uuid::from_u128(2)),
                },
                progress,
                color_interpolation: ColorInterpolation::Oklab,
                scope: scope.clone(),
            }),
            &frame.unassigned,
            &frame.zones,
        );
        let stats = self
            .manager
            .write_frame_with_brightness(&colors, &routed, 0.8, None);
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        self.delivered().await
    }

    /// What every device shows once its queue has sent the frames it took.
    async fn delivered(&self) -> HashMap<String, Vec<[u8; 3]>> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self
                .manager
                .debug_snapshot()
                .queues
                .iter()
                .any(|queue| queue.frames_sent < queue.frames_received)
            {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the devices should receive the frame");
        self.devices
            .iter()
            .filter_map(|(name, id)| Some((name.clone(), self.backend.last_colors(id)?)))
            .collect()
    }
}

/// A frame as both rigs showed it.
struct Shown {
    progress: Option<f32>,
    faded: HashMap<String, Vec<[u8; 3]>>,
    control: HashMap<String, Vec<[u8; 3]>>,
}

/// Show `before` until it has settled, then the frames `after` makes: on one
/// rig as a transition over `scope`, and on the control as a cut. Returns
/// what the devices showed before, and then at each step of [`FADE`].
async fn run(
    devices: &[Device],
    scope: &TransitionScope,
    before: &Frame,
    after: impl Fn(usize) -> Frame,
) -> (HashMap<String, Vec<[u8; 3]>>, Vec<Shown>) {
    let mut rig = Rig::new(devices).await;
    let mut control = Rig::new(devices).await;
    let settled = rig.show(before, None).await;
    assert_eq!(
        settled,
        control.show(before, None).await,
        "both rigs start from the same LEDs"
    );
    let mut shown = Vec::new();
    for (index, progress) in FADE.into_iter().enumerate() {
        let frame = after(index);
        let fade = progress.map(|progress| (1, progress, scope));
        shown.push(Shown {
            progress,
            faded: rig.show(&frame, fade).await,
            control: control.show(&frame, None).await,
        });
    }
    (settled, shown)
}

/// Whether `color` is strictly between `from` and `to` on every channel that
/// changes.
fn between(color: [u8; 3], from: [u8; 3], to: [u8; 3]) -> bool {
    (0..3).all(|channel| {
        let (low, high) = (
            from[channel].min(to[channel]),
            from[channel].max(to[channel]),
        );
        low == high || (low < color[channel] && color[channel] < high)
    })
}

/// The theater fades to its new look and brightness. The desk animates
/// through it at its own brightness, byte for byte as with no transition:
/// while the fade waits, while it runs and after it, whether the zones are on
/// two devices or share one.
#[tokio::test]
async fn a_zone_left_out_routes_as_with_no_transition() {
    let cases: [(&str, &[Device], Output, Output); 3] = [
        (
            "two devices",
            &[
                ("sconces", 8, Wiring::Segments),
                ("keys", 6, Wiring::Segments),
            ],
            output("sconces", "sconces", 8),
            output("keys", "keys", 6),
        ),
        (
            "parts of one device",
            &[("strip", 10, Wiring::Segments)],
            part("left", "strip", 0, 4),
            part("right", "strip", 4, 6),
        ),
        (
            "halves of one device",
            &[("strip", 8, Wiring::Halves)],
            output("left", "strip-left", 4),
            output("right", "strip-right", 4),
        ),
    ];
    for (case, devices, theater_output, desk_output) in cases {
        let theater = zone("Theater", 1.0, vec![theater_output.clone()]);
        let desk = zone("Desk", 0.4, vec![desk_output.clone()]);
        let mut dimmed = theater.clone();
        dimmed.brightness = 0.3;
        let (theater_leds, desk_leds) = if devices.len() == 2 {
            (("sconces", 0..8), ("keys", 0..6))
        } else {
            let split = usize::try_from(theater_output.topology.led_count()).expect("fits");
            let end = split + usize::try_from(desk_output.topology.led_count()).expect("fits");
            (("strip", 0..split), ("strip", split..end))
        };
        // The zones are rendered in either order.
        for desk_first in [false, true] {
            let frame = |theater: &Zone, color, desk_color| {
                let mut zones = [(theater, color), (&desk, desk_color)];
                if desk_first {
                    zones.reverse();
                }
                Frame::new(&zones)
            };
            let (before, shown) = run(
                devices,
                &TransitionScope::zones([theater.id], false),
                &frame(&theater, RED, animated(0)),
                |index| frame(&dimmed, BLUE, animated(index + 1)),
            )
            .await;
            for Shown {
                progress,
                faded,
                control,
            } in &shown
            {
                let (device, leds) = &desk_leds;
                assert_eq!(
                    faded[*device][leds.clone()],
                    control[*device][leds.clone()],
                    "{case}, desk first {desk_first}, at {progress:?}: the desk"
                );
                let (device, leds) = &theater_leds;
                let [from, now, to] =
                    [&before, faded, control].map(|frame| &frame[*device][leds.clone()]);
                match progress {
                    Some(progress) if *progress <= 0.0 => assert_eq!(now, from, "{case}: waiting"),
                    None => assert_eq!(now, to, "{case}: after"),
                    Some(progress) if (0.3..0.8).contains(progress) => assert!(
                        now.iter()
                            .zip(from.iter().zip(to))
                            .all(|(now, (from, to))| between(*now, *from, *to)),
                        "{case}, at {progress}: the theater should be partway from {from:?} to \
                         {to:?}: {now:?}"
                    ),
                    Some(_) => {}
                }
            }
        }
    }
}

/// Where outputs of both zones drive the same LEDs, the LEDs go with the
/// output that wrote them last, whichever that is.
#[tokio::test]
async fn shared_leds_go_with_the_output_that_wrote_them_last() {
    let theater = zone("Theater", 1.0, vec![part("low", "strip", 0, 6)]);
    let desk = zone("Desk", 1.0, vec![part("high", "strip", 4, 6)]);
    for desk_last in [true, false] {
        let frame = |color, desk_color| {
            let mut zones = [(&theater, color), (&desk, desk_color)];
            if !desk_last {
                zones.reverse();
            }
            Frame::new(&zones)
        };
        let (before, shown) = run(
            &[("strip", 10, Wiring::Segments)],
            &TransitionScope::zones([theater.id], false),
            &frame(RED, animated(0)),
            |index| frame(BLUE, animated(index + 1)),
        )
        .await;
        let split = if desk_last { 4 } else { 6 };
        for Shown {
            progress,
            faded,
            control,
        } in &shown
        {
            let (now, plain) = (&faded["strip"], &control["strip"]);
            assert_eq!(
                now[split..],
                plain[split..],
                "desk last {desk_last}, at {progress:?}: the LEDs the desk wrote last"
            );
            match progress {
                Some(progress) if *progress <= 0.0 => assert_eq!(
                    now[..split],
                    before["strip"][..split],
                    "desk last {desk_last}: the theater waits"
                ),
                None => assert_eq!(now, plain, "after"),
                Some(_) => assert!(
                    now[..split].iter().all(|led| led[0] > 0 && led[2] > 0),
                    "desk last {desk_last}, at {progress:?}: the theater crosses: {now:?}"
                ),
            }
        }
    }
}

/// A look that turns its zone off fades the zone out. Its LEDs are then
/// written as outputs no zone holds, or by nothing, and neither takes the
/// LEDs beside them along.
#[tokio::test]
async fn a_zone_that_goes_dark_fades_out_alone() {
    let cases: [(&str, &[Device], Output, Output); 3] = [
        (
            "its own device",
            &[
                ("strip", 6, Wiring::Segments),
                ("keys", 6, Wiring::Segments),
            ],
            output("strip", "strip", 6),
            output("keys", "keys", 6),
        ),
        (
            "part of a device",
            &[("strip", 12, Wiring::Segments)],
            part("left", "strip", 0, 6),
            part("right", "strip", 6, 4),
        ),
        (
            "half of a device",
            &[("strip", 12, Wiring::Halves)],
            output("left", "strip-left", 6),
            output("right", "strip-right", 6),
        ),
    ];
    for (case, devices, theater_output, desk_output) in cases {
        let theater = zone("Theater", 0.7, vec![theater_output]);
        let desk = zone("Desk", 0.5, vec![desk_output]);
        let mut dark = theater.clone();
        dark.enabled = false;
        let (before, shown) = run(
            devices,
            &TransitionScope::zones([theater.id], false),
            &Frame::new(&[(&theater, RED), (&desk, animated(0))]),
            |index| Frame::new(&[(&dark, BLACK), (&desk, animated(index + 1))]),
        )
        .await;
        let mut last = before["strip"][..6].to_vec();
        for Shown {
            progress,
            faded,
            control,
        } in &shown
        {
            for (device, leds) in faded {
                let skip = if device == "strip" { 6 } else { 0 };
                assert_eq!(
                    leds[skip..],
                    control[device][skip..],
                    "{case}, at {progress:?}: {device} beside the theater"
                );
            }
            let now = faded["strip"][..6].to_vec();
            match progress {
                Some(progress) if *progress <= 0.0 => {
                    assert_eq!(now, last, "{case}: waiting");
                }
                None => assert_eq!(now, [BLACK; 6], "{case}: after"),
                Some(progress) => assert!(
                    now.iter()
                        .zip(&last)
                        .all(|(now, last)| now[0] <= last[0] && (*progress > 0.9 || now[0] > 0)),
                    "{case}, at {progress}: the theater fades out: {last:?} then {now:?}"
                ),
            }
            last = now;
        }
    }
}

/// An output no zone holds follows the desk. With the rig in the scope it
/// holds until the fade moves, as in a transition of the whole rig. Without
/// it the output follows the desk's every frame.
#[tokio::test]
async fn an_unassigned_output_takes_part_with_the_rig() {
    let devices: &[Device] = &[
        ("sconces", 4, Wiring::Segments),
        ("keys", 4, Wiring::Segments),
        ("spare", 4, Wiring::Segments),
    ];
    let theater = zone("Theater", 1.0, vec![output("sconces", "sconces", 4)]);
    let desk = zone("Desk", 0.6, vec![output("keys", "keys", 4)]);
    let follows = UnassignedBehavior::Fallback(desk.id);
    for rig in [false, true] {
        let (before, shown) = run(
            devices,
            &TransitionScope::zones([theater.id], rig),
            &Frame::new(&[(&theater, RED), (&desk, animated(0))]).unassigned(follows.clone()),
            |index| {
                Frame::new(&[(&theater, BLUE), (&desk, animated(index + 1))])
                    .unassigned(follows.clone())
            },
        )
        .await;
        for Shown {
            progress,
            faded,
            control,
        } in &shown
        {
            assert_eq!(faded["keys"], control["keys"], "rig {rig}: the desk");
            let waits = rig && progress.is_some_and(|progress| progress <= 0.0);
            let expected = if waits {
                &before["spare"]
            } else {
                &control["spare"]
            };
            assert_eq!(
                &faded["spare"], expected,
                "rig {rig}, at {progress:?}: the output that follows the desk"
            );
        }
    }
}

/// The scene that speaks for the rig stops lighting what no zone holds. With
/// the rig in the scope that fades out. Without it nothing in the scope
/// speaks for those LEDs, and they go as they would with no transition.
#[tokio::test]
async fn unassigned_leds_fade_out_with_the_rig() {
    let devices: &[Device] = &[
        ("sconces", 4, Wiring::Segments),
        ("spare", 4, Wiring::Segments),
    ];
    let theater = zone("Theater", 1.0, vec![output("sconces", "sconces", 4)]);
    for rig in [false, true] {
        let (before, shown) = run(
            devices,
            &TransitionScope::zones([ZoneId::new()], rig),
            &Frame::new(&[(&theater, RED)]).unassigned(UnassignedBehavior::Fallback(theater.id)),
            |_| Frame::new(&[(&theater, RED)]),
        )
        .await;
        for Shown {
            progress,
            faded,
            control,
        } in &shown
        {
            assert_eq!(faded["sconces"], control["sconces"], "rig {rig}");
            let now = &faded["spare"];
            match progress {
                Some(progress) if rig && *progress <= 0.0 => assert_eq!(now, &before["spare"]),
                Some(progress) if rig && *progress < 0.9 => assert!(
                    now.iter().all(|led| (1..255).contains(&led[0])),
                    "at {progress}: {now:?}"
                ),
                Some(_) if rig => {}
                _ => assert_eq!(now, &control["spare"], "rig {rig}, at {progress:?}"),
            }
        }
    }
}

/// An output that follows a zone in the scope shows that zone's picture, so
/// it goes with the zone and holds until the fade moves, rig or no rig.
#[tokio::test]
async fn an_output_that_follows_a_zone_in_the_scope_goes_with_it() {
    let devices: &[Device] = &[
        ("sconces", 4, Wiring::Segments),
        ("spare", 4, Wiring::Segments),
    ];
    let theater = zone("Theater", 0.6, vec![output("sconces", "sconces", 4)]);
    let follows = UnassignedBehavior::Fallback(theater.id);
    let (before, shown) = run(
        devices,
        &TransitionScope::zones([theater.id], false),
        &Frame::new(&[(&theater, RED)]).unassigned(follows.clone()),
        // The theater has nothing to draw until the fade moves.
        |index| {
            let color = if index < 3 { BLACK } else { GREEN };
            Frame::new(&[(&theater, color)]).unassigned(follows.clone())
        },
    )
    .await;
    for Shown {
        progress,
        faded,
        control,
    } in &shown
    {
        let waits = progress.is_some_and(|progress| progress <= 0.0);
        let expected = if waits { &before } else { control };
        assert_eq!(faded["spare"], expected["spare"], "at {progress:?}");
    }
}

/// `Hold` keeps LEDs no output drives on what they show, beside a zone that
/// fades and beside one that is left out.
#[tokio::test]
async fn held_leds_keep_their_colors_beside_either_zone() {
    let theater = zone("Theater", 1.0, vec![part("a", "low", 0, 4)]);
    let shelf = zone("Shelf", 0.5, vec![part("b", "low", 4, 4)]);
    let desk = zone("Desk", 1.0, vec![part("c", "high", 0, 4)]);
    let lamp = zone("Lamp", 0.5, vec![part("d", "high", 4, 4)]);
    let hold = |frame: Frame| frame.unassigned(UnassignedBehavior::Hold);
    for rig in [false, true] {
        let (before, shown) = run(
            &[("low", 8, Wiring::Segments), ("high", 8, Wiring::Segments)],
            &TransitionScope::zones([theater.id], rig),
            &hold(Frame::new(&[
                (&theater, RED),
                (&shelf, GREEN),
                (&desk, animated(0)),
                (&lamp, GREEN),
            ])),
            |index| {
                hold(Frame::new(&[
                    (&theater, BLUE),
                    (&desk, animated(index + 1)),
                ]))
            },
        )
        .await;
        for Shown {
            progress,
            faded,
            control,
        } in &shown
        {
            assert_eq!(faded["high"], control["high"], "rig {rig}, at {progress:?}");
            assert_eq!(
                faded["low"][4..],
                before["low"][4..],
                "rig {rig}, at {progress:?}: the LEDs the theater's device holds"
            );
        }
    }
}

/// A static frame, such as the off color, ends the fade for every LED. The
/// transition that resumes brings the theater up from it, and the desk is
/// back at once, as with no transition.
#[tokio::test]
async fn a_zone_left_out_is_back_at_once_after_a_static_frame() {
    let devices: &[Device] = &[("strip", 8, Wiring::Segments)];
    let theater = zone("Theater", 1.0, vec![part("left", "strip", 0, 4)]);
    let desk = zone("Desk", 0.5, vec![part("right", "strip", 4, 4)]);
    let scope = TransitionScope::zones([theater.id], false);
    let mut rig = Rig::new(devices).await;
    let mut control = Rig::new(devices).await;
    let frame = |index| Frame::new(&[(&theater, BLUE), (&desk, animated(index))]);
    for rig in [&mut rig, &mut control] {
        rig.show(&Frame::new(&[(&theater, RED), (&desk, animated(0))]), None)
            .await;
    }
    rig.show(&frame(1), Some((1, 0.5, &scope))).await;
    control.show(&frame(1), None).await;
    for rig in [&mut rig, &mut control] {
        let outputs = layout(vec![output("off", "strip", 8)]);
        rig.manager.write_frame(
            &[ZoneColors {
                zone_id: "off".into(),
                colors: vec![BLACK; 8],
            }],
            &outputs,
        );
        assert_eq!(rig.delivered().await["strip"], [BLACK; 8], "off");
    }
    let resumed = rig.show(&frame(2), Some((1, 0.5, &scope))).await;
    let plain = control.show(&frame(2), None).await;
    assert_eq!(resumed["strip"][4..], plain["strip"][4..], "the desk");
    assert!(
        resumed["strip"][..4]
            .iter()
            .zip(&plain["strip"][..4])
            .all(|(now, to)| between(*now, BLACK, *to)),
        "the theater comes up from dark: {resumed:?}"
    );
}

/// An output that changes hands while the fade runs goes the way of its new
/// zone from what it shows.
#[tokio::test]
async fn an_output_moved_into_the_scope_fades_from_what_it_shows() {
    let devices: &[Device] = &[
        ("sconces", 4, Wiring::Segments),
        ("lamp", 4, Wiring::Segments),
    ];
    let theater = zone("Theater", 1.0, vec![output("sconces", "sconces", 4)]);
    let desk = zone("Desk", 1.0, vec![output("lamp", "lamp", 4)]);
    let scope = TransitionScope::zones([theater.id], false);
    let mut rig = Rig::new(devices).await;
    rig.show(&Frame::new(&[(&theater, RED), (&desk, RED)]), None)
        .await;
    let lamp = rig
        .show(
            &Frame::new(&[(&theater, BLUE), (&desk, GREEN)]),
            Some((1, 0.2, &scope)),
        )
        .await["lamp"]
        .clone();
    let mut joined = theater.clone();
    joined.layout.zones.push(output("lamp", "lamp", 4));
    let mut left = desk.clone();
    left.layout.zones.clear();
    let moved = rig
        .show(
            &Frame::new(&[(&joined, BLUE), (&left, GREEN)]),
            Some((1, 0.25, &scope)),
        )
        .await["lamp"]
        .clone();
    assert!(
        moved
            .iter()
            .all(|led| led[0] <= 8 && led[1] > 0 && led[2] > 0),
        "the lamp should cross from green, not the red it showed before: {lamp:?} then {moved:?}"
    );
}

/// What is cut out of a fade shows its own colors on that frame, the LEDs no
/// zone holds as much as a zone's. The zone that stays goes on byte for byte
/// as if nothing had been cut.
#[tokio::test]
async fn what_is_cut_out_of_a_fade_is_there_at_once() {
    let devices: &[Device] = &[
        ("sconces", 4, Wiring::Segments),
        ("keys", 4, Wiring::Segments),
        ("spare", 4, Wiring::Segments),
    ];
    let theater = zone("Theater", 1.0, vec![output("sconces", "sconces", 4)]);
    let desk = zone("Desk", 0.6, vec![output("keys", "keys", 4)]);
    let before = Frame::new(&[(&theater, RED), (&desk, RED)])
        .unassigned(UnassignedBehavior::Fallback(desk.id));
    let after = Frame::new(&[(&theater, BLUE), (&desk, GREEN)]);
    let both = TransitionScope::zones([theater.id, desk.id], true);
    let theater_alone = TransitionScope::zones([theater.id], false);
    let mut rigs = Vec::new();
    for _ in 0..3 {
        let mut rig = Rig::new(devices).await;
        rig.show(&before, None).await;
        rigs.push(rig);
    }
    let [cut, whole, control] = &mut rigs[..] else {
        unreachable!("three rigs were built");
    };
    let control = control.show(&after, None).await;
    // Short of the end, where red on its way to black rounds to black.
    for progress in [0.0, 0.1, 0.2, 0.3, 0.4] {
        let scope = if progress < 0.15 {
            &both
        } else {
            &theater_alone
        };
        let cut = cut.show(&after, Some((1, progress, scope))).await;
        let whole = whole.show(&after, Some((1, progress, &both))).await;
        assert_eq!(cut["sconces"], whole["sconces"], "at {progress}");
        for device in ["keys", "spare"] {
            assert_ne!(whole[device], control[device], "{device} at {progress}");
            let expected = if progress < 0.15 { &whole } else { &control };
            assert_eq!(cut[device], expected[device], "{device} at {progress}");
        }
    }
}
