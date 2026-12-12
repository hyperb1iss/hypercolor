//! Scene transitions in the router: every physical LED moves from the color
//! it showed to the one the incoming scene gives it, whatever either scene
//! calls the output that drives it.

use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{BackendManager, SceneFade, SceneZoneBrightness};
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
const LEDS: u32 = 8;

/// An output on LEDs `start..start + count` of the one strip.
fn output(id: &str, start: u32, count: u32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: "mock:strip".into(),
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
        attachment: Some(OutputComponent {
            template_id: "strip".into(),
            slot_id: "strip".into(),
            instance: 0,
            led_start: Some(start),
            led_count: Some(count),
            led_mapping: None,
        }),
        brightness: None,
    }
}

fn layout(outputs: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "scene-fade".into(),
        name: "Scene Fade".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: outputs,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn zone(brightness: f32, outputs: Vec<Output>) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: "Zone".into(),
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

fn transition(epoch: u64) -> TransitionIdentity {
    TransitionIdentity {
        epoch,
        from_scene: SceneId(uuid::Uuid::from_u128(1)),
        to_scene: SceneId(uuid::Uuid::from_u128(2)),
    }
}

/// One scene's outputs, their colors, and what it does beside them.
struct Scene {
    outputs: Vec<(Output, [u8; 3])>,
    /// The output no zone of the scene holds, which follows one.
    follower: Option<(Output, [u8; 3])>,
    brightness: f32,
    unassigned: UnassignedBehavior,
}

impl Scene {
    fn new(outputs: Vec<(Output, [u8; 3])>) -> Self {
        Self {
            outputs,
            follower: None,
            brightness: 1.0,
            unassigned: UnassignedBehavior::Off,
        }
    }
}

struct Strip {
    backend: Arc<MockDeviceBackend>,
    device: DeviceId,
    manager: BackendManager,
    interpolation: ColorInterpolation,
}

fn strip_config(device: DeviceId, led_count: u32) -> MockDeviceConfig {
    MockDeviceConfig {
        name: "Strip".into(),
        led_count,
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device),
    }
}

impl Strip {
    async fn new() -> Self {
        let device = DeviceId::new();
        let backend = Arc::new(MockDeviceBackend::new().with_device(&strip_config(device, LEDS)));
        backend.connect(&device).await.expect("connect the strip");
        let mut manager = BackendManager::new();
        manager.register_backend(backend.clone());
        manager.map_device("mock:strip", "mock", device);
        assert!(manager.set_device_zone_segments("mock:strip", &backend.device_infos()[0]));
        Self {
            backend,
            device,
            manager,
            interpolation: ColorInterpolation::Srgb,
        }
    }

    /// Route one frame of `scene` and return what the LEDs were sent.
    async fn show(&mut self, scene: &Scene, fade: Option<(u64, f32)>) -> Vec<[u8; 3]> {
        let held = scene
            .outputs
            .iter()
            .map(|(output, _)| output.clone())
            .collect::<Vec<_>>();
        let routed = scene.outputs.iter().chain(&scene.follower);
        let outputs = routed
            .clone()
            .map(|(output, _)| output.clone())
            .collect::<Vec<_>>();
        let colors = routed
            .map(|(output, color)| ZoneColors {
                zone_id: output.id.clone(),
                colors: vec![
                    *color;
                    usize::try_from(output.topology.led_count())
                        .expect("LED count fits usize")
                ],
            })
            .collect::<Vec<_>>();
        let zones: Arc<[Zone]> = [zone(scene.brightness, held)].into();
        self.manager
            .set_scene_zone_brightness(&Arc::new(SceneZoneBrightness::from_zones(
                &zones,
                &scene.unassigned,
            )));
        self.manager.set_scene_fade(
            fade.map(|(epoch, progress)| SceneFade {
                transition: transition(epoch),
                progress,
                color_interpolation: self.interpolation.clone(),
                scope: TransitionScope::WholeRig,
            }),
            &scene.unassigned,
            &zones,
        );
        let stats = self
            .manager
            .write_frame_with_brightness(&colors, &layout(outputs), 1.0, None);
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        self.delivered().await
    }

    /// What the strip shows once its queue has sent every frame it took.
    /// A frame the LEDs already show is never queued.
    async fn delivered(&self) -> Vec<[u8; 3]> {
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
        .expect("the strip should receive the frame");
        self.backend
            .last_colors(&self.device)
            .expect("the strip was written")
    }
}

/// Whether `color` is between black and full on `channel` and black on the
/// others.
fn partway(color: [u8; 3], channel: usize) -> bool {
    (1..255).contains(&color[channel]) && (0..3).all(|other| other == channel || color[other] == 0)
}

/// Both scenes drive the same LEDs and call them different things, as a
/// scene of generated outputs and one of mapped components do. The LEDs
/// cross from one color to the other without going dark between them.
#[tokio::test]
async fn the_same_leds_under_other_output_ids_cross_fade() {
    let mut strip = Strip::new().await;
    let old = Scene::new(vec![(output("auto-strip", 0, 8), RED)]);
    let new = Scene::new(vec![
        (output("case-front", 0, 4), BLUE),
        (output("case-back", 4, 4), BLUE),
    ]);
    let before = strip.show(&old, None).await;

    assert_eq!(strip.show(&new, Some((1, 0.0))).await, before, "at 0");
    let middle = strip.show(&new, Some((1, 0.5))).await;
    assert!(
        middle.iter().all(|led| led[0] > 60 && led[2] > 60),
        "halfway every LED should hold some of both colors: {middle:?}"
    );
    assert_eq!(strip.show(&new, None).await, vec![BLUE; 8], "after");
}

/// Where the ranges only overlap, the incoming output drives the LEDs it
/// shares, and the rest of the outgoing one fades out beside it.
#[tokio::test]
async fn leds_the_incoming_outputs_leave_out_fade_to_black() {
    let mut strip = Strip::new().await;
    let old = Scene::new(vec![(output("whole", 0, 8), RED)]);
    let new = Scene::new(vec![(output("part", 0, 4), GREEN)]);
    let before = strip.show(&old, None).await;

    assert_eq!(strip.show(&new, Some((1, 0.0))).await, before, "at 0");
    let middle = strip.show(&new, Some((1, 0.5))).await;
    assert!(
        middle[..4].iter().all(|led| led[0] > 0 && led[1] > 0),
        "shared LEDs should cross: {middle:?}"
    );
    assert!(
        middle[4..].iter().all(|led| partway(*led, 0)),
        "the others should be partway out: {middle:?}"
    );
    assert_eq!(
        strip.show(&new, None).await,
        [[GREEN; 4], [BLACK; 4]].concat(),
        "after"
    );
}

/// `Hold` keeps the LEDs no output drives on the colors they show, on a
/// device other outputs still write to: through the transition, after it, and
/// on a cut.
#[tokio::test]
async fn held_leds_of_a_partly_lit_device_keep_their_colors() {
    for cut in [false, true] {
        let mut strip = Strip::new().await;
        let old = Scene::new(vec![
            (output("kept", 0, 4), GREEN),
            (output("held", 4, 4), RED),
        ]);
        let mut new = Scene::new(vec![(output("kept", 0, 4), BLUE)]);
        new.unassigned = UnassignedBehavior::Hold;
        let before = strip.show(&old, None).await;

        let fades: &[_] = if cut {
            &[None, None]
        } else {
            &[Some((1, 0.0)), Some((1, 0.5)), None, None]
        };
        for fade in fades {
            let shown = strip.show(&new, *fade).await;
            assert_eq!(shown[4..], before[4..], "cut {cut}, at {fade:?}");
        }
        assert_eq!(
            strip.show(&new, None).await,
            [[BLUE; 4], [RED; 4]].concat(),
            "cut {cut}, after"
        );
    }
}

/// An unassigned output that follows a zone holds with the rest until the
/// fade moves, and then shows its zone outright.
#[tokio::test]
async fn an_output_that_follows_a_zone_shows_it_once_the_fade_moves() {
    let mut strip = Strip::new().await;
    let old = Scene::new(vec![(output("whole", 0, 8), RED)]);
    let follower = output("__unassigned:mock:strip", 4, 4);
    let mut new = Scene::new(vec![(output("part", 0, 4), GREEN)]);
    new.follower = Some((follower.clone(), BLACK));
    new.unassigned = UnassignedBehavior::Fallback(ZoneId::new());
    let before = strip.show(&old, None).await;

    assert_eq!(strip.show(&new, Some((1, 0.0))).await, before, "at 0");
    let colorless = strip.show(&new, Some((1, 0.1))).await;
    assert!(
        colorless[4..].iter().all(|led| led[0] > 128),
        "a follower with no color yet fades with the rest: {colorless:?}"
    );
    // Its zone then flashes: the follower shows every frame of it, the dark
    // one too.
    for color in [GREEN, BLACK, BLUE] {
        new.follower = Some((follower.clone(), color));
        let moving = strip.show(&new, Some((1, 0.25))).await;
        assert!(
            moving[..4].iter().all(|led| led[0] > 0),
            "the zone's own output is still fading: {moving:?}"
        );
        assert_eq!(moving[4..], [color; 4], "the follower shows its zone");
    }
}

/// An output a zone holds fades like any other, even when its id looks like
/// the ones the router gives the outputs no zone holds.
#[tokio::test]
async fn a_held_output_fades_whatever_its_id_looks_like() {
    let mut strip = Strip::new().await;
    strip
        .show(&Scene::new(vec![(output("whole", 0, 8), RED)]), None)
        .await;
    let mut new = Scene::new(vec![(output("__unassigned:custom", 0, 8), GREEN)]);
    new.unassigned = UnassignedBehavior::Fallback(ZoneId::new());
    let shown = strip.show(&new, Some((1, 0.5))).await;
    assert!(
        shown.iter().all(|led| led[0] > 0 && led[1] > 0),
        "halfway every LED should hold some of both colors: {shown:?}"
    );
}

/// LEDs nothing has written have no color to fade from, so the first scene a
/// rig shows is there at once even when it was activated with a transition.
#[tokio::test]
async fn leds_never_written_show_their_first_color_at_once() {
    let mut strip = Strip::new().await;
    let mut first = Scene::new(vec![(output("first", 0, 4), GREEN)]);
    first.follower = Some((output("__unassigned:mock:strip", 4, 4), GREEN));
    first.unassigned = UnassignedBehavior::Fallback(ZoneId::new());
    for fade in [Some((1, 0.0)), Some((1, 0.5)), None] {
        assert_eq!(strip.show(&first, fade).await, vec![GREEN; 8], "{fade:?}");
    }
}

/// Zone brightness fades with the color of each LED, by the LED: an LED both
/// scenes light moves between their brightnesses whatever its outputs are
/// called, and one that only fades out never shows brighter on the way.
#[tokio::test]
async fn zone_brightness_fades_with_the_led_it_dims() {
    for interpolation in [ColorInterpolation::Srgb, ColorInterpolation::Oklab] {
        let mut strip = Strip::new().await;
        strip.interpolation = interpolation.clone();
        let mut old = Scene::new(vec![(output("auto-strip", 0, 8), RED)]);
        old.brightness = 0.1;
        let new = Scene::new(vec![(output("case-front", 0, 4), RED)]);
        let after = strip.show(&new, None).await;
        let before = strip.show(&old, None).await;
        assert!(
            before[0][0] < after[0][0],
            "the old scene is the dimmer one"
        );

        let mut previous = before.clone();
        for step in 0..=20_u8 {
            let progress = f32::from(step) / 20.0;
            let shown = strip.show(&new, Some((1, progress))).await;
            if step == 0 {
                assert_eq!(shown, before, "at 0");
            }
            assert!(
                shown[0][0] >= previous[0][0] && shown[7][0] <= previous[7][0],
                "{interpolation:?} at {progress}: shared LEDs only brighten and the others \
                 only dim: {previous:?} then {shown:?}"
            );
            previous = shown;
        }
        assert_eq!(previous[..4], after[..4], "at 1");
    }
}

/// Between scenes of different brightness, an LED on its way to black and one
/// on its way to nearly black show nearly the same, so an effect that
/// sparkles on black does not flicker while it fades in.
#[tokio::test]
async fn leds_near_black_fade_like_black_ones() {
    for interpolation in [ColorInterpolation::Srgb, ColorInterpolation::Oklab] {
        let mut strip = Strip::new().await;
        strip.interpolation = interpolation.clone();
        strip
            .show(&Scene::new(vec![(output("whole", 0, 8), RED)]), None)
            .await;
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let mut sparkle = Scene::new(
            (0_u8..)
                .zip(names)
                .map(|(level, name)| (output(name, level.into(), 1), [level; 3]))
                .collect(),
        );
        sparkle.brightness = 0.2;
        for progress in [0.25, 0.5, 0.75] {
            let shown = strip.show(&sparkle, Some((1, progress))).await;
            assert!(
                shown
                    .windows(2)
                    .all(|pair| (0..3).all(|c| pair[0][c].abs_diff(pair[1][c]) <= 4)),
                "{interpolation:?} at {progress}: targets one step apart: {shown:?}"
            );
        }
    }
}

/// A transition that interrupts another starts from the mix on the LEDs, and
/// one that resumes after a static frame, such as the off color, starts from
/// that frame.
#[tokio::test]
async fn a_transition_starts_from_whatever_the_leds_show() {
    let mut strip = Strip::new().await;
    let first = Scene::new(vec![(output("one", 0, 8), RED)]);
    let second = Scene::new(vec![(output("two", 0, 8), GREEN)]);
    let third = Scene::new(vec![(output("three", 0, 8), BLUE)]);
    strip.show(&first, None).await;
    let mix = strip.show(&second, Some((1, 0.5))).await;
    assert!(mix[0][0] > 0 && mix[0][1] > 0, "{mix:?}");
    assert_eq!(strip.show(&third, Some((2, 0.0))).await, mix, "interrupted");

    strip.manager.write_frame(
        &[ZoneColors {
            zone_id: "three".into(),
            colors: vec![BLACK; 8],
        }],
        &layout(vec![output("three", 0, 8)]),
    );
    assert_eq!(strip.delivered().await, vec![BLACK; 8], "off");
    let resumed = strip.show(&third, Some((2, 0.5))).await;
    assert!(
        resumed.iter().all(|led| partway(*led, 2)),
        "a resumed fade comes up from dark: {resumed:?}"
    );
}

/// A device remapped to fewer LEDs while it is connected gets frames of its
/// new length, whatever it showed before.
#[tokio::test]
async fn held_frames_shrink_with_the_device() {
    let mut strip = Strip::new().await;
    strip
        .show(&Scene::new(vec![(output("whole", 0, 8), RED)]), None)
        .await;
    let shorter = MockDeviceBackend::new().with_device(&strip_config(strip.device, 4));
    assert!(
        strip
            .manager
            .set_device_zone_segments("mock:strip", &shorter.device_infos()[0])
    );
    let mut held = Scene::new(vec![(output("part", 0, 2), GREEN)]);
    held.unassigned = UnassignedBehavior::Hold;
    assert_eq!(
        strip.show(&held, None).await,
        [GREEN, GREEN, RED, RED],
        "the LEDs the device still has keep their color"
    );
}
