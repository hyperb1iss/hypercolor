//! Spec 86 §8 acceptance cases that need the whole frame pipeline on the
//! GPU backend: the render-zone pass, LED sampling resolved against the
//! published frame, and the output stage that writes devices. The harness
//! drives `execute_frame` one frame at a time, so a case can inject a
//! failure or keep a layer loading between frames, which the render
//! thread's own loop cannot.

use std::time::{Duration, Instant};

use hypercolor_core::bus::{CanvasFrame, HypercolorBus};
use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{BackendManager, DeviceRegistry, SegmentRange};
use hypercolor_core::engine::{FpsTier, RenderLoop};
use hypercolor_core::input::{InputManager, SourceKind};
use hypercolor_core::scene::{SceneManager, make_scene};
use hypercolor_driver_api::DeviceBackend;
use hypercolor_types::config::RenderAccelerationMode;
use hypercolor_types::device::DeviceId;
use hypercolor_types::event::FrameData;
use hypercolor_types::layer::LayerScope;
use hypercolor_types::scene::{Scene, TransitionSpec, UnassignedBehavior};
use hypercolor_types::session::OffOutputBehavior;
use tokio::sync::{Mutex, watch};

use super::*;
use crate::SceneTransactionQueue;
use crate::domain::scene::SceneService;
use crate::domain::spatial::SpatialService;
use crate::output_power::OutputPowerState;
use crate::performance::PerformanceTracker;
use crate::preview_runtime::{
    PreviewFrameReceiver, PreviewPixelFormat, PreviewRuntime, PreviewStreamDemand,
    ZonePreviewSelection,
};
use crate::render_thread::failure_log::CapturedLogs;
use crate::render_thread::frame_executor::execute_frame;
use crate::render_thread::frame_policy::SkipDecision;
use crate::render_thread::pipeline_runtime::PipelineRuntime;
use crate::render_thread::scene_snapshot::RenderLoopSnapshot;
use crate::render_thread::sparkleflinger::MediaTextureSourceKey;
use crate::render_thread::{
    CanvasDims, InputPublicationConsumer, InputPublicationDemand, RenderThreadState,
};

mod scoped_transitions;

const CANVAS: (u32, u32) = (320, 200);
/// The render loop's pacing at 60 fps, so deferred GPU samples land the way
/// they do live.
const FRAME_PACING: Duration = Duration::from_millis(16);
/// Frames a case waits for an expected published state before failing.
const MAX_WAIT_FRAMES: u32 = 120;
/// Frames a cold-start zone stays without a frame.
const PENDING_FRAMES: u32 = 6;

/// Arms one scene render failure on the zone runtime.
type InjectFailure = fn(&mut ZoneRuntime);

/// A render pipeline whose frames the test steps.
struct SteppedPipeline {
    state: RenderThreadState,
    /// Boxed so the futures that hold the pipeline stay small.
    runtime: Box<PipelineRuntime>,
    /// The scenes a test moves between, each put on with the rig it brings.
    scenes: HashMap<SceneId, Scene>,
    /// The harness reads each published frame off the frame lane without a
    /// receiver, so it holds output demand to keep the pipeline rendering
    /// whether or not a case attaches a device.
    _output_demand: hypercolor_core::bus::OutputDemandHold,
}

impl SteppedPipeline {
    /// `None` when a GPU pipeline cannot start and GPU tests are optional.
    async fn start(
        mode: RenderAccelerationMode,
        scenes: Vec<Scene>,
        active_scene_id: SceneId,
        backend_manager: BackendManager,
    ) -> Option<Self> {
        let runtime = Box::new(
            match PipelineRuntime::new(
                CANVAS.0,
                CANVAS.1,
                SpatialEngine::new(empty_layout()),
                false,
                mode,
                FpsTier::Full,
            ) {
                Ok(runtime) => runtime,
                Err(error) => {
                    assert!(
                        mode != RenderAccelerationMode::Gpu
                            || std::env::var_os("HYPERCOLOR_REQUIRE_GPU_TESTS").is_none(),
                        "GPU pipeline test was required but initialization failed: {error:#}"
                    );
                    return None;
                }
            },
        );
        assert_eq!(
            runtime.render.sparkleflinger.supports_gpu_output_frames(),
            mode == RenderAccelerationMode::Gpu,
            "the pipeline should run on the {mode:?} backend"
        );
        let state = render_state(backend_manager, mode);
        let mut mutation = state.scene_manager.begin_mutation().await;
        let active = scenes
            .iter()
            .find(|scene| scene.id == active_scene_id)
            .expect("the active scene is one of the test's");
        crate::test_rig::show_scene(&mut mutation, active);
        state
            .scene_manager
            .commit_mutation(mutation)
            .await
            .expect("test scenes should commit");
        state.render_loop.write().await.start();
        let output_demand = state.event_bus.hold_output_demand();
        Some(Self {
            state,
            runtime,
            scenes: scenes.into_iter().map(|scene| (scene.id, scene)).collect(),
            _output_demand: output_demand,
        })
    }

    async fn activate(&self, scene_id: SceneId) {
        let mut mutation = self.state.scene_manager.begin_mutation().await;
        crate::test_rig::show_scene(&mut mutation, &self.scenes[&scene_id]);
        self.state
            .scene_manager
            .commit_mutation(mutation)
            .await
            .expect("scene activation should commit");
    }

    /// Replace the live scene's definition.
    async fn update_scene(&mut self, scene: Scene) {
        let mut mutation = self.state.scene_manager.begin_mutation().await;
        crate::test_rig::write_scene(&mut mutation, &scene);
        self.scenes.insert(scene.id, scene);
        self.state
            .scene_manager
            .commit_mutation(mutation)
            .await
            .expect("scene update should commit");
    }

    /// Delay new LED samples without changing any already in flight.
    fn withhold_readback_polls(&mut self, polls: u32) {
        self.runtime
            .render
            .sparkleflinger
            .withhold_readback_polls_for_test(polls);
    }

    fn zone_runtime(&mut self) -> &mut ZoneRuntime {
        &mut self.runtime.render.render_zone_runtime
    }

    async fn render_frame_number(&self) -> u64 {
        self.state.render_loop.read().await.frame_number()
    }

    /// Render one frame and return the frame it published.
    async fn frame(&mut self) -> FrameData {
        // Every stepped frame renders: a budget-driven reuse decision would
        // skip the scene pass a case injected into.
        self.frame_with(SkipDecision::None).await
    }

    /// Run one frame under `skip_decision` and return the frame it
    /// published.
    async fn frame_with(&mut self, skip_decision: SkipDecision) -> FrameData {
        let timing = {
            let mut render_loop = self.state.render_loop.write().await;
            let _ = render_loop.tick();
            RenderLoopSnapshot::on_time(&render_loop, Instant::now())
        };
        let _ = execute_frame(&self.state, &mut self.runtime, timing, skip_decision).await;
        tokio::time::sleep(FRAME_PACING).await;
        self.state.event_bus.frame_lane().borrow().clone()
    }

    /// Compose passes the main compositor dispatched since the last call.
    fn take_compose_dispatches(&mut self) -> usize {
        self.runtime
            .render
            .sparkleflinger
            .take_compose_dispatches_for_test()
            .expect("a GPU pipeline counts its compose passes")
    }

    /// The color at the center of the frame the main compositor last
    /// composed, the scene canvas of a GPU pipeline.
    fn scene_output_center(&mut self) -> [u8; 3] {
        let sparkleflinger = &mut self.runtime.render.sparkleflinger;
        let Some(ProducerFrame::GpuTexture(output)) = sparkleflinger
            .immutable_current_output_frame()
            .expect("the composed output should snapshot")
        else {
            panic!("a GPU pipeline should hold a composed GPU output");
        };
        let pixels = sparkleflinger
            .read_texture_for_test(&output)
            .expect("a GPU pipeline should read its own texture");
        let center = (output.height / 2 * output.width + output.width / 2) as usize * 4;
        [pixels[center], pixels[center + 1], pixels[center + 2]]
    }

    async fn frame_where(
        &mut self,
        description: &str,
        predicate: impl Fn(&FrameData) -> bool,
    ) -> FrameData {
        let mut last = String::from("no frame published");
        for _ in 0..MAX_WAIT_FRAMES {
            let frame = self.frame().await;
            if predicate(&frame) {
                return frame;
            }
            last = frame_summary(&frame);
        }
        panic!("no frame within {MAX_WAIT_FRAMES} frames showed {description}; last: {last}");
    }
}

/// A render failure on a GPU multi-zone scene resumes from the retained
/// colors instead of going dark (Spec 86 §4.2, §8 criterion 6). A retained
/// zone set keeps no colors of its own, so the frame must hold the published
/// colors. Both resume paths run: a projected scene composition that fails
/// without a CPU replay reuses the last good scene inside the zone pass, and
/// a render error reuses the retained scene in the composer.
#[tokio::test]
async fn gpu_multi_zone_render_failures_resume_from_retained_colors() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Overlapping Zones");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    // The projection composes only for a frame something reads it on.
    let _scene_canvas = pipeline.state.preview_runtime.scene_canvas_receiver();
    let lit = |frame: &FrameData| {
        zone_leds(frame, "zone_red") == Some(vec![[255, 0, 0]])
            && zone_leds(frame, "zone_blue") == Some(vec![[0, 0, 255]])
    };
    pipeline.frame_where("both zones lit", lit).await;

    let failures: [(&str, InjectFailure); 2] = [
        (
            "projected scene composition",
            ZoneRuntime::fail_next_projected_scene_composition_for_test,
        ),
        ("scene render", ZoneRuntime::fail_next_scene_render_for_test),
    ];
    for (failure, inject) in failures {
        inject(pipeline.zone_runtime());
        let frame_number = pipeline.render_frame_number().await;
        let frame = pipeline.frame().await;
        assert!(
            !pipeline
                .zone_runtime()
                .injected_scene_failure_pending_for_test(),
            "the {failure} failure should have hit the rendered frame"
        );
        assert!(
            pipeline.render_frame_number().await > frame_number,
            "the {failure} failure frame should complete"
        );
        assert!(
            lit(&frame),
            "after a {failure} failure the LEDs should resume from the retained colors: {}",
            frame_summary(&frame)
        );
        for _ in 0..3 {
            let frame = pipeline.frame().await;
            assert!(
                lit(&frame),
                "frames after a {failure} failure should stay lit: {}",
                frame_summary(&frame)
            );
        }
    }
}

/// The scene canvas of a multi-zone scene is composed only for a frame
/// something reads it on (Spec 86 §5.1). With nothing subscribed the frame
/// dispatches no projection pass, and the LEDs are the same bytes whether a
/// preview watches or not. A `canvas` subscriber that arrives on a frame
/// that would reuse the last scene pass gets the scene's own picture as its
/// first frame, never black, because a retained frame that made no picture
/// is rendered again instead.
#[tokio::test]
async fn the_scene_canvas_is_composed_only_for_a_frame_that_reads_it() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Overlapping Zones");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_micros(16_667));
    let lit = |frame: &FrameData| {
        zone_leds(frame, "zone_red") == Some(vec![[255, 0, 0]])
            && zone_leds(frame, "zone_blue") == Some(vec![[0, 0, 255]])
    };
    pipeline.frame_where("both zones lit", lit).await;
    for _ in 0..3 {
        let _ = pipeline.frame().await;
    }

    // Nothing reads the scene canvas: no projection pass, and the zones'
    // unchanged frames cost none either.
    let _ = pipeline.take_compose_dispatches();
    let mut unwatched = Vec::new();
    for _ in 0..4 {
        let frame = pipeline.frame().await;
        assert_eq!(
            pipeline.take_compose_dispatches(),
            0,
            "an unwatched scene canvas should cost no compose pass"
        );
        unwatched.push(frame.zones);
    }

    // A preview arrives on a frame that would reuse the last scene pass.
    let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
    drop(canvas.borrow_and_update());
    let mut watched = vec![pipeline.frame_with(SkipDecision::ReuseCanvas).await.zones];
    for _ in 0..MAX_WAIT_FRAMES {
        if canvas
            .has_changed()
            .expect("the canvas lane should stay open")
        {
            break;
        }
        watched.push(pipeline.frame().await.zones);
    }
    let first = canvas.borrow_and_update().clone();
    assert_eq!((first.width, first.height), CANVAS, "the canvas frame size");
    // Where both zones' outputs overlap the scene canvas shows the later
    // zone, and nothing is drawn where no output sits.
    let pixel = |x: u32, y: u32| {
        let index = usize::try_from((y * CANVAS.0 + x) * 4).expect("pixel index fits usize");
        [
            first.rgba_bytes()[index],
            first.rgba_bytes()[index + 1],
            first.rgba_bytes()[index + 2],
        ]
    };
    assert_eq!(
        pixel(CANVAS.0 / 2, CANVAS.1 / 2),
        [0, 0, 255],
        "the first canvas frame should be the scene's picture"
    );
    assert_eq!(pixel(2, 2), [0, 0, 0], "no output sits in the corner");

    // At the canvas preview's own cadence, a frame projects the scene only
    // when its preview is due: one pass per output over the one-texel black
    // ground the scene starts from, stretched to the canvas.
    let mut due_frames = 0;
    for _ in 0..12 {
        let _ = pipeline.take_compose_dispatches();
        watched.push(pipeline.frame().await.zones);
        let passes = pipeline.take_compose_dispatches();
        assert!(
            passes == 0 || passes == 3,
            "a frame projects both outputs over the ground or nothing, not {passes}"
        );
        due_frames += usize::from(passes == 3);
    }
    assert_eq!(
        due_frames, 3,
        "a 15 fps preview is due every fourth frame of a 60 fps loop"
    );
    drop(canvas);

    // A scene canvas receiver reads every frame.
    let _scene_canvas = pipeline.state.preview_runtime.scene_canvas_receiver();
    for _ in 0..4 {
        let _ = pipeline.take_compose_dispatches();
        watched.push(pipeline.frame().await.zones);
        assert_eq!(
            pipeline.take_compose_dispatches(),
            3,
            "a scene canvas read every frame projects both outputs every frame"
        );
    }
    for zones in unwatched.iter().chain(&watched) {
        assert_eq!(
            zones, &unwatched[0],
            "the LEDs should be the same bytes with and without a preview"
        );
    }
}

/// A pipeline on a stepped 60 fps clock showing two overlapping zones, blue
/// at the canvas center, whose preview readbacks land exactly `late_frames`
/// frames after the one that composed them, on a GPU of any speed. A frame
/// resolves a readback twice.
async fn late_preview_pipeline(late_frames: u32) -> Option<SteppedPipeline> {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Overlapping Zones");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let mut pipeline = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await?;
    pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_micros(16_667));
    pipeline
        .runtime
        .render
        .sparkleflinger
        .withhold_preview_map_polls_for_test(late_frames * 2);
    Some(pipeline)
}

fn preview_demand(fps: u32, width: u32, height: u32) -> PreviewStreamDemand {
    PreviewStreamDemand {
        fps,
        width,
        height,
        ..PreviewStreamDemand::default()
    }
}

#[tokio::test]
async fn preview_cadence_follows_the_deadlines_of_back_to_back_frames() {
    let solid = builtin_effect_id(&builtin_registry(), "solid_color");
    let mut scene = make_scene("Scheduled previews");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid, [255, 0, 0], [0, 0, 255]);
    let mut pipeline = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    .expect("CPU pipeline");
    let mut full = pipeline.state.preview_runtime.canvas_receiver();
    let mut half = pipeline.state.preview_runtime.scene_canvas_receiver();
    full.update_demand(preview_demand(60, 0, 0));
    half.update_demand(preview_demand(30, 0, 0));

    // Dispatch without sleeping, as when the loop catches up after a late wake.
    let start = Instant::now();
    for frame in 0..12 {
        let deadline = start + Duration::from_nanos(frame * 1_000_000_000 / 60);
        let timing = {
            let mut render_loop = pipeline.state.render_loop.write().await;
            assert!(render_loop.tick());
            RenderLoopSnapshot::on_time(&render_loop, deadline)
        };
        drop(full.borrow_and_update());
        drop(half.borrow_and_update());
        let _ = execute_frame(
            &pipeline.state,
            &mut pipeline.runtime,
            timing,
            SkipDecision::None,
        )
        .await;
        assert!(full.has_changed().expect("canvas"), "60 fps frame {frame}");
        assert_eq!(
            half.has_changed().expect("scene canvas"),
            frame % 2 == 0,
            "30 fps frame {frame}"
        );
    }
}

/// Step until `lane` publishes, so a case starts from a running cadence.
async fn first_preview(pipeline: &mut SteppedPipeline, lane: &mut PreviewFrameReceiver) {
    for _ in 0..MAX_WAIT_FRAMES {
        let _ = pipeline.frame().await;
        if lane.has_changed().expect("the preview lane stays open") {
            drop(lane.borrow_and_update());
            return;
        }
    }
    panic!("the preview never published");
}

/// Step until a frame composes the scene for a preview whose readback is
/// still in flight when the frame ends.
async fn frame_with_preview_in_flight(pipeline: &mut SteppedPipeline) {
    for _ in 0..MAX_WAIT_FRAMES {
        let _ = pipeline.take_compose_dispatches();
        let _ = pipeline.frame().await;
        if pipeline.take_compose_dispatches() > 0 {
            assert!(
                pipeline
                    .runtime
                    .render
                    .sparkleflinger
                    .scene_previews_in_flight()
                    .canvas,
                "the composed preview should still be read back"
            );
            return;
        }
    }
    panic!("no frame composed the scene for its preview");
}

/// The canvas center a preview shows, black for an empty frame.
fn preview_center(frame: &CanvasFrame) -> [u8; 3] {
    let index = usize::try_from((frame.height / 2 * frame.width + frame.width / 2) * 4)
        .expect("pixel index fits usize");
    frame
        .rgba_bytes()
        .get(index..index + 3)
        .map_or([0, 0, 0], |rgb| [rgb[0], rgb[1], rgb[2]])
}

/// A GPU that finishes a preview readback one or more frames late delays
/// that picture and nothing else: the scene is still composed on every
/// fourth frame of a 60 fps loop for a 15 fps preview, and each picture
/// composed is one published.
#[tokio::test]
async fn a_late_preview_readback_keeps_the_preview_cadence() {
    for late_frames in 1..=3 {
        let Some(mut pipeline) = late_preview_pipeline(late_frames).await else {
            return;
        };
        let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
        drop(canvas.borrow_and_update());
        first_preview(&mut pipeline, &mut canvas).await;

        let mut composed = String::new();
        let mut published = String::new();
        for _ in 0..24 {
            let _ = pipeline.take_compose_dispatches();
            let _ = pipeline.frame().await;
            composed.push(if pipeline.take_compose_dispatches() > 0 {
                '#'
            } else {
                '.'
            });
            let landed = canvas.has_changed().expect("the canvas lane stays open");
            published.push(if landed { '#' } else { '.' });
            drop(canvas.borrow_and_update());
        }
        for (what, frames) in [("composed", &composed), ("published", &published)] {
            let at: Vec<usize> = frames.match_indices('#').map(|(frame, _)| frame).collect();
            assert!(
                at.len() == 6 && at.windows(2).all(|pair| pair[1] - pair[0] == 4),
                "a preview read back {late_frames} frames late should be {what} on every \
                 fourth frame: composed {composed}, published {published}"
            );
        }
    }
}

/// The `canvas` and scene canvas previews share one readback. While a scene
/// canvas receiver keeps one in flight on every frame, the `canvas` preview
/// still publishes only the pictures made for it, at its own rate, whether
/// both ask for one size or the scene canvas asks for a smaller one that
/// would drop the readback the `canvas` preview waits for.
#[tokio::test]
async fn late_readbacks_shared_with_the_scene_canvas_keep_each_preview_at_its_rate() {
    for (canvas_fps, scene_size) in [(15, (0, 0)), (15, (160, 100)), (30, (160, 100))] {
        let Some(mut pipeline) = late_preview_pipeline(1).await else {
            return;
        };
        let mut scene_canvas = pipeline.state.preview_runtime.scene_canvas_receiver();
        scene_canvas.update_demand(preview_demand(60, scene_size.0, scene_size.1));
        let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
        canvas.update_demand(preview_demand(canvas_fps, 0, 0));
        drop(canvas.borrow_and_update());
        first_preview(&mut pipeline, &mut canvas).await;
        // The first readback finds the queue empty. Later ones wait behind
        // the scene canvas's, by the same number of frames each time.
        for _ in 0..8 {
            let _ = pipeline.frame().await;
        }
        drop(canvas.borrow_and_update());
        drop(scene_canvas.borrow_and_update());

        let mut published = String::new();
        let mut scene_frames = 0;
        for _ in 0..24 {
            let _ = pipeline.frame().await;
            let landed = canvas.has_changed().expect("the canvas lane stays open");
            published.push(if landed { '#' } else { '.' });
            drop(canvas.borrow_and_update());
            scene_frames += u32::from(
                scene_canvas
                    .has_changed()
                    .expect("the scene canvas lane stays open"),
            );
            drop(scene_canvas.borrow_and_update());
        }
        let at: Vec<usize> = published
            .match_indices('#')
            .map(|(frame, _)| frame)
            .collect();
        let stride = usize::try_from(60 / canvas_fps).expect("a stride fits usize");
        assert!(
            at.len() == 24 / stride && at.windows(2).all(|pair| pair[1] - pair[0] == stride),
            "a {canvas_fps} fps canvas preview beside a {scene_size:?} scene canvas: {published}"
        );
        assert_eq!(
            scene_frames, 12,
            "one readback at a time, each a frame late, brings the {scene_size:?} scene canvas \
             a picture every other frame beside a {canvas_fps} fps canvas: {published}"
        );
    }
}

/// A preview readback the GPU drops is not waited for: the preview is due
/// again on the next frame rather than a whole cadence later.
#[tokio::test]
async fn a_lost_preview_readback_makes_the_preview_due_again() {
    let Some(mut pipeline) = late_preview_pipeline(2).await else {
        return;
    };
    let _canvas = pipeline.state.preview_runtime.canvas_receiver();
    frame_with_preview_in_flight(&mut pipeline).await;
    pipeline
        .runtime
        .render
        .sparkleflinger
        .discard_scene_preview();

    let mut composed = String::new();
    for _ in 0..3 {
        let _ = pipeline.frame().await;
        composed.push(if pipeline.take_compose_dispatches() > 0 {
            '#'
        } else {
            '.'
        });
    }
    assert_eq!(
        composed, ".#.",
        "the frame that finds its preview gone makes the next one due"
    );
}

/// A picture still being read back when its scene goes dark never reaches
/// the preview. The next frame shows black instead, a picture a viewer can
/// draw rather than an empty frame it skips, at any preview size, and even
/// when the loop goes on rendering for an audio reader and so never enters
/// idle on a frame of its own.
#[tokio::test]
async fn a_scene_that_goes_dark_leaves_no_late_picture_on_its_preview() {
    for (audio_reader, size) in [(false, 0), (false, 160), (true, 0), (true, 160)] {
        let case = format!("audio reader: {audio_reader}, preview width: {size}");
        let Some(mut pipeline) = late_preview_pipeline(1).await else {
            return;
        };
        let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
        canvas.update_demand(preview_demand(15, size, size));
        drop(canvas.borrow_and_update());
        first_preview(&mut pipeline, &mut canvas).await;
        let audio = audio_reader.then(|| {
            pipeline.runtime.frame_loop.input_demands.register(
                InputPublicationConsumer::PassiveStream,
                InputPublicationDemand::default().with_source(SourceKind::Audio, 60),
            )
        });
        frame_with_preview_in_flight(&mut pipeline).await;
        drop(canvas.borrow_and_update());

        let mut dark = pipeline
            .scenes
            .values()
            .next()
            .expect("the pipeline shows one scene")
            .clone();
        for zone in &mut dark.zones {
            zone.enabled = false;
        }
        pipeline.update_scene(dark).await;
        let shows_black = |canvas: &mut PreviewFrameReceiver| {
            let frame = canvas.borrow_and_update();
            assert!(frame.width > 0, "the dark preview is a picture ({case})");
            assert_eq!(preview_center(&frame), [0, 0, 0], "{case}");
        };
        for _ in 0..3 {
            let _ = pipeline.frame().await;
            shows_black(&mut canvas);
        }
        drop(audio);
        for _ in 0..6 {
            let _ = pipeline.frame().await;
            shows_black(&mut canvas);
        }
    }
}

/// A fade to a scene that renders nothing shows on the preview while it
/// runs, however late its readbacks land, and ends on black.
#[tokio::test]
async fn late_previews_show_a_fade_to_a_dark_scene() {
    for late_frames in 1..=3 {
        let Some(mut pipeline) = late_preview_pipeline(late_frames).await else {
            return;
        };
        let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
        drop(canvas.borrow_and_update());
        first_preview(&mut pipeline, &mut canvas).await;

        let mut dark = pipeline
            .scenes
            .values()
            .next()
            .expect("the pipeline shows one scene")
            .clone();
        dark.id = SceneId::new();
        dark.transition.duration_ms = 500;
        for zone in &mut dark.zones {
            zone.enabled = false;
        }
        let dark_id = dark.id;
        pipeline.scenes.insert(dark_id, dark);
        pipeline.activate(dark_id).await;

        let mut blues = Vec::new();
        for _ in 0..48 {
            let _ = pipeline.frame().await;
            if canvas.has_changed().expect("the canvas lane stays open") {
                blues.push(preview_center(&canvas.borrow_and_update())[2]);
            }
        }
        let partway = blues.iter().filter(|blue| (1..255).contains(*blue)).count();
        assert!(
            partway >= 4,
            "a preview read back {late_frames} frames late should show the fade: {blues:?}"
        );
        assert!(
            blues.windows(2).all(|pair| pair[0] >= pair[1]),
            "the fade never goes back: {blues:?}"
        );
        assert_eq!(blues.last(), Some(&0), "the fade ends on black: {blues:?}");
    }
}

/// A picture still being read back when output sleeps is not shown after
/// it: the held color stays until the scene that wakes is composed.
#[tokio::test]
async fn a_sleep_drops_the_preview_in_flight() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let Some(mut pipeline) = late_preview_pipeline(1).await else {
        return;
    };
    let mut canvas = pipeline.state.preview_runtime.canvas_receiver();
    drop(canvas.borrow_and_update());
    first_preview(&mut pipeline, &mut canvas).await;
    frame_with_preview_in_flight(&mut pipeline).await;

    pipeline.state.power_state = watch::channel(OutputPowerState {
        session_sleeping: true,
        off_output_behavior: OffOutputBehavior::Static,
        off_output_color: [40, 40, 40],
        ..OutputPowerState::default()
    })
    .1;
    let _ = pipeline.frame().await;
    assert_eq!(preview_center(&canvas.borrow_and_update()), [40, 40, 40]);

    let mut woken = pipeline
        .scenes
        .values()
        .next()
        .expect("the pipeline shows one scene")
        .clone();
    let green = overlapping_zones(solid_id, [255, 0, 0], [0, 255, 0]);
    for (zone, mut replacement) in woken.zones.iter_mut().zip(green) {
        replacement.id = zone.id;
        *zone = replacement;
    }
    pipeline.update_scene(woken).await;
    pipeline.state.power_state = watch::channel(OutputPowerState::default()).1;
    let mut shown = Vec::new();
    for _ in 0..12 {
        let _ = pipeline.frame().await;
        let center = preview_center(&canvas.borrow_and_update());
        if shown.last() != Some(&center) {
            shown.push(center);
        }
    }
    assert_eq!(
        shown,
        [[40, 40, 40], [0, 255, 0]],
        "the preview should go from the held color to the woken scene"
    );
}

/// A scoped zone's preview subscribed below the render rate keeps its GPU
/// preview lane on the frames it is not due, and goes on publishing. The
/// zone's picture exists only on due frames, so a lane kept by the frame's
/// preview list alone was dropped between them, cancelling the readback in
/// flight and the latched preview.
#[tokio::test]
async fn a_scoped_zone_preview_below_the_render_rate_keeps_its_lane_and_publishes() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut keys = point_zone("keys");
    keys.position = NormalizedPosition::new(0.3, 0.5);
    let mut case = point_zone("case");
    case.position = NormalizedPosition::new(0.7, 0.5);
    let mut desk = solid_zone("Desk", solid_id, [255, 0, 0], vec![keys, case]);
    let mut overlay = super::gpu_zone_acceptance::color_fill_layer(Rgba::new(0, 255, 0, 255));
    overlay.scope = Some(LayerScope {
        outputs: vec!["keys".to_owned()],
    });
    desk.layers.push(overlay);
    let lights = desk.layers[0].id;
    let desk_id = desk.id;
    let mut scene = make_scene("Scoped Desk");
    scene.transition.duration_ms = 0;
    scene.zones = vec![desk];
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the keys and the case lit", |frame| {
            zone_led(frame, "keys") == Some([0, 255, 0])
                && zone_led(frame, "case") == Some([255, 0, 0])
        })
        .await;

    let mut previews = pipeline
        .state
        .preview_runtime
        .selected_zone_preview_receiver(
            ZonePreviewSelection::from_zone_ids([desk_id]),
            PreviewStreamDemand {
                // Slower than any runner's frames, so most are not due.
                fps: 1,
                format: PreviewPixelFormat::Rgba,
                width: 0,
                height: 0,
            },
        );
    drop(previews.borrow_and_update());
    let mut lane_made = false;
    let mut not_due = 0;
    let mut published = 0;
    let mut last_published = None;
    for frame in 0..2_000_u32 {
        // A new picture every frame, so every due frame has one to publish.
        let [shade, ..] = (frame * 5).to_le_bytes();
        pipeline.zone_runtime().inject_effect_layer_frame_for_test(
            lights,
            ProducerFrame::Canvas(filled_canvas([shade, 0, 0])),
        );
        let _ = pipeline.frame().await;
        // What the frame's preview cadence asked the scene pass for.
        let due = pipeline.zone_runtime().pictured_zones.is_some();
        let latest = previews
            .borrow_and_update()
            .iter()
            .find(|preview| preview.zone_id == desk_id)
            .map(|preview| preview.frame.frame_number);
        if latest.is_some() && latest != last_published {
            last_published = latest;
            published += 1;
        }
        let lanes = pipeline
            .runtime
            .render
            .sparkleflinger
            .zone_preview_lane_count_for_test();
        lane_made |= lanes == Some(1);
        if lane_made {
            assert_eq!(
                lanes,
                Some(1),
                "frame {frame}: the zone's lane should survive a frame its preview is not due"
            );
            not_due += u32::from(!due);
        }
        // A busy GPU can answer a readback after the next due frame, so the
        // previews are counted as they come, not expected on a given frame.
        if published >= 2 && not_due >= 4 {
            return;
        }
    }
    panic!("the preview published {published} times over {not_due} frames it was not due");
}

/// A transition out of a multi-zone scene into one whose render fails with
/// no retained frame fades the LEDs to the black frame it publishes: the
/// colors fall monotonically from the outgoing scene's, pass through the
/// middle, and reach black without a step at the end.
#[tokio::test]
async fn leds_fade_to_the_black_frame_of_a_failed_render() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut lit_scene = make_scene("Lit");
    lit_scene.transition.duration_ms = 0;
    lit_scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    lit_scene.unassigned_behavior = UnassignedBehavior::Off;
    let mut failing = make_scene("Failing");
    // Long enough that one late frame on a slow runner is a small part of
    // the fade: the step check below needs a frame over a second long to
    // trip on a fade that is otherwise smooth.
    failing.transition.duration_ms = 3000;
    failing.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    failing.unassigned_behavior = UnassignedBehavior::Off;
    let failing_zone = failing.zones[0].clone();
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![lit_scene.clone(), failing.clone()],
        lit_scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    // The layout the black frame's LEDs are sampled through holds both
    // outputs, as a rig's spatial layout does.
    let rig_layout = zone_layout(vec![point_zone("zone_red"), point_zone("zone_blue")]);
    pipeline
        .state
        .spatial_engine
        .replace(SpatialEngine::new(rig_layout.clone()));
    pipeline
        .runtime
        .scene
        .render_state
        .replace_spatial_engine(SpatialEngine::new(rig_layout));
    pipeline
        .frame_where("both zones lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
                && zone_led(frame, "zone_blue") == Some([0, 0, 255])
        })
        .await;

    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(Some(ZoneEffectError {
            effect_id: solid_id.to_string(),
            effect_name: "Solid Color".into(),
            zone_id: failing_zone.id,
            zone_name: failing_zone.name.clone(),
            error: "renderer lost its device".into(),
        }));
    pipeline.activate(failing.id).await;
    // Both series open on the lit color the zones held before the fade, so
    // the step check below covers the first faded frame however late a slow
    // runner delivers it.
    let mut reds = vec![255];
    let mut blues = vec![255];
    for _ in 0..600 {
        let frame = pipeline.frame().await;
        reds.push(zone_led(&frame, "zone_red").map_or(0, |color| color[0]));
        blues.push(zone_led(&frame, "zone_blue").map_or(0, |color| color[2]));
        if reds.len() > 8 && reds.iter().rev().take(8).all(|red| *red == 0) {
            break;
        }
    }
    for (name, fade) in [("zone_red", &reds), ("zone_blue", &blues)] {
        assert!(
            fade.windows(2).all(|pair| pair[1] <= pair[0]),
            "{name} should fade monotonically: {fade:?}"
        );
        assert_eq!(fade.last(), Some(&0), "{name} should end black: {fade:?}");
        assert!(
            fade.iter()
                .filter(|value| (32..=223).contains(*value))
                .count()
                >= 2,
            "{name} should pass through the middle of the fade: {fade:?}"
        );
        let largest_step = fade
            .windows(2)
            .map(|pair| pair[0] - pair[1])
            .max()
            .unwrap_or(0);
        assert!(
            largest_step <= 96,
            "{name} should fade without a step, not one of {largest_step}: {fade:?}"
        );
    }
}

/// A frame that skips its scene pass under load reuses the last pass's
/// LEDs whether or not a preview watches it. A preview that needs a picture
/// the reused pass never composed gets one composed from that pass's class
/// textures, not a fresh render of the scene, so the LEDs stay the reused
/// ones.
#[tokio::test]
async fn a_skipped_pass_keeps_its_leds_with_a_preview_and_shows_the_retained_scene() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Overlapping Zones");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let blue_lights = scene.zones[1].layers[0].id;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    let lit = |frame: &FrameData| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    };
    pipeline.frame_where("both zones lit", lit).await;

    // A shade the blue zone's effect never draws on its own.
    let shade = [20, 200, 90];
    let mut reused_leds = Vec::new();
    for watched in [false, true] {
        // Render the shade until the LEDs show it: a GPU sample can land a
        // frame late, and a skipped pass keeps the published colors.
        let mut shown = false;
        for _ in 0..MAX_WAIT_FRAMES {
            pipeline.zone_runtime().inject_effect_layer_frame_for_test(
                blue_lights,
                ProducerFrame::Canvas(filled_canvas(shade)),
            );
            if zone_led(&pipeline.frame().await, "zone_blue") == Some(shade) {
                shown = true;
                break;
            }
        }
        assert!(shown, "watched {watched}: the shade should reach the LEDs");
        pipeline.zone_runtime().inject_effect_layer_frame_for_test(
            blue_lights,
            ProducerFrame::Canvas(filled_canvas(shade)),
        );
        let _ = pipeline.frame().await;
        // Nothing reads the scene canvas on the pass that rendered the
        // shade, so the retained pass holds no picture of it.
        let scene_canvas = watched.then(|| pipeline.state.preview_runtime.scene_canvas_receiver());
        let mut reused = Vec::new();
        for _ in 0..4 {
            reused.push(pipeline.frame_with(SkipDecision::ReuseCanvas).await.zones);
        }
        assert_eq!(
            reused.last().and_then(|zones| zones
                .iter()
                .find(|zone| zone.zone_id == "zone_blue")
                .and_then(|zone| zone.colors.first().copied())),
            Some(shade),
            "watched {watched}: skipped passes should keep the shade the last pass rendered"
        );
        if watched {
            assert_eq!(
                pipeline.scene_output_center(),
                shade,
                "a skipped pass's preview should show the retained scene"
            );
        }
        reused_leds.push(reused.pop());
        drop(scene_canvas);
        pipeline.frame_where("both zones lit again", lit).await;
    }
    assert_eq!(
        reused_leds[0], reused_leds[1],
        "skipped passes should publish the same LEDs with and without a preview"
    );
}

/// A live edit of the incoming scene mid-fade reconciles its zones, which
/// drops every zone's held frame, and while the edited layers load the
/// zone set samples nothing and holds every output at its published
/// colors. The fade keeps going toward the incoming colors it already
/// sampled instead of blending toward those held colors, which would pull
/// the LEDs back toward the outgoing scene.
#[tokio::test]
async fn a_fade_keeps_going_while_an_edited_incoming_scene_loads() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut outgoing = make_scene("Outgoing");
    outgoing.transition.duration_ms = 0;
    outgoing.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    outgoing.unassigned_behavior = UnassignedBehavior::Off;
    let mut incoming = make_scene("Incoming");
    incoming.transition.duration_ms = 1500;
    incoming.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    incoming.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![outgoing.clone(), incoming.clone()],
        outgoing.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the outgoing scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;

    pipeline.activate(incoming.id).await;
    let mut fade = Vec::new();
    for _ in 0..6 {
        fade.push(zone_led(&pipeline.frame().await, "zone_red"));
    }
    // The same scene with new layers, which load for a few frames.
    let mut edited = incoming.clone();
    for zone in &mut edited.zones {
        for layer in &mut zone.layers {
            layer.id = SceneLayerId::new();
            pipeline
                .zone_runtime()
                .pend_effect_layer_renders_for_test(layer.id, 10);
        }
    }
    pipeline.update_scene(edited).await;
    for _ in 0..90 {
        let led = zone_led(&pipeline.frame().await, "zone_red");
        fade.push(led);
        if fade.len() > 12
            && fade
                .iter()
                .rev()
                .take(6)
                .all(|led| *led == Some([0, 255, 0]))
        {
            break;
        }
    }
    let fade = fade
        .into_iter()
        .map(|led| led.expect("zone_red should stay lit through the fade"))
        .collect::<Vec<_>>();
    assert!(
        fade.windows(2)
            .all(|pair| pair[1][0] <= pair[0][0] && pair[1][1] >= pair[0][1]),
        "zone_red should fade from red to green without turning back: {fade:?}"
    );
    assert_eq!(fade.last(), Some(&[0, 255, 0]), "{fade:?}");
}

/// A transition that interrupts another fades toward its own scene from
/// its first frame. A frame whose LED sample is still in flight blends
/// toward the incoming colors sampled last, and those belong to the
/// interrupted transition until the new one samples its own.
#[tokio::test]
async fn an_interrupting_fade_never_heads_for_the_scene_it_interrupted() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let scene = |name: &str, red: [u8; 3], blue: [u8; 3]| {
        let mut scene = make_scene(name);
        scene.transition.duration_ms = 2000;
        scene.zones = overlapping_zones(solid_id, red, blue);
        scene.unassigned_behavior = UnassignedBehavior::Off;
        scene
    };
    let mut first = scene("First", [255, 0, 0], [0, 0, 255]);
    first.transition.duration_ms = 0;
    let interrupted = scene("Interrupted", [0, 255, 0], [255, 255, 0]);
    let interrupting = scene("Interrupting", [0, 0, 255], [255, 0, 255]);
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![first.clone(), interrupted.clone(), interrupting.clone()],
        first.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the first scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;

    // Partway from red toward the interrupted scene's green.
    // Stepped until the fade is well under way, however many frames a
    // runner takes to get there, and no further.
    pipeline.activate(interrupted.id).await;
    let mut start = [0, 0, 0];
    for _ in 0..600 {
        start = zone_led(&pipeline.frame().await, "zone_red").unwrap_or_default();
        if start[1] >= 48 {
            break;
        }
    }
    // The blend runs in Oklab, so a color between red and green can carry a
    // rounding trace of blue; the held check below compares against it.
    assert!(
        (1..255).contains(&start[1]) && start[2] <= 4,
        "the first fade should be partway: {start:?}"
    );

    // The next scene interrupts while every LED sample is in flight.
    pipeline.withhold_readback_polls(3);
    pipeline.activate(interrupting.id).await;
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(zone_led(&pipeline.frame().await, "zone_red"));
    }
    pipeline.withhold_readback_polls(0);
    // Each frame holds the colors the interrupted fade left, or has set
    // off toward the interrupting scene's blue. A blend toward the
    // interrupted scene's green leaves blue at nothing.
    assert!(
        held.iter()
            .all(|led| led.is_some_and(|led| led == start || led[2] > start[2])),
        "zone_red should not head for the interrupted scene from {start:?}: {held:?}"
    );
    pipeline
        .frame_where("the interrupting scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([0, 0, 255])
        })
        .await;
}

/// Why the first frames of a fade have no colors of the incoming scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unsampled {
    /// Every page is still loading and has nothing to draw, as an HTML
    /// effect's is on the first frames of a scene switch.
    Loading,
    /// The same, and every other frame skips its scene pass.
    LoadingWithSkippedPasses,
    /// Every layer draws something else while it loads.
    StandIn,
    /// The layers rendered, and the GPU has not finished their samples.
    InFlight,
}

/// Frames a fade is kept without colors. A slow runner's frames have to fit
/// the time a fade waits for them.
const UNSAMPLED_FRAMES: usize = 3;

/// Keep every layer of `zones` without a frame, or let it render.
fn set_loading(pipeline: &mut SteppedPipeline, zones: &[Zone], loading: bool) {
    for layer in zones.iter().flat_map(|zone| &zone.layers) {
        pipeline
            .zone_runtime()
            .pend_effect_layer_renders_for_test(layer.id, if loading { u32::MAX } else { 0 });
    }
}

/// Keep every layer of `zones` on a picture that is not its content, or let
/// it render.
fn set_standing_in(pipeline: &mut SteppedPipeline, zones: &[Zone], standing_in: bool) {
    for layer in zones.iter().flat_map(|zone| &zone.layers) {
        pipeline
            .zone_runtime()
            .show_stand_in_for_test(layer.id, standing_in);
    }
}

/// The green of a fade from blue that has run since `since`. A fade's
/// progress is summed from its frames, so it never passes this, however a
/// runner paces them.
fn furthest_green(transition: &TransitionSpec, since: Instant) -> u8 {
    let elapsed = since.elapsed().as_secs_f32() * 1000.0
        / f32::from(u16::try_from(transition.duration_ms).expect("a short fade"));
    let scene = hypercolor_types::scene::SceneId::new();
    hypercolor_core::device::SceneFade {
        transition: hypercolor_core::scene::TransitionIdentity {
            epoch: 0,
            from_scene: scene,
            to_scene: scene,
        },
        progress: transition.easing.apply(elapsed.min(1.0)),
        color_interpolation: transition.color_interpolation.clone(),
        scope: hypercolor_core::scene::TransitionScope::WholeRig,
    }
    .blend(BLUE, GREEN)[1]
        .saturating_add(2)
}

/// Two scenes on four one-LED devices. The outgoing one is blue on
/// `leaving`, `shared`, and `renamed`, which it calls something else. The
/// incoming one is green on `shared`, `renamed`, and `joining`. Each scene
/// renders from one zone, or from a zone per output.
struct FadeRig {
    pipeline: SteppedPipeline,
    backend: Arc<RecordingBackend>,
    devices: HashMap<String, DeviceId>,
    incoming: Scene,
    /// The writes the rig had taken when the incoming scene was activated.
    writes_before: usize,
}

impl FadeRig {
    /// `None` when a GPU pipeline cannot start and GPU tests are optional.
    async fn start(
        mode: RenderAccelerationMode,
        zones: (usize, usize),
        edit: impl FnOnce(&mut Scene),
    ) -> Option<Self> {
        let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
        let scene = |name: &str, zone_count: usize, color, outputs: Vec<Output>| {
            let mut scene = make_scene(name);
            scene.unassigned_behavior = UnassignedBehavior::Off;
            scene.zones = if zone_count == 1 {
                vec![solid_zone(name, solid_id, color, outputs)]
            } else {
                outputs
                    .into_iter()
                    .map(|output| solid_zone(&output.id.clone(), solid_id, color, vec![output]))
                    .collect()
            };
            scene
        };
        let mut renamed = led_output("renamed", 1);
        renamed.id = "auto-renamed".into();
        let mut outgoing = scene(
            "Outgoing",
            zones.0,
            BLUE,
            vec![led_output("leaving", 1), led_output("shared", 1), renamed],
        );
        outgoing.transition.duration_ms = 0;
        let mut incoming = scene(
            "Incoming",
            zones.1,
            GREEN,
            ["shared", "renamed", "joining"]
                .map(|id| led_output(id, 1))
                .to_vec(),
        );
        incoming.transition.duration_ms = 1600;
        edit(&mut incoming);
        let (backend, devices, backend_manager) = recorded_rig(&[
            ("leaving", 1),
            ("shared", 1),
            ("renamed", 1),
            ("joining", 1),
        ]);
        let pipeline = SteppedPipeline::start(
            mode,
            vec![outgoing.clone(), incoming.clone()],
            outgoing.id,
            backend_manager,
        )
        .await?;
        let mut rig = Self {
            pipeline,
            backend,
            devices,
            incoming,
            writes_before: 0,
        };
        rig.step_until("the outgoing scene lit", |rig| {
            ["leaving", "shared", "renamed"].map(|device| rig.shows(device)) == [BLUE; 3]
        })
        .await;
        rig.writes_before = rig.backend.write_count();
        Some(rig)
    }

    /// Author another scene, red on `shared` alone.
    fn add_scene(&mut self, name: &str, duration_ms: u64) -> Scene {
        let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
        let mut scene = make_scene(name);
        scene.unassigned_behavior = UnassignedBehavior::Off;
        scene.transition.duration_ms = duration_ms;
        scene.zones = vec![
            solid_zone(name, solid_id, RED, vec![led_output("shared", 1)]),
            solid_zone("Elsewhere", solid_id, RED, vec![led_output("elsewhere", 1)]),
        ];
        self.pipeline.scenes.insert(scene.id, scene.clone());
        scene
    }

    /// Activate the incoming scene with `loading` of its zones held back.
    async fn activate(&mut self, loading: &[Zone]) {
        set_loading(&mut self.pipeline, loading, true);
        self.pipeline.activate(self.incoming.id).await;
    }

    /// The color `device` was sent last, black if none.
    fn shows(&self, device: &str) -> [u8; 3] {
        self.backend
            .last_write_to_within(self.devices[device], usize::MAX)
            .map_or(BLACK, |colors| colors[0])
    }

    /// Every color `device` was sent since the incoming scene was activated.
    fn sent(&self, device: &str) -> Vec<[u8; 3]> {
        self.backend
            .writes_to_since(self.devices[device], self.writes_before)
            .into_iter()
            .map(|colors| colors[0])
            .collect()
    }

    async fn step_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Vec<FrameData> {
        let mut frames = Vec::new();
        while frames.len() < 600 {
            frames.push(self.pipeline.frame().await);
            if done(self) {
                return frames;
            }
        }
        panic!(
            "no frame showed {what}; since the switch: {:?}",
            self.devices
                .keys()
                .map(|device| (device, self.sent(device)))
                .collect::<Vec<_>>()
        );
    }

    async fn settle(&mut self) -> Vec<FrameData> {
        self.step_until("the incoming scene settled", |rig| {
            rig.shows("leaving") == BLACK
                && ["shared", "renamed", "joining"].map(|device| rig.shows(device)) == [GREEN; 3]
        })
        .await
    }

    /// What every device was sent has to look like for a whole fade: the
    /// leaving LED falls, the joining one rises, and no shared one goes dark
    /// on the way, whatever its outputs are called.
    fn assert_faded(&self, case: &str) {
        let monotonic = |series: &[[u8; 3]], channel: usize| {
            series.iter().any(|led| (1..255).contains(&led[channel]))
        };
        let leaving = self.sent("leaving");
        assert!(
            leaving.windows(2).all(|pair| pair[1][2] <= pair[0][2]) && monotonic(&leaving, 2),
            "{case}: leaving should fade out: {leaving:?}"
        );
        let joining = self.sent("joining");
        assert!(
            joining.windows(2).all(|pair| pair[1][1] >= pair[0][1]) && monotonic(&joining, 1),
            "{case}: joining should fade in: {joining:?}"
        );
        for device in ["shared", "renamed"] {
            let sent = self.sent(device);
            assert!(
                sent.windows(2)
                    .all(|pair| pair[1][2] <= pair[0][2] && pair[1][1] >= pair[0][1])
                    && sent.iter().all(|led| led[1].max(led[2]) >= 96),
                "{case}: {device} should cross from blue to green: {sent:?}"
            );
        }
    }
}

/// A fade waits for the incoming scene's colors and then runs its whole
/// length, on both backends and between scenes of one zone or several. Until
/// the colors land every LED shows the outgoing scene exactly, and when they
/// do nothing jumps: no frame is further along than the time since.
#[tokio::test]
async fn a_fade_holds_until_the_incoming_scene_has_colors() {
    use RenderAccelerationMode::{Cpu, Gpu};
    for (mode, zones, unsampled) in [
        (Gpu, (3, 3), Unsampled::Loading),
        (Gpu, (3, 3), Unsampled::LoadingWithSkippedPasses),
        (Gpu, (3, 3), Unsampled::StandIn),
        (Gpu, (3, 3), Unsampled::InFlight),
        (Gpu, (3, 1), Unsampled::Loading),
        (Gpu, (1, 1), Unsampled::Loading),
        (Gpu, (1, 1), Unsampled::StandIn),
        (Cpu, (3, 3), Unsampled::Loading),
        (Cpu, (3, 3), Unsampled::LoadingWithSkippedPasses),
        (Cpu, (3, 3), Unsampled::StandIn),
        (Cpu, (1, 1), Unsampled::Loading),
    ] {
        let case = format!("{mode:?}, {zones:?} zones, {unsampled:?}");
        let Some(mut rig) = FadeRig::start(mode, zones, |_| {}).await else {
            return;
        };
        let incoming = rig.incoming.clone();
        let mut waited_since = Instant::now();
        if unsampled == Unsampled::InFlight {
            rig.pipeline.withhold_readback_polls(4);
            rig.activate(&[]).await;
            rig.pipeline.frame().await;
            rig.pipeline.withhold_readback_polls(0);
        } else {
            if unsampled == Unsampled::StandIn {
                set_standing_in(&mut rig.pipeline, &incoming.zones, true);
                rig.activate(&[]).await;
            } else {
                rig.activate(&incoming.zones).await;
            }
            for index in 0..UNSAMPLED_FRAMES {
                waited_since = Instant::now();
                let skips = unsampled == Unsampled::LoadingWithSkippedPasses && index % 2 == 1;
                let frame = if skips {
                    rig.pipeline.frame_with(SkipDecision::ReuseCanvas).await
                } else {
                    rig.pipeline.frame().await
                };
                assert_eq!(
                    zone_led(&frame, "shared"),
                    Some(BLUE),
                    "{case}: frame {index} publishes the outgoing color"
                );
            }
            for (device, held) in [
                ("leaving", BLUE),
                ("shared", BLUE),
                ("renamed", BLUE),
                ("joining", BLACK),
            ] {
                let sent = rig.sent(device);
                assert!(
                    sent.iter().all(|led| *led == held),
                    "{case}: {device} should wait on {held:?}: {sent:?}"
                );
            }
            set_loading(&mut rig.pipeline, &incoming.zones, false);
            set_standing_in(&mut rig.pipeline, &incoming.zones, false);
        }

        let mut shown = BLACK;
        for _ in 0..600 {
            shown = zone_led(&rig.pipeline.frame().await, "shared").unwrap_or_default();
            let green = shown[1];
            let furthest = furthest_green(&incoming.transition, waited_since);
            assert!(
                green <= furthest,
                "{case}: shared jumped to {green} where the fade is at most at {furthest}"
            );
            if green == 255 {
                break;
            }
        }
        assert_eq!(
            shown[1], 255,
            "{case}: shared never finished its fade, last at {shown:?}"
        );
        rig.settle().await;
        rig.assert_faded(&case);
    }
}

/// A scene fades in as a whole: while one of its zones is still loading, the
/// outputs of the zones that are ready wait with it.
#[tokio::test]
async fn a_fade_waits_for_every_zone_of_the_incoming_scene() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        let Some(mut rig) = FadeRig::start(mode, (3, 3), |_| {}).await else {
            return;
        };
        let late = rig.incoming.zones[2..].to_vec();
        rig.activate(&late).await;
        for _ in 0..UNSAMPLED_FRAMES {
            rig.pipeline.frame().await;
        }
        let shared = rig.sent("shared");
        assert!(
            shared.iter().all(|led| *led == BLUE),
            "{mode:?}: shared should wait for the zone beside it: {shared:?}"
        );
        set_loading(&mut rig.pipeline, &late, false);
        rig.settle().await;
        rig.assert_faded(&format!("{mode:?}"));
    }
}

/// A scene that never loads holds the lights for two seconds and no longer:
/// the fade then runs toward black, and the scene shows when it does load.
#[tokio::test]
async fn a_scene_that_never_loads_fades_to_black() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        let Some(mut rig) = FadeRig::start(mode, (3, 3), |_| {}).await else {
            return;
        };
        let incoming = rig.incoming.clone();
        let activated = Instant::now();
        rig.activate(&incoming.zones).await;
        rig.step_until("the fade moving", |rig| rig.shows("shared") != BLUE)
            .await;
        assert!(
            activated.elapsed() >= Duration::from_millis(1900),
            "{mode:?}: the fade should have waited, not {:?}",
            activated.elapsed()
        );
        rig.step_until("every LED black", |rig| {
            ["leaving", "shared", "renamed", "joining"].map(|device| rig.shows(device))
                == [BLACK; 4]
        })
        .await;
        for device in ["leaving", "shared", "renamed"] {
            let sent = rig.sent(device);
            assert!(
                sent.windows(2).all(|pair| pair[1][2] <= pair[0][2])
                    && sent.iter().any(|led| (1..255).contains(&led[2])),
                "{mode:?}: {device} should fade out: {sent:?}"
            );
        }
        set_loading(&mut rig.pipeline, &incoming.zones, false);
        rig.settle().await;
    }
}

/// Which of a zone's layers comes late.
#[derive(Clone, Copy, Debug)]
enum LateLayer {
    /// A layer over a red one that is ready.
    Overlay,
    /// A layer scoped to the zone's outputs, with nothing under it.
    Scoped,
}

impl LateLayer {
    /// Make the green layer of every zone of `scene` the late one.
    fn add_to(self, scene: &mut Scene) {
        for zone in &mut scene.zones {
            match self {
                Self::Overlay => zone.layers.insert(
                    0,
                    super::gpu_zone_acceptance::color_fill_layer(Rgba::new(255, 0, 0, 255)),
                ),
                Self::Scoped => {
                    zone.layers[0].scope = Some(LayerScope {
                        outputs: zone
                            .layout
                            .zones
                            .iter()
                            .map(|output| output.id.clone())
                            .collect(),
                    });
                }
            }
        }
    }
}

/// A zone has colors when every layer that draws in it has its content. One
/// that is ready under a late one, and the black a scoped layer leaves until
/// it draws, are not what the scene shows, so the LEDs never see them.
#[tokio::test]
async fn a_fade_waits_for_every_layer_that_draws() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        for (late, draws) in [
            (LateLayer::Overlay, false),
            (LateLayer::Overlay, true),
            (LateLayer::Scoped, false),
            (LateLayer::Scoped, true),
        ] {
            let case = format!("{mode:?}, {late:?}, draws while it loads: {draws}");
            let Some(mut rig) =
                FadeRig::start(mode, (3, 1), |incoming| late.add_to(incoming)).await
            else {
                return;
            };
            let set = if draws { set_standing_in } else { set_loading };
            let incoming = rig.incoming.clone();
            set(&mut rig.pipeline, &incoming.zones, true);
            rig.activate(&[]).await;
            for _ in 0..UNSAMPLED_FRAMES {
                rig.pipeline.frame().await;
            }
            let shared = rig.sent("shared");
            assert!(
                shared.iter().all(|led| *led == BLUE),
                "{case}: shared should wait for the late layer: {shared:?}"
            );
            set(&mut rig.pipeline, &incoming.zones, false);
            rig.settle().await;
            rig.assert_faded(&case);
            let shared = rig.sent("shared");
            assert!(
                shared.iter().all(|led| led[0] <= 4),
                "{case}: shared should never show the layer underneath: {shared:?}"
            );
        }
    }
}

/// A fade that has waited two seconds for a layer goes ahead with the rest of
/// the scene, so one stream that never connects costs the LEDs its own layer
/// and not the ones under it.
#[tokio::test]
async fn a_fade_that_waited_for_nothing_shows_what_there_is() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        let Some(mut rig) = FadeRig::start(mode, (3, 1), |incoming| {
            LateLayer::Overlay.add_to(incoming);
        })
        .await
        else {
            return;
        };
        let incoming = rig.incoming.clone();
        let activated = Instant::now();
        rig.activate(&incoming.zones).await;
        rig.step_until("the fade moving", |rig| rig.shows("shared") != BLUE)
            .await;
        assert!(
            activated.elapsed() >= Duration::from_millis(1900),
            "{mode:?}: the fade should have waited, not {:?}",
            activated.elapsed()
        );
        rig.step_until("the layer underneath", |rig| rig.shows("shared") == RED)
            .await;
        let shared = rig.sent("shared");
        assert!(
            shared.windows(2).all(|pair| pair[1][0] >= pair[0][0])
                && shared.iter().any(|led| (1..255).contains(&led[0])),
            "{mode:?}: shared should fade to the layer underneath: {shared:?}"
        );
    }
}

/// The same against real pages, whose scripts block before they draw. Three
/// of the quick ones load one after another, still within the time a fade
/// waits. A slow one takes longer, and the LEDs fade toward black until it
/// draws. A cut to a page holds the lights until it draws. Ignored because it hosts Servo in the test process, which can crash
/// as the process exits after the test has passed.
#[cfg(feature = "servo")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "hosts a real Servo page; run it on its own"]
async fn a_fade_waits_for_a_real_page_to_load() {
    let pages = tempfile::tempdir().expect("page directory should be created");
    let [quick, slow] = [500, 2800].map(|blocks_ms| {
        let page = pages.path().join(format!("green-after-{blocks_ms}.html"));
        std::fs::write(
            &page,
            format!(
                r#"<!doctype html><html><head><title>Green After {blocks_ms}</title>
<meta description="Draws green after a slow start"/><meta publisher="test"/></head>
<body style="margin:0"><canvas id="exCanvas" width="320" height="200"></canvas><script>
const started = Date.now();
while (Date.now() - started < {blocks_ms}) {{}}
const context = document.getElementById("exCanvas").getContext("2d");
function draw() {{
  context.fillStyle = "rgb(0,255,0)";
  context.fillRect(0, 0, 320, 200);
  requestAnimationFrame(draw);
}}
draw();
</script></body></html>"#
            ),
        )
        .expect("the page should be written");
        hypercolor_core::effect::load_html_effect_file(&page)
            .expect("the page should be read")
            .expect("the page should be an effect")
    });
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        for (zones, entry, duration_ms) in [
            ((3, 3), &quick, 1600),
            ((1, 1), &quick, 1600),
            ((3, 3), &slow, 1600),
            ((1, 1), &slow, 1600),
            ((1, 1), &slow, 0),
        ] {
            let case = format!(
                "{mode:?}, {zones:?} zones, {}, over {duration_ms} ms",
                entry.metadata.name
            );
            let in_time = entry.metadata.id == quick.metadata.id;
            let Some(mut rig) = FadeRig::start(mode, zones, |incoming| {
                incoming.transition.duration_ms = duration_ms;
                for zone in &mut incoming.zones {
                    set_effect_zone(zone, entry.metadata.id, HashMap::new());
                }
            })
            .await
            else {
                return;
            };
            rig.pipeline
                .state
                .effect_registry
                .write()
                .await
                .register(entry.clone());
            let activated = Instant::now();
            rig.activate(&[]).await;
            let mut shown = vec![(0, rig.shows("shared"))];
            let mut waited = None;
            while rig.shows("shared") != GREEN && activated.elapsed() < Duration::from_secs(20) {
                rig.pipeline.frame().await;
                let led = rig.shows("shared");
                if led != BLUE {
                    waited.get_or_insert_with(|| activated.elapsed());
                }
                shown.push((activated.elapsed().as_millis(), led));
            }
            rig.settle().await;
            let every_200_ms = shown
                .iter()
                .enumerate()
                .filter(|(index, (at, _))| *index == 0 || at / 200 != shown[index - 1].0 / 200)
                .map(|(_, shown)| shown)
                .collect::<Vec<_>>();
            let largest_step = shown
                .windows(2)
                .map(|pair| (pair[0].1[1].abs_diff(pair[1].1[1]), pair[1].0))
                .max();
            eprintln!(
                "{case}: waited {waited:?}, largest green step {largest_step:?}, \
                 shared {every_200_ms:?}"
            );
            let waited = waited.expect("the fade should move");
            assert!(
                waited >= Duration::from_millis(if in_time { 450 } else { 1900 }),
                "{case}: the fade moved {waited:?} after activation, before the page drew"
            );
            if duration_ms == 0 {
                let sent = rig.sent("shared");
                assert!(
                    sent.iter().all(|led| [BLUE, GREEN].contains(led)),
                    "{case}: shared should go from blue straight to green: {sent:?}"
                );
            } else if in_time {
                rig.assert_faded(&case);
            }
            // Blue, black, and green are all there is to see. A page that
            // draws late shows at the point its fade has reached, so the blue
            // it fades from comes back with it.
            for device in ["shared", "renamed", "joining"] {
                let sent = rig.sent(device);
                assert!(
                    sent.iter().all(|led| led[0] <= 4)
                        && sent.windows(2).all(|pair| {
                            let drew = pair[0][1] == 0 && pair[1][1] > 0;
                            pair[1][1] >= pair[0][1] && (drew || pair[1][2] <= pair[0][2])
                        }),
                    "{case}: {device} should show the scenes' own colors alone: {sent:?}"
                );
            }
        }
    }
}

/// A cut out of a fade goes straight to its own scene. The abandoned scene's
/// full colors, which the LEDs never reached, are not shown on the way,
/// whether the new scene is ready or still loading.
#[tokio::test]
async fn a_cut_out_of_a_fade_never_shows_the_abandoned_scene() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        for loading in [false, true] {
            let case = format!("{mode:?}, loading: {loading}");
            let Some(mut rig) = FadeRig::start(mode, (3, 3), |_| {}).await else {
                return;
            };
            let cut = rig.add_scene("Cut", 0);
            rig.activate(&[]).await;
            rig.step_until("the fade under way", |rig| rig.shows("joining")[1] > 0)
                .await;
            set_loading(&mut rig.pipeline, &cut.zones, loading);
            rig.writes_before = rig.backend.write_count();
            rig.pipeline.activate(cut.id).await;
            let mut published = Vec::new();
            for _ in 0..UNSAMPLED_FRAMES {
                published.push(zone_led(&rig.pipeline.frame().await, "shared"));
            }
            set_loading(&mut rig.pipeline, &cut.zones, false);
            rig.step_until("the cut scene", |rig| rig.shows("shared") == RED)
                .await;
            let sent = rig.sent("shared");
            assert!(
                sent.iter()
                    .copied()
                    .chain(published.iter().copied().flatten())
                    .all(|led| led[1] < 200),
                "{case}: shared flashed the abandoned green: published {published:?}, \
                 sent {sent:?}"
            );
        }
    }
}

/// A transition that interrupts another holds the mix the other left on
/// every LED, the ones its own scene does not light included, until its own
/// scene has colors. One that interrupts a transition still waiting holds the
/// scene before both.
#[tokio::test]
async fn an_interrupting_fade_holds_what_the_leds_show() {
    for waiting in [false, true] {
        let Some(mut rig) = FadeRig::start(RenderAccelerationMode::Gpu, (3, 3), |_| {}).await
        else {
            return;
        };
        let interrupting = rig.add_scene("Interrupting", 1600);
        let incoming = rig.incoming.clone();
        rig.activate(if waiting { &incoming.zones } else { &[] })
            .await;
        if waiting {
            rig.pipeline.frame().await;
        } else {
            rig.step_until("the first fade under way", |rig| {
                rig.shows("joining")[1] > 0
            })
            .await;
        }
        let devices = ["leaving", "shared", "renamed", "joining"];
        let mix = devices.map(|device| rig.shows(device));
        set_loading(&mut rig.pipeline, &interrupting.zones, true);
        rig.pipeline.activate(interrupting.id).await;
        // A device can still be taking the frame before the interruption.
        rig.pipeline.frame().await;
        let held = devices.map(|device| rig.shows(device));
        if waiting {
            assert_eq!(held, mix, "a waiting fade left the first scene up");
        }
        for _ in 1..UNSAMPLED_FRAMES {
            rig.pipeline.frame().await;
            assert_eq!(
                devices.map(|device| rig.shows(device)),
                held,
                "waiting {waiting}: every LED should hold while the new scene loads"
            );
        }
        set_loading(&mut rig.pipeline, &interrupting.zones, false);
        rig.step_until("the interrupting scene settled", |rig| {
            devices.map(|device| rig.shows(device)) == [BLACK, RED, BLACK, BLACK]
        })
        .await;
    }
}

/// Colors sampled before a switch are the outgoing scene's, even when both
/// scenes have the same zones and so the same sampling plans. A readback of
/// them that lands after the switch does not start the fade: its first step
/// is one frame long, however late the incoming scene's own readback is.
#[tokio::test]
async fn a_late_readback_of_the_outgoing_scene_does_not_start_the_fade() {
    let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
    let outputs = || ["shared", "beside"].map(|id| led_output(id, 1));
    for zone_count in [2, 1] {
        let mut outgoing = make_scene("Outgoing");
        outgoing.unassigned_behavior = UnassignedBehavior::Off;
        outgoing.transition.duration_ms = 0;
        outgoing.zones = if zone_count == 1 {
            vec![solid_zone("Both", solid_id, BLUE, outputs().to_vec())]
        } else {
            outputs()
                .map(|output| solid_zone(&output.id.clone(), solid_id, BLUE, vec![output]))
                .to_vec()
        };
        for zone in &mut outgoing.zones {
            // A stored layout has its LED positions, so a zone keeps its
            // sampling plan from one scene to the next.
            let engine = SpatialEngine::try_new(zone.layout.clone()).expect("a valid layout");
            zone.layout = engine.layout().as_ref().clone();
        }
        // Two layers to a zone, so one zone composes on the GPU as well.
        LateLayer::Overlay.add_to(&mut outgoing);
        let mut incoming = outgoing.clone();
        incoming.id = hypercolor_types::scene::SceneId::new();
        incoming.name = "Incoming".into();
        incoming.transition.duration_ms = 600;
        for zone in &mut incoming.zones {
            zone.layers[1] = solid_zone("Green", solid_id, GREEN, Vec::new()).layers[0].clone();
        }
        let Some(mut pipeline) = SteppedPipeline::start(
            RenderAccelerationMode::Gpu,
            vec![outgoing.clone(), incoming.clone()],
            outgoing.id,
            BackendManager::new(),
        )
        .await
        else {
            return;
        };
        pipeline
            .frame_where("the outgoing scene lit", |frame| {
                zone_led(frame, "shared") == Some(BLUE)
            })
            .await;

        // The outgoing scene's last readback, of a shade not sampled before,
        // lands a few frames late, and the incoming scene's own a few frames
        // after it.
        pipeline.withhold_readback_polls(1);
        for zone in &outgoing.zones {
            pipeline.zone_runtime().inject_effect_layer_frame_for_test(
                zone.layers[1].id,
                ProducerFrame::Canvas(filled_canvas([0, 0, 240])),
            );
        }
        pipeline.frame().await;
        pipeline.withhold_readback_polls(0);
        pipeline.activate(incoming.id).await;
        pipeline.withhold_readback_polls(24);
        let mut started = Instant::now();
        let mut shown = Vec::new();
        for _ in 0..600 {
            let frame_before = std::mem::replace(&mut started, Instant::now());
            let led = zone_led(&pipeline.frame().await, "shared").unwrap_or_default();
            shown.push(led);
            if led[1] > 0 {
                let furthest = furthest_green(&incoming.transition, frame_before);
                assert!(
                    led[1] <= furthest,
                    "{zone_count} zones: the fade began at {} where one frame takes it to at \
                     most {furthest}: {shown:?}",
                    led[1]
                );
                break;
            }
        }
        pipeline.withhold_readback_polls(0);
        pipeline
            .frame_where("the incoming scene lit", |frame| {
                zone_led(frame, "shared") == Some(GREEN)
            })
            .await;
    }
}

/// New layers in a settled scene, as applying an effect makes them, draw
/// nothing until their pages do. Every LED holds its color until then, on
/// both backends, in a scene of one zone or several, and where the layer is
/// scoped to its outputs. The scene canvas goes black instead: a preview or a
/// captured cover would show the effect before as the one applied.
#[tokio::test]
async fn applying_an_effect_holds_the_lights_until_it_draws() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        for (zones, scoped) in [(1, false), (3, false), (1, true)] {
            let case = format!("{mode:?}, {zones} zones, scoped: {scoped}");
            let Some(mut rig) = FadeRig::start(mode, (3, zones), |incoming| {
                incoming.transition.duration_ms = 0;
            })
            .await
            else {
                return;
            };
            rig.activate(&[]).await;
            rig.settle().await;
            let _watched = rig.pipeline.state.preview_runtime.scene_canvas_receiver();

            let solid_id = builtin_effect_id(&builtin_registry(), "solid_color");
            let mut applied = rig.incoming.clone();
            for zone in &mut applied.zones {
                zone.layers = solid_zone("Applied", solid_id, RED, Vec::new()).layers;
            }
            if scoped {
                LateLayer::Scoped.add_to(&mut applied);
            }
            set_loading(&mut rig.pipeline, &applied.zones, true);
            rig.writes_before = rig.backend.write_count();
            rig.pipeline.update_scene(applied.clone()).await;
            let mut published = Vec::new();
            for _ in 0..UNSAMPLED_FRAMES {
                published.push(zone_led(&rig.pipeline.frame().await, "shared"));
            }
            assert_eq!(
                published,
                [Some(GREEN); UNSAMPLED_FRAMES],
                "{case}: the published frame should hold"
            );
            if mode == RenderAccelerationMode::Gpu {
                assert_eq!(rig.pipeline.scene_output_center(), BLACK, "{case}");
            }
            set_loading(&mut rig.pipeline, &applied.zones, false);
            let lit = ["shared", "renamed", "joining"];
            rig.step_until("the applied effect", |rig| {
                lit.map(|device| rig.shows(device)) == [RED; 3]
            })
            .await;
            for device in lit {
                let sent = rig.sent(device);
                assert!(
                    sent.iter().all(|led| [GREEN, RED].contains(led)),
                    "{case}: {device} should go from green straight to red: {sent:?}"
                );
            }
        }
    }
}

/// A live edit of the incoming scene mid-fade, of one zone or every zone and
/// with an output added, leaves its edited layers loading. The fade keeps
/// going toward the colors each output last sampled, so none turns back.
#[tokio::test]
async fn an_edit_of_the_incoming_scene_never_turns_its_fade_back() {
    for edited_zones in [1, 3] {
        let Some(mut rig) = FadeRig::start(RenderAccelerationMode::Gpu, (3, 3), |incoming| {
            // Long enough that the edit loads inside it on a slow runner.
            incoming.transition.duration_ms = 4000;
        })
        .await
        else {
            return;
        };
        rig.activate(&[]).await;
        rig.step_until("the fade under way", |rig| rig.shows("shared")[1] > 48)
            .await;
        let mut edited = rig.incoming.clone();
        for layer in edited.zones[..edited_zones]
            .iter_mut()
            .flat_map(|zone| &mut zone.layers)
        {
            layer.id = SceneLayerId::new();
        }
        edited.zones[0].layout.zones.push(led_output("added", 1));
        set_loading(&mut rig.pipeline, &edited.zones[..edited_zones], true);
        rig.pipeline.update_scene(edited.clone()).await;
        for _ in 0..UNSAMPLED_FRAMES {
            rig.pipeline.frame().await;
        }
        set_loading(&mut rig.pipeline, &edited.zones, false);
        rig.settle().await;
        rig.assert_faded(&format!("{edited_zones} zones edited"));
    }
}

/// What the incoming scene does with an output it does not light decides how
/// that output leaves: `Hold` keeps its color, through the fade and after it,
/// and `Fallback` sends it the followed zone's color once the fade moves,
/// without going dark first.
#[tokio::test]
async fn outputs_the_incoming_scene_holds_or_follows_do_not_fade_out() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        for follows in [false, true] {
            let case = format!("{mode:?}, follows a zone: {follows}");
            let Some(mut rig) = FadeRig::start(mode, (3, 3), |incoming| {
                incoming.unassigned_behavior = if follows {
                    UnassignedBehavior::Fallback(incoming.zones[0].id)
                } else {
                    UnassignedBehavior::Hold
                };
            })
            .await
            else {
                return;
            };
            let incoming = rig.incoming.clone();
            rig.activate(&incoming.zones).await;
            for _ in 0..UNSAMPLED_FRAMES {
                rig.pipeline.frame().await;
            }
            assert_eq!(rig.shows("leaving"), BLUE, "{case}: while loading");
            set_loading(&mut rig.pipeline, &incoming.zones, false);
            rig.step_until("the incoming scene settled", |rig| {
                rig.shows("shared") == GREEN && rig.shows("joining") == GREEN
            })
            .await;
            let sent = rig.sent("leaving");
            if follows {
                assert_eq!(sent.last(), Some(&GREEN), "{case}: {sent:?}");
                assert!(
                    sent.iter().all(|led| led[1].max(led[2]) >= 96),
                    "{case}: leaving should not go dark: {sent:?}"
                );
            } else {
                assert!(
                    sent.iter().all(|led| *led == BLUE),
                    "{case}: leaving should keep its color: {sent:?}"
                );
            }
        }
    }
}

/// A fade into a scene that renders nothing runs to black before the loop
/// idles.
#[tokio::test]
async fn a_fade_into_an_empty_scene_reaches_black() {
    for mode in [RenderAccelerationMode::Gpu, RenderAccelerationMode::Cpu] {
        let Some(mut rig) = FadeRig::start(mode, (3, 3), |incoming| incoming.zones.clear()).await
        else {
            return;
        };
        rig.activate(&[]).await;
        rig.step_until("every LED black", |rig| {
            ["leaving", "shared", "renamed"].map(|device| rig.shows(device)) == [BLACK; 3]
        })
        .await;
        let sent = rig.sent("leaving");
        assert!(
            sent.windows(2).all(|pair| pair[1][2] <= pair[0][2])
                && sent.iter().any(|led| (1..255).contains(&led[2])),
            "{mode:?}: leaving should fade out: {sent:?}"
        );
    }
}

/// A full-canvas frame of one color.
fn filled_canvas(color: [u8; 3]) -> Canvas {
    let mut canvas = Canvas::new(CANVAS.0, CANVAS.1);
    for y in 0..CANVAS.1 {
        for x in 0..CANVAS.0 {
            canvas.set_pixel(x, y, Rgba::new(color[0], color[1], color[2], 255));
        }
    }
    canvas
}

/// An effect that keeps failing before the scene ever rendered leaves no
/// retained frame, so every failed frame publishes black. Its `EffectError`
/// and failed `EffectDegraded` publish, and the frame composer warns, once
/// when the failure starts and once more when it changes, not on every
/// frame. The scene's first good frame publishes one recovery and logs that
/// the scene renders again, and a later failure that a retained frame
/// covers warns once too.
#[tokio::test]
async fn persistent_effect_failure_reports_once_per_transition() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Failing Effect");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let failing_zone = scene.zones[0].clone();
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    let mut events = pipeline.state.event_bus.subscribe_all();
    // The frames render on this test's thread, so a thread default catches
    // the frame composer's logs.
    let logs = CapturedLogs::default();
    let _log_guard = tracing::subscriber::set_default(logs.subscriber());
    let failure = |error: &str| ZoneEffectError {
        effect_id: solid_id.to_string(),
        effect_name: "Solid Color".into(),
        zone_id: failing_zone.id,
        zone_name: failing_zone.name.clone(),
        error: error.into(),
    };

    for (error, frames) in [("renderer lost its device", 12), ("renderer timed out", 6)] {
        pipeline
            .zone_runtime()
            .fail_scene_renders_with_effect_error_for_test(Some(failure(error)));
        for _ in 0..frames {
            let _ = pipeline.frame().await;
        }
        assert_eq!(
            drain_effect_events(&mut events),
            EffectEventCounts {
                errors: 1,
                failed: 1,
                recovered: 0,
            },
            "{frames} frames failing with \"{error}\" should publish its events once"
        );
    }
    assert_eq!(
        logs.lines_containing("publishing black frame"),
        2,
        "each failure should warn once:\n{}",
        logs.text()
    );

    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(None);
    pipeline
        .frame_where("the scene lit again", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;
    for _ in 0..3 {
        let _ = pipeline.frame().await;
    }
    assert_eq!(
        drain_effect_events(&mut events),
        EffectEventCounts {
            errors: 0,
            failed: 0,
            recovered: 1,
        },
        "the first good frame should publish one recovery"
    );
    assert_eq!(
        logs.lines_containing("active scene zones render again failed_frames=6"),
        1,
        "the recovery should log once, counting the second failure's frames:\n{}",
        logs.text()
    );
    assert_eq!(logs.lines_containing("publishing black frame"), 2);

    // With a good frame retained, the next failure keeps the LEDs on it and
    // warns once while it persists.
    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(Some(failure("renderer lost its device")));
    for frame in 0..8 {
        let published = pipeline.frame().await;
        assert_eq!(
            zone_led(&published, "zone_red"),
            Some([255, 0, 0]),
            "retained failure frame {frame} should keep the last good colors"
        );
    }
    assert_eq!(
        drain_effect_events(&mut events),
        EffectEventCounts {
            errors: 1,
            failed: 1,
            recovered: 0,
        },
        "a failure after the recovery is a new one"
    );
    assert_eq!(
        logs.lines_containing("retaining the last frame"),
        1,
        "the retained failure should warn once:\n{}",
        logs.text()
    );
}

/// A page that cannot load is one zone's trouble. Its `EffectError` reaches
/// the bus once, on the frame its layer fails, and the zone beside it keeps
/// its color, because the scene itself renders.
#[cfg(feature = "servo")]
#[tokio::test]
async fn a_page_that_cannot_load_reports_once_and_leaves_its_neighbor_lit() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Missing Page");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    let page_id =
        super::layers::register_missing_page(&mut *pipeline.state.effect_registry.write().await);
    set_effect_zone(&mut scene.zones[1], page_id, HashMap::new());
    let mut events = pipeline.state.event_bus.subscribe_all();
    pipeline.update_scene(scene.clone()).await;

    let mut counts = EffectEventCounts::default();
    for _ in 0..MAX_WAIT_FRAMES {
        let _ = pipeline.frame().await;
        counts = drain_effect_events(&mut events);
        if counts.errors > 0 {
            break;
        }
    }
    assert_eq!(counts.errors, 1, "the failed load should publish its error");

    for _ in 0..8 {
        let frame = pipeline.frame().await;
        assert_eq!(
            zone_led(&frame, "zone_red"),
            Some([255, 0, 0]),
            "the zone beside the failed page should stay lit: {}",
            frame_summary(&frame)
        );
    }
    assert_eq!(
        drain_effect_events(&mut events).errors,
        0,
        "the error should not publish on every frame"
    );
}

/// A scene that keeps failing after its zones rendered publishes black, but
/// keeps its admitted zone resources: it does not tear down and rebuild its
/// effect pool and layer registry every frame, so its layers report their
/// health once rather than reporting it again as new on every frame.
#[tokio::test]
async fn persistent_scene_failure_keeps_zone_resources_and_layer_health_steady() {
    const FAILED_FRAMES: usize = 12;
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Failing Scene");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let failing_zone = scene.zones[1].clone();
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    let mut events = pipeline.state.event_bus.subscribe_all();
    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(Some(ZoneEffectError {
            effect_id: solid_id.to_string(),
            effect_name: "Solid Color".into(),
            zone_id: failing_zone.id,
            zone_name: failing_zone.name.clone(),
            error: "renderer lost its device".into(),
        }));

    let mut health_reports = Vec::with_capacity(FAILED_FRAMES);
    for frame in 0..FAILED_FRAMES {
        let published = pipeline.frame().await;
        assert_eq!(
            zone_led(&published, "zone_red"),
            None,
            "failed frame {frame} should publish black, not the zones"
        );
        let runtime = pipeline.zone_runtime();
        assert!(
            runtime.reconciled_dependency_key.is_some(),
            "failed frame {frame} released the scene's admitted zone resources"
        );
        assert_eq!(
            runtime.effect_pool.slot_count(),
            scene.zones.len(),
            "failed frame {frame} tore down the effect pool"
        );
        health_reports.push(drain_layer_health_events(&mut events));
    }

    assert!(
        health_reports[0] > 0,
        "the first frame should report the rendered layers' health"
    );
    assert!(
        health_reports[1..].iter().all(|reports| *reports == 0),
        "layer health should publish only when it changes, got {health_reports:?}"
    );
}

/// A scene whose zones fail to admit because its controls are invalid
/// publishes black and releases the zones the previous scene
/// left admitted, since no frame renders them anymore. Once they are gone
/// the failing frames after it have nothing left to release.
#[tokio::test]
async fn scene_that_fails_to_admit_releases_the_previous_scenes_zones() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut working = make_scene("Working Scene");
    working.transition.duration_ms = 0;
    working.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    working.unassigned_behavior = UnassignedBehavior::Off;
    let mut unadmittable = make_scene("Invalid Controls");
    unadmittable.transition.duration_ms = 0;
    unadmittable.zones = overlapping_zones(solid_id, [0, 255, 0], [0, 255, 0]);
    let LayerSource::Effect { controls, .. } = &mut unadmittable.zones[1].layers[0].source else {
        panic!("test layer should be an effect");
    };
    controls.insert("color".into(), ControlValue::Bool(true));
    unadmittable.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![working.clone(), unadmittable.clone()],
        working.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the working scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;
    assert_eq!(pipeline.zone_runtime().effect_pool.slot_count(), 2);

    pipeline.activate(unadmittable.id).await;
    let mut events = pipeline.state.event_bus.subscribe_all();
    for frame in 0..8 {
        let published = pipeline.frame().await;
        assert_eq!(
            zone_led(&published, "zone_red"),
            None,
            "unadmitted frame {frame} should publish black"
        );
        let runtime = pipeline.zone_runtime();
        assert_eq!(
            runtime.effect_pool.slot_count(),
            0,
            "unadmitted frame {frame} kept the previous scene's effects alive"
        );
        assert!(runtime.reconciled_dependency_key.is_none());
    }
    assert_eq!(drain_layer_health_events(&mut events), 0);
}

/// Missing effects leave an admitted scene inactive. The previous scene's
/// effects and lit pixels must disappear, while unavailable-layer health
/// remains stable until a different scene is activated.
#[tokio::test]
async fn missing_effect_scene_stays_admitted_without_previous_scene_output() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut working = make_scene("Working Scene");
    working.transition.duration_ms = 0;
    working.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    working.unassigned_behavior = UnassignedBehavior::Off;
    let mut unavailable = make_scene("Unregistered Effect");
    unavailable.transition.duration_ms = 0;
    unavailable.zones = overlapping_zones(EffectId::from(Uuid::now_v7()), [0, 255, 0], [0, 255, 0]);
    unavailable.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Cpu,
        vec![working.clone(), unavailable.clone()],
        working.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the working scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;
    assert_eq!(pipeline.zone_runtime().effect_pool.slot_count(), 2);

    pipeline.activate(unavailable.id).await;
    let mut events = pipeline.state.event_bus.subscribe_all();
    for frame in 0..8 {
        let published = pipeline.frame().await;
        assert_eq!(
            zone_led(&published, "zone_red"),
            Some([0, 0, 0]),
            "inactive frame {frame} must not retain the previous scene's light"
        );
        let runtime = pipeline.zone_runtime();
        assert_eq!(runtime.effect_pool.slot_count(), 0);
        assert!(runtime.reconciled_dependency_key.is_some());
        for zone in &unavailable.zones {
            assert!(
                runtime
                    .effect_pool
                    .layer_unavailable(zone.id, zone.layers[0].id)
            );
        }
        let health_changes = drain_layer_health_events(&mut events);
        if frame == 0 {
            assert!(
                health_changes > 0,
                "missing effects should report their health"
            );
        } else {
            assert_eq!(health_changes, 0, "unchanged health should not republish");
        }
    }
    pipeline.activate(working.id).await;
    pipeline
        .frame_where("the working scene relit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;
    assert_eq!(pipeline.zone_runtime().effect_pool.slot_count(), 2);
}

/// A scene switch whose first frame fails publishes black and lets go of
/// the frame the previous scene left retained. A later projection failure,
/// which resumes the last good scene, therefore has nothing to resume, and
/// the previous scene never comes back onto the scene canvas.
#[tokio::test]
async fn failed_scene_switch_never_resumes_the_previous_scene() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut first = make_scene("First");
    first.transition.duration_ms = 0;
    first.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    first.unassigned_behavior = UnassignedBehavior::Off;
    let mut second = make_scene("Second");
    second.transition.duration_ms = 0;
    second.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    second.unassigned_behavior = UnassignedBehavior::Off;
    let failing_zone = second.zones[0].clone();
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![first.clone(), second.clone()],
        first.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    // The scene canvas is composed only for a frame something reads it on.
    let _scene_canvas = pipeline.state.preview_runtime.scene_canvas_receiver();
    pipeline
        .frame_where("the first scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;
    // Where both zones' outputs overlap, the scene canvas shows the later
    // zone: blue for the first scene.
    assert_eq!(pipeline.scene_output_center(), [0, 0, 255]);

    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(Some(ZoneEffectError {
            effect_id: solid_id.to_string(),
            effect_name: "Solid Color".into(),
            zone_id: failing_zone.id,
            zone_name: failing_zone.name.clone(),
            error: "renderer lost its device".into(),
        }));
    pipeline.activate(second.id).await;
    let failed = pipeline.frame().await;
    assert_eq!(
        zone_led(&failed, "zone_red"),
        None,
        "{}",
        frame_summary(&failed)
    );

    pipeline
        .zone_runtime()
        .fail_scene_renders_with_effect_error_for_test(None);
    pipeline
        .zone_runtime()
        .fail_next_projected_scene_composition_for_test();
    let _ = pipeline.frame().await;
    assert!(
        !pipeline
            .zone_runtime()
            .injected_scene_failure_pending_for_test(),
        "the projection failure should have hit the rendered frame"
    );
    assert_ne!(
        pipeline.scene_output_center(),
        [0, 0, 255],
        "the projection failure resumed the previous scene on the scene canvas"
    );
}

/// The scene canvas can be read while every LED readback is still in
/// flight, which a slow GPU leaves behind after any few frames.
#[tokio::test]
async fn the_scene_canvas_reads_back_while_every_led_readback_is_in_flight() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut scene = make_scene("Overlapping Zones");
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene.clone()],
        scene.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    let _scene_canvas = pipeline.state.preview_runtime.scene_canvas_receiver();
    pipeline
        .frame_where("the scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
        })
        .await;

    pipeline.withhold_readback_polls(MAX_WAIT_FRAMES);
    let slots = pipeline
        .runtime
        .render
        .sparkleflinger
        .max_pending_zone_sampling();
    for _ in 0..=slots {
        let _ = pipeline.frame().await;
    }
    assert_eq!(pipeline.scene_output_center(), [0, 0, 255]);
}

/// A still scene asks the display compositor for each screen's backdrop
/// once, over real frames.
///
/// Nothing here is supplied by the test but the scene and the screen: the
/// zone runtime renders the zone every frame and says what its frame was
/// made from, and the composer holds the screen's picture by that. However
/// many frames pass, one finalize pass and one readback are dispatched and
/// one frame reaches the screen's lane. Counting what a panel is sent would
/// miss a pass whose picture the display worker recognises and drops.
#[tokio::test]
async fn still_scene_finalizes_its_screen_once_over_real_frames() {
    const FRAMES: u32 = 150;
    let screen = DeviceId::new();
    let mut zone = sample_zone(CANVAS.0, CANVAS.1);
    zone.name = "Still".into();
    make_color_fill_zone(&mut zone);
    let mut screen_box = point_zone_at("screen-box", 0.5, 0.5);
    screen_box.device_id = "screen".into();
    screen_box.zone_name = Some(hypercolor_core::spatial::DISPLAY_ZONE_NAME.to_owned());
    zone.layout = zone_layout(vec![point_zone("zone_still"), screen_box]);
    let mut scene = make_scene("Still");
    scene.zones = vec![zone];
    scene.unassigned_behavior = UnassignedBehavior::Off;
    scene.transition.duration_ms = 0;
    let scene_id = scene.id;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![scene],
        scene_id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .state
        .event_bus
        .replace_screen_backdrop_routes(HashMap::from([(
            screen,
            hypercolor_core::bus::ScreenBackdropRoute {
                layout_device_ids: vec!["screen".to_owned()],
                has_led_segments: false,
                output: hypercolor_core::bus::DisplayZoneOutputRoute {
                    device_id: screen,
                    width: 16,
                    height: 16,
                    circular: false,
                    brightness: 1.0,
                    frame_format: hypercolor_types::device::DisplayFrameFormat::Rgb,
                    viewport: hypercolor_core::bus::DisplayZoneViewport {
                        position: NormalizedPosition::new(0.5, 0.5),
                        size: NormalizedPosition::new(1.0, 1.0),
                        rotation: 0.0,
                        scale: 1.0,
                        edge_behavior: EdgeBehavior::Clamp,
                    },
                },
                target_fps: 30,
            },
        )]));
    let lane = hypercolor_core::bus::screen_backdrop_lane_id(screen);
    let mut lane_rx = pipeline
        .state
        .event_bus
        .zone_canvas_sender(lane)
        .subscribe();

    let mut published = 0;
    for _ in 0..FRAMES {
        pipeline.frame().await;
        if lane_rx.has_changed().unwrap_or(false) {
            let frame = lane_rx.borrow_and_update();
            assert_eq!(
                frame.rgba_bytes().get(..3),
                Some([255, 0, 0].as_slice()),
                "the screen's backdrop should be the zone's red"
            );
            published += 1;
        }
    }

    assert_eq!(
        pipeline
            .runtime
            .render
            .display_finalize_runtime
            .dispatch_count(),
        1,
        "{FRAMES} frames of a still scene should finalize its screen once"
    );
    assert_eq!(
        published, 1,
        "{FRAMES} frames of a still scene should publish its screen's backdrop once"
    );
}

/// Count the `LayerHealthChanged` events published since the last drain.
fn drain_layer_health_events(
    events: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
) -> usize {
    let mut reports = 0;
    loop {
        match events.try_recv() {
            Ok(event) => {
                if matches!(event.event, HypercolorEvent::LayerHealthChanged { .. }) {
                    reports += 1;
                }
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                panic!("the test event receiver lagged {skipped} events");
            }
            Err(_) => return reports,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct EffectEventCounts {
    errors: usize,
    failed: usize,
    recovered: usize,
}

/// Count the effect error events published since the last drain.
fn drain_effect_events(
    events: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
) -> EffectEventCounts {
    use hypercolor_types::event::EffectDegradationState;

    let mut counts = EffectEventCounts::default();
    loop {
        match events.try_recv() {
            Ok(event) => match event.event {
                HypercolorEvent::EffectError { .. } => counts.errors += 1,
                HypercolorEvent::EffectDegraded {
                    state: EffectDegradationState::Failed,
                    ..
                } => counts.failed += 1,
                HypercolorEvent::EffectDegraded {
                    state: EffectDegradationState::Recovered,
                    ..
                } => counts.recovered += 1,
                _ => {}
            },
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                panic!("the test event receiver lagged {skipped} events");
            }
            Err(_) => return counts,
        }
    }
}

/// A zone with no snapshot yet whose layers are all still loading samples
/// nothing on its first frames: its LEDs hold the published colors when the
/// published frame carries them in the same shape, and go black otherwise
/// (Spec 86 §2.2, §8 criterion 14). The zone beside it renders its own
/// colors meanwhile, and the cold zone shows its own once it loads.
#[tokio::test]
async fn cold_start_zone_holds_published_colors_or_goes_black() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut first = make_scene("Red And Blue");
    first.transition.duration_ms = 0;
    first.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    first.unassigned_behavior = UnassignedBehavior::Off;
    // Same outputs, so the published frame has the cold zone's shape.
    let mut matching = make_scene("Green And Yellow");
    matching.transition.duration_ms = 0;
    matching.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    matching.unassigned_behavior = UnassignedBehavior::Off;
    // The cold zone's output grows from one LED to four.
    let mut reshaped = make_scene("Green And Yellow Strip");
    reshaped.transition.duration_ms = 0;
    reshaped.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    let mut strip = point_zone("zone_blue");
    strip.topology = LedTopology::Strip {
        count: 4,
        direction: StripDirection::LeftToRight,
    };
    reshaped.zones[1].layout.zones = vec![strip];
    reshaped.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![first.clone(), matching.clone(), reshaped.clone()],
        first.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline
        .frame_where("the first scene lit", |frame| {
            zone_led(frame, "zone_red") == Some([255, 0, 0])
                && zone_led(frame, "zone_blue") == Some([0, 0, 255])
        })
        .await;

    for (scene, held, case) in [
        (&matching, vec![[0, 0, 255]], "a matching published shape"),
        (
            &reshaped,
            vec![[0, 0, 0]; 4],
            "a mismatched published shape",
        ),
    ] {
        pipeline.activate(scene.id).await;
        let cold_layer = scene.zones[1].layers[0].id;
        // The cold zone stays loading for at least `PENDING_FRAMES`, and on
        // until its neighbor has rendered, however many frames a slow GPU
        // takes to deliver that sample.
        pipeline
            .zone_runtime()
            .pend_effect_layer_renders_for_test(cold_layer, 4 * MAX_WAIT_FRAMES);
        let mut neighbor_rendered = false;
        for index in 0..MAX_WAIT_FRAMES {
            let frame = pipeline.frame().await;
            assert_eq!(
                zone_leds(&frame, "zone_blue"),
                Some(held.clone()),
                "pending frame {index} with {case}: {}",
                frame_summary(&frame)
            );
            neighbor_rendered |= zone_led(&frame, "zone_red") == Some([0, 255, 0]);
            if neighbor_rendered && index + 1 >= PENDING_FRAMES {
                break;
            }
        }
        assert!(
            pipeline
                .zone_runtime()
                .pending_effect_layers
                .contains_key(&cold_layer),
            "with {case}: the cold zone should have stayed pending for every stepped frame"
        );
        assert!(
            neighbor_rendered,
            "with {case}: the loaded zone should render while the cold zone waits"
        );
        pipeline
            .zone_runtime()
            .pend_effect_layer_renders_for_test(cold_layer, 0);
        let loaded = vec![[255, 255, 0]; held.len()];
        pipeline
            .frame_where("the cold zone's own colors once it loads", |frame| {
                zone_leds(frame, "zone_blue") == Some(loaded.clone())
            })
            .await;
    }
}

/// A zone whose layout defaults to Gaussian-area sampling while its own
/// outputs override to Bilinear, with `Fallback(zone)` active, samples both
/// kinds of output correctly on the GPU (Spec 86 §4.3, §11.1, §8 criterion
/// 17 as amended): the assigned outputs with their Bilinear override and the
/// synthesized fallback outputs, which carry no override, with the layout's
/// Gaussian default. Striped content tells the two modes apart. Each lands
/// within the sampler's CPU parity tolerance of the CPU sampler, and the
/// unplaced device receives what the CPU backend sends it for the same
/// scene.
#[tokio::test]
async fn bilinear_outputs_under_a_gaussian_default_sample_assigned_and_fallback_outputs_on_the_gpu()
{
    let Some(gpu) = run_striped_fallback(RenderAccelerationMode::Gpu).await else {
        return;
    };
    let cpu = run_striped_fallback(RenderAccelerationMode::Cpu)
        .await
        .expect("the CPU pipeline always starts");
    let stripes = striped_canvas(STRIPED_EXTENT.0, STRIPED_EXTENT.1);
    let expected_assigned = flatten(&SpatialEngine::new(gpu.zone.layout.clone()).sample(&stripes));
    let mut gaussian_layout = gpu.zone.layout.clone();
    gaussian_layout.zones = gpu
        .fallback_outputs
        .clone()
        .expect("a GPU-backed fallback zone should register its GPU fallback plan");
    assert!(
        gaussian_layout
            .zones
            .iter()
            .all(|output| output.sampling_mode.is_none()),
        "synthesized fallback outputs should carry no sampling override"
    );
    let mut bilinear_layout = gaussian_layout.clone();
    bilinear_layout.default_sampling_mode = SamplingMode::Bilinear;
    let expected_fallback = flatten(&SpatialEngine::new(gaussian_layout).sample(&stripes));
    let bilinear_fallback = flatten(&SpatialEngine::new(bilinear_layout).sample(&stripes));
    assert_ne!(
        expected_fallback, bilinear_fallback,
        "the striped content should tell Gaussian and Bilinear sampling apart"
    );

    assert!(
        within(&gpu.assigned, &expected_assigned, 1),
        "the assigned outputs should sample Bilinear on the GPU: {:?}, expected {expected_assigned:?}",
        gpu.assigned
    );
    let fallback_samples = gpu
        .fallback_samples
        .expect("the GPU dispatch should sample the fallback outputs");
    assert!(
        within(&fallback_samples, &expected_fallback, 1),
        "the fallback outputs should sample the layout's Gaussian default on the GPU: \
         {fallback_samples:?}, expected {expected_fallback:?} (Bilinear would be \
         {bilinear_fallback:?})"
    );
    assert!(
        within(&cpu.assigned, &expected_assigned, 0),
        "the CPU backend reference should sample the assigned outputs exactly"
    );
    // Device output re-encodes each sample, which can stretch the sampler's
    // one-step parity tolerance to two.
    assert!(
        within(&gpu.device, &cpu.device, 2),
        "the unplaced device should get the CPU backend's fallback colors: GPU {:?}, CPU {:?}",
        gpu.device,
        cpu.device
    );
}

const STRIPED_EXTENT: (u32, u32) = (160, 100);

/// What one stepped run of the striped fallback scene ended with.
struct StripedFallbackRun {
    zone: Zone,
    assigned: Vec<[u8; 3]>,
    device: Vec<[u8; 3]>,
    /// The fallback plan's outputs, when the GPU sampled them.
    fallback_outputs: Option<Vec<Output>>,
    /// The fallback colors the latest GPU dispatch returned.
    fallback_samples: Option<Vec<[u8; 3]>>,
}

/// Render the striped Gaussian-default zone beside a solid zone with
/// `Fallback(striped zone)` on `mode`, feeding the striped content as the
/// zone's producer frame, and report what the outputs show once settled.
async fn run_striped_fallback(mode: RenderAccelerationMode) -> Option<StripedFallbackRun> {
    const FALLBACK_LEDS: u32 = 8;
    const SETTLE_FRAMES: u32 = 30;
    let (backend, device_id, backend_manager) = unplaced_mock_device(FALLBACK_LEDS).await;
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut striped_output = point_zone("zone_striped");
    striped_output.size = NormalizedPosition::new(1.0, 0.2);
    striped_output.topology = LedTopology::Strip {
        count: 8,
        direction: StripDirection::LeftToRight,
    };
    striped_output.sampling_mode = Some(SamplingMode::Bilinear);
    let mut striped = solid_zone("Striped", solid_id, [0, 0, 0], vec![striped_output]);
    striped.layout.canvas_width = STRIPED_EXTENT.0;
    striped.layout.canvas_height = STRIPED_EXTENT.1;
    striped.layout.default_sampling_mode = SamplingMode::GaussianArea {
        sigma: 2.0,
        radius: 3,
    };
    let striped_layer = striped.layers[0].id;
    let mut scene = make_scene("Gaussian Fallback");
    scene.transition.duration_ms = 0;
    scene.zones = vec![
        striped.clone(),
        solid_zone(
            "Solid",
            solid_id,
            [0, 0, 255],
            vec![point_zone("zone_solid")],
        ),
    ];
    scene.unassigned_behavior = UnassignedBehavior::Fallback(striped.id);
    let mut pipeline =
        SteppedPipeline::start(mode, vec![scene.clone()], scene.id, backend_manager).await?;
    let stripes = striped_canvas(STRIPED_EXTENT.0, STRIPED_EXTENT.1);

    let mut published = FrameData::empty();
    for _ in 0..SETTLE_FRAMES {
        let frame = if mode == RenderAccelerationMode::Gpu {
            ProducerFrame::GpuTexture(
                pipeline
                    .runtime
                    .render
                    .sparkleflinger
                    .upload_media_canvas_frame(MediaTextureSourceKey::for_test(1), &stripes)
                    .expect("the striped producer frame should upload"),
            )
        } else {
            ProducerFrame::Canvas(stripes.clone())
        };
        pipeline
            .zone_runtime()
            .inject_effect_layer_frame_for_test(striped_layer, frame);
        published = pipeline.frame().await;
    }
    let cache = &pipeline
        .runtime
        .render
        .output_artifacts
        .unassigned_output_cache;
    let fallback = cache
        .gpu_fallback()
        .filter(|fallback| fallback.zone_id == striped.id);
    let fallback_outputs = fallback.map(|fallback| fallback.engine.layout().zones.clone());
    let fallback_samples = fallback_outputs.as_ref().and_then(|outputs| {
        let shape = outputs
            .iter()
            .map(|output| ZoneColors {
                zone_id: output.id.clone(),
                colors: vec![
                    [0, 0, 0];
                    usize::try_from(FALLBACK_LEDS).expect("LED count fits usize")
                ],
            })
            .collect::<Vec<_>>();
        cache.gpu_fallback_colors(striped.id, &shape).map(flatten)
    });
    Some(StripedFallbackRun {
        zone: striped,
        assigned: zone_leds(&published, "zone_striped").unwrap_or_default(),
        device: backend.last_colors(&device_id).unwrap_or_default(),
        fallback_outputs,
        fallback_samples,
    })
}

fn render_state(
    backend_manager: BackendManager,
    mode: RenderAccelerationMode,
) -> RenderThreadState {
    let (_, power_state) = watch::channel(OutputPowerState::default());
    let event_bus = Arc::new(HypercolorBus::new());
    let scene_manager =
        SceneService::with_temporary_store(SceneManager::with_default(), Arc::clone(&event_bus))
            .expect("temporary scene store should open");
    let scene_plan = scene_manager.plan_reader();
    let asset_tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    RenderThreadState {
        effect_registry: Arc::new(RwLock::new(builtin_registry())),
        asset_library: Arc::new(RwLock::new(
            AssetLibrary::open(asset_tempdir.path().join("assets"))
                .expect("test asset library should open"),
        )),
        spatial_engine: SpatialService::new(SpatialEngine::new(empty_layout())),
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: DeviceRegistry::new(),
        performance: Arc::new(RwLock::new(PerformanceTracker::default())),
        discovery_runtime: None,
        event_bus: Arc::clone(&event_bus),
        preview_runtime: Arc::new(PreviewRuntime::new(event_bus)),
        zone_layout_previews: Arc::new(
            crate::zone_layout_preview::ZoneLayoutPreviewStore::default(),
        ),
        render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
        scene_manager,
        scene_plan,
        input_manager: InputManager::new(),
        interaction_routing: crate::interaction_routing::InteractionRoutingControl::default(),
        power_state,
        scene_transactions: SceneTransactionQueue::default(),
        screen_capture_configured: false,
        canvas_dims: CanvasDims::new(CANVAS.0, CANVAS.1),
        render_acceleration_mode: mode,
        render_gpu_device: None,
        configured_max_fps_tier: FpsTier::Full.into(),
        face_fps_cap: 30,
    }
}

/// A mock device the router knows but no layout output covers, so every
/// scene leaves its LEDs unassigned.
async fn unplaced_mock_device(
    led_count: u32,
) -> (Arc<MockDeviceBackend>, DeviceId, BackendManager) {
    let device_id = DeviceId::new();
    let backend = Arc::new(MockDeviceBackend::new().with_device(&MockDeviceConfig {
        name: "Unplaced Strip".into(),
        led_count,
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    }));
    backend
        .connect(&device_id)
        .await
        .expect("mock device should connect");
    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(backend.clone());
    backend_manager.map_device_with_segment(
        "mock:unplaced",
        "mock",
        device_id,
        Some(SegmentRange::new(
            0,
            usize::try_from(led_count).expect("LED count fits usize"),
        )),
    );
    (backend, device_id, backend_manager)
}

fn empty_layout() -> SpatialLayout {
    zone_layout(Vec::new())
}

fn zone_layout(outputs: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "pipeline-test".into(),
        name: "Pipeline Test".into(),
        description: None,
        canvas_width: CANVAS.0,
        canvas_height: CANVAS.1,
        zones: outputs,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

/// Two zones whose single LEDs sit at the same scene position.
fn overlapping_zones(solid_id: EffectId, red_led: [u8; 3], blue_led: [u8; 3]) -> Vec<Zone> {
    vec![
        solid_zone("Red", solid_id, red_led, vec![point_zone("zone_red")]),
        solid_zone("Blue", solid_id, blue_led, vec![point_zone("zone_blue")]),
    ]
}

fn solid_zone(name: &str, solid_id: EffectId, color: [u8; 3], outputs: Vec<Output>) -> Zone {
    let mut zone = sample_zone(CANVAS.0, CANVAS.1);
    zone.name = name.into();
    set_effect_zone(
        &mut zone,
        solid_id,
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([
                f32::from(color[0]) / 255.0,
                f32::from(color[1]) / 255.0,
                f32::from(color[2]) / 255.0,
                1.0,
            ]),
        )]),
    );
    zone.layout = zone_layout(outputs);
    zone
}

/// Vertical red and blue stripes two pixels wide.
fn striped_canvas(width: u32, height: u32) -> Canvas {
    let mut canvas = Canvas::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let color = if x % 4 < 2 {
                Rgba::new(255, 0, 0, 255)
            } else {
                Rgba::new(0, 0, 255, 255)
            };
            canvas.set_pixel(x, y, color);
        }
    }
    canvas
}

fn flatten(zones: &[ZoneColors]) -> Vec<[u8; 3]> {
    zones
        .iter()
        .flat_map(|zone| zone.colors.iter().copied())
        .collect()
}

/// Whether `actual` matches `expected` within `tolerance` steps per channel.
/// One step is the GPU sampler's CPU parity tolerance.
fn within(actual: &[[u8; 3]], expected: &[[u8; 3]], tolerance: u8) -> bool {
    actual.len() == expected.len()
        && actual.iter().zip(expected).all(|(actual, expected)| {
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(*expected) <= tolerance)
        })
}

fn zone_leds(frame: &FrameData, zone_id: &str) -> Option<Vec<[u8; 3]>> {
    frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == zone_id)
        .map(|zone| zone.colors.clone())
}

fn zone_led(frame: &FrameData, zone_id: &str) -> Option<[u8; 3]> {
    zone_leds(frame, zone_id).and_then(|colors| colors.first().copied())
}

fn frame_summary(frame: &FrameData) -> String {
    let zones = frame
        .zones
        .iter()
        .map(|zone| format!("{}={:?}", zone.zone_id, zone.colors))
        .collect::<Vec<_>>()
        .join(", ");
    format!("frame {} [{zones}]", frame.frame_number)
}

/// Both polls of the incoming scene's first sample miss on the next frame.
/// Its two textures have not changed, so that frame must keep the sample
/// in flight and the fade can start as soon as its colors arrive.
#[tokio::test]
async fn a_scoped_fade_keeps_the_pending_sample_of_unchanged_textures() {
    use super::gpu_zone_acceptance::color_fill_layer;

    let mut zone = sample_zone(CANVAS.0, CANVAS.1);
    zone.layout = zone_layout(vec![point_zone("red"), point_zone("blue")]);
    zone.layers = vec![color_fill_layer(Rgba::new(0, 255, 0, 255))];
    let mut outgoing = make_scene("Green");
    outgoing.transition.duration_ms = 0;
    outgoing.zones = vec![zone.clone()];
    let mut overlay = color_fill_layer(Rgba::new(0, 0, 255, 255));
    overlay.scope = Some(LayerScope {
        outputs: vec!["blue".to_owned()],
    });
    zone.layers = vec![color_fill_layer(Rgba::new(255, 0, 0, 255)), overlay];
    let mut incoming = make_scene("Scoped blue over red");
    incoming.transition.duration_ms = 400;
    incoming.zones = vec![zone];
    let (from, to) = (outgoing.id, incoming.id);
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![outgoing, incoming],
        from,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline.runtime.frame_loop.clock.step_for_test = Some(Duration::from_millis(100));
    let sparkleflinger = &mut pipeline.runtime.render.sparkleflinger;
    sparkleflinger.settles_led_samples_for_test = true;
    let colors = |frame: &FrameData| ["red", "blue"].map(|id| zone_led(frame, id));
    let green = [Some(GREEN); 2];
    pipeline
        .frame_where("the outgoing green", |frame| colors(frame) == green)
        .await;

    pipeline.withhold_readback_polls(2);
    pipeline.activate(to).await;
    for passes in [2, 0, 0] {
        assert_eq!(colors(&pipeline.frame().await), green);
        let metrics = pipeline.state.performance.read().await.snapshot();
        let latest = metrics.latest_frame.expect("a rendered frame");
        assert_eq!(latest.gpu_sampling_passes, passes, "sample each class once");
    }
    let [Some(red), Some(blue)] = colors(&pipeline.frame().await) else {
        panic!("both LEDs should be published");
    };
    assert!(red[0] > 0 && red[1] > 0 && blue[2] > 0 && blue[1] > 0);
    pipeline
        .frame_where("the two classes lit", |frame| {
            colors(frame) == [Some(RED), Some(BLUE)]
        })
        .await;
}

/// A GPU slower than the frame cadence still drives a multi-zone scene's
/// LEDs. Each sample finishes only after the next frame has dispatched a
/// newer one, so every sample in flight at a frame start is stale; the
/// frame must publish the newest one that finished instead of dropping
/// them all, and the LEDs follow scene changes without leaking readback
/// slots.
#[tokio::test]
async fn slow_gpu_readbacks_keep_multi_zone_leds_following_the_scene() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut first = make_scene("Red And Blue");
    first.transition.duration_ms = 0;
    first.zones = overlapping_zones(solid_id, [255, 0, 0], [0, 0, 255]);
    first.unassigned_behavior = UnassignedBehavior::Off;
    let mut second = make_scene("Green And Yellow");
    second.transition.duration_ms = 0;
    second.zones = overlapping_zones(solid_id, [0, 255, 0], [255, 255, 0]);
    second.unassigned_behavior = UnassignedBehavior::Off;
    let Some(mut pipeline) = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        vec![first.clone(), second.clone()],
        first.id,
        BackendManager::new(),
    )
    .await
    else {
        return;
    };
    pipeline.withhold_readback_polls(4);
    let shows = |red: [u8; 3], blue: [u8; 3]| {
        move |frame: &FrameData| {
            zone_leds(frame, "zone_red") == Some(vec![red])
                && zone_leds(frame, "zone_blue") == Some(vec![blue])
        }
    };

    for round in 0..4 {
        pipeline.activate(first.id).await;
        pipeline
            .frame_where(
                &format!("round {round}: the first scene with slow readbacks"),
                shows([255, 0, 0], [0, 0, 255]),
            )
            .await;
        pipeline.activate(second.id).await;
        pipeline
            .frame_where(
                &format!("round {round}: the second scene with slow readbacks"),
                shows([0, 255, 0], [255, 255, 0]),
            )
            .await;
    }
}

/// A backend that keeps every color frame each device was sent, in order.
#[derive(Default)]
struct RecordingBackend {
    writes: std::sync::Mutex<Vec<(DeviceId, Vec<[u8; 3]>)>>,
}

impl RecordingBackend {
    fn write_count(&self) -> usize {
        self.writes
            .lock()
            .expect("recorded writes lock should not be poisoned")
            .len()
    }

    /// The frames `device_id` was sent after the first `skip` writes.
    fn writes_to_since(&self, device_id: DeviceId, skip: usize) -> Vec<Vec<[u8; 3]>> {
        self.writes
            .lock()
            .expect("recorded writes lock should not be poisoned")
            .iter()
            .skip(skip)
            .filter(|(written, _)| *written == device_id)
            .map(|(_, colors)| colors.clone())
            .collect()
    }

    /// The last frame `device_id` was sent among the first `count` writes.
    fn last_write_to_within(&self, device_id: DeviceId, count: usize) -> Option<Vec<[u8; 3]>> {
        self.writes
            .lock()
            .expect("recorded writes lock should not be poisoned")
            .iter()
            .take(count)
            .rev()
            .find(|(written, _)| *written == device_id)
            .map(|(_, colors)| colors.clone())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for RecordingBackend {
    fn info(&self) -> hypercolor_driver_api::BackendInfo {
        hypercolor_driver_api::BackendInfo {
            id: "mock".to_owned(),
            name: "Recording Backend".to_owned(),
            description: "Keeps every frame each device was sent".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn disconnect(
        &self,
        _id: &DeviceId,
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn retire(&self) -> Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn write_colors(
        &self,
        id: &DeviceId,
        colors: &[[u8; 3]],
    ) -> Result<(), hypercolor_types::device::DeviceError> {
        self.writes
            .lock()
            .expect("recorded writes lock should not be poisoned")
            .push((*id, colors.to_vec()));
        Ok(())
    }
}

/// An LED output on its own recorded device.
fn led_output(id: &str, leds: u32) -> Output {
    let mut output = point_zone(id);
    output.device_id = format!("mock:{id}");
    output.topology = LedTopology::Strip {
        count: leds,
        direction: StripDirection::LeftToRight,
    };
    output
}

/// A recording backend with one device per `(output id, LED count)`.
fn recorded_rig(
    outputs: &[(&str, u32)],
) -> (
    Arc<RecordingBackend>,
    HashMap<String, DeviceId>,
    BackendManager,
) {
    let backend = Arc::new(RecordingBackend::default());
    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(backend.clone());
    let mut devices = HashMap::new();
    for (output, leds) in outputs {
        let device_id = DeviceId::new();
        backend_manager.map_device_with_segment(
            format!("mock:{output}"),
            "mock",
            device_id,
            Some(SegmentRange::new(
                0,
                usize::try_from(*leds).expect("LED count fits usize"),
            )),
        );
        devices.insert((*output).to_owned(), device_id);
    }
    (backend, devices, backend_manager)
}

/// How a shape change is stepped.
#[derive(Clone, Copy)]
struct ShapeChangeConditions {
    /// Polls each LED readback stays not ready for once the change is made.
    withheld_polls: u32,
    /// Hold the scene canvas the way a canvas consumer does, which keeps a
    /// canvas-sized CPU surface resident on every frame.
    scene_canvas_consumer: bool,
}

/// What a rig showed from the frame a scene changed its LED shape until the
/// new shape's own colors settled.
struct ShapeChangeRun {
    /// Every frame published since the change, oldest first.
    frames: Vec<FrameData>,
    /// Every frame each output's device was sent since the change.
    device_writes: HashMap<String, Vec<Vec<[u8; 3]>>>,
    /// The frame each output's device was last sent before the change.
    shown_before: HashMap<String, Option<Vec<[u8; 3]>>>,
}

impl ShapeChangeRun {
    fn published(&self, output: &str) -> Vec<Option<Vec<[u8; 3]>>> {
        self.frames
            .iter()
            .map(|frame| zone_leds(frame, output))
            .collect()
    }

    /// What `output` showed outside `allowed`, on the frames its device was
    /// sent and on the published frames. `None` when it never strayed.
    fn strays(&self, case: &str, output: &str, allowed: &[&[[u8; 3]]]) -> Option<String> {
        let sent = &self.device_writes[output];
        let shown_before = &self.shown_before[output];
        let published = self.published(output);
        // A device sent nothing since the change still shows the frame it
        // was last sent before it.
        let kept_showing_a_stray = sent.is_empty()
            && !shown_before
                .as_deref()
                .is_some_and(|colors| allowed.contains(&colors));
        let strayed = kept_showing_a_stray
            || sent
                .iter()
                .any(|colors| !allowed.contains(&colors.as_slice()))
            || published.iter().any(|colors| {
                !colors
                    .as_deref()
                    .is_some_and(|colors| allowed.contains(&colors))
            });
        strayed.then(|| {
            format!(
                "{case}: the {output} output should only show {allowed:?}; \
                 its device was last sent {shown_before:?} before the change and \
                 {sent:?} since, and the frames published {published:?}"
            )
        })
    }
}

/// Fail a shape-change test with everything its cases found.
fn assert_no_strays(strays: &[String]) {
    assert!(
        strays.is_empty(),
        "outputs lost their colors across an LED shape change:\n{}",
        strays.join("\n")
    );
}

/// Light `before`, change to `after`, and step until `settled` holds. An
/// `after` with `before`'s id is an edit of the live scene; any other scene
/// is switched to.
async fn run_shape_change(
    before: Scene,
    after: Scene,
    rig: &[(&str, u32)],
    conditions: ShapeChangeConditions,
    lit: impl Fn(&FrameData) -> bool,
    settled: impl Fn(&FrameData) -> bool,
) -> Option<ShapeChangeRun> {
    const SETTLE_FRAMES: u32 = 4;
    let (backend, devices, backend_manager) = recorded_rig(rig);
    let edits_live_scene = after.id == before.id;
    let mut scenes = vec![before.clone()];
    if !edits_live_scene {
        scenes.push(after.clone());
    }
    let mut pipeline = SteppedPipeline::start(
        RenderAccelerationMode::Gpu,
        scenes,
        before.id,
        backend_manager,
    )
    .await?;
    let _scene_canvas = conditions
        .scene_canvas_consumer
        .then(|| pipeline.state.preview_runtime.scene_canvas_receiver());
    pipeline
        .frame_where("the scene lit before the change", lit)
        .await;
    for _ in 0..SETTLE_FRAMES {
        let _ = pipeline.frame().await;
    }
    let writes_before = backend.write_count();

    pipeline.withhold_readback_polls(conditions.withheld_polls);
    if edits_live_scene {
        pipeline.update_scene(after).await;
    } else {
        pipeline.activate(after.id).await;
    }
    let mut frames = Vec::new();
    let mut settled_frames = 0;
    for _ in 0..MAX_WAIT_FRAMES {
        let frame = pipeline.frame().await;
        if settled(&frame) {
            settled_frames += 1;
        }
        frames.push(frame);
        if settled_frames > SETTLE_FRAMES {
            break;
        }
    }
    assert!(
        settled_frames > SETTLE_FRAMES,
        "the new shape never settled; last: {}",
        frames.last().map_or_else(String::new, frame_summary)
    );
    let device_writes = devices
        .iter()
        .map(|(output, device_id)| {
            (
                output.clone(),
                backend.writes_to_since(*device_id, writes_before),
            )
        })
        .collect();
    let shown_before = devices
        .iter()
        .map(|(output, device_id)| {
            (
                output.clone(),
                backend.last_write_to_within(*device_id, writes_before),
            )
        })
        .collect();
    Some(ShapeChangeRun {
        frames,
        device_writes,
        shown_before,
    })
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
const BLACK: [u8; 3] = [0, 0, 0];

/// How a scene comes to light a different set of LEDs.
#[derive(Clone, Copy, Debug)]
enum ShapeChangeTrigger {
    /// Another scene is activated.
    SceneSwitch,
    /// The live scene's own zone layout is edited.
    LiveEdit,
}

/// A single-zone scene before and after it gains a second output. Both show
/// the same red, so the kept output never has a reason to change.
fn single_zone_gaining_an_output(trigger: ShapeChangeTrigger) -> (Scene, Scene) {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let scene = |name: &str, outputs: Vec<Output>| {
        let mut scene = make_scene(name);
        scene.transition.duration_ms = 0;
        scene.zones = vec![solid_zone("Whole Rig", solid_id, RED, outputs)];
        scene.unassigned_behavior = UnassignedBehavior::Off;
        scene
    };
    let before = scene("One Output", vec![led_output("kept", 1)]);
    let after = match trigger {
        ShapeChangeTrigger::SceneSwitch => scene(
            "Two Outputs",
            vec![led_output("kept", 1), led_output("added", 1)],
        ),
        ShapeChangeTrigger::LiveEdit => {
            let mut edited = before.clone();
            edited.zones[0].layout.zones.push(led_output("added", 1));
            edited
        }
    };
    (before, after)
}

/// A single-zone scene that gains an output changes the shape of the LED
/// frame, so the first GPU sample for the new shape is in flight with no
/// published frame of that shape to hold. With nothing consuming the canvas
/// there is no CPU copy of it to sample either. The output the change did
/// not touch must keep its color on every published frame and on every frame
/// its device is sent, however late the sample lands and whether the change
/// was a scene switch or an edit of the live scene. The added output has no
/// color of its own until then: it is black, never another output's pixels.
#[tokio::test]
async fn single_zone_shape_change_keeps_untouched_leds_lit() {
    let cases = [
        (ShapeChangeTrigger::SceneSwitch, 0),
        (ShapeChangeTrigger::SceneSwitch, 3),
        (ShapeChangeTrigger::LiveEdit, 0),
        (ShapeChangeTrigger::LiveEdit, 3),
    ];
    let mut strays = Vec::new();
    for (trigger, withheld_polls) in cases {
        let (before, after) = single_zone_gaining_an_output(trigger);
        let Some(run) = run_shape_change(
            before,
            after,
            &[("kept", 1), ("added", 1)],
            ShapeChangeConditions {
                withheld_polls,
                scene_canvas_consumer: false,
            },
            |frame| zone_leds(frame, "kept") == Some(vec![RED]),
            |frame| zone_leds(frame, "added") == Some(vec![RED]),
        )
        .await
        else {
            return;
        };
        let case = format!("{trigger:?} with {withheld_polls} withheld readback polls");
        strays.extend(run.strays(&case, "kept", &[&[RED]]));
        strays.extend(run.strays(&case, "added", &[&[BLACK], &[RED]]));
        if withheld_polls > 0 && zone_leds(&run.frames[0], "added") != Some(vec![BLACK]) {
            strays.push(format!(
                "{case}: the added output has no sample on the frame of the change, \
                 but published {:?}",
                zone_leds(&run.frames[0], "added")
            ));
        }
    }
    assert_no_strays(&strays);
}

/// A canvas consumer keeps a canvas-sized CPU surface resident, so the frame
/// of a shape change samples it on the CPU while the GPU sample is in flight:
/// every output, the added one included, shows its real color at once.
#[tokio::test]
async fn single_zone_shape_change_samples_a_resident_canvas_at_once() {
    let (before, after) = single_zone_gaining_an_output(ShapeChangeTrigger::SceneSwitch);
    let Some(run) = run_shape_change(
        before,
        after,
        &[("kept", 1), ("added", 1)],
        ShapeChangeConditions {
            withheld_polls: 3,
            scene_canvas_consumer: true,
        },
        |frame| zone_leds(frame, "kept") == Some(vec![RED]),
        |frame| zone_leds(frame, "added") == Some(vec![RED]),
    )
    .await
    else {
        return;
    };
    let case = "with a resident canvas";
    let strays = [
        run.strays(case, "kept", &[&[RED]]),
        run.strays(case, "added", &[&[RED]]),
    ];
    assert_no_strays(&strays.into_iter().flatten().collect::<Vec<_>>());
}

/// A multi-zone scene samples each zone's own texture, which never reaches
/// the CPU. When one zone's output is reshaped, the other zone's output must
/// keep its color while the first sample for the new shape is in flight. The
/// reshaped output has no colors in its new shape until then, so it is black.
#[tokio::test]
async fn multi_zone_shape_change_keeps_untouched_leds_lit() {
    let registry = builtin_registry();
    let solid_id = builtin_effect_id(&registry, "solid_color");
    let mut strays = Vec::new();
    for withheld_polls in [0, 3] {
        let scene = |name: &str, reshaped_leds: u32| {
            let mut scene = make_scene(name);
            scene.transition.duration_ms = 0;
            scene.zones = vec![
                solid_zone("Kept", solid_id, RED, vec![led_output("kept", 1)]),
                solid_zone(
                    "Reshaped",
                    solid_id,
                    BLUE,
                    vec![led_output("reshaped", reshaped_leds)],
                ),
            ];
            scene.unassigned_behavior = UnassignedBehavior::Off;
            scene
        };
        let Some(run) = run_shape_change(
            scene("One LED", 1),
            scene("Four LEDs", 4),
            &[("kept", 1), ("reshaped", 4)],
            ShapeChangeConditions {
                withheld_polls,
                scene_canvas_consumer: false,
            },
            |frame| {
                zone_leds(frame, "kept") == Some(vec![RED])
                    && zone_leds(frame, "reshaped") == Some(vec![BLUE])
            },
            |frame| zone_leds(frame, "reshaped") == Some(vec![BLUE; 4]),
        )
        .await
        else {
            return;
        };
        let case = format!("with {withheld_polls} withheld readback polls");
        strays.extend(run.strays(&case, "kept", &[&[RED]]));
        strays.extend(run.strays(&case, "reshaped", &[&[BLACK; 4], &[BLUE; 4]]));
    }
    assert_no_strays(&strays);
}
