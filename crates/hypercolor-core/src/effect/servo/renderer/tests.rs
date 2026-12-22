use super::*;
use crate::config::paths::IsolatedUserDirs;
#[cfg(feature = "servo-gpu-import")]
use crate::effect::servo::set_servo_gpu_import_mode;
use crate::effect::servo::worker::{
    HARD_STALL_TIMEOUT, install_running_shared_worker, reset_shared_servo_worker_state,
    shutdown_shared_servo_worker,
    test_support::{
        SHARED_WORKER_STATE_TEST_LOCK, spawn_blocking_load_test_worker,
        spawn_contended_render_test_worker, spawn_load_test_worker, spawn_render_test_worker,
        spawn_test_worker, worker_client_from,
    },
};
use crate::effect::servo::worker_client::ServoPendingRenderTiming;
use hypercolor_types::audio::AudioData;
#[cfg(feature = "servo-gpu-import")]
use hypercolor_types::config::ServoGpuImportMode;
use hypercolor_types::effect::{
    ControlDefinition, ControlType, EffectCategory, EffectId, EffectSource,
};
use hypercolor_types::event::{
    InputButtonState, InputEvent, PointerScrollPhase, PointerScrollUnit, TimedInputEvent,
    TouchPhase,
};
use hypercolor_types::sensor::SystemSnapshot;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

static SILENCE: LazyLock<AudioData> = LazyLock::new(AudioData::silence);
static DEFAULT_INTERACTION: LazyLock<crate::input::InteractionData> =
    LazyLock::new(crate::input::InteractionData::default);
static EMPTY_SENSORS: LazyLock<SystemSnapshot> = LazyLock::new(SystemSnapshot::empty);
static SOFT_STALL_TELEMETRY_TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(Mutex::default);

/// Serializes every test that can record a soft stall.
///
/// Soft stalls land in a process-global counter, and any test that polls
/// an in-flight render bumps it once the render's age crosses
/// `soft_stall_timeout()`, whether the test sleeps on purpose or the
/// scheduler stalls it. The lock guards no data, so a panicking holder
/// corrupts nothing; recovering from poison keeps one failure from
/// cascading into every later soft-stall test.
fn soft_stall_telemetry_guard() -> MutexGuard<'static, ()> {
    SOFT_STALL_TELEMETRY_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

trait RenderFrameExt: EffectRenderer {
    fn render_frame(&mut self, input: &FrameInput<'_>) -> anyhow::Result<Canvas> {
        let mut canvas = Canvas::new(input.canvas_width, input.canvas_height);
        self.render_into(input, &mut canvas)?;
        Ok(canvas)
    }
}

impl<T: EffectRenderer + ?Sized> RenderFrameExt for T {}

fn apply_control(renderer: &mut ServoRenderer, name: &str, value: ControlValue) {
    let changes = [(hypercolor_types::control::ControlId::from(name), value)];
    renderer
        .apply_controls(&ControlDeltaBatch::new(
            hypercolor_types::control::SetRevision::default(),
            0,
            &changes,
        ))
        .expect("Servo renderer should accept admitted controls");
}

fn frame_input(delta_secs: f32) -> FrameInput<'static> {
    FrameInput {
        time_secs: 0.0,
        delta_secs,
        frame_number: 0,
        audio: &SILENCE,
        interaction: &DEFAULT_INTERACTION,
        screen: None,
        sensors: &EMPTY_SENSORS,
        sources: crate::effect::traits::FrameDataSources::default(),
        canvas_width: DEFAULT_CANVAS_WIDTH,
        canvas_height: DEFAULT_CANVAS_HEIGHT,
    }
}

fn frame_payload_value(frame_payloads: &[ServoFramePayload]) -> serde_json::Value {
    let payload = frame_payloads
        .first()
        .expect("render should include a frame payload");
    serde_json::from_str(payload.as_json()).expect("frame payload should be valid JSON")
}

fn custom_interaction(
    recent_keys: &[&str],
    pressed_keys: &[&str],
) -> crate::input::InteractionData {
    // Mirror producer behavior: distinct content gets a distinct generation
    // (real sources bump on every held-state change or delivered press).
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    (recent_keys, pressed_keys).hash(&mut hasher);
    crate::input::InteractionData {
        keyboard: crate::input::KeyboardData {
            pressed_keys: pressed_keys.iter().map(ToString::to_string).collect(),
            recent_keys: recent_keys.iter().map(ToString::to_string).collect(),
        },
        mouse: crate::input::MouseData::default(),
        generation: hasher.finish(),
        ..Default::default()
    }
}

fn timed_key(
    source_id: &str,
    key: &str,
    state: InputButtonState,
    seq: u64,
    repeat_count: u32,
) -> TimedInputEvent {
    TimedInputEvent {
        event: InputEvent::Key {
            source_id: source_id.into(),
            key: key.into(),
            state,
        },
        at_ms: seq * 10,
        seq,
        physical_code: None,
        repeat_count,
    }
}

fn timed_event(event: InputEvent, seq: u64) -> TimedInputEvent {
    TimedInputEvent {
        event,
        at_ms: seq * 10,
        seq,
        physical_code: None,
        repeat_count: 1,
    }
}

fn timed_line_scroll(source_id: &str, delta_line120: i64, seq: u64) -> TimedInputEvent {
    timed_event(
        InputEvent::PointerScroll {
            source_id: source_id.into(),
            delta_x_q16_16: 0,
            delta_y_q16_16: delta_line120 << 16,
            unit: PointerScrollUnit::Line120,
            phase: PointerScrollPhase::None,
            momentum_phase: PointerScrollPhase::None,
        },
        seq,
    )
}

fn custom_audio(rms_level: f32) -> AudioData {
    let mut audio = AudioData::silence();
    audio.rms_level = rms_level;
    audio
}

fn frame_input_with<'a>(
    delta_secs: f32,
    frame_number: u64,
    audio: &'a AudioData,
    interaction: &'a crate::input::InteractionData,
    canvas_width: u32,
    canvas_height: u32,
) -> FrameInput<'a> {
    FrameInput {
        time_secs: f64::from(delta_secs) * frame_number as f64,
        delta_secs,
        frame_number,
        audio,
        interaction,
        screen: None,
        sensors: &EMPTY_SENSORS,
        sources: crate::effect::traits::FrameDataSources::default(),
        canvas_width,
        canvas_height,
    }
}

fn solid_canvas(width: u32, height: u32, r: u8, g: u8, b: u8) -> Canvas {
    let mut canvas = Canvas::new(width, height);
    canvas.fill(Rgba::new(r, g, b, 255));
    canvas
}

fn wait_for_load_completion(renderer: &mut ServoRenderer) {
    for _ in 0..20 {
        renderer.poll_load_task();
        if renderer.load_task.is_none() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("Servo load task should complete");
}

/// An HTML effect on disk with the user directories claimed. Loading a page
/// writes a runtime copy to the cache, so a test that loads one needs both.
///
/// Field order matters: the claim clears its overrides before the directory
/// it pointed at is removed.
struct PageFixture {
    _dirs: Arc<IsolatedUserDirs>,
    _root: tempfile::TempDir,
    source_path: PathBuf,
}

fn page_fixture() -> PageFixture {
    let root = tempfile::tempdir().expect("temporary directory");
    let dirs = IsolatedUserDirs::claim(root.path());
    let source_path = root.path().join("effect.html");
    std::fs::write(&source_path, "<!doctype html><html><body></body></html>")
        .expect("write source html");
    PageFixture {
        _dirs: dirs,
        _root: root,
        source_path,
    }
}

fn html_metadata(path: PathBuf) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::from(Uuid::nil()),
        name: "HTML Test".to_owned(),
        author: "hypercolor".to_owned(),
        version: "0.1.0".to_owned(),
        description: "test".to_owned(),
        category: EffectCategory::Interactive,
        tags: Vec::new(),
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        source: EffectSource::Html { path },
        license: None,
    }
}

fn display_html_metadata(path: PathBuf) -> EffectMetadata {
    let mut metadata = html_metadata(path);
    metadata.category = EffectCategory::Display;
    metadata
}

fn attach_renderer_session(
    renderer: &mut ServoRenderer,
    worker: &crate::effect::servo::worker::ServoWorker,
) {
    let mut session = ServoSessionHandle::new(
        worker_client_from(worker),
        SessionConfig {
            render_width: DEFAULT_CANVAS_WIDTH,
            render_height: DEFAULT_CANVAS_HEIGHT,
            inject_engine_globals: true,
            producer_role: ServoProducerRole::SceneHtml,
        },
    )
    .expect("test session should initialize");
    session
        .load_html_with_console(
            std::path::Path::new("test.html"),
            crate::effect::console::EffectConsoleSource::verbatim("test", "test.html"),
        )
        .expect("test session should load");
    renderer.session = Some(session);
}

/// A failed page load and a hung render are the two states only a rebuild
/// gets a page out of, and the pool reads this to rebuild instead of
/// handing the renderer on.
#[test]
fn failed_load_or_hung_render_reports_the_renderer_failed() {
    let mut renderer = ServoRenderer::new();
    assert!(!renderer.has_failed());

    renderer.load_failed = Some("page did not load".to_owned());
    assert!(renderer.has_failed());

    renderer.load_failed = None;
    renderer.hard_stall = Some(ServoHardStall {
        executing: HARD_STALL_TIMEOUT,
    });
    assert!(renderer.has_failed());

    renderer.hard_stall = None;
    assert!(!renderer.has_failed());
}

#[test]
fn destroy_clears_renderer_state_without_shutting_down_shared_worker() {
    let (worker, stopped) = spawn_test_worker();

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.pending_scripts.push("tick()".to_owned());
    renderer
        .pending_frame_payloads
        .push(ServoFramePayload::from_json("{\"frame\":1}".to_owned()).expect("valid JSON"));
    renderer
        .controls
        .insert("speed".to_owned(), ControlValue::Float(1.0));
    renderer.html_source = Some(PathBuf::from("source.html"));
    renderer.html_resolved_path = Some(PathBuf::from("resolved.html"));
    renderer.runtime_html_path = Some(PathBuf::from("runtime.html"));
    renderer.warned_fallback_frame = true;
    renderer.warned_stalled_frame = true;
    renderer.warned_queued_render = true;
    renderer.hard_stall = Some(ServoHardStall {
        executing: HARD_STALL_TIMEOUT,
    });
    renderer.command_queue_saturated = true;
    renderer.include_audio_updates = false;
    renderer.host_driven_animation = true;
    renderer.queue_frame(&frame_input(1.0 / 30.0));
    renderer
        .session
        .as_mut()
        .expect("attached test session")
        .request_render_cpu(Vec::new())
        .expect("test render should queue");
    renderer.last_canvas = Some(solid_canvas(
        DEFAULT_CANVAS_WIDTH,
        DEFAULT_CANVAS_HEIGHT,
        1,
        2,
        3,
    ));

    renderer.destroy();

    assert!(!stopped.load(Ordering::SeqCst));
    assert!(renderer.session.is_none());
    assert!(renderer.pending_scripts.is_empty());
    assert!(renderer.pending_frame_payloads.is_empty());
    assert!(renderer.queued_frame.is_none());
    assert!(renderer.last_canvas.is_none());
    assert!(renderer.controls.is_empty());
    assert!(renderer.html_source.is_none());
    assert!(renderer.html_resolved_path.is_none());
    assert!(renderer.runtime_html_path.is_none());
    assert!(!renderer.initialized);
    assert!(!renderer.warned_fallback_frame);
    assert!(!renderer.warned_stalled_frame);
    assert!(!renderer.warned_queued_render);
    assert!(renderer.hard_stall.is_none());
    assert!(!renderer.command_queue_saturated);
    assert!(renderer.include_audio_updates);
    assert!(!renderer.include_sensor_updates);
    assert!(!renderer.host_driven_animation);

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn render_admission_stays_pending_while_a_frame_is_in_flight() {
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();
    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);

    let session = renderer.session.as_mut().expect("attached test session");
    session
        .request_render_cpu(Vec::new())
        .expect("first render should queue");
    render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first render command");

    assert!(matches!(
        session.reserve_render().expect("render admission"),
        crate::effect::servo::session::ServoRenderAdmission::Pending
    ));

    result_tx
        .send(Ok(solid_canvas(
            DEFAULT_CANVAS_WIDTH,
            DEFAULT_CANVAS_HEIGHT,
            1,
            2,
            3,
        )))
        .expect("first result should be delivered");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first result delivery ack");

    renderer.destroy();
    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn bootstrap_scripts_track_default_animation_cap_without_js_throttle() {
    let mut renderer = ServoRenderer::new();

    renderer.enqueue_bootstrap_scripts();

    assert_eq!(
        renderer.last_animation_fps_cap,
        Some(DEFAULT_EFFECT_FPS_CAP)
    );
    assert!(
        renderer
            .pending_scripts
            .iter()
            .all(|script| !script.contains("__hypercolorFpsCap"))
    );
    assert!(
        renderer
            .pending_scripts
            .iter()
            .all(|script| !script.contains("__hypercolorHostDrivenAnimation"))
    );
}

#[test]
fn display_bootstrap_marks_host_driven_animation() {
    let mut renderer = ServoRenderer::new();
    renderer.host_driven_animation = true;

    renderer.enqueue_bootstrap_scripts();

    assert!(
        renderer
            .pending_scripts
            .iter()
            .any(|script| script.contains("__hypercolorHostDrivenAnimation = true"))
    );
}

#[test]
fn display_animation_cadence_stays_fixed_at_30_fps() {
    let metadata = display_html_metadata(PathBuf::from("display.html"));

    assert_eq!(animation_cadence(&metadata), AnimationCadence::Fixed(30));
    assert_eq!(animation_cadence(&metadata).fps_cap(1.0 / 60.0), 30);
    assert_eq!(animation_cadence(&metadata).fps_cap(1.0 / 20.0), 30);
}

#[cfg(feature = "servo-gpu-import")]
#[test]
fn no_ready_gpu_cache_reuse_is_display_only() {
    let html = html_metadata(PathBuf::from("effect.html"));
    let display = display_html_metadata(PathBuf::from("display.html"));

    assert!(!should_reuse_cached_gpu_frame_on_no_ready(&html));
    assert!(should_reuse_cached_gpu_frame_on_no_ready(&display));
}

#[cfg(feature = "servo-gpu-import")]
#[test]
fn display_faces_submit_gpu_preferred_renders_when_import_is_on() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();
    set_servo_gpu_import_mode(ServoGpuImportMode::On);

    let (worker, render_rx, result_tx, delivered_rx, unload_rx, stopped) =
        spawn_render_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let metadata = display_html_metadata(source_path);
    let mut renderer = ServoRenderer::new();
    renderer
        .init_with_canvas_size(&metadata, 640, 480)
        .expect("renderer should queue initialization");
    wait_for_load_completion(&mut renderer);

    let output = renderer
        .render_output(&frame_input_with(
            1.0 / 60.0,
            1,
            &SILENCE,
            &DEFAULT_INTERACTION,
            640,
            480,
        ))
        .expect("display render should submit");
    assert!(matches!(output, EffectRenderOutput::Pending));

    let render = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("render command should be queued");
    assert!(render.prefer_gpu);
    assert!(render.reuse_cached_on_no_ready);
    assert_eq!(render.width, 640);
    assert_eq!(render.height, 480);

    result_tx
        .send(Ok(solid_canvas(640, 480, 1, 2, 3)))
        .expect("render result should send");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("render result should deliver");

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    set_servo_gpu_import_mode(ServoGpuImportMode::Off);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn sensor_updates_are_limited_to_sensor_aware_metadata() {
    let plain = html_metadata(PathBuf::from("bubble.html"));
    assert!(!plain.requires_sensors());

    let display = display_html_metadata(PathBuf::from("face.html"));
    assert!(!display.requires_sensors());

    let mut sensor_control = html_metadata(PathBuf::from("sensor.html"));
    sensor_control.category = EffectCategory::Display;
    sensor_control.controls.push(ControlDefinition {
        id: "targetSensor".to_owned(),
        name: "Sensor".to_owned(),
        kind: ControlKind::Sensor,
        control_type: ControlType::Dropdown,
        default_value: hypercolor_types::control::ControlValue::Enum("cpu_temp".to_owned()),
        min: None,
        max: None,
        step: None,
        labels: vec!["cpu_temp".to_owned()],
        group: None,
        tooltip: None,
        aspect_lock: None,
        preview_source: None,
        binding: None,
    });
    assert!(sensor_control.requires_sensors());
    assert_eq!(
        scoped_sensor_control_ids(&sensor_control),
        vec!["targetSensor".to_owned()]
    );

    let mut tagged = plain;
    tagged.tags.push("system-monitor".to_owned());
    assert!(tagged.requires_sensors());
    assert!(scoped_sensor_control_ids(&tagged).is_empty());
}

#[test]
fn interaction_updates_are_limited_to_interaction_aware_metadata() {
    let mut ambient = html_metadata(PathBuf::from("ambient.html"));
    ambient.category = EffectCategory::Ambient;
    assert!(!ambient.requires_interaction());

    let interactive = html_metadata(PathBuf::from("interactive.html"));
    assert!(interactive.requires_interaction());

    let mut tagged = ambient;
    tagged
        .tags
        .extend(["interactive", "input", "mouse", "keyboard"].map(ToOwned::to_owned));
    assert!(!tagged.requires_interaction());
}

#[test]
fn fixed_animation_cadence_waits_for_next_due_frame() {
    let cadence = AnimationCadence::Fixed(30);

    assert!(cadence.render_due(None, 0.0));
    assert!(!cadence.render_due(Some(0.0), 0.01));
    assert!(cadence.render_due(Some(0.0), 1.0 / 30.0));
    assert!(cadence.render_due(Some(0.0), 0.05));
}

#[test]
fn fixed_animation_cadence_stays_precise_after_long_uptime() {
    let cadence = AnimationCadence::Fixed(30);
    let last_submit = Duration::from_hours(60 * 24).as_secs_f64();

    assert!(!cadence.render_due(Some(last_submit), last_submit + 0.01));
    assert!(cadence.render_due(Some(last_submit), last_submit + 1.0 / 30.0));
}

#[test]
fn take_pending_scripts_preserves_capacity() {
    let mut renderer = ServoRenderer::new();
    renderer.pending_scripts = Vec::with_capacity(8);
    renderer.pending_scripts.push("tick()".to_owned());

    let capacity = renderer.pending_scripts.capacity();
    let scripts = renderer.take_pending_scripts();

    assert_eq!(scripts, vec!["tick()"]);
    assert!(renderer.pending_scripts.is_empty());
    assert!(renderer.pending_scripts.capacity() >= capacity);
}

#[test]
fn init_with_canvas_size_returns_before_servo_session_create_completes() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, unload_rx, stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let metadata = html_metadata(source_path);
    let mut renderer = ServoRenderer::new();
    let started_at = Instant::now();
    renderer
        .init_with_canvas_size(&metadata, 640, 480)
        .expect("renderer should queue initialization");

    assert!(started_at.elapsed() < Duration::from_millis(50));
    assert!(renderer.load_task.is_some());
    assert!(renderer.session.is_none());

    let load = load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");
    assert_eq!(load.width, 640);
    assert_eq!(load.height, 480);

    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);
    assert!(renderer.session.is_some());

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn a_page_that_is_still_loading_has_nothing_to_draw() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, unload_rx, stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let metadata = html_metadata(source_path);
    let mut renderer = ServoRenderer::new();
    renderer
        .init_with_canvas_size(&metadata, 640, 480)
        .expect("renderer should queue initialization");

    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");

    let audio = custom_audio(0.5);
    let interaction = custom_interaction(&[], &[]);
    let input = frame_input_with(1.0 / 30.0, 7, &audio, &interaction, 4, 3);
    let mut target = solid_canvas(1, 1, 9, 9, 9);
    let started_at = Instant::now();

    renderer
        .render_into(&input, &mut target)
        .expect("a render should succeed while the Servo load is pending");

    assert!(started_at.elapsed() < Duration::from_millis(20));
    assert!(renderer.load_task.is_some());
    assert!(renderer.session.is_none());
    assert_eq!(target.width(), 4);
    assert_eq!(target.height(), 3);
    assert_eq!(target.get_pixel(0, 0), Rgba::TRANSPARENT);
    assert_draws_nothing_yet(&mut renderer, &input);

    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);
    assert_draws_nothing_yet(&mut renderer, &input);

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

/// Whatever consumer asks, a page without a frame hands its layer none.
fn assert_draws_nothing_yet(renderer: &mut ServoRenderer, input: &FrameInput<'_>) {
    let gpu = renderer.render_output(input).expect("render");
    assert!(matches!(gpu, EffectRenderOutput::Pending), "{gpu:?}");
    let cpu = renderer.render_cpu_output(input).expect("render");
    assert!(matches!(cpu, EffectRenderOutput::Pending), "{cpu:?}");
}

#[test]
fn init_with_canvas_size_reuses_previous_canvas_while_new_effect_loads() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, unload_rx, stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let metadata = html_metadata(source_path);
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    renderer.last_canvas = Some(solid_canvas(640, 480, 12, 34, 56));

    renderer
        .init_with_canvas_size(&metadata, 640, 480)
        .expect("renderer should queue initialization");

    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");

    let input = frame_input_with(1.0 / 30.0, 1, &SILENCE, &DEFAULT_INTERACTION, 640, 480);
    let mut target = Canvas::new(640, 480);
    renderer
        .render_into(&input, &mut target)
        .expect("render should reuse the previous completed frame");

    assert_eq!(target.get_pixel(0, 0), Rgba::new(12, 34, 56, 255));

    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn renderer_warms_from_load_start_until_the_new_page_renders_its_first_frame() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, unload_rx, stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let mut renderer = ServoRenderer::new();
    assert!(
        !renderer.is_warming(),
        "an uninitialized renderer has nothing to warm"
    );
    renderer.park();

    // A reload keeps the previous page's canvas on screen, so the canvas
    // alone must not read as warm.
    renderer.initialized = true;
    renderer.last_canvas = Some(solid_canvas(640, 480, 12, 34, 56));
    renderer
        .init_with_canvas_size(&html_metadata(source_path), 640, 480)
        .expect("renderer should queue initialization");
    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");
    assert!(renderer.is_warming(), "a loading page is warming");

    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);
    assert!(renderer.session.is_some());
    assert!(
        renderer.is_warming(),
        "a loaded page stays warming until its first frame lands"
    );
    renderer.park();

    renderer.accept_completed_canvas(solid_canvas(640, 480, 1, 2, 3), false);
    assert!(
        !renderer.is_warming(),
        "the first completed frame ends warming"
    );

    renderer.destroy();
    assert!(!renderer.is_warming());
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn presented_frames_count_only_frames_the_current_page_completed() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, unload_rx, stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    renderer.last_canvas = Some(solid_canvas(640, 480, 12, 34, 56));
    renderer
        .init_with_canvas_size(&html_metadata(source_path), 640, 480)
        .expect("renderer should queue initialization");
    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");

    let input = frame_input_with(1.0 / 30.0, 1, &SILENCE, &DEFAULT_INTERACTION, 640, 480);
    let mut target = Canvas::new(640, 480);
    renderer
        .render_into(&input, &mut target)
        .expect("render should reuse the previous page's canvas");
    assert_eq!(target.get_pixel(0, 0), Rgba::new(12, 34, 56, 255));
    assert_eq!(
        renderer.presented_frames(),
        0,
        "the previous page's retained canvas is not a presented frame"
    );

    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);
    assert_eq!(renderer.presented_frames(), 0);

    renderer.accept_completed_canvas(solid_canvas(640, 480, 1, 2, 3), false);
    renderer.accept_completed_canvas(solid_canvas(640, 480, 4, 5, 6), false);
    assert_eq!(renderer.presented_frames(), 2);

    renderer.destroy();
    assert_eq!(renderer.presented_frames(), 0);
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

/// A session lost before its first frame ends warming without counting a
/// load failure, and no frame can follow, so its layer draws nothing from
/// then on instead of waiting. Only the presented-frame count tells that
/// state apart from a rendered page.
#[test]
fn a_session_lost_before_its_first_frame_presents_nothing() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, release_tx, _unload_rx, _stopped) = spawn_blocking_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let mut renderer = ServoRenderer::new();
    renderer
        .init_with_canvas_size(&html_metadata(source_path), 640, 480)
        .expect("renderer should queue initialization");
    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued asynchronously");
    release_tx.send(()).expect("release create-session");
    wait_for_load_completion(&mut renderer);
    assert!(renderer.is_warming());

    renderer.handle_poll_error(anyhow::anyhow!("Servo worker disconnected mid-render"));

    assert!(
        renderer.session.is_none(),
        "a fatal poll error drops the session"
    );
    assert!(!renderer.is_warming(), "a lost session no longer warms");
    assert_eq!(renderer.presented_frames(), 0);
    let input = frame_input_with(1.0 / 30.0, 7, &SILENCE, &DEFAULT_INTERACTION, 640, 480);
    let mut target = Canvas::new(640, 480);
    renderer
        .render_into(&input, &mut target)
        .expect("a lost session still renders");
    assert_eq!(target.get_pixel(0, 0), Rgba::TRANSPARENT);
    let output = renderer.render_output(&input).expect("render");
    assert!(
        matches!(output, EffectRenderOutput::Cpu(_)),
        "nothing is pending: {output:?}"
    );

    renderer.destroy();
    reset_shared_servo_worker_state();
}

#[test]
fn destroy_discards_completed_load_task_before_it_is_polled() {
    let (worker, load_rx, unload_rx, stopped) = spawn_load_test_worker();
    let mut session = ServoSessionHandle::new(
        worker_client_from(&worker),
        SessionConfig {
            render_width: 640,
            render_height: 480,
            inject_engine_globals: true,
            producer_role: ServoProducerRole::SceneHtml,
        },
    )
    .expect("test session should initialize");

    load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("create-session command should be queued");
    session
        .load_html_with_console(
            std::path::Path::new("test.html"),
            crate::effect::console::EffectConsoleSource::verbatim("test", "test.html"),
        )
        .expect("test session should load");

    let (response_tx, response_rx) = std::sync::mpsc::sync_channel(1);
    response_tx
        .send(Ok(LoadedServoSession {
            session,
            runtime_source: PathBuf::from("runtime.html"),
            runtime_html_path: None,
        }))
        .expect("completed load should queue");

    let mut renderer = ServoRenderer::new();
    renderer.load_task = Some(ServoLoadTask {
        response_rx,
        shared: Arc::new(Mutex::new(ServoLoadTaskState { canceled: false })),
        started_at: Instant::now(),
    });

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("completed background load should be detached during destroy");

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn init_with_canvas_size_loads_servo_page_at_target_resolution() {
    let _lock = SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    let (worker, load_rx, unload_rx, stopped) = spawn_load_test_worker();
    install_running_shared_worker(worker);

    let page = page_fixture();
    let source_path = page.source_path.clone();

    let metadata = html_metadata(source_path);
    let mut renderer = ServoRenderer::new();
    renderer
        .init_with_canvas_size(&metadata, 640, 480)
        .expect("renderer should initialize");

    let load = load_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("load command should be recorded");
    assert_eq!(load.width, 640);
    assert_eq!(load.height, 480);
    wait_for_load_completion(&mut renderer);
    assert!(
        renderer
            .pending_scripts
            .iter()
            .any(|script| script.contains("window.engine.width = 640"))
    );
    assert!(
        renderer
            .pending_scripts
            .iter()
            .any(|script| script.contains("window.engine.height = 480"))
    );

    renderer.destroy();
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload test worker");

    shutdown_shared_servo_worker().expect("shared worker shutdown should succeed");
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn frame_payloads_track_animation_cap_without_js_throttle() {
    let mut renderer = ServoRenderer::new();
    renderer.enqueue_bootstrap_scripts();
    renderer.pending_scripts.clear();

    renderer.enqueue_frame_payloads(&frame_input(1.0 / 30.0));
    assert_eq!(renderer.last_animation_fps_cap, Some(30));
    assert!(renderer.pending_scripts.is_empty());
    assert_eq!(renderer.pending_frame_payloads.len(), 1);

    renderer.pending_scripts.clear();
    renderer.pending_frame_payloads.clear();
    renderer.enqueue_frame_payloads(&frame_input(1.0 / 15.0));
    assert_eq!(renderer.last_animation_fps_cap, Some(20));
    assert!(
        renderer
            .pending_scripts
            .first()
            .is_some_and(|script| script.starts_with("window.__hypercolorApplyFrameTiming("))
    );
    assert!(renderer.pending_frame_payloads.is_empty());
}

#[test]
fn host_driven_frames_use_fast_host_script_without_payload() {
    let mut renderer = ServoRenderer::new();
    renderer.host_driven_animation = true;
    renderer.include_audio_updates = false;
    let mut input = frame_input(1.0 / 30.0);
    input.time_secs = 2.5;

    renderer.enqueue_frame_payloads(&input);

    assert!(renderer.pending_frame_payloads.is_empty());
    let script = renderer
        .pending_scripts
        .first()
        .expect("host-driven frame should queue a fast script");
    assert!(script.starts_with("window.__hypercolorApplyHostFrame(2.5,"));
    assert!(
        renderer
            .pending_scripts
            .iter()
            .all(|script| !script.contains("window.__hypercolorRenderHostFrame"))
    );
    assert!(
        renderer
            .pending_scripts
            .iter()
            .all(|script| !script.contains("instance.render("))
    );
}

#[test]
fn raf_driven_capture_frames_publish_timing_without_host_render() {
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    let mut input = frame_input(1.0 / 30.0);
    input.time_secs = 2.5;
    input.frame_number = 75;

    renderer.enqueue_frame_payloads(&input);

    assert!(renderer.pending_frame_payloads.is_empty());
    let script = renderer
        .pending_scripts
        .first()
        .expect("RAF-driven capture frame should publish host timing");
    assert!(script.starts_with("window.__hypercolorApplyFrameTiming(2.5,"));
    assert!(!script.contains("__hypercolorApplyHostFrame"));
}

#[test]
fn host_driven_control_updates_still_use_full_payload() {
    let mut renderer = ServoRenderer::new();
    renderer.host_driven_animation = true;
    renderer.include_audio_updates = false;
    apply_control(&mut renderer, "speed", ControlValue::Float(0.75));

    renderer.enqueue_frame_payloads(&frame_input(1.0 / 30.0));

    assert!(renderer.pending_scripts.is_empty());
    assert_eq!(
        frame_payload_value(&renderer.pending_frame_payloads)["renderHostFrame"],
        serde_json::json!(true)
    );
    assert_eq!(
        frame_payload_value(&renderer.pending_frame_payloads)["controls"]["speed"],
        serde_json::json!(0.75)
    );
}

#[test]
fn display_frame_payloads_keep_fixed_animation_cap() {
    let mut renderer = ServoRenderer::new();
    renderer.animation_cadence = AnimationCadence::Fixed(30);
    renderer.host_driven_animation = true;
    renderer.include_audio_updates = false;
    renderer.enqueue_bootstrap_scripts();
    renderer.pending_scripts.clear();

    renderer.enqueue_frame_payloads(&frame_input(1.0 / 60.0));

    assert_eq!(renderer.last_animation_fps_cap, Some(30));
    assert!(renderer.pending_frame_payloads.is_empty());
    assert!(
        renderer
            .pending_scripts
            .first()
            .is_some_and(|script| script.starts_with("window.__hypercolorApplyHostFrame("))
    );
}

#[test]
fn html_effects_use_the_platform_animation_driver() {
    let html = html_metadata(PathBuf::from("effect.html"));
    let display = display_html_metadata(PathBuf::from("display.html"));
    let mut webgl = html_metadata(PathBuf::from("webgl.html"));
    let mut canvas2d = html_metadata(PathBuf::from("canvas2d.html"));
    webgl.tags.push("webgl".to_owned());
    canvas2d.tags.push("canvas2d".to_owned());

    assert!(host_driven_animation(&html));
    assert!(host_driven_animation(&display));
    assert_eq!(host_driven_animation(&webgl), cfg!(target_os = "macos"));
    assert_eq!(host_driven_animation(&canvas2d), cfg!(target_os = "macos"));
}

#[test]
fn soft_stall_timeout_tracks_active_animation_cap() {
    let mut renderer = ServoRenderer::new();

    assert_eq!(
        renderer.soft_stall_timeout(),
        FpsTier::Medium
            .frame_interval()
            .mul_f32(SOFT_STALL_FRAME_INTERVALS as f32)
    );

    renderer.last_animation_fps_cap = Some(60);
    assert_eq!(
        renderer.soft_stall_timeout(),
        FpsTier::Full
            .frame_interval()
            .mul_f32(SOFT_STALL_FRAME_INTERVALS as f32)
    );

    renderer.last_animation_fps_cap = Some(10);
    assert_eq!(
        renderer.soft_stall_timeout(),
        FpsTier::Minimal
            .frame_interval()
            .mul_f32(SOFT_STALL_FRAME_INTERVALS as f32)
    );
}

#[test]
fn poll_in_flight_render_marks_soft_stall_before_hard_timeout() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();
    let baseline_stalls = crate::effect::servo::servo_telemetry_snapshot().soft_stalls_total;

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.last_animation_fps_cap = Some(60);
    renderer.last_canvas = Some(solid_canvas(
        DEFAULT_CANVAS_WIDTH,
        DEFAULT_CANVAS_HEIGHT,
        20,
        40,
        60,
    ));
    renderer
        .session
        .as_mut()
        .expect("attached test session")
        .request_render_cpu(Vec::new())
        .expect("test render should queue");
    let _ = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("render command");

    thread::sleep(renderer.soft_stall_timeout() + Duration::from_millis(25));
    renderer.poll_in_flight_render();

    assert!(renderer.warned_stalled_frame);
    assert_eq!(
        crate::effect::servo::servo_telemetry_snapshot().soft_stalls_total,
        baseline_stalls + 1
    );

    renderer.poll_in_flight_render();
    assert_eq!(
        crate::effect::servo::servo_telemetry_snapshot().soft_stalls_total,
        baseline_stalls + 1
    );

    result_tx
        .send(Ok(solid_canvas(
            DEFAULT_CANVAS_WIDTH,
            DEFAULT_CANVAS_HEIGHT,
            1,
            1,
            1,
        )))
        .expect("cleanup render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("cleanup result delivery ack");

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn poll_in_flight_render_clears_stall_warning_after_completed_frame() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.last_animation_fps_cap = Some(60);
    renderer.last_canvas = Some(solid_canvas(
        DEFAULT_CANVAS_WIDTH,
        DEFAULT_CANVAS_HEIGHT,
        20,
        40,
        60,
    ));
    renderer
        .session
        .as_mut()
        .expect("attached test session")
        .request_render_cpu(Vec::new())
        .expect("test render should queue");
    let _ = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("render command");

    thread::sleep(renderer.soft_stall_timeout() + Duration::from_millis(25));
    renderer.poll_in_flight_render();
    assert!(renderer.warned_stalled_frame);

    result_tx
        .send(Ok(solid_canvas(
            DEFAULT_CANVAS_WIDTH,
            DEFAULT_CANVAS_HEIGHT,
            9,
            8,
            7,
        )))
        .expect("completed render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("completed result delivery ack");

    renderer.poll_in_flight_render();

    assert!(!renderer.warned_stalled_frame);
    assert_eq!(
        renderer
            .last_canvas
            .as_ref()
            .expect("completed frame")
            .get_pixel(0, 0),
        Rgba::new(9, 8, 7, 255)
    );

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

fn executing_render(executing: Duration) -> ServoPendingRenderTiming {
    ServoPendingRenderTiming {
        queue_wait: Duration::ZERO,
        executing: Some(executing),
    }
}

#[test]
fn hard_stalled_render_surfaces_an_error_until_a_frame_completes() {
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    renderer.update_stall_state(
        Some(executing_render(
            HARD_STALL_TIMEOUT + Duration::from_millis(1),
        )),
        Duration::from_millis(50),
    );
    let mut target = Canvas::new(DEFAULT_CANVAS_WIDTH, DEFAULT_CANVAS_HEIGHT);

    let error = renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect_err("hard-stalled renders must reach the effect error seam");
    assert!(error.to_string().contains("hard-stalled after 501ms"));
    renderer.update_stall_state(
        Some(executing_render(
            HARD_STALL_TIMEOUT + Duration::from_millis(300),
        )),
        Duration::from_millis(50),
    );
    let repeated = renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect_err("hard-stalled renders remain degraded until recovery");
    assert_eq!(repeated.to_string(), error.to_string());

    renderer.handle_poll_error(anyhow::anyhow!("render failed after the stall"));
    let after_error = renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect_err("a failed render is not hard-stall recovery");
    assert_eq!(after_error.to_string(), error.to_string());

    renderer.accept_completed_canvas(
        solid_canvas(DEFAULT_CANVAS_WIDTH, DEFAULT_CANVAS_HEIGHT, 4, 5, 6),
        false,
    );

    assert!(renderer.hard_stall.is_none());
    assert!(
        renderer
            .render_into(&frame_input(1.0 / 60.0), &mut target)
            .is_ok()
    );
}

#[test]
fn queue_wait_alone_never_hard_stalls_a_render() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    let mut target = Canvas::new(DEFAULT_CANVAS_WIDTH, DEFAULT_CANVAS_HEIGHT);

    // The rehearsal that motivated this split: a render queued 1069ms
    // behind five display faces' page loads, then ran normally.
    renderer.update_stall_state(
        Some(ServoPendingRenderTiming {
            queue_wait: Duration::from_millis(1069),
            executing: None,
        }),
        Duration::from_millis(50),
    );
    assert!(renderer.hard_stall.is_none());
    assert!(renderer.warned_queued_render);
    assert!(
        renderer.warned_stalled_frame,
        "a queued frame is still late"
    );
    renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect("queue wait must not reach the effect error seam");

    renderer.update_stall_state(
        Some(ServoPendingRenderTiming {
            queue_wait: Duration::from_millis(1069),
            executing: Some(Duration::from_millis(40)),
        }),
        Duration::from_millis(50),
    );
    assert!(renderer.hard_stall.is_none());
    renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect("a render that started recently is not stalled");

    renderer.update_stall_state(
        Some(ServoPendingRenderTiming {
            queue_wait: Duration::from_millis(1069),
            executing: Some(HARD_STALL_TIMEOUT + Duration::from_millis(1)),
        }),
        Duration::from_millis(50),
    );
    let error = renderer
        .render_into(&frame_input(1.0 / 60.0), &mut target)
        .expect_err("a started render past the budget is hard-stalled");
    assert!(
        error.to_string().contains("hard-stalled after 501ms"),
        "the reported stall excludes queue wait: {error}"
    );
}

#[test]
fn render_queued_behind_a_slow_command_is_not_stalled_until_it_starts() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let contended = spawn_contended_render_test_worker();
    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &contended.worker);
    renderer.initialized = true;
    renderer.last_canvas = Some(solid_canvas(
        DEFAULT_CANVAS_WIDTH,
        DEFAULT_CANVAS_HEIGHT,
        20,
        40,
        60,
    ));

    // A second session's page load holds the shared worker.
    let neighbor_client = worker_client_from(&contended.worker);
    let neighbor = thread::spawn(move || {
        let mut session = ServoSessionHandle::new(
            neighbor_client,
            SessionConfig {
                render_width: DEFAULT_CANVAS_WIDTH,
                render_height: DEFAULT_CANVAS_HEIGHT,
                inject_engine_globals: false,
                producer_role: ServoProducerRole::DisplayFaceHtml,
            },
        )
        .expect("neighbor session should initialize");
        session
            .load_url("about:blank")
            .expect("neighbor page should load once released");
        session
    });
    contended
        .slow_load_started
        .recv_timeout(Duration::from_secs(2))
        .expect("the neighbor's page load should occupy the worker");

    renderer
        .session
        .as_mut()
        .expect("attached test session")
        .request_render_cpu(Vec::new())
        .expect("render should queue behind the page load");
    thread::sleep(HARD_STALL_TIMEOUT + Duration::from_millis(100));
    renderer.poll_in_flight_render();

    let queued = renderer
        .session
        .as_ref()
        .and_then(ServoSessionHandle::pending_render_timing)
        .expect("the render is still in flight");
    assert!(queued.executing.is_none(), "the worker never started it");
    assert!(queued.queue_wait > HARD_STALL_TIMEOUT);
    assert!(renderer.hard_stall.is_none());
    assert!(renderer.warned_queued_render);
    renderer
        .fail_if_render_degraded()
        .expect("a render waiting on the worker is not degraded");

    let released_at = Instant::now();
    contended
        .release_slow_load
        .send(())
        .expect("release the neighbor's page load");
    let neighbor = neighbor.join().expect("neighbor thread should finish");
    contended
        .render_started
        .recv_timeout(Duration::from_secs(2))
        .expect("the worker should start the queued render");

    // The render now runs and never finishes: the protection still trips.
    thread::sleep(HARD_STALL_TIMEOUT + Duration::from_millis(100));
    renderer.poll_in_flight_render();
    let error = renderer
        .fail_if_render_degraded()
        .expect_err("a started render that stops progressing is hard-stalled");
    assert!(error.to_string().contains("hard-stalled"));
    let stall = renderer.hard_stall.expect("hard stall recorded");
    assert!(stall.executing >= HARD_STALL_TIMEOUT);
    assert!(
        stall.executing <= released_at.elapsed(),
        "the stall clock starts when the worker starts the render, not at submission"
    );

    contended
        .render_result
        .send(Ok(solid_canvas(
            DEFAULT_CANVAS_WIDTH,
            DEFAULT_CANVAS_HEIGHT,
            9,
            8,
            7,
        )))
        .expect("finish the wedged render");
    contended
        .render_delivered
        .recv_timeout(Duration::from_secs(2))
        .expect("render result delivery ack");
    renderer.poll_in_flight_render();
    assert!(renderer.hard_stall.is_none());
    assert!(!renderer.warned_queued_render);
    renderer
        .fail_if_render_degraded()
        .expect("a completed frame clears the stall");

    neighbor.close().expect("neighbor session should close");
    renderer.destroy();
    let stopped = Arc::clone(&contended.stopped);
    drop(contended);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn frame_payloads_skip_near_tier_jitter_updates() {
    let mut renderer = ServoRenderer::new();
    renderer.enqueue_bootstrap_scripts();
    renderer.pending_scripts.clear();

    renderer.enqueue_frame_payloads(&frame_input(1.0 / 60.0));
    assert_eq!(renderer.last_animation_fps_cap, Some(60));
    assert!(renderer.pending_scripts.is_empty());
    assert_eq!(renderer.pending_frame_payloads.len(), 1);

    renderer.pending_scripts.clear();
    renderer.pending_frame_payloads.clear();
    renderer.enqueue_frame_payloads(&frame_input(1.0 / 58.0));
    assert_eq!(renderer.last_animation_fps_cap, Some(60));
    assert!(
        renderer
            .pending_scripts
            .first()
            .is_some_and(|script| script.starts_with("window.__hypercolorApplyFrameTiming("))
    );
    assert!(renderer.pending_frame_payloads.is_empty());
}

#[test]
fn frame_payloads_skip_unchanged_input_updates() {
    let mut renderer = ServoRenderer::new();
    renderer.include_interaction_updates = true;

    renderer.enqueue_frame_payloads(&frame_input(1.0 / 30.0));
    let first_payload = frame_payload_value(&renderer.pending_frame_payloads);
    assert!(first_payload["interaction"].is_object());

    renderer.pending_scripts.clear();
    renderer.pending_frame_payloads.clear();
    renderer.enqueue_frame_payloads(&frame_input(1.0 / 30.0));
    assert!(
        renderer
            .pending_scripts
            .first()
            .is_some_and(|script| script.starts_with("window.__hypercolorApplyFrameTiming("))
    );
    assert!(renderer.pending_frame_payloads.is_empty());
}

#[test]
fn render_into_without_completed_frame_draws_nothing() {
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;

    let audio = custom_audio(0.5);
    let interaction = custom_interaction(&[], &[]);
    let input = frame_input_with(1.0 / 30.0, 7, &audio, &interaction, 4, 3);
    let mut target = Canvas::new(1, 1);

    renderer
        .render_into(&input, &mut target)
        .expect("a render without a frame should succeed");

    assert_eq!(target.width(), 4);
    assert_eq!(target.height(), 3);
    assert_eq!(target.get_pixel(0, 0), Rgba::TRANSPARENT);
    assert_eq!(target.get_pixel(3, 2), Rgba::TRANSPARENT);
}

#[test]
fn render_into_ignores_completed_frame_with_stale_dimensions() {
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    renderer.last_canvas = Some(Canvas::new(2, 2));

    let audio = custom_audio(0.5);
    let interaction = custom_interaction(&[], &[]);
    let input = frame_input_with(1.0 / 30.0, 7, &audio, &interaction, 4, 3);
    let mut target = Canvas::new(1, 1);

    renderer
        .render_into(&input, &mut target)
        .expect("a render without a frame should succeed");

    assert_eq!(target.width(), 4);
    assert_eq!(target.height(), 3);
    assert_eq!(target.get_pixel(0, 0), Rgba::TRANSPARENT);
}

#[test]
fn render_into_copies_completed_frame_into_existing_target_storage() {
    let mut renderer = ServoRenderer::new();
    renderer.initialized = true;
    renderer.last_canvas = Some(solid_canvas(4, 3, 9, 8, 7));

    let audio = custom_audio(0.5);
    let interaction = custom_interaction(&[], &[]);
    let input = frame_input_with(1.0 / 30.0, 7, &audio, &interaction, 4, 3);
    let mut target = Canvas::new(4, 3);
    let target_ptr = target.as_rgba_bytes().as_ptr();

    renderer
        .render_into(&input, &mut target)
        .expect("completed frame render should succeed");

    assert_eq!(target.as_rgba_bytes().as_ptr(), target_ptr);
    assert_eq!(target.get_pixel(0, 0), Rgba::new(9, 8, 7, 255));
    assert_eq!(target.get_pixel(3, 2), Rgba::new(9, 8, 7, 255));
}

#[test]
fn queued_frames_submit_latest_state_after_in_flight_render_finishes() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.include_interaction_updates = true;
    renderer.enqueue_bootstrap_scripts();
    apply_control(&mut renderer, "speed", ControlValue::Float(0.25));

    let first_audio = custom_audio(0.1);
    let mut first_interaction = custom_interaction(&["a"], &["a"]);
    first_interaction.batch.events = vec![timed_key("host", "a", InputButtonState::Pressed, 1, 1)];
    let first_frame = frame_input_with(1.0 / 30.0, 1, &first_audio, &first_interaction, 320, 200);

    let first_output = renderer.render_frame(&first_frame).expect("first frame");
    assert_eq!(first_output.width(), 320);
    assert_eq!(first_output.height(), 200);

    let first_render = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first render command");
    assert_eq!(first_render.width, 320);
    assert_eq!(first_render.height, 200);
    let bootstrap = first_render
        .scripts
        .first()
        .expect("first render should include bootstrap script");
    assert!(bootstrap.contains("window.__hypercolorApplyFramePayload = function(payload)"));
    assert!(first_render.scripts.iter().all(|script| {
        !script
            .trim_start()
            .starts_with("window.__hypercolorApplyFramePayload(")
    }));
    let first_payload = frame_payload_value(&first_render.frame_payloads);
    assert_eq!(first_payload["controls"]["speed"], serde_json::json!(0.25));

    apply_control(&mut renderer, "speed", ControlValue::Float(0.75));
    let second_audio = custom_audio(0.6);
    let mut second_interaction = custom_interaction(&["b"], &["b"]);
    second_interaction.batch.events = vec![timed_key("host", "b", InputButtonState::Pressed, 2, 1)];
    let second_frame =
        frame_input_with(1.0 / 15.0, 2, &second_audio, &second_interaction, 640, 360);
    renderer.render_frame(&second_frame).expect("second frame");
    assert!(render_rx.recv_timeout(Duration::from_millis(20)).is_err());

    let mut third_interaction = custom_interaction(&["c"], &["c"]);
    third_interaction.batch.events = vec![timed_key("host", "c", InputButtonState::Pressed, 3, 1)];
    let third_frame = frame_input_with(1.0 / 15.0, 3, &second_audio, &third_interaction, 640, 360);
    renderer.render_frame(&third_frame).expect("third frame");
    assert!(render_rx.recv_timeout(Duration::from_millis(20)).is_err());

    result_tx
        .send(Ok(solid_canvas(640, 360, 9, 8, 7)))
        .expect("first result should be delivered");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first result delivery ack");

    let resumed_output = renderer.render_frame(&third_frame).expect("resumed frame");
    assert_eq!(resumed_output.get_pixel(0, 0), Rgba::new(9, 8, 7, 255));

    let second_render = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("second render command");
    assert_eq!(second_render.width, 640);
    assert_eq!(second_render.height, 360);
    assert!(
        second_render
            .scripts
            .iter()
            .all(|script| !script.contains("__hypercolorFpsCap"))
    );
    let second_payload = frame_payload_value(&second_render.frame_payloads);
    assert_eq!(second_payload["canvas"]["width"], serde_json::json!(640));
    assert_eq!(second_payload["controls"]["speed"], serde_json::json!(0.75));
    let recent_keys = second_payload["interaction"]["keyboard"]["recent"]
        .as_array()
        .expect("recent keys should be an array");
    assert!(recent_keys.contains(&serde_json::json!("b")));
    assert!(recent_keys.contains(&serde_json::json!("c")));
    assert_eq!(
        second_payload["interaction"]["mouse"]["down"],
        serde_json::json!(false)
    );

    result_tx
        .send(Ok(solid_canvas(640, 360, 1, 1, 1)))
        .expect("cleanup render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("cleanup result delivery ack");

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn queued_frames_do_not_retain_undemanded_input_domains() {
    let audio = custom_audio(0.8);
    let interaction = custom_interaction(&["space"], &["space"]);
    let screen = crate::input::SyntheticScreenPublisher::surface(
        crate::input::screen::PixelExtent::new(8, 6).expect("fixture extent is non-empty"),
    )
    .publish_rgba(&[0_u8; 8 * 6 * 4]);
    let mut sensors = SystemSnapshot::empty();
    sensors.cpu_loads = vec![10.0, 20.0, 30.0];
    let media = hypercolor_types::media::MediaState {
        track: "heavy-track".to_owned(),
        art_data_url: Some("data:image/jpeg;base64,payload".to_owned()),
        ..Default::default()
    };
    let net = hypercolor_types::net::NetStats {
        iface: "ethernet-test".to_owned(),
        ..Default::default()
    };
    let lighting = hypercolor_types::lighting::LightingState {
        effect_names: vec!["large-lighting-state".to_owned()],
        ..Default::default()
    };
    let surfaces = pad_surfaces(hypercolor_types::device::DeviceId::new(), 0.5);
    let input = FrameInput {
        time_secs: 1.0,
        delta_secs: 1.0 / 30.0,
        frame_number: 30,
        audio: &audio,
        interaction: &interaction,
        screen: Some(&screen),
        sensors: &sensors,
        sources: crate::effect::traits::FrameDataSources {
            input_availability: crate::effect::traits::InputSourceAvailability::default(),
            media: Some(&media),
            media_time: None,
            net: Some(&net),
            lighting: Some(&lighting),
            device_surfaces: Some(&surfaces),
        },
        canvas_width: 320,
        canvas_height: 200,
    };
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;

    renderer.queue_frame(&input);

    let queued = renderer.queued_frame.as_ref().expect("queued frame");
    assert_eq!(queued.retained_input_domains(), [false; 7]);
    assert!(queued.queued_device_surfaces().is_none());
}

fn pad_surfaces(
    device: hypercolor_types::device::DeviceId,
    x: f32,
) -> crate::spatial::DeviceSurfaceMap {
    use hypercolor_types::spatial::{
        Corner, EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    };

    let layout = SpatialLayout {
        id: "pad".into(),
        name: "Pad".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![Output {
            id: "pad".into(),
            name: "Pad".into(),
            device_id: "blocks:pad".into(),
            zone_name: None,
            position: NormalizedPosition::new(x, 0.5),
            size: NormalizedPosition::new(0.2, 0.2),
            rotation: 0.0,
            scale: 1.0,
            orientation: None,
            topology: LedTopology::Matrix {
                width: 15,
                height: 15,
                serpentine: false,
                start_corner: Corner::TopLeft,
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
        }],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    crate::spatial::DeviceSurfaceMap::from_layout(&layout, |_| Some(device))
}

#[test]
fn queued_frames_map_superseded_touches_with_the_newest_placement() {
    let pad = hypercolor_types::device::DeviceId::new();
    let audio = custom_audio(0.0);
    let mut first_interaction = custom_interaction(&[], &[]);
    first_interaction.batch.events = vec![TimedInputEvent {
        event: InputEvent::Touch {
            source_id: "device:pad".into(),
            device_id: pad,
            contact: 0,
            phase: TouchPhase::Began,
            x_q16_16: 1 << 15,
            y_q16_16: 1 << 15,
            pressure_q16_16: 1 << 15,
            segment: None,
        },
        at_ms: 5,
        seq: 1,
        physical_code: None,
        repeat_count: 1,
    }];
    let second_interaction = custom_interaction(&[], &[]);
    let old_place = pad_surfaces(pad, 0.25);
    let new_place = pad_surfaces(pad, 0.75);
    let mut first = frame_input_with(1.0 / 30.0, 1, &audio, &first_interaction, 320, 200);
    first.sources.device_surfaces = Some(&old_place);
    let mut second = frame_input_with(1.0 / 30.0, 2, &audio, &second_interaction, 320, 200);
    second.sources.device_surfaces = Some(&new_place);
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    renderer.include_interaction_updates = true;

    renderer.queue_frame(&first);
    renderer.queue_frame(&second);

    let queued = renderer.queued_frame.as_ref().expect("queued frame");
    assert_eq!(queued.queued_device_surfaces(), Some(&new_place));
    let interaction = queued.queued_interaction().expect("demanded interaction");
    assert_eq!(
        interaction.batch.events.len(),
        1,
        "the superseded touch edge survives"
    );

    let payload = renderer
        .runtime
        .frame_payload_json(
            &queued.as_frame_input(),
            &HashMap::new(),
            crate::effect::lightscript::LightScriptFrameUpdateOptions {
                include_audio: false,
                include_screen: false,
                include_sensors: false,
                include_interaction: true,
                include_media: false,
                include_net: false,
                include_lighting: false,
                emit_frame_timing: false,
                render_host_frame: false,
                selected_sensor_labels: None,
            },
        )
        .expect("touch edge emits");
    let payload: serde_json::Value = serde_json::from_str(&payload).expect("valid payload");
    let touch = &payload["interaction"]["events"][0];
    assert_eq!(touch["kind"], "touch");
    assert_eq!(touch["phase"], "began");
    let nx = touch["canvas"]["nx"]
        .as_f64()
        .expect("placed touch has a canvas point");
    assert!(
        (nx - 0.75).abs() < 1.0e-6,
        "mapped with the newest placement, got {nx}"
    );
}

#[test]
fn queued_frames_merge_recent_keys_from_superseded_inputs() {
    let audio = custom_audio(0.0);
    let mut first_interaction = custom_interaction(&["ghost"], &["a", "b"]);
    first_interaction.batch.events = vec![
        timed_key("host", "a", InputButtonState::Pressed, 1, 1),
        timed_key("host", "b", InputButtonState::Pressed, 2, 1),
    ];
    let mut second_interaction = custom_interaction(&["stale"], &["a", "c"]);
    second_interaction.batch.events = vec![
        timed_key("host", "a", InputButtonState::Pressed, 3, 1),
        timed_key("host", "c", InputButtonState::Pressed, 4, 1),
    ];
    let first = frame_input_with(1.0 / 30.0, 1, &audio, &first_interaction, 320, 200);
    let second = frame_input_with(1.0 / 30.0, 2, &audio, &second_interaction, 320, 200);
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    renderer.include_interaction_updates = true;

    renderer.queue_frame(&first);
    renderer.queue_frame(&second);

    let queued = renderer.queued_frame.as_ref().expect("queued frame");
    let interaction = queued.queued_interaction().expect("demanded interaction");
    assert_eq!(interaction.keyboard.pressed_keys, ["a", "c"]);
    assert_eq!(interaction.keyboard.recent_keys, ["a", "b", "a", "c"]);
}

#[test]
fn queued_macos_transition_keeps_canonical_edges_and_latest_state() {
    let audio = custom_audio(0.0);
    let mut first_interaction = custom_interaction(&["legacy-a"], &["a"]);
    first_interaction.batch.events = vec![timed_key(
        "host:macos",
        "a",
        InputButtonState::Pressed,
        1,
        1,
    )];
    let mut second_interaction = custom_interaction(&["legacy-b"], &["b"]);
    second_interaction.batch.events = vec![
        timed_key("host:macos", "a", InputButtonState::Released, 2, 1),
        timed_key("host:macos", "b", InputButtonState::Pressed, 3, 1),
    ];
    let first = frame_input_with(1.0 / 60.0, 1, &audio, &first_interaction, 320, 200);
    let second = frame_input_with(1.0 / 60.0, 2, &audio, &second_interaction, 320, 200);
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    renderer.include_interaction_updates = true;

    renderer.queue_frame(&first);
    renderer.queue_frame(&second);

    let interaction = renderer
        .queued_frame
        .as_ref()
        .and_then(QueuedFrameInput::queued_interaction)
        .expect("coalesced macOS interaction");
    assert_eq!(interaction.keyboard.pressed_keys, ["b"]);
    assert_eq!(interaction.keyboard.recent_keys, ["a", "b"]);
    assert_eq!(
        interaction
            .batch
            .events
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

#[test]
fn queued_frames_append_event_batches_from_superseded_inputs() {
    let audio = custom_audio(0.0);
    let mut first_interaction = custom_interaction(&[], &[]);
    first_interaction.batch.events = vec![
        timed_key("test", "a", InputButtonState::Pressed, 1, 2),
        timed_event(
            InputEvent::MouseButton {
                source_id: "test".into(),
                button: "left".into(),
                state: InputButtonState::Pressed,
            },
            2,
        ),
        timed_line_scroll("test", 120, 3),
        timed_key("test", "a", InputButtonState::Released, 4, 1),
    ];
    first_interaction.batch.scroll.line120_y_q16_16 = 120 << 16;
    let mut second_interaction = custom_interaction(&[], &[]);
    second_interaction.batch.events = vec![
        timed_key("test", "a", InputButtonState::Pressed, 5, 4),
        timed_event(
            InputEvent::MouseButton {
                source_id: "test".into(),
                button: "left".into(),
                state: InputButtonState::Released,
            },
            6,
        ),
        timed_line_scroll("test", -240, 7),
    ];
    second_interaction.batch.scroll.line120_y_q16_16 = -240 << 16;

    let first = frame_input_with(1.0 / 30.0, 1, &audio, &first_interaction, 320, 200);
    let second = frame_input_with(1.0 / 30.0, 2, &audio, &second_interaction, 320, 200);
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    renderer.include_interaction_updates = true;

    renderer.queue_frame(&first);
    renderer.queue_frame(&second);

    let queued = renderer.queued_frame.as_ref().expect("queued frame");
    let interaction = queued.queued_interaction().expect("demanded interaction");
    let seqs = interaction
        .batch
        .events
        .iter()
        .map(|event| event.seq)
        .collect::<Vec<_>>();
    assert_eq!(seqs, [1, 2, 3, 4, 5, 6, 7], "ordering survives coalescing");
    assert_eq!(
        interaction
            .batch
            .events
            .iter()
            .map(|event| event.repeat_count)
            .collect::<Vec<_>>(),
        [2, 1, 1, 1, 4, 1, 1],
        "repeat multiplicity survives coalescing"
    );
    assert_eq!(interaction.keyboard.recent_keys, ["a", "a"]);
    assert_eq!(
        interaction.batch.scroll.line120_y_q16_16,
        -120 << 16,
        "scroll travel sums"
    );
}

#[test]
fn prolonged_frame_coalescing_bounds_legacy_recents_to_retained_events() {
    let audio = custom_audio(0.0);
    let mut renderer = ServoRenderer::new();
    renderer.include_audio_updates = false;
    renderer.include_interaction_updates = true;

    for frame_number in 0_u64..6 {
        let held = format!("held-{frame_number}");
        let mut interaction = custom_interaction(&["ghost"], &[]);
        interaction.keyboard.pressed_keys.push(held);
        interaction.batch.events = (0_u64..100)
            .map(|offset| {
                let seq = frame_number * 100 + offset;
                timed_key(
                    &format!("host-{}", frame_number / 2),
                    &format!("key-{seq}"),
                    InputButtonState::Pressed,
                    seq,
                    1,
                )
            })
            .collect();
        let input = frame_input_with(1.0 / 60.0, frame_number, &audio, &interaction, 320, 200);
        renderer.queue_frame(&input);
    }

    let interaction = renderer
        .queued_frame
        .as_ref()
        .and_then(QueuedFrameInput::queued_interaction)
        .expect("coalesced interaction");
    let retained_seqs = interaction
        .batch
        .events
        .iter()
        .map(|event| event.seq)
        .collect::<Vec<_>>();
    let retained_keys = interaction
        .batch
        .events
        .iter()
        .filter_map(|event| match &event.event {
            InputEvent::Key {
                key,
                state: InputButtonState::Pressed,
                ..
            } => Some(key.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(retained_seqs, (344_u64..600).collect::<Vec<_>>());
    assert_eq!(interaction.batch.dropped_events, 344);
    assert_eq!(interaction.keyboard.recent_keys, retained_keys);
    assert_eq!(
        interaction.keyboard.recent_keys.len(),
        crate::input::InteractionBatch::MAX_EVENTS
    );
    assert_eq!(interaction.keyboard.pressed_keys, ["held-5"]);
    assert!(
        !interaction
            .keyboard
            .recent_keys
            .iter()
            .any(|key| key == "ghost")
    );
}

#[test]
fn queue_saturation_preserves_runtime_deltas_until_admission() {
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();
    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.include_interaction_updates = true;
    renderer
        .pending_scripts
        .push("persistent-control".to_owned());
    let reservations = renderer
        .session
        .as_ref()
        .expect("attached session")
        .reserve_all_render_capacity()
        .expect("test should exhaust render admission");
    let audio = custom_audio(0.0);
    let mut old_source = custom_interaction(&["ghost-old"], &["legacy-old"]);
    old_source.batch.events = vec![
        timed_key("host-v1", "legacy-old", InputButtonState::Pressed, 1, 1),
        timed_event(
            InputEvent::MouseButton {
                source_id: "host-v1".into(),
                button: "left".into(),
                state: InputButtonState::Pressed,
            },
            2,
        ),
        timed_line_scroll("host-v1", 120, 3),
    ];
    old_source.batch.scroll.line120_y_q16_16 = 120 << 16;
    let old_frame = frame_input_with(1.0 / 60.0, 3, &audio, &old_source, 320, 200);

    let error = renderer
        .render_frame(&old_frame)
        .expect_err("saturated render admission should report degradation");
    assert!(error.to_string().contains("render queue is saturated"));

    let mut new_source = custom_interaction(&["ghost-new"], &["legacy-new"]);
    new_source.mouse.buttons.push("right".into());
    new_source.mouse.down = true;
    new_source.mouse.norm_x = 0.75;
    new_source.mouse.norm_y = 0.25;
    new_source.mouse.mode = crate::input::PointerMode::Virtual;
    new_source.mouse.injected = true;
    new_source.batch.events = vec![
        timed_key("host-v1", "legacy-old", InputButtonState::Released, 4, 1),
        timed_key("host-v2", "legacy-new", InputButtonState::Pressed, 5, 3),
        timed_event(
            InputEvent::MouseButton {
                source_id: "host-v2".into(),
                button: "right".into(),
                state: InputButtonState::Pressed,
            },
            6,
        ),
    ];
    let new_frame = frame_input_with(1.0 / 60.0, 4, &audio, &new_source, 320, 200);
    let error = renderer
        .render_frame(&new_frame)
        .expect_err("replacement frame should remain retained while saturated");
    assert!(error.to_string().contains("render queue is saturated"));
    assert_eq!(renderer.pending_scripts, ["persistent-control"]);
    assert!(renderer.pending_frame_payloads.is_empty());
    let queued = renderer.queued_frame.as_ref().expect("latest queued frame");
    assert_eq!(queued.queued_frame_number(), 4);
    let interaction = queued.queued_interaction().expect("queued interaction");
    assert_eq!(interaction.keyboard.pressed_keys, ["legacy-new"]);
    assert_eq!(
        interaction.keyboard.recent_keys,
        ["legacy-old", "legacy-new"]
    );
    assert_eq!(
        interaction
            .batch
            .events
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(interaction.batch.scroll.line120_y_q16_16, 120 << 16);
    assert_eq!(interaction.mouse.buttons, ["right"]);
    assert!(interaction.mouse.injected);
    assert!(render_rx.try_recv().is_err());

    drop(reservations);
    let mut ready_interaction = custom_interaction(&["ghost-ready"], &["legacy-new"]);
    ready_interaction.mouse.clone_from(&new_source.mouse);
    let ready_frame = frame_input_with(1.0 / 60.0, 5, &audio, &ready_interaction, 320, 200);
    renderer
        .render_frame(&ready_frame)
        .expect("the retained frame should submit when capacity returns");
    let command = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("retained render command");
    assert_eq!(command.scripts, ["persistent-control"]);
    let payload = frame_payload_value(&command.frame_payloads);
    assert_eq!(
        payload["interaction"]["events"]
            .as_array()
            .expect("ordered event payload")
            .iter()
            .map(|event| event["seq"].as_u64().expect("event sequence"))
            .collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        payload["interaction"]["keyboard"]["recent"],
        serde_json::json!(["legacy-old", "legacy-new"])
    );
    assert_eq!(
        payload["interaction"]["mouse"]["down"],
        serde_json::json!(true)
    );

    result_tx
        .send(Ok(solid_canvas(320, 200, 1, 2, 3)))
        .expect("render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("render delivery");
    renderer.destroy();
    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn render_into_reuses_last_completed_canvas_while_next_servo_frame_is_pending() {
    let _soft_stall_guard = soft_stall_telemetry_guard();
    let (worker, render_rx, result_tx, delivered_rx, _unload_rx, stopped) =
        spawn_render_test_worker();

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.enqueue_bootstrap_scripts();

    let interaction = custom_interaction(&[], &[]);
    let audio = custom_audio(0.0);
    let frame = frame_input_with(1.0 / 30.0, 1, &audio, &interaction, 320, 200);

    renderer.render_frame(&frame).expect("initial frame");
    let _ = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first render command");

    result_tx
        .send(Ok(solid_canvas(320, 200, 20, 40, 60)))
        .expect("first result should be delivered");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first result delivery ack");

    let first_completed = renderer.render_frame(&frame).expect("completed frame");
    assert_eq!(first_completed.get_pixel(0, 0), Rgba::new(20, 40, 60, 255));
    let _ = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("second render command");

    let reused = renderer.render_frame(&frame).expect("reused frame");
    assert_eq!(reused.get_pixel(0, 0), Rgba::new(20, 40, 60, 255));
    assert!(render_rx.recv_timeout(Duration::from_millis(20)).is_err());

    result_tx
        .send(Ok(solid_canvas(320, 200, 1, 1, 1)))
        .expect("cleanup render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("cleanup result delivery ack");

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn destroy_detaches_in_flight_render_before_unloading_worker_page() {
    let (worker, render_rx, result_tx, delivered_rx, unload_rx, stopped) =
        spawn_render_test_worker();

    let mut renderer = ServoRenderer::new();
    attach_renderer_session(&mut renderer, &worker);
    renderer.initialized = true;
    renderer.enqueue_bootstrap_scripts();

    let interaction = custom_interaction(&[], &[]);
    let audio = custom_audio(0.0);
    let frame = frame_input_with(1.0 / 30.0, 1, &audio, &interaction, 320, 200);

    renderer.render_frame(&frame).expect("initial frame");
    let _ = render_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("first render command");

    let started_at = std::time::Instant::now();

    renderer.destroy();

    assert!(started_at.elapsed() < Duration::from_millis(20));
    assert!(unload_rx.recv_timeout(Duration::from_millis(20)).is_err());
    result_tx
        .send(Ok(solid_canvas(
            DEFAULT_CANVAS_WIDTH,
            DEFAULT_CANVAS_HEIGHT,
            7,
            8,
            9,
        )))
        .expect("cleanup render result");
    delivered_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("cleanup result delivery ack");
    unload_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("destroy should unload the active Servo page");

    drop(worker);
    assert!(stopped.load(Ordering::SeqCst));
}
