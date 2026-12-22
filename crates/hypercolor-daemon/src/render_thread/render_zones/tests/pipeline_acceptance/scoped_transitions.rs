//! Transitions that move part of the rig: a scene that speaks for the theater
//! goes on over one that speaks for the theater and the desk. Every case runs
//! the whole frame pipeline, so it covers the desk's renderers and their phase
//! as much as the LEDs they end up on.

use hypercolor_core::scene::OutputPlacement;
use hypercolor_types::event::SceneChangeReason;
use hypercolor_types::scene::EasingFunction;

use super::*;
use crate::domain::scene::SceneMutation;
use crate::render_thread::led_transition::OUTPUT_MAPS;

/// The LEDs of the device the theater and the desk share.
const HALF: usize = 3;
/// Where the outputs of each zone are centered on the canvas.
const THEATER_X: f32 = 0.25;
const DESK_X: f32 = 0.75;

/// A theater and a desk, each with a device of its own and half of a third.
struct SplitRig {
    pipeline: SteppedPipeline,
    backend: Arc<RecordingBackend>,
    devices: HashMap<String, DeviceId>,
    outgoing: Scene,
    incoming: Scene,
    /// The red the desk draws, for a case that draws it by hand.
    desk_shade: Option<u8>,
}

/// What one frame published and left on the devices.
#[derive(Clone, Debug, PartialEq)]
struct SplitFrame {
    desk: Vec<Vec<[u8; 3]>>,
    theater: Vec<Vec<[u8; 3]>>,
}

impl SplitRig {
    /// The incoming scene has a look for the theater alone, which is green.
    /// `edit` changes it and the scene's own settings.
    ///
    /// `None` when a GPU pipeline cannot start and GPU tests are optional.
    async fn start(
        mode: RenderAccelerationMode,
        step: Duration,
        desk_effect: &str,
        edit: impl FnOnce(&mut Scene),
    ) -> Option<Self> {
        Self::start_at(DESK_X, mode, step, desk_effect, edit).await
    }

    /// The same with the desk's outputs centered on `desk_x`. The desk is
    /// drawn over the theater where they overlap.
    async fn start_at(
        desk_x: f32,
        mode: RenderAccelerationMode,
        step: Duration,
        desk_effect: &str,
        edit: impl FnOnce(&mut Scene),
    ) -> Option<Self> {
        let registry = builtin_registry();
        let solid_id = builtin_effect_id(&registry, "solid_color");
        let outputs = |x: f32, ids: [&str; 2]| {
            let leds = u32::try_from(HALF).expect("a short strip");
            let placed = ids.into_iter().zip([0.2, 0.8]).map(|(id, y)| {
                let mut output = led_output(id, leds);
                output.position = NormalizedPosition::new(x, y);
                output.size = NormalizedPosition::new(0.4, 0.2);
                output
            });
            placed.collect::<Vec<_>>()
        };
        let sconces = outputs(THEATER_X, ["sconces", "low"]);
        let theater = solid_zone("Theater", solid_id, BLUE, sconces);
        let mut desk = solid_zone("Desk", solid_id, RED, outputs(desk_x, ["keys", "high"]));
        desk.role = ZoneRole::Primary;
        desk.brightness = 0.6;
        if desk_effect != "solid_color" {
            set_effect_zone(
                &mut desk,
                builtin_effect_id(&registry, desk_effect),
                HashMap::new(),
            );
        }
        let mut outgoing = make_scene("Studio Session");
        outgoing.unassigned_behavior = UnassignedBehavior::Off;
        outgoing.transition.duration_ms = 0;
        outgoing.zones = vec![theater, desk];
        let mut incoming = outgoing.clone();
        incoming.id = SceneId::new();
        incoming.name = "Movie Night".into();
        incoming.transition.duration_ms = 400;
        incoming.zones.truncate(1);
        incoming.zones[0].layers = solid_zone("Green", solid_id, GREEN, Vec::new()).layers;
        edit(&mut incoming);

        let (backend, mut devices, mut manager) = recorded_rig(&[("sconces", 3), ("keys", 3)]);
        let strip = DeviceId::new();
        for (half, start) in [("low", 0), ("high", HALF)] {
            manager.map_device_with_segment(
                format!("mock:{half}"),
                "mock",
                strip,
                Some(SegmentRange::new(start, HALF)),
            );
        }
        devices.insert("strip".to_owned(), strip);
        let mut pipeline =
            SteppedPipeline::start(mode, vec![outgoing.clone()], outgoing.id, manager).await?;
        pipeline.runtime.frame_loop.clock.step_for_test = Some(step);
        Some(Self {
            pipeline,
            backend,
            devices,
            outgoing,
            incoming,
            desk_shade: None,
        })
    }

    /// Have every LED sample land when it is first asked for, for a case that
    /// compares two runs frame by frame.
    fn settle_samples(&mut self) {
        let sparkleflinger = &mut self.pipeline.runtime.render.sparkleflinger;
        sparkleflinger.settles_led_samples_for_test = true;
    }

    fn theater(&self) -> Vec<Zone> {
        self.incoming.zones.clone()
    }

    fn desk(&self) -> Vec<Zone> {
        self.outgoing.zones[1..].to_vec()
    }

    /// The scene canvas in the middle of each zone's first output: the
    /// theater's, then the desk's.
    fn preview(&self) -> [[u8; 3]; 2] {
        let canvas = self.pipeline.state.event_bus.scene_canvas_lane().borrow();
        [THEATER_X, DESK_X].map(|x| {
            if (canvas.width, canvas.height) != CANVAS {
                return BLACK;
            }
            let x = if x < 0.5 {
                CANVAS.0 / 4
            } else {
                CANVAS.0 * 3 / 4
            };
            let start = usize::try_from((CANVAS.1 / 5 * CANVAS.0 + x) * 4).expect("fits usize");
            let pixel = &canvas.rgba_bytes()[start..start + 3];
            [pixel[0], pixel[1], pixel[2]]
        })
    }

    async fn switch(&self) {
        self.put_on(&self.incoming).await;
    }

    /// Save a scene and activate it over the rig as it is.
    async fn put_on(&self, scene: &Scene) {
        self.change(|scenes| {
            scenes
                .create_scene(scene.clone())
                .expect("the scene should be created");
            scenes
                .activate(scene.id, None, SceneChangeReason::UserActivate)
                .expect("the scene should activate");
        })
        .await;
    }

    /// Commit one change to the scenes.
    async fn change(&self, change: impl FnOnce(&mut SceneMutation)) {
        let scenes = &self.pipeline.state.scene_manager;
        let mut mutation = scenes.begin_mutation().await;
        change(&mut mutation);
        scenes
            .commit_mutation(mutation)
            .await
            .expect("the change should commit");
    }

    /// A scene of solid colors for some of the rig's zones: the theater, the
    /// desk, or both.
    fn solid_scene(
        &self,
        name: &str,
        duration_ms: u64,
        theater: Option<[u8; 3]>,
        desk: Option<[u8; 3]>,
    ) -> Scene {
        let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
        let mut scene = make_scene(name);
        scene.unassigned_behavior = UnassignedBehavior::Off;
        scene.transition.duration_ms = duration_ms;
        scene.transition.easing = EasingFunction::Linear;
        scene.zones = self
            .outgoing
            .zones
            .iter()
            .zip([theater, desk])
            .filter_map(|(zone, color)| {
                let mut look = zone.clone();
                look.layers = solid_zone(name, solid_id, color?, Vec::new()).layers;
                Some(look)
            })
            .collect();
        scene
    }

    /// The LEDs `device` was sent last, empty before its first frame.
    fn shows(&self, device: &str) -> Vec<[u8; 3]> {
        self.backend
            .last_write_to_within(self.devices[device], usize::MAX)
            .unwrap_or_default()
    }

    /// Step one frame and wait until the devices have it.
    async fn frame(&mut self) -> SplitFrame {
        self.frame_with(SkipDecision::None).await
    }

    async fn frame_with(&mut self, skip_decision: SkipDecision) -> SplitFrame {
        if let Some(shade) = self.desk_shade {
            let layer = self.outgoing.zones[1].layers[0].id;
            self.pipeline
                .zone_runtime()
                .inject_effect_layer_frame_for_test(
                    layer,
                    ProducerFrame::Canvas(filled_canvas([shade, 0, 0])),
                );
        }
        let published = self.pipeline.frame_with(skip_decision).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let manager = self.pipeline.state.backend_manager.lock().await;
                let queues = manager.debug_snapshot().queues;
                drop(manager);
                if queues
                    .iter()
                    .all(|queue| queue.frames_sent >= queue.frames_received)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the devices should take the frame");
        let leds = |output: &str| zone_leds(&published, output).unwrap_or_default();
        let strip = self.shows("strip");
        let (low, high) = strip.split_at(strip.len().min(HALF));
        SplitFrame {
            desk: vec![
                leds("keys"),
                leds("high"),
                self.shows("keys"),
                high.to_vec(),
            ],
            theater: vec![
                leds("sconces"),
                leds("low"),
                self.shows("sconces"),
                low.to_vec(),
            ],
        }
    }

    async fn step_until(&mut self, what: &str, done: impl Fn(&SplitFrame) -> bool) -> SplitFrame {
        let mut last = None;
        for _ in 0..600 {
            let frame = self.frame().await;
            if done(&frame) {
                return frame;
            }
            last = Some(frame);
        }
        panic!("no frame showed {what}, last {last:?}");
    }
}

/// How the theater's incoming look arrives.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TheaterLook {
    Ready,
    /// Its page has nothing to draw for a while.
    Loading,
    /// It draws something else for a while.
    StandIn,
    /// It has no layer: the theater goes dark.
    Dark,
    /// It is there at another zone brightness.
    Dimmed,
}

/// What happens to the theater.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    /// A transition this long, or a cut.
    Over(u64),
    Never,
}

/// The desk runs an animating effect over a scene switch that takes the
/// theater alone. What it publishes and what its LEDs get is what they would
/// be had the scene never changed, frame for frame: while the transition waits
/// for the theater to load, while it runs, and after it. A cut to the scene
/// says the same. A GPU that finishes its samples a frame late makes no
/// difference, and a pass skipped just before the switch costs the desk no
/// time.
#[tokio::test]
async fn a_zone_left_out_keeps_its_frames_through_a_transition() {
    const SETTLE: usize = 5;
    const LOADING: usize = 4;
    const CHANGED: usize = 20;
    use RenderAccelerationMode::{Cpu, Gpu};
    for (mode, withheld_polls) in [(Cpu, 0), (Gpu, 0), (Gpu, 1)] {
        for look in [
            TheaterLook::Ready,
            TheaterLook::Loading,
            TheaterLook::StandIn,
            TheaterLook::Dark,
            TheaterLook::Dimmed,
        ] {
            let case = format!("{mode:?}, {withheld_polls} polls late, {look:?}");
            let mut runs = Vec::new();
            for switch in [Switch::Over(400), Switch::Never, Switch::Over(0)] {
                let step = Duration::from_millis(40);
                let rig = SplitRig::start(mode, step, "rainbow", |incoming| {
                    if let Switch::Over(duration_ms) = switch {
                        incoming.transition.duration_ms = duration_ms;
                    }
                    match look {
                        TheaterLook::Dark => incoming.zones[0].layers.clear(),
                        TheaterLook::Dimmed => incoming.zones[0].brightness = 0.3,
                        TheaterLook::Ready | TheaterLook::Loading | TheaterLook::StandIn => {}
                    }
                })
                .await;
                let Some(mut rig) = rig else {
                    return;
                };
                rig.pipeline.withhold_readback_polls(withheld_polls);
                rig.settle_samples();
                let mut frames = Vec::new();
                for _ in 1..SETTLE {
                    frames.push(rig.frame().await);
                }
                frames.push(rig.frame_with(SkipDecision::ReuseCanvas).await);
                let theater = rig.theater();
                match look {
                    TheaterLook::Loading => set_loading(&mut rig.pipeline, &theater, true),
                    TheaterLook::StandIn => set_standing_in(&mut rig.pipeline, &theater, true),
                    TheaterLook::Ready | TheaterLook::Dark | TheaterLook::Dimmed => {}
                }
                if switch != Switch::Never {
                    rig.switch().await;
                }
                for index in 0..CHANGED {
                    if index == LOADING {
                        set_loading(&mut rig.pipeline, &theater, false);
                        set_standing_in(&mut rig.pipeline, &theater, false);
                    }
                    frames.push(rig.frame().await);
                }
                runs.push((switch, frames));
            }
            let (_, faded) = runs.remove(0);
            for (control, frames) in &runs {
                for (index, (frame, plain)) in faded.iter().zip(frames).enumerate() {
                    assert_eq!(
                        frame.desk, plain.desk,
                        "{case}, frame {index}: the desk in a transition and with {control:?}"
                    );
                }
            }
            assert!(
                faded[SETTLE + 1..]
                    .windows(2)
                    .all(|pair| pair[0].desk != pair[1].desk),
                "{case}: the desk should move on every frame"
            );

            let before = &faded[SETTLE - 1].theater;
            let after = &faded.last().expect("the run has frames").theater;
            for (control, frames) in &runs {
                let last = &frames.last().expect("the run has frames").theater;
                assert_eq!(
                    last == after,
                    *control != Switch::Never,
                    "{case}: the theater should arrive: {after:?}, and with {control:?} {last:?}"
                );
            }
            let waits = match look {
                TheaterLook::Loading | TheaterLook::StandIn => LOADING,
                TheaterLook::Ready | TheaterLook::Dark | TheaterLook::Dimmed => 1,
            };
            for frame in &faded[SETTLE..SETTLE + waits] {
                assert_eq!(
                    frame.theater[2..],
                    before[2..],
                    "{case}: the theater should hold while its look loads"
                );
            }
            let partway = faded[SETTLE + waits..]
                .iter()
                .filter(|frame| {
                    (2..4).all(|led| {
                        frame.theater[led] != before[led] && frame.theater[led] != after[led]
                    })
                })
                .count();
            assert!(
                partway >= 5,
                "{case}: the theater should take its time on both devices, not {partway} frames"
            );
        }
    }
}

/// The red of a desk frame, which says which shade it is of.
fn shade(frame: &SplitFrame) -> u8 {
    frame.desk[0].first().map_or(0, |led| led[0])
}

/// The desk goes on while a transition waits for the theater, on both
/// backends and for as long as it waits. On the GPU the desk's samples travel
/// with the theater's, so this also says that a theater with none to take
/// does not hold them up.
#[tokio::test]
async fn a_zone_left_out_goes_on_while_the_transition_waits() {
    for mode in [RenderAccelerationMode::Cpu, RenderAccelerationMode::Gpu] {
        for stands_in in [false, true] {
            let case = format!("{mode:?}, draws while it loads: {stands_in}");
            // The wait for the theater runs out after two thousand frames.
            let step = Duration::from_millis(1);
            let Some(mut rig) = SplitRig::start(mode, step, "solid_color", |_| {}).await else {
                return;
            };
            rig.desk_shade = Some(40);
            rig.step_until("both zones", |frame| {
                shade(frame) == 40 && frame.theater[0] == [BLUE; HALF]
            })
            .await;
            let theater = rig.theater();
            let set = if stands_in {
                set_standing_in
            } else {
                set_loading
            };
            set(&mut rig.pipeline, &theater, true);
            rig.switch().await;

            let mut shown = vec![40];
            let mut next = 41;
            while *shown.last().expect("not empty") < 60 {
                assert!(next < 255, "{case}: the desk stopped at {shown:?}");
                rig.desk_shade = Some(next);
                next += 1;
                let frame = rig.frame().await;
                shown.push(shade(&frame));
                for output in &frame.desk[..2] {
                    assert!(
                        output.iter().all(|led| *led == [shade(&frame), 0, 0]),
                        "{case}: the desk shows its own picture: {frame:?}"
                    );
                }
                assert_eq!(
                    frame.theater[..2],
                    [vec![BLUE; HALF], vec![BLUE; HALF]],
                    "{case}: the theater should wait"
                );
            }
            assert!(
                shown.windows(2).all(|pair| pair[0] <= pair[1]),
                "{case}: the desk should never go back: {shown:?}"
            );
            set(&mut rig.pipeline, &theater, false);
            rig.pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_millis(40));
            rig.step_until("the theater's new look", |frame| {
                frame.theater[0] == [GREEN; HALF]
            })
            .await;
        }
    }
}

/// A desk that is loading something of its own does not keep the theater
/// waiting, and the transition does not hold the desk: it shows what it draws
/// meanwhile, as it does with no transition.
#[tokio::test]
async fn a_zone_left_out_does_not_hold_the_transition() {
    for mode in [RenderAccelerationMode::Cpu, RenderAccelerationMode::Gpu] {
        for stands_in in [false, true] {
            let case = format!("{mode:?}, draws while it loads: {stands_in}");
            // The wait would run out after a thousand frames.
            let step = Duration::from_millis(2);
            let Some(mut rig) = SplitRig::start(mode, step, "solid_color", |_| {}).await else {
                return;
            };
            rig.desk_shade = Some(40);
            rig.step_until("both zones", |frame| {
                shade(frame) == 40 && frame.theater[0] == [BLUE; HALF]
            })
            .await;
            let desk = rig.desk();
            let set = if stands_in {
                set_standing_in
            } else {
                set_loading
            };
            set(&mut rig.pipeline, &desk, true);
            rig.switch().await;
            rig.step_until("the theater on its way", |frame| {
                frame.theater[0][0] != BLUE
            })
            .await;
            if stands_in {
                rig.step_until("what the desk draws meanwhile", |frame| {
                    frame.desk[0] == [RED; HALF]
                })
                .await;
            } else {
                let frame = rig.frame().await;
                assert_eq!(shade(&frame), 40, "{case}: the desk keeps its last color");
            }
            rig.pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_millis(40));
            rig.step_until("the theater's new look", |frame| {
                frame.theater[0] == [GREEN; HALF]
            })
            .await;
        }
    }
}

/// Interleave two rigs on one thread. Changing one rig's delay must leave the
/// other rig's new samples and its own pending samples alone.
#[tokio::test]
async fn a_slow_gpu_only_delays_its_own_rig() {
    let step = Duration::from_millis(40);
    let start = || SplitRig::start(RenderAccelerationMode::Gpu, step, "solid_color", |_| {});
    let (Some(mut slow), Some(mut fast)) = (start().await, start().await) else {
        return;
    };
    for rig in [&mut slow, &mut fast] {
        rig.settle_samples();
        rig.desk_shade = Some(40);
        rig.step_until("the initial shade", |frame| shade(frame) == 40)
            .await;
        rig.desk_shade = Some(80);
    }
    slow.pipeline.withhold_readback_polls(60);
    fast.pipeline.withhold_readback_polls(1);
    assert_eq!(shade(&fast.frame().await), 40);
    fast.pipeline.withhold_readback_polls(0);
    for _ in 0..3 {
        assert_eq!(shade(&slow.frame().await), 40);
        fast.frame().await;
    }
    assert_eq!(shade(&fast.frame().await), 80);
}

/// A frame that reuses the canvas has no zone textures to sample. If it
/// loses the previous frame's late readback, each reuse strands a slot
/// until no sample of the incoming scene can ever land.
#[tokio::test]
async fn reusing_the_canvas_with_late_samples_keeps_the_fade_moving() {
    let step = Duration::from_millis(40);
    let Some(mut rig) =
        SplitRig::start(RenderAccelerationMode::Gpu, step, "solid_color", |_| {}).await
    else {
        return;
    };
    rig.settle_samples();
    let before = rig
        .step_until("both zones", |frame| {
            frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
        })
        .await;
    rig.pipeline.withhold_readback_polls(1);
    rig.switch().await;
    let slots = rig
        .pipeline
        .runtime
        .render
        .sparkleflinger
        .max_pending_zone_sampling();
    for _ in 0..slots {
        rig.frame().await;
        rig.frame_with(SkipDecision::ReuseCanvas).await;
    }

    rig.pipeline.withhold_readback_polls(0);
    rig.frame().await;
    let metrics = rig.pipeline.state.performance.read().await.snapshot();
    let latest = metrics.latest_frame.expect("a rendered frame");
    assert!(
        !latest.gpu_sample_queue_saturated,
        "reusing the canvas stranded every readback slot"
    );

    // Allow a readback and the full 400 ms fade in 40 ms steps.
    for _ in 0..11 {
        rig.frame().await;
    }
    let frame = rig.frame().await;
    assert_eq!(frame.theater[0], [GREEN; HALF]);
    assert_eq!(frame.desk, before.desk);
}

/// A sample of the desk taken before the switch and read back after it is
/// still the desk's. It reaches the desk's LEDs, and says nothing about the
/// theater, whose transition goes on waiting for a sample of its own.
#[tokio::test]
async fn a_readback_from_before_the_switch_still_reaches_a_zone_left_out() {
    let step = Duration::from_millis(1);
    let Some(mut rig) =
        SplitRig::start(RenderAccelerationMode::Gpu, step, "solid_color", |_| {}).await
    else {
        return;
    };
    rig.desk_shade = Some(40);
    rig.step_until("both zones", |frame| {
        shade(frame) == 40 && frame.theater[0] == [BLUE; HALF]
    })
    .await;
    rig.pipeline.withhold_readback_polls(1);
    rig.desk_shade = Some(80);
    let frame = rig.frame().await;
    assert_eq!(shade(&frame), 40, "the sample of the new shade is late");
    rig.pipeline.withhold_readback_polls(0);

    rig.switch().await;
    // Nothing sampled from here on is read back for a while.
    rig.pipeline.withhold_readback_polls(60);
    rig.desk_shade = Some(120);
    let frame = rig
        .step_until("the desk's late sample", |frame| shade(frame) != 40)
        .await;
    assert_eq!(shade(&frame), 80, "the sample from before the switch");
    for _ in 0..4 {
        let frame = rig.frame().await;
        assert_eq!(shade(&frame), 80, "nothing newer has landed");
        assert_eq!(frame.theater[0], [BLUE; HALF], "the theater has no sample");
    }
    rig.pipeline.withhold_readback_polls(0);
    rig.pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_millis(40));
    rig.step_until("both zones after the switch", |frame| {
        shade(frame) == 120 && frame.theater[0] == [GREEN; HALF]
    })
    .await;
}

/// The desk changes hands while the theater is still fading, over a transition
/// of its own or at once. The theater goes on from where it is instead of
/// jumping to its end.
#[tokio::test]
async fn a_transition_goes_on_when_another_zone_changes_hands() {
    for duration_ms in [400, 0] {
        let case = format!("a desk that takes {duration_ms} ms");
        let step = Duration::from_millis(20);
        let mut rig = SplitRig::start(RenderAccelerationMode::Cpu, step, "solid_color", |_| {})
            .await
            .expect("a CPU pipeline should start");
        rig.step_until("both zones", |frame| {
            frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
        })
        .await;
        let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
        let mut late_desk = rig.outgoing.clone();
        late_desk.id = SceneId::new();
        late_desk.name = "Late Desk".into();
        late_desk.transition.duration_ms = duration_ms;
        late_desk.zones.remove(0);
        late_desk.zones[0].layers = solid_zone("Blue", solid_id, BLUE, Vec::new()).layers;

        rig.switch().await;
        let green = |frame: &SplitFrame| frame.theater[2][0][1];
        let halfway = rig
            .step_until("the theater on its way", |frame| green(frame) > 20)
            .await;
        rig.put_on(&late_desk).await;
        let mut shown = vec![green(&halfway)];
        while shown.last() != Some(&255) && shown.len() < 100 {
            shown.push(green(&rig.frame().await));
        }
        assert!(
            shown
                .windows(2)
                .all(|pair| pair[0] <= pair[1] && pair[1] - pair[0] < 64),
            "{case}: the theater should go on without a jump: {shown:?}"
        );
        let frame = rig.frame().await;
        assert_eq!(frame.theater[0], [GREEN; HALF], "{case}: the theater");
        assert_eq!(frame.desk[0], [BLUE; HALF], "{case}: the desk");
    }
}

/// The preview of the whole canvas fades where the theater is and nowhere
/// else: the desk's part of it goes on while the transition waits and while
/// it runs.
#[tokio::test]
async fn the_preview_fades_only_where_the_transition_does() {
    for mode in [RenderAccelerationMode::Cpu, RenderAccelerationMode::Gpu] {
        let step = Duration::from_millis(1);
        let Some(mut rig) = SplitRig::start(mode, step, "solid_color", |_| {}).await else {
            return;
        };
        let _watched = rig.pipeline.state.preview_runtime.scene_canvas_receiver();
        rig.desk_shade = Some(40);
        for _ in 0..600 {
            rig.frame().await;
            if rig.preview() == [BLUE, [40, 0, 0]] {
                break;
            }
        }
        assert_eq!(rig.preview(), [BLUE, [40, 0, 0]], "{mode:?}: before");

        let theater = rig.theater();
        set_loading(&mut rig.pipeline, &theater, true);
        rig.switch().await;
        let mut seen = Vec::new();
        let mut partway = false;
        for shade in 41..=255 {
            rig.desk_shade = Some(shade);
            rig.frame().await;
            let [theater_shows, desk_shows] = rig.preview();
            assert!(
                desk_shows[1..] == [0, 0] && desk_shows[0] <= shade,
                "{mode:?}: the desk's part shows the desk: {desk_shows:?}"
            );
            seen.push(desk_shows[0]);
            if shade < 70 {
                assert_eq!(theater_shows, BLUE, "{mode:?}: the theater's part waits");
            } else if shade == 70 {
                assert!(
                    desk_shows[0] > 50,
                    "{mode:?}: the desk's part goes on: {seen:?}"
                );
                set_loading(&mut rig.pipeline, &theater, false);
                let step = Duration::from_millis(20);
                rig.pipeline.runtime.frame_loop.clock.step_for_test = Some(step);
            }
            partway |= theater_shows[1] > 16 && theater_shows[2] > 16;
            if theater_shows == GREEN {
                break;
            }
        }
        assert!(
            seen.windows(2).all(|pair| pair[0] <= pair[1]),
            "{mode:?}: the desk's part never goes back: {seen:?}"
        );
        assert!(partway, "{mode:?}: the theater's part should cross over");
        assert_eq!(rig.preview()[0], GREEN, "{mode:?}: the theater's part");
    }
}

/// How a zone is taken out of a fade that moves both.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    /// The scene that fades in lets go of the zone.
    Release,
    /// Another scene takes the zone without a fade.
    Replace,
    /// Another scene took the zone with a fade of its own, and is taken off
    /// before either fade is over.
    TakeOff,
}

/// A zone that is cut out of a fade shows its look at once and the other goes
/// on from where it is. On the way neither shows the full colors of the look
/// the cut zone was fading to, which it never reached. That holds whichever
/// zone is cut, and on the GPU whether its samples land at once or late.
#[tokio::test]
async fn a_cut_takes_its_zone_out_of_a_fade_and_leaves_the_other_fading() {
    use RenderAccelerationMode::{Cpu, Gpu};
    for (mode, withheld_polls) in [(Cpu, 0), (Gpu, 0), (Gpu, 1)] {
        for cut in [Cut::Release, Cut::Replace, Cut::TakeOff] {
            for cuts_desk in [false, true] {
                let case = format!(
                    "{mode:?}, {withheld_polls} polls late, {cut:?}, cuts the desk: {cuts_desk}"
                );
                let step = Duration::from_millis(40);
                let Some(mut rig) = SplitRig::start(mode, step, "solid_color", |_| {}).await else {
                    return;
                };
                rig.pipeline.withhold_readback_polls(withheld_polls);
                rig.settle_samples();
                rig.step_until("both zones", |frame| {
                    frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
                })
                .await;
                let zone_id = rig.outgoing.zones[usize::from(cuts_desk)].id;
                // The zone that is cut and the one that goes on, as published.
                let split = |frame: &SplitFrame| {
                    let (theater, desk) = (frame.theater[0][0], frame.desk[0][0]);
                    if cuts_desk {
                        (desk, theater)
                    } else {
                        (theater, desk)
                    }
                };
                let both = rig.solid_scene("Both", 2000, Some(GREEN), Some(GREEN));
                rig.put_on(&both).await;
                rig.step_until("both on their way", |frame| {
                    split(frame).0[1] > 40 && split(frame).1[1] > 40
                })
                .await;
                let first = if cuts_desk { RED } else { BLUE };
                let over = |color, duration_ms| {
                    let (theater, desk) = if cuts_desk {
                        (None, Some(color))
                    } else {
                        (Some(color), None)
                    };
                    rig.solid_scene("Over", duration_ms, theater, desk)
                };
                // What the cut zone was fading to, and what it shows after.
                let (abandoned, target) = match cut {
                    Cut::Release => {
                        rig.change(|scenes| {
                            scenes.release_zones(&[zone_id], SceneChangeReason::UserDeactivate);
                        })
                        .await;
                        (GREEN, first)
                    }
                    Cut::Replace => {
                        rig.put_on(&over([255, 0, 255], 0)).await;
                        (GREEN, [255, 0, 255])
                    }
                    Cut::TakeOff => {
                        rig.put_on(&over([255; 3], 2000)).await;
                        rig.step_until("the zone on its way again", |frame| {
                            split(frame).0.iter().all(|channel| *channel > 20)
                        })
                        .await;
                        rig.change(|scenes| {
                            scenes.deactivate_current(SceneChangeReason::UserDeactivate);
                        })
                        .await;
                        ([255; 3], GREEN)
                    }
                };

                let frames = {
                    let mut frames = vec![rig.frame().await];
                    while split(frames.last().expect("not empty")).1 != GREEN && frames.len() < 120
                    {
                        frames.push(rig.frame().await);
                    }
                    frames
                };
                let (gone, going): (Vec<_>, Vec<_>) = frames.iter().map(split).unzip();
                assert!(
                    gone.iter().skip(3).all(|led| *led == target),
                    "{case}: the cut zone should show {target:?} at once: {gone:?}"
                );
                assert!(
                    !gone.contains(&abandoned),
                    "{case}: the cut zone flashed what it was fading to: {gone:?}"
                );
                assert!(
                    going
                        .windows(2)
                        .all(|pair| pair[0][1] <= pair[1][1] && pair[1][1] - pair[0][1] < 40),
                    "{case}: the other zone should go on without a jump: {going:?}"
                );
                assert!(
                    going.len() > 15 && going.last() == Some(&GREEN),
                    "{case}: the other zone should take its time and arrive: {going:?}"
                );
            }
        }
    }
}

/// Two scenes go on between two frames. The render thread never sees the plan
/// of the first, and the zone only that one moves fades all the same.
#[tokio::test]
async fn scenes_put_on_between_two_frames_fade_every_zone_they_take() {
    let step = Duration::from_millis(40);
    let mut rig = SplitRig::start(RenderAccelerationMode::Cpu, step, "solid_color", |_| {})
        .await
        .expect("a CPU pipeline should start");
    rig.step_until("both zones", |frame| {
        frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
    })
    .await;
    rig.put_on(&rig.solid_scene("Both", 800, Some(GREEN), Some(GREEN)))
        .await;
    rig.put_on(&rig.solid_scene("Theater", 800, Some(GREEN), None))
        .await;
    let mut desk = Vec::new();
    while desk.last() != Some(&GREEN) && desk.len() < 60 {
        desk.push(rig.frame().await.desk[0][0]);
    }
    assert!(
        desk.iter().filter(|led| (1..255).contains(&led[1])).count() >= 10
            && desk.last() == Some(&GREEN),
        "the desk should fade: {desk:?}"
    );
}

/// An effect that starts with a switch starts at its beginning, however many
/// passes were skipped before it. The desk goes on through the switch, and its
/// effect is still owed the time of those passes.
#[tokio::test]
async fn an_effect_that_starts_with_a_switch_is_owed_no_time() {
    let mut runs = Vec::new();
    for skipped in [0, 3] {
        let step = Duration::from_millis(40);
        let mut rig = SplitRig::start(RenderAccelerationMode::Cpu, step, "rainbow", |incoming| {
            incoming.transition.duration_ms = 0;
            let rainbow_id = builtin_effect_id(&builtin_registry(), "rainbow");
            set_effect_zone(&mut incoming.zones[0], rainbow_id, HashMap::new());
        })
        .await
        .expect("a CPU pipeline should start");
        // Both runs switch at the same time.
        for _ in skipped..6 {
            rig.frame().await;
        }
        for _ in 0..skipped {
            rig.frame_with(SkipDecision::ReuseCanvas).await;
        }
        rig.switch().await;
        let mut frames = Vec::new();
        for _ in 0..4 {
            frames.push(rig.frame().await);
        }
        runs.push(frames);
    }
    for (index, (plain, skipped)) in runs[0].iter().zip(&runs[1]).enumerate() {
        assert_eq!(
            plain.theater, skipped.theater,
            "frame {index}: the effect that starts"
        );
        assert_eq!(
            plain.desk, skipped.desk,
            "frame {index}: the effect that goes on"
        );
    }
}

/// A zone's layout covers the whole canvas, so zones overlap. Where the desk
/// lies over the theater the canvas shows the desk, and a transition of the
/// theater leaves that part of it alone.
#[tokio::test]
async fn the_preview_shows_the_desk_where_it_covers_a_fading_theater() {
    for mode in [RenderAccelerationMode::Cpu, RenderAccelerationMode::Gpu] {
        let step = Duration::from_millis(20);
        let rig = SplitRig::start_at(THEATER_X, mode, step, "solid_color", |_| {}).await;
        let Some(mut rig) = rig else {
            return;
        };
        let _watched = rig.pipeline.state.preview_runtime.scene_canvas_receiver();
        rig.settle_samples();
        rig.desk_shade = Some(40);
        rig.step_until("both zones", |frame| {
            shade(frame) == 40 && frame.theater[0] == [BLUE; HALF]
        })
        .await;
        rig.switch().await;
        let mut seen = Vec::new();
        for shade in 41..=80 {
            rig.desk_shade = Some(shade);
            rig.frame().await;
            seen.push(rig.preview()[0]);
        }
        assert!(
            seen.iter().all(|pixel| pixel[1..] == [0, 0])
                && seen.windows(2).all(|pair| pair[0][0] <= pair[1][0])
                && seen[9][0] > 45,
            "{mode:?}: the canvas should follow the desk: {seen:?}"
        );
    }
}

/// Which outputs fade is worked out when a fade starts or one of its zones is
/// cut, and not on every frame. A fade of the whole rig needs no such map.
#[tokio::test]
async fn a_fade_works_out_its_outputs_once() {
    let step = Duration::from_millis(40);
    let mut rig = SplitRig::start(RenderAccelerationMode::Cpu, step, "solid_color", |_| {})
        .await
        .expect("a CPU pipeline should start");
    rig.step_until("both zones", |frame| {
        frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
    })
    .await;
    let maps = || OUTPUT_MAPS.with(std::cell::Cell::get);
    let before = maps();
    rig.switch().await;
    for _ in 0..20 {
        rig.frame().await;
    }
    assert_eq!(maps() - before, 1, "a fade of the theater");

    let before = maps();
    rig.put_on(&rig.solid_scene("Both", 400, Some(RED), Some(BLUE)))
        .await;
    for _ in 0..4 {
        rig.frame().await;
    }
    assert_eq!(maps() - before, 0, "a fade of the whole rig");
    let theater = rig.outgoing.zones[0].id;
    rig.change(|scenes| scenes.release_zones(&[theater], SceneChangeReason::UserDeactivate))
        .await;
    for _ in 0..10 {
        rig.frame().await;
    }
    assert_eq!(maps() - before, 1, "with the theater cut out of it");
}

/// For one frame of the theater's fade no zone holds an output. One that the
/// theater gets after that still fades from the color it had.
#[tokio::test]
async fn an_output_assigned_to_a_fading_zone_fades_after_a_frame_without_any() {
    let step = Duration::from_millis(40);
    let mut rig = SplitRig::start(
        RenderAccelerationMode::Cpu,
        step,
        "solid_color",
        |incoming| {
            incoming.transition.duration_ms = 2000;
        },
    )
    .await
    .expect("a CPU pipeline should start");
    rig.step_until("both zones", |frame| {
        frame.theater[0] == [BLUE; HALF] && frame.desk[0] == [RED; HALF]
    })
    .await;
    rig.switch().await;
    rig.step_until("the theater on its way", |frame| {
        (40..200).contains(&frame.theater[0][0][1])
    })
    .await;
    let scene = rig.incoming.id;
    rig.change(|scenes| {
        for output in ["sconces", "low", "keys", "high"] {
            scenes
                .unassign_output(scene, output)
                .expect("the output should leave its zone");
        }
    })
    .await;
    rig.frame().await;
    let [theater, desk] = &rig.outgoing.zones[..] else {
        unreachable!("the rig has two zones");
    };
    let (theater, keys) = (theater.id, desk.layout.zones[0].clone());
    rig.change(|scenes| {
        scenes
            .assign_output(scene, theater, keys, OutputPlacement::Preserve)
            .expect("the theater should take the output");
    })
    .await;
    let keys = rig.frame().await.desk[0][0];
    assert!(
        (1..255).contains(&keys[0]) && (1..255).contains(&keys[1]),
        "the output should be between red and green: {keys:?}"
    );
}
