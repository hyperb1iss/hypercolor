use std::sync::Arc;

use hypercolor_core::config::{BootConfig, ConfigManager};
#[cfg(target_os = "windows")]
use hypercolor_core::input::screen::ResolvedCaptureSource;
use hypercolor_core::input::screen::planner::ScreenAdmissionCapacity;
use hypercolor_core::input::{SourceKind, SourceStatusHandle, SourceStatusReporter};

use super::CaptureConfigPersistenceGate;
#[cfg(target_os = "linux")]
use super::CaptureConfigPersistenceUpdate;
#[cfg(target_os = "windows")]
use super::windows_capture_source_sink;
use super::{
    HostPorts, screen_capacity_plan, screen_capacity_plan_for_backend, screen_capture_config_from,
    screen_capture_config_with_capacity_from,
};

#[test]
fn steady_capacity_uses_configured_budget_and_live_backend_memory() {
    let capture = hypercolor_types::config::CaptureConfig {
        publication_memory_bytes: Some(1),
        ..Default::default()
    };

    let plan = screen_capacity_plan(&capture).expect("capacity resolves");

    assert_eq!(plan.total_capacity().byte_budget(), 1);
    assert!(plan.total_capacity().backend_capacity() > 0);
    assert!(plan.total_capacity().backend_capacity() < u64::MAX);
}

#[test]
fn steady_capacity_defaults_to_live_backend_memory() {
    let plan = screen_capacity_plan_for_backend(
        &hypercolor_types::config::CaptureConfig::default(),
        1_000_000,
    )
    .expect("capacity resolves");
    let total = plan.total_capacity();

    assert_eq!(total.byte_budget(), total.backend_capacity());
    assert_eq!(total.byte_budget(), 1_000_000);
}

#[cfg(target_os = "windows")]
fn persistence_gate(
    manager: &Arc<ConfigManager>,
    committed: bool,
) -> (
    CaptureConfigPersistenceGate,
    Arc<hypercolor_types::config::HypercolorConfig>,
) {
    let expected = Arc::clone(&manager.get());
    let persistence = CaptureConfigPersistenceGate::new(Arc::clone(manager), &expected, committed)
        .expect("capture persistence authority is reserved");
    persistence.bind_source(live_screen_status());
    (persistence, expected)
}

fn live_screen_status() -> SourceStatusHandle {
    let mut reporter =
        SourceStatusReporter::new("test-screen", SourceKind::Screen, "test", true, true, true);
    reporter.set_source_graph_generation(1);
    let session = reporter
        .begin_session()
        .expect("test source session begins")
        .expect("manager-bound source creates a session");
    session.mark_event_driven_live_without_deadline(1);
    reporter.handle()
}

fn picker_gate(
    manager: &Arc<ConfigManager>,
) -> (
    CaptureConfigPersistenceGate,
    Arc<hypercolor_types::config::HypercolorConfig>,
) {
    let expected = Arc::clone(&manager.get());
    let persistence = CaptureConfigPersistenceGate::for_picker(
        Arc::clone(manager),
        &expected,
        live_screen_status(),
    )
    .expect("picker persistence authority is reserved");
    (persistence, expected)
}

#[test]
fn display_picker_selection_persists_stable_uuid() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));
    let (persistence, expected) = picker_gate(&manager);

    persistence.publish_picker_selection(
        expected.capture.source.clone(),
        "display:7a3f4954-3d72-47a6-a914-16ef68d02122".to_owned(),
    );

    assert_eq!(
        manager.get().capture.source,
        "display:7a3f4954-3d72-47a6-a914-16ef68d02122"
    );
    drop(manager);
    let restarted = ConfigManager::new(path).expect("config manager reopens");
    assert_eq!(
        restarted.get().capture.source,
        "display:7a3f4954-3d72-47a6-a914-16ef68d02122"
    );
}

#[test]
fn window_picker_selection_persists_only_session_scope() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));
    let (persistence, expected) = picker_gate(&manager);

    persistence
        .publish_picker_selection(expected.capture.source.clone(), "session_scoped".to_owned());

    assert_eq!(manager.get().capture.source, "session_scoped");
    drop(persistence);
    drop(manager);
    let restarted = ConfigManager::new(path).expect("config manager reopens");
    assert_eq!(restarted.get().capture.source, "session_scoped");
}

#[test]
fn picker_update_cannot_overwrite_newer_config() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let manager = Arc::new(
        ConfigManager::new(directory.path().join("hypercolor.toml")).expect("config manager opens"),
    );
    let (persistence, expected) = picker_gate(&manager);
    manager.modify(|config| config.capture.source = "primary_display".to_owned());

    persistence.publish_picker_selection(
        expected.capture.source.clone(),
        "display:7a3f4954-3d72-47a6-a914-16ef68d02122".to_owned(),
    );

    assert_eq!(manager.get().capture.source, "primary_display");
}

#[test]
fn revoked_picker_gate_preserves_current_selection() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let manager = Arc::new(
        ConfigManager::new(directory.path().join("hypercolor.toml")).expect("config manager opens"),
    );
    let (persistence, expected) = picker_gate(&manager);
    persistence.revoke();

    persistence
        .publish_picker_selection(expected.capture.source.clone(), "session_scoped".to_owned());

    assert_eq!(manager.get().capture.source, expected.capture.source);
}

#[cfg(target_os = "windows")]
#[test]
fn resolved_windows_capture_source_survives_daemon_restart() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));
    manager.modify(|config| config.capture.source = "monitor:1".to_owned());
    assert!(
        manager
            .save()
            .expect("legacy source is persisted")
            .is_durable()
    );

    let (persistence, _) = persistence_gate(&manager, true);
    windows_capture_source_sink(persistence)(ResolvedCaptureSource {
        configured_source: "monitor:1".to_owned(),
        stable_source: "monitor:display:stable".to_owned(),
    });
    drop(manager);

    let restarted = ConfigManager::new(path).expect("config manager reopens after restart");
    assert_eq!(restarted.get().capture.source, "monitor:display:stable");
}

#[cfg(target_os = "windows")]
#[test]
fn resolved_windows_capture_source_does_not_overwrite_a_newer_selection() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));
    manager.modify(|config| config.capture.source = "monitor:new-choice".to_owned());
    assert!(
        manager
            .save()
            .expect("new source is persisted")
            .is_durable()
    );

    let (persistence, _) = persistence_gate(&manager, true);
    windows_capture_source_sink(persistence)(ResolvedCaptureSource {
        configured_source: "monitor:1".to_owned(),
        stable_source: "monitor:display:stale".to_owned(),
    });
    drop(manager);

    let restarted = ConfigManager::new(path).expect("config manager reopens after restart");
    assert_eq!(restarted.get().capture.source, "monitor:new-choice");
}

#[cfg(target_os = "windows")]
#[test]
fn resolved_windows_capture_source_waits_for_graph_commit() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));
    manager.modify(|config| config.capture.source = "monitor:1".to_owned());
    let (persistence, expected) = persistence_gate(&manager, false);

    windows_capture_source_sink(persistence.clone())(ResolvedCaptureSource {
        configured_source: "monitor:1".to_owned(),
        stable_source: "monitor:display:stable".to_owned(),
    });

    assert_eq!(manager.get().capture.source, "monitor:1");
    assert!(!path.exists());
    let activated = manager
        .save_capture_and_activate_if_current(
            &expected,
            persistence.epoch(),
            persistence.source_identity(),
            expected.capture.clone(),
        )
        .expect("prepared capture config is persisted")
        .expect("prepared capture authority activates");
    assert_eq!(activated.capture.source, "monitor:1");
    persistence.commit();
    assert_eq!(manager.get().capture.source, "monitor:display:stable");
    assert!(path.exists());
}

#[cfg(target_os = "windows")]
#[test]
fn stale_windows_callback_cannot_rewrite_a_newer_capture_epoch() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path).expect("config manager opens"));
    manager.modify(|config| config.capture.source = "monitor:1".to_owned());
    let (stale, _) = persistence_gate(&manager, true);
    let (current, expected) = persistence_gate(&manager, false);
    let activated = manager
        .save_capture_and_activate_if_current(
            &expected,
            current.epoch(),
            current.source_identity(),
            expected.capture.clone(),
        )
        .expect("new capture config is persisted")
        .expect("new capture epoch activates");
    assert_eq!(activated.capture.source, "monitor:1");
    current.commit();

    windows_capture_source_sink(stale)(ResolvedCaptureSource {
        configured_source: "monitor:1".to_owned(),
        stable_source: "monitor:display:stale".to_owned(),
    });
    assert_eq!(manager.get().capture.source, "monitor:1");

    windows_capture_source_sink(current)(ResolvedCaptureSource {
        configured_source: "monitor:1".to_owned(),
        stable_source: "monitor:display:current".to_owned(),
    });
    assert_eq!(manager.get().capture.source, "monitor:display:current");
}

#[test]
fn screen_capture_config_conversion_preserves_validated_values_exactly() {
    let capture = hypercolor_types::config::CaptureConfig {
        capture_fps: hypercolor_core::input::screen::MAX_REPRESENTABLE_CAPTURE_FPS,
        grid_cols: 64,
        grid_rows: 1,
        smoothing: 1.0,
        gamma: 5.0,
        target_led_white_x: 0.2,
        target_led_white_y: 0.3,
        target_led_reference_white_nits: 100.0,
        target_led_peak_nits: 1_000.0,
        exposure_ev: -2.0,
        ..hypercolor_types::config::CaptureConfig::default()
    };

    let runtime = screen_capture_config_from(&capture).expect("boundary config should validate");

    assert_eq!(
        runtime.target_fps,
        hypercolor_core::input::screen::MAX_REPRESENTABLE_CAPTURE_FPS
    );
    assert_eq!(runtime.grid_cols, 64);
    assert_eq!(runtime.grid_rows, 1);
    assert_eq!(runtime.analysis_memory_bytes, u64::MAX);
    assert!((runtime.smoothing_alpha - 1.0).abs() < f32::EPSILON);
    assert!((runtime.tuning.gamma - 5.0).abs() < f32::EPSILON);
    assert!((runtime.target_led_white_x - 0.2).abs() < f32::EPSILON);
    assert!((runtime.target_led_white_y - 0.3).abs() < f32::EPSILON);
    assert!((runtime.target_led_reference_white_nits - 100.0).abs() < f32::EPSILON);
    assert!((runtime.target_led_peak_nits - 1_000.0).abs() < f32::EPSILON);
    assert!((runtime.exposure_ev - -2.0).abs() < f32::EPSILON);
}

#[test]
fn platform_capture_config_installs_the_steady_analysis_budget() {
    let capture = hypercolor_types::config::CaptureConfig::default();
    let capacity = ScreenAdmissionCapacity::new(1_000_000, 2_000_000);

    let runtime = screen_capture_config_with_capacity_from(&capture, capacity)
        .expect("platform analysis capacity should be admitted");

    assert_eq!(runtime.analysis_memory_bytes, 1_000_000);
}

#[test]
fn screen_capture_config_conversion_rejects_unrepresentable_scheduler_cadence() {
    let capture = hypercolor_types::config::CaptureConfig {
        capture_fps: hypercolor_core::input::screen::MAX_REPRESENTABLE_CAPTURE_FPS + 1,
        ..hypercolor_types::config::CaptureConfig::default()
    };

    let error = screen_capture_config_from(&capture)
        .expect_err("runtime cadence beyond clock resolution must fail admission");

    assert!(format!("{error:#}").contains("scheduler clock limit"));
}

#[tokio::test]
async fn isolated_ports_compose_no_session_monitor() {
    let directory = tempfile::tempdir().expect("fixture root is created");
    let dirs = hypercolor_core::config::paths::IsolatedUserDirs::claim(directory.path());
    let config = hypercolor_types::config::HypercolorConfig::default();
    let manager = Arc::new(ConfigManager::from_config_unchecked(
        directory.path().join("hypercolor.toml"),
        config.clone(),
    ));

    let state = super::DaemonState::initialize(
        BootConfig::from_config_unchecked(config),
        manager,
        HostPorts::isolated(&dirs),
    )
    .expect("isolated daemon initializes");

    // An empty list replaces the platform monitors at start, so it never
    // reaches logind or takes a sleep inhibitor.
    assert!(
        state
            .session_monitors
            .as_ref()
            .is_some_and(std::vec::Vec::is_empty)
    );
    let host = state.capabilities;
    assert!((host.hardware_broker)().is_none());
    assert!((host.cpu_scheduling)().is_none());
    assert!((host.capture_monitors)().is_empty());
    assert!((host.audio_devices)().expect("listing succeeds").is_empty());
    assert!(matches!(
        (host.running_software)(),
        hypercolor_types::host_software::HostInventory::Listed(snapshot)
            if snapshot == hypercolor_types::host_software::HostSoftwareSnapshot::default()
    ));
    let monitor = hypercolor_core::device::UsbHotplugMonitor::new(1);
    assert!(
        (host.usb_hotplug)(&monitor)
            .expect("no watch to fail")
            .is_none()
    );
    assert!((host.interaction_source)(&hypercolor_types::config::InputConfig::default()).is_none());
    let audio = hypercolor_types::config::AudioConfig::default();
    let spec = (host.audio_input)(&audio);
    assert_eq!(spec.name, format!("AudioInput({})", audio.device));
    assert_eq!(
        spec.pipeline.source,
        hypercolor_types::audio::AudioSourceType::None
    );
}

#[test]
fn daemon_initialization_rejects_invalid_capture_config_before_startup() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let dirs = hypercolor_core::config::paths::IsolatedUserDirs::claim(directory.path());
    let config = hypercolor_types::config::HypercolorConfig {
        capture: hypercolor_types::config::CaptureConfig {
            capture_fps: 0,
            ..hypercolor_types::config::CaptureConfig::default()
        },
        ..hypercolor_types::config::HypercolorConfig::default()
    };

    let manager = Arc::new(ConfigManager::from_config_unchecked(
        directory.path().join("hypercolor.toml"),
        config.clone(),
    ));
    let result = super::DaemonState::initialize(
        BootConfig::from_config_unchecked(config),
        manager,
        HostPorts::isolated(&dirs),
    );
    let Err(error) = result else {
        panic!("invalid capture config must stop daemon initialization");
    };

    assert!(format!("{error:#}").contains("capture.capture_fps"));
}

#[cfg(target_os = "linux")]
fn linux_gate(manager: &Arc<ConfigManager>) -> CaptureConfigPersistenceGate {
    let expected = Arc::clone(&manager.get());
    CaptureConfigPersistenceGate::new(Arc::clone(manager), &expected, true)
        .expect("capture persistence authority is reserved")
}

#[cfg(target_os = "linux")]
fn publish_token(gate: &CaptureConfigPersistenceGate, token: &str) {
    gate.publish(CaptureConfigPersistenceUpdate::RestoreToken {
        configured: None,
        resolved: Some(token.to_owned()),
    });
}

#[cfg(target_os = "linux")]
#[test]
fn restore_token_persists_without_source_status() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let path = directory.path().join("hypercolor.toml");
    let manager = Arc::new(ConfigManager::new(path.clone()).expect("config manager opens"));

    let gate = linux_gate(&manager);
    publish_token(&gate, "granted-token");

    assert_eq!(
        manager.get().capture.restore_token.as_deref(),
        Some("granted-token"),
        "tokens authorize by epoch alone; no status identity is required"
    );
    drop(manager);
    let restarted = ConfigManager::new(path).expect("config manager reopens");
    assert_eq!(
        restarted.get().capture.restore_token.as_deref(),
        Some("granted-token")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn restore_token_rotations_persist_across_session_generations() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let manager = Arc::new(
        ConfigManager::new(directory.path().join("hypercolor.toml")).expect("config manager opens"),
    );

    let gate = linux_gate(&manager);
    publish_token(&gate, "first-session-token");
    publish_token(&gate, "successor-session-token");
    publish_token(&gate, "post-flap-token");

    assert_eq!(
        manager.get().capture.restore_token.as_deref(),
        Some("post-flap-token"),
        "later sessions must rotate freely; a first-persist pin strands \
         consumed tokens"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn revoked_gate_drops_restore_token_updates() {
    let directory = tempfile::tempdir().expect("test config directory is created");
    let manager = Arc::new(
        ConfigManager::new(directory.path().join("hypercolor.toml")).expect("config manager opens"),
    );

    let gate = linux_gate(&manager);
    gate.revoke();
    publish_token(&gate, "late-token");

    assert_eq!(manager.get().capture.restore_token, None);
}
