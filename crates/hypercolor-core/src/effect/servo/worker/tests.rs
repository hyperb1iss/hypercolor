use super::super::telemetry::servo_telemetry_snapshot;
use super::super::worker_client::{ServoRenderStart, ServoWorkerLost};
use super::*;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TryRecvError;

fn queued_render_command(
    session_id: ServoSessionId,
    script: &str,
) -> (WorkerCommand, mpsc::Receiver<Result<EffectRenderOutput>>) {
    queued_render_command_with_role(session_id, ServoProducerRole::SceneHtml, script)
}

fn queued_render_command_with_role(
    session_id: ServoSessionId,
    producer_role: ServoProducerRole,
    script: &str,
) -> (WorkerCommand, mpsc::Receiver<Result<EffectRenderOutput>>) {
    let (response_tx, response_rx) = mpsc::sync_channel(1);
    (
        WorkerCommand::Render {
            session_id,
            producer_role,
            scripts: vec![script.to_owned()],
            frame_payloads: Vec::new(),
            width: 320,
            height: 200,
            mode: ServoRenderMode::Cpu,
            submitted_at: Instant::now(),
            started: ServoRenderStart::default(),
            response_tx,
        },
        response_rx,
    )
}

fn no_page_loads(_: ServoSessionId) -> bool {
    false
}

#[test]
fn combined_script_appends_frame_payloads_through_stable_adapter() {
    let scripts = vec!["window.__hypercolorApplyFramePayload = function(payload) {};".to_owned()];
    let frame_payloads = vec![
        ServoFramePayload::from_json("{\"canvas\":{\"width\":320}}".to_owned())
            .expect("valid JSON object"),
    ];
    let mut buffer = String::new();

    combined_script(&mut buffer, &scripts, &frame_payloads);

    assert_eq!(
        buffer,
        concat!(
            "window.__hypercolorApplyFramePayload = function(payload) {};\n",
            "window.__hypercolorApplyFramePayload({\"canvas\":{\"width\":320}});\n"
        )
    );
    let adapter_index = buffer
        .find("window.__hypercolorApplyFramePayload = function")
        .expect("adapter assignment should be present");
    let delivery_index = buffer
        .find("window.__hypercolorApplyFramePayload({")
        .expect("payload delivery should be present");
    assert!(adapter_index < delivery_index);
}

#[test]
fn frame_payload_requires_json_object() {
    assert!(ServoFramePayload::from_json("not json".to_owned()).is_err());
    assert!(ServoFramePayload::from_json("[]".to_owned()).is_err());
    assert!(ServoFramePayload::from_json("null".to_owned()).is_err());
    assert!(ServoFramePayload::from_json("\"text\"".to_owned()).is_err());
    assert!(ServoFramePayload::from_json("{\"ok\":true}".to_owned()).is_ok());
}

#[test]
fn frame_payload_preserves_serialization_and_escapes_js_line_separators() {
    let payload = ServoFramePayload::from_json(
        "{ \"z\": 1, \"text\":\"line\u{2028}middle\u{2029}end\" }".to_owned(),
    )
    .expect("valid JSON object");

    assert_eq!(
        payload.as_json(),
        "{ \"z\": 1, \"text\":\"line\\u2028middle\\u2029end\" }"
    );
}

#[test]
fn scheduler_coalesces_redundant_renders_by_session() {
    let mut scheduler = ServoWorkerScheduler::default();
    let before = servo_telemetry_snapshot();
    let session_id = ServoSessionId(42);
    let (first, first_rx) = queued_render_command(session_id, "old()");
    let (second, second_rx) = queued_render_command(session_id, "new()");

    scheduler.push(first);
    scheduler.push(second);

    let superseded = first_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("superseded render should receive a response");
    assert!(superseded.is_err());
    let after = servo_telemetry_snapshot();
    assert!(after.render_superseded_total > before.render_superseded_total);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected latest render work");
    };
    assert_eq!(render.session_id, session_id);
    assert_eq!(render.scripts, vec!["new()"]);
    assert_eq!(render.width, 320);
    assert_eq!(render.height, 200);
    assert!(matches!(second_rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(scheduler.next(no_page_loads).is_none());
    assert!(scheduler.is_empty());
}

#[test]
fn scheduler_keeps_one_fair_render_slot_per_session() {
    let mut scheduler = ServoWorkerScheduler::default();
    let first_session = ServoSessionId(1);
    let second_session = ServoSessionId(2);
    let (first, first_rx) = queued_render_command(first_session, "first-old()");
    let (second, _second_rx) = queued_render_command(second_session, "second()");
    let (latest_first, _latest_first_rx) = queued_render_command(first_session, "first-new()");

    scheduler.push(first);
    scheduler.push(second);
    scheduler.push(latest_first);

    let superseded = first_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("superseded render should receive a response");
    assert!(superseded.is_err());

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected first session render");
    };
    assert_eq!(render.session_id, first_session);
    assert_eq!(render.scripts, vec!["first-new()"]);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected second session render");
    };
    assert_eq!(render.session_id, second_session);
    assert_eq!(render.scripts, vec!["second()"]);

    assert!(scheduler.next(no_page_loads).is_none());
}

#[test]
fn scheduler_bounds_heavy_session_churn_to_one_slot() {
    let mut scheduler = ServoWorkerScheduler::default();
    let display_session = ServoSessionId(1);
    let led_session = ServoSessionId(2);
    let (display, display_rx) = queued_render_command(display_session, "display-face-0()");
    let (led, led_rx) = queued_render_command(led_session, "led-html()");
    let mut superseded_receivers = vec![display_rx];
    let mut latest_display_rx = None;

    scheduler.push(display);
    scheduler.push(led);
    for frame in 1..=64 {
        if let Some(rx) = latest_display_rx.take() {
            superseded_receivers.push(rx);
        }
        let script = format!("display-face-{frame}()");
        let (display, display_rx) = queued_render_command(display_session, &script);
        scheduler.push(display);
        latest_display_rx = Some(display_rx);
    }

    for rx in superseded_receivers {
        let superseded = rx
            .recv_timeout(Duration::from_millis(100))
            .expect("superseded display render should receive a response");
        assert!(superseded.is_err());
    }

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected latest display render");
    };
    assert_eq!(render.session_id, display_session);
    assert_eq!(render.scripts, vec!["display-face-64()"]);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected led render after display slot");
    };
    assert_eq!(render.session_id, led_session);
    assert_eq!(render.scripts, vec!["led-html()"]);
    assert!(matches!(led_rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(scheduler.next(no_page_loads).is_none());
}

#[test]
fn scheduler_preserves_lifecycle_command_order() {
    let mut scheduler = ServoWorkerScheduler::default();
    let (create_tx, _create_rx) = mpsc::sync_channel(1);
    let (render, _render_rx) = queued_render_command(ServoSessionId(7), "tick()");
    let (shutdown_tx, _shutdown_rx) = mpsc::sync_channel(1);

    scheduler.push(WorkerCommand::CreateSession {
        session_id: ServoSessionId(7),
        producer_role: ServoProducerRole::SceneHtml,
        width: 320,
        height: 200,
        response_tx: create_tx,
    });
    scheduler.push(render);
    scheduler.push(WorkerCommand::Shutdown {
        response_tx: shutdown_tx,
    });

    assert!(matches!(
        scheduler.next(no_page_loads),
        Some(ScheduledServoWork::Command(
            WorkerCommand::CreateSession { .. }
        ))
    ));
    assert!(matches!(
        scheduler.next(no_page_loads),
        Some(ScheduledServoWork::Render(PendingRenderCommand { .. }))
    ));
    assert!(matches!(
        scheduler.next(no_page_loads),
        Some(ScheduledServoWork::Command(WorkerCommand::Shutdown { .. }))
    ));
    assert!(scheduler.next(no_page_loads).is_none());
}

#[test]
fn scheduler_alternates_scene_and_display_render_lanes_before_barrier() {
    let mut scheduler = ServoWorkerScheduler::default();
    let scene_a = ServoSessionId(1);
    let scene_b = ServoSessionId(2);
    let display = ServoSessionId(3);

    let (scene_first, _scene_first_rx) =
        queued_render_command_with_role(scene_a, ServoProducerRole::SceneHtml, "scene-a()");
    let (scene_second, _scene_second_rx) =
        queued_render_command_with_role(scene_b, ServoProducerRole::SceneHtml, "scene-b()");
    let (display_work, _display_rx) =
        queued_render_command_with_role(display, ServoProducerRole::DisplayFaceHtml, "display()");

    scheduler.push(scene_first);
    scheduler.push(scene_second);
    scheduler.push(display_work);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected first scene render");
    };
    assert_eq!(render.session_id, scene_a);
    assert_eq!(render.producer_role, ServoProducerRole::SceneHtml);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected display render to alternate after scene lane");
    };
    assert_eq!(render.session_id, display);
    assert_eq!(render.producer_role, ServoProducerRole::DisplayFaceHtml);

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected remaining scene render");
    };
    assert_eq!(render.session_id, scene_b);
    assert_eq!(render.producer_role, ServoProducerRole::SceneHtml);
    assert!(scheduler.next(no_page_loads).is_none());
}

#[cfg(feature = "servo-gpu-import")]
#[test]
fn cached_gpu_frame_reuse_requires_policy_no_ready_and_matching_size() {
    assert!(can_reuse_cached_gpu_frame(
        true,
        false,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        480,
        480,
        480,
        480
    ));
    assert!(!can_reuse_cached_gpu_frame(
        true, false, 1, 480, 480, 480, 480
    ));
    assert!(!can_reuse_cached_gpu_frame(
        false,
        false,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        480,
        480,
        480,
        480
    ));
    assert!(!can_reuse_cached_gpu_frame(
        true,
        true,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        480,
        480,
        480,
        480
    ));
    assert!(!can_reuse_cached_gpu_frame(
        true,
        false,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        480,
        480,
        640,
        480
    ));
    assert!(!can_reuse_cached_gpu_frame(
        true,
        false,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        480,
        480,
        480,
        640
    ));
}

#[test]
fn scheduler_treats_lifecycle_commands_as_render_barriers() {
    let mut scheduler = ServoWorkerScheduler::default();
    let session_id = ServoSessionId(7);
    let (old_render, old_rx) = queued_render_command(session_id, "old()");
    let (destroy_tx, _destroy_rx) = mpsc::sync_channel(1);
    let (new_render, new_rx) = queued_render_command(session_id, "new()");

    scheduler.push(old_render);
    scheduler.push(WorkerCommand::DestroySession {
        session_id,
        response_tx: destroy_tx,
    });
    scheduler.push(new_render);

    assert!(matches!(old_rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(new_rx.try_recv(), Err(TryRecvError::Empty)));

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected old render before destroy");
    };
    assert_eq!(render.scripts, vec!["old()"]);

    assert!(matches!(
        scheduler.next(no_page_loads),
        Some(ScheduledServoWork::Command(
            WorkerCommand::DestroySession { .. }
        ))
    ));

    let Some(ScheduledServoWork::Render(render)) = scheduler.next(no_page_loads) else {
        panic!("expected new render after destroy");
    };
    assert_eq!(render.scripts, vec!["new()"]);

    assert!(scheduler.next(no_page_loads).is_none());
}

#[test]
fn work_for_a_loading_page_keeps_its_order_and_lets_the_rest_pass() {
    let mut scheduler = ServoWorkerScheduler::default();
    let loading = ServoSessionId(1);
    let drawing = ServoSessionId(2);
    let (busy_tx, _busy_rx) = mpsc::sync_channel(1);
    let (destroy_tx, _destroy_rx) = mpsc::sync_channel(1);
    let (held, _held_rx) = queued_render_command(loading, "held()");
    let (first, _first_rx) = queued_render_command(drawing, "first()");
    let (second, _second_rx) = queued_render_command(drawing, "second()");
    let render_of = |work| match work {
        Some(ScheduledServoWork::Render(render)) => render.scripts.concat(),
        _ => panic!("expected a render"),
    };

    scheduler.push(first);
    scheduler.push(WorkerCommand::CheckPageBusy {
        session_id: loading,
        response_tx: busy_tx,
    });
    scheduler.push(held);
    scheduler.push(second);

    let is_loading = |session_id| session_id == loading;
    assert_eq!(render_of(scheduler.next(is_loading)), "first()");
    assert_eq!(render_of(scheduler.next(is_loading)), "second()");
    assert!(scheduler.next(is_loading).is_none());
    assert!(!scheduler.is_empty(), "the page still has work to come");

    assert!(matches!(
        scheduler.next(no_page_loads),
        Some(ScheduledServoWork::Command(
            WorkerCommand::CheckPageBusy { .. }
        ))
    ));
    scheduler.push(WorkerCommand::DestroySession {
        session_id: loading,
        response_tx: destroy_tx,
    });
    assert!(
        matches!(
            scheduler.next(is_loading),
            Some(ScheduledServoWork::Command(
                WorkerCommand::DestroySession { .. }
            ))
        ),
        "closing a page does not wait for it to load"
    );
    assert_eq!(render_of(scheduler.next(no_page_loads)), "held()");
    assert!(scheduler.is_empty());
}

#[test]
fn only_a_lost_worker_is_fatal_whatever_an_error_says() {
    let lost = || anyhow::Error::from(ServoWorkerLost::new("the worker thread exited"));
    assert!(servo_worker_is_fatal_error(&lost()));
    assert!(servo_worker_is_fatal_error(
        &lost().context("failed to load the page")
    ));

    // Addresses and console output reach these messages from the page.
    for about_one_page in [
        "http://disconnected.local/ is at home",
        "timed out waiting for Servo page load after 10000ms",
        "timed out waiting for Servo page load completion; recent console: disconnected",
        "javascript evaluation failed: TypeError: boom",
    ] {
        assert!(
            !servo_worker_is_fatal_error(&anyhow!(about_one_page)),
            "{about_one_page}"
        );
    }
}

#[test]
fn soft_frame_failures_do_not_gate_worker_acquisition() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();
    let frame_error = anyhow!("javascript evaluation failed: TypeError: boom");

    for _ in 0..3 {
        poison_shared_servo_worker_if_fatal("Servo frame render failed", &frame_error);
    }

    assert!(shared_worker_acquisition_allowed());
    reset_shared_servo_worker_state();
}

#[test]
fn post_readback_gl_errors_reject_the_candidate() {
    assert!(super::readback::validate_post_readback_gl_errors(&[]).is_ok());

    let error = super::readback::validate_post_readback_gl_errors(&[0x0506])
        .expect_err("GL errors after read_pixels must reject the candidate");

    assert!(error.to_string().contains("0x506"));
}

#[test]
fn cached_canvas_reuse_waits_for_settled_no_ready_frames() {
    let cached = Canvas::new(320, 200);

    assert!(!can_reuse_cached_canvas(
        false,
        0,
        1,
        Some(&cached),
        320,
        200
    ));
    assert!(can_reuse_cached_canvas(
        false,
        0,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        Some(&cached),
        320,
        200
    ));
    assert!(!can_reuse_cached_canvas(
        false,
        1,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        Some(&cached),
        320,
        200
    ));
    assert!(!can_reuse_cached_canvas(
        true,
        0,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        Some(&cached),
        320,
        200
    ));
}

#[test]
fn cached_canvas_reuse_requires_matching_dimensions() {
    let cached = Canvas::new(320, 200);

    assert!(!can_reuse_cached_canvas(
        false,
        0,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        Some(&cached),
        640,
        360
    ));
    assert!(!can_reuse_cached_canvas(
        false,
        0,
        STATIC_CANVAS_REUSE_NO_READY_FRAMES,
        None,
        320,
        200
    ));
}

#[test]
fn transparent_startup_readback_reuse_is_bounded() {
    use hypercolor_types::canvas::Rgba;

    let mut cached = Canvas::new(320, 200);
    cached.fill(Rgba::new(12, 34, 56, 255));
    let transparent = Canvas::from_vec(vec![0; 320 * 200 * 4], 320, 200);
    let mut visible = Canvas::new(320, 200);
    visible.fill(Rgba::new(12, 34, 56, 255));

    assert!(should_reuse_cached_canvas_after_transparent_readback(
        TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES,
        Some(&cached),
        &transparent,
        320,
        200
    ));
    assert!(!should_reuse_cached_canvas_after_transparent_readback(
        TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES + 1,
        Some(&cached),
        &transparent,
        320,
        200
    ));
    assert!(!should_reuse_cached_canvas_after_transparent_readback(
        TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES,
        Some(&cached),
        &visible,
        320,
        200
    ));
    assert!(!should_reuse_cached_canvas_after_transparent_readback(
        TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES,
        Some(&cached),
        &transparent,
        480,
        480
    ));
    assert!(!should_reuse_cached_canvas_after_transparent_readback(
        TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES,
        Some(&transparent),
        &transparent,
        320,
        200
    ));
}

#[test]
fn trimmed_servo_preferences_use_transparent_shell_background() {
    assert_eq!(
        trimmed_servo_preferences().shell_background_color_rgba,
        [0.0, 0.0, 0.0, 0.0]
    );
}

#[test]
fn trimmed_servo_preferences_leave_jit_enabled() {
    let preferences = trimmed_servo_preferences();
    assert!(!preferences.js_disable_jit);
    assert!(preferences.js_baseline_jit_enabled);
    assert!(preferences.js_ion_enabled);
    assert!(preferences.js_offthread_compilation_enabled);
}

#[test]
fn trimmed_servo_preferences_tighten_embedder_gc_policy() {
    let preferences = trimmed_servo_preferences();
    assert!(!preferences.js_mem_gc_incremental_enabled);
    assert_eq!(preferences.js_mem_gc_empty_chunk_count_min, 0);
    assert_eq!(preferences.js_mem_gc_high_frequency_heap_growth_max, 150);
    assert_eq!(preferences.js_mem_gc_high_frequency_heap_growth_min, 120);
    assert_eq!(preferences.js_mem_gc_high_frequency_high_limit_mb, 128);
    assert_eq!(preferences.js_mem_gc_high_frequency_low_limit_mb, 64);
    assert_eq!(preferences.js_mem_gc_low_frequency_heap_growth, 120);
}

#[test]
fn servo_readback_buffers_reuse_exclusive_retired_canvas_storage() {
    let pixels = vec![0x7f; 16];
    let original_ptr = pixels.as_ptr();
    let mut buffers = ServoReadbackBuffers::default();
    buffers.retire_canvas(Canvas::from_vec(pixels, 2, 2));

    let reused = buffers.take_buffer(16);

    assert_eq!(reused.as_ptr(), original_ptr);
    assert!(buffers.retired_canvases.is_empty());
}

#[test]
fn servo_readback_buffers_wait_for_downstream_canvas_release() {
    let pixels = vec![0x3f; 16];
    let original_ptr = pixels.as_ptr();
    let canvas = Canvas::from_vec(pixels, 2, 2);
    let downstream = canvas.clone();
    let mut buffers = ServoReadbackBuffers::default();
    buffers.retire_canvas(canvas);

    let first = buffers.take_buffer(16);
    assert_ne!(first.as_ptr(), original_ptr);
    assert_eq!(buffers.retired_canvases.len(), 1);

    drop(downstream);
    let reused = buffers.take_buffer(16);
    assert_eq!(reused.as_ptr(), original_ptr);
}

#[test]
fn servo_worker_shutdown_joins_thread() {
    let (mut worker, stopped) = test_support::spawn_test_worker();

    worker.shutdown().expect("worker shutdown should succeed");

    assert!(stopped.load(Ordering::SeqCst));
    assert!(worker.command_tx.is_none());
    assert!(worker.thread_handle.is_none());
}

#[test]
fn poisoned_shared_worker_requires_daemon_restart() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    install_poisoned_shared_worker("test failure");

    let result = acquire_servo_worker();
    assert!(result.is_err(), "poisoned worker should fail closed");
    let error = result.err().expect("poisoned worker should fail closed");
    assert!(
        error
            .to_string()
            .contains("Servo runtime is unrecoverable until the daemon restarts")
    );

    reset_shared_servo_worker_state();
}

#[test]
fn poison_reason_reports_only_an_unusable_runtime() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();
    assert_eq!(servo_runtime_poison_reason(), None, "a vacant runtime");

    let (worker, _stopped) = test_support::spawn_test_worker();
    install_running_shared_worker(worker);
    assert_eq!(servo_runtime_poison_reason(), None, "a running runtime");
    shutdown_shared_servo_worker().expect("test worker should stop");

    install_poisoned_shared_worker("test failure");
    assert_eq!(
        servo_runtime_poison_reason().as_deref(),
        Some("test failure")
    );

    reset_shared_servo_worker_state();
}

#[test]
fn process_exit_shutdown_reports_a_poisoned_runtime() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();
    let (worker, _stopped) = test_support::spawn_test_worker();
    install_running_shared_worker(worker);

    shutdown_servo_runtime().expect("process-exit shutdown should stop shared worker");

    let reason = servo_runtime_poison_reason().expect("shutdown poisons the runtime");
    assert!(reason.contains("shut down for process exit"), "{reason}");
    reset_shared_servo_worker_state();
}

#[test]
fn shutdown_clears_poisoned_shared_worker_state() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();

    install_poisoned_shared_worker("test failure");

    shutdown_shared_servo_worker().expect("shutdown should clear poisoned state");

    assert!(shared_worker_is_vacant());
}

#[test]
fn process_exit_shutdown_retires_shared_worker() {
    let _lock = test_support::SHARED_WORKER_STATE_TEST_LOCK
        .lock()
        .expect("shared worker test lock");
    reset_shared_servo_worker_state();
    let (worker, stopped) = test_support::spawn_test_worker();
    install_running_shared_worker(worker);

    shutdown_servo_runtime().expect("process-exit shutdown should stop shared worker");

    assert!(stopped.load(Ordering::SeqCst));
    let result = acquire_servo_worker();
    assert!(
        result.is_err(),
        "Servo runtime should not restart after process-exit shutdown"
    );
    reset_shared_servo_worker_state();
}

#[test]
fn load_completion_url_matches_exact_expected_url() {
    assert!(load_completion_url_matches(
        Some("https://example.com"),
        Some("https://example.com")
    ));
}

#[test]
fn load_completion_url_matches_redirected_url() {
    assert!(load_completion_url_matches(
        Some("https://example.com"),
        Some("https://www.example.com/en")
    ));
}

#[test]
fn load_completion_url_rejects_blank_page() {
    assert!(!load_completion_url_matches(
        Some("https://example.com"),
        Some("about:blank")
    ));
    assert!(!load_completion_url_matches(
        Some("https://example.com"),
        None
    ));
}

#[test]
fn wake_signal_latches_a_wake_raised_before_the_wait() {
    let signal = ServoWakeSignal::default();
    signal.wake();

    let started = Instant::now();
    signal.wait_until(started + Duration::from_secs(5));

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a latched wake should return without waiting for the deadline"
    );
}

#[test]
fn a_command_ends_only_the_wait_for_work() {
    let signal = ServoWakeSignal::default();
    let grace = Duration::from_millis(20);
    signal.wake_for_command();

    let started = Instant::now();
    signal.wait_until(started + grace);
    assert!(
        started.elapsed() >= grace,
        "a command cut short the wait for a page's answer"
    );

    let started = Instant::now();
    signal.wait_for_work(started + Duration::from_secs(5));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the command that came before the wait was lost"
    );

    let started = Instant::now();
    signal.wait_for_work(started + grace);
    assert!(started.elapsed() >= grace, "one command ended two waits");
}

#[test]
fn a_command_wakes_a_worker_that_waits_for_work() {
    let signal = Arc::new(ServoWakeSignal::default());
    let sender = Arc::clone(&signal);
    let started = Instant::now();
    let command = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        sender.wake_for_command();
    });
    signal.wait_for_work(started + Duration::from_secs(5));
    assert!(started.elapsed() < Duration::from_secs(2));
    command.join().expect("the sender should finish");
}

#[test]
fn wake_signal_consumes_the_latch_and_honors_the_deadline() {
    let signal = ServoWakeSignal::default();
    signal.wake();
    signal.wait_until(Instant::now() + Duration::from_secs(5));

    let started = Instant::now();
    signal.wait_until(started + Duration::from_millis(20));

    assert!(
        started.elapsed() >= Duration::from_millis(20),
        "a consumed latch should leave the next wait blocked until its deadline"
    );
}

#[test]
fn event_loop_waker_releases_a_blocked_wait_from_another_thread() {
    let signal = Arc::new(ServoWakeSignal::default());
    let waker = servo::EventLoopWaker::clone_box(&ServoEventLoopWaker::new(Arc::clone(&signal)));

    let waking_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        waker.wake();
    });
    let started = Instant::now();
    signal.wait_until(started + Duration::from_secs(5));
    waking_thread.join().expect("waking thread should finish");

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a cross-thread wake should release the wait well before the deadline"
    );
}

#[test]
fn frame_clock_runs_every_registered_callback_once_per_frame() {
    let clock = ServoFrameClock::default();
    let fired = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..2 {
        let fired = Arc::clone(&fired);
        servo::RefreshDriver::observe_next_frame(
            &clock,
            Box::new(move || {
                fired.fetch_add(1, Ordering::Relaxed);
            }),
        );
    }
    assert_eq!(clock.pending_callbacks(), 2);

    clock.start_frame();
    assert_eq!(fired.load(Ordering::Relaxed), 2);
    assert_eq!(clock.pending_callbacks(), 0);

    clock.start_frame();
    assert_eq!(
        fired.load(Ordering::Relaxed),
        2,
        "a frame with no new observers should not replay old callbacks"
    );
}

#[test]
fn waking_sender_disconnects_then_wakes_when_dropped_undelivered() {
    let signal = Arc::new(ServoWakeSignal::default());
    let (reply_tx, reply_rx) = mpsc::sync_channel::<u32>(1);
    let reply_tx = WakingSender::new(reply_tx, Arc::clone(&signal));

    let dropping_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        drop(reply_tx);
    });
    let started = Instant::now();
    signal.wait_until(started + Duration::from_secs(5));
    dropping_thread
        .join()
        .expect("dropping thread should finish");

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "dropping the sender should release the wait well before the deadline"
    );
    assert_eq!(
        reply_rx.try_recv(),
        Err(TryRecvError::Disconnected),
        "the woken worker should already see the reply channel disconnected"
    );
}

#[test]
fn waking_sender_delivers_then_wakes() {
    let signal = Arc::new(ServoWakeSignal::default());
    let (reply_tx, reply_rx) = mpsc::sync_channel::<u32>(1);
    WakingSender::new(reply_tx, Arc::clone(&signal)).send(7);

    let started = Instant::now();
    signal.wait_until(started + Duration::from_secs(5));

    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(reply_rx.try_recv(), Ok(7));
}
