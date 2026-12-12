//! End-to-end lifecycle orchestration tests.
//!
//! These tests exercise discovery -> lifecycle actions -> backend manager
//! routing using a deterministic mock backend.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use hypercolor_core::device::{
    BackendManager, DeviceLifecycleManager, DiscoveryMiss, FLAP_ESCALATION_THRESHOLD,
    LifecycleAction, RECONNECT_STABLE_AFTER, ReconnectPolicy,
};
use hypercolor_core::input::{
    InputData, InputManager, InteractionSource, InteractionSourceRole, ManagedSource,
    ManagedSourceKey, ManagedSourceRole, SourceIssue, SourceKind, SourceRoleBinding, SourceState,
    SourceStatusHandle, SourceStatusReporter, SourceSwapTarget,
};
use hypercolor_driver_api::{BackendInfo, DeviceBackend, DiscoveryConnectBehavior};
use hypercolor_types::canvas::{linear_to_output_u8, srgb_to_linear};
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceError, DeviceFamily,
    DeviceFeatures, DeviceFingerprint, DeviceId, DeviceInfo, DeviceOrigin, DeviceState,
    DeviceTopologyHint, SegmentInfo,
};
use hypercolor_types::event::ZoneColors;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
};
use tokio::sync::Mutex;

fn register_test_source(manager: &mut InputManager, source: ManagedSourceRole) {
    manager
        .add_source(source)
        .expect("lifecycle fixture source should match its declared role");
}

// ── LED color pipeline helpers (mirrors prepare_output_for_leds) ────────────

const LED_PERCEPTUAL_COMPENSATION_STRENGTH: f32 = 0.22;
const LED_NEUTRAL_COMPENSATION_WEIGHT: f32 = 0.25;
const LED_HEADROOM_WEIGHT_FLOOR: f32 = 0.1;

fn expected_led_color(color: [u8; 3]) -> [u8; 3] {
    let compensated = apply_led_perceptual_compensation([
        srgb_to_linear(f32::from(color[0]) / 255.0),
        srgb_to_linear(f32::from(color[1]) / 255.0),
        srgb_to_linear(f32::from(color[2]) / 255.0),
    ]);

    [
        linear_to_output_u8(compensated[0]),
        linear_to_output_u8(compensated[1]),
        linear_to_output_u8(compensated[2]),
    ]
}

// ── Input-source lifecycle fault injection ────────────────────────────────

#[derive(Clone, Copy)]
enum InputWorkerFault {
    Stable,
    LateReady,
    ExitAfterReady,
    PanicAfterReady,
    FailStart,
}

#[derive(Default)]
struct InputLifecycleProbe {
    starts: AtomicUsize,
    stops: AtomicUsize,
    accepted_publications: AtomicUsize,
    exit_now: AtomicBool,
}

struct FaultWorker {
    stop_tx: mpsc::Sender<()>,
    exit_rx: mpsc::Receiver<()>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl FaultWorker {
    fn stop(&mut self) {
        let Some(join_handle) = self.join_handle.as_ref() else {
            return;
        };
        let _ = self.stop_tx.send(());
        let _ = self.exit_rx.recv_timeout(Duration::from_millis(200));
        if join_handle.is_finished() {
            let join_handle = self
                .join_handle
                .take()
                .expect("finished fault worker remains owned");
            let _ = join_handle.join();
        }
    }

    fn observe_exit(&mut self) -> Option<String> {
        let join_handle = self.join_handle.as_ref()?;
        if !join_handle.is_finished() {
            return None;
        }
        let join_handle = self
            .join_handle
            .take()
            .expect("finished fault worker remains owned");
        Some(join_handle.join().map_or_else(
            |panic| format!("fault worker panicked: {panic:?}"),
            |()| "fault worker exited".to_owned(),
        ))
    }
}

impl Drop for FaultWorker {
    fn drop(&mut self) {
        self.stop();
        if let Some(join_handle) = self.join_handle.take() {
            let _ = std::thread::Builder::new()
                .name("hypercolor-test-input-reaper".to_owned())
                .spawn(move || {
                    let _ = join_handle.join();
                });
        }
    }
}

struct FaultInputSource {
    name: &'static str,
    fault: InputWorkerFault,
    running: bool,
    worker: Option<FaultWorker>,
    probe: Arc<InputLifecycleProbe>,
    status: SourceStatusReporter,
}

impl FaultInputSource {
    fn new(name: &'static str, fault: InputWorkerFault, probe: Arc<InputLifecycleProbe>) -> Self {
        Self {
            name,
            fault,
            running: false,
            worker: None,
            probe,
            status: SourceStatusReporter::new(
                name,
                SourceKind::Interaction,
                "fault_injection",
                true,
                true,
                true,
            ),
        }
    }

    fn spawn_worker(&mut self) -> Result<()> {
        let session = self
            .status
            .session()
            .expect("fault source has an active manager-bound session");
        let probe = Arc::clone(&self.probe);
        let fault = self.fault;
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = mpsc::channel();
        let (exit_tx, exit_rx) = mpsc::sync_channel(1);
        let join_handle = std::thread::Builder::new()
            .name(format!("hypercolor-test-{name}", name = self.name))
            .spawn(move || {
                if matches!(fault, InputWorkerFault::LateReady) {
                    std::thread::sleep(Duration::from_millis(40));
                }
                if session.mark_event_driven_live_without_deadline(1) {
                    probe.accepted_publications.fetch_add(1, Ordering::SeqCst);
                }
                let _ = ready_tx.send(());

                match fault {
                    InputWorkerFault::Stable | InputWorkerFault::LateReady => {
                        while stop_rx.recv_timeout(Duration::from_millis(5)).is_err() {}
                    }
                    InputWorkerFault::ExitAfterReady | InputWorkerFault::PanicAfterReady => {
                        while !probe.exit_now.load(Ordering::SeqCst) {
                            if stop_rx.recv_timeout(Duration::from_millis(5)).is_ok() {
                                let _ = exit_tx.send(());
                                return;
                            }
                        }
                        if matches!(fault, InputWorkerFault::PanicAfterReady) {
                            panic!("injected worker panic");
                        }
                    }
                    InputWorkerFault::FailStart => {}
                }
                let _ = exit_tx.send(());
            })?;
        self.worker = Some(FaultWorker {
            stop_tx,
            exit_rx,
            join_handle: Some(join_handle),
        });

        let ready_timeout = if matches!(self.fault, InputWorkerFault::LateReady) {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(100)
        };
        if ready_rx.recv_timeout(ready_timeout).is_err() {
            self.status.stop();
            if let Some(worker) = self.worker.as_mut() {
                worker.stop();
            }
            self.worker = None;
            bail!("fault worker readiness timed out");
        }
        Ok(())
    }
}

impl ManagedSource for FaultInputSource {
    fn name(&self) -> &str {
        self.name
    }

    fn start(&mut self) -> Result<()> {
        if self.running {
            return Ok(());
        }
        self.probe.starts.fetch_add(1, Ordering::SeqCst);
        self.status.begin_session()?;
        if matches!(self.fault, InputWorkerFault::FailStart) {
            self.running = true;
            bail!("injected start failure after entering starting");
        }
        if let Err(error) = self.spawn_worker() {
            self.running = false;
            return Err(error);
        }
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.status.stop();
        if !self.running && self.worker.is_none() {
            return;
        }
        self.probe.stops.fetch_add(1, Ordering::SeqCst);
        if let Some(worker) = self.worker.as_mut() {
            worker.stop();
        }
        self.worker = None;
        self.running = false;
    }

    fn sample(&mut self) -> Result<InputData> {
        let failure = self.worker.as_mut().and_then(FaultWorker::observe_exit);
        if let Some(failure) = failure {
            self.worker = None;
            if let Some(status) = self.status.session() {
                status.failed(SourceIssue::new("fault_worker_exited", failure, true));
            }
            return Ok(InputData::None);
        }
        Ok(InputData::None)
    }

    fn is_running(&self) -> bool {
        self.running
    }

    fn source_status_handle(&self) -> Option<SourceStatusHandle> {
        Some(self.status.handle())
    }

    fn source_status_reporter(&mut self) -> Option<&mut SourceStatusReporter> {
        Some(&mut self.status)
    }
}

impl SourceRoleBinding for FaultInputSource {
    type Role = InteractionSourceRole;
}

impl InteractionSource for FaultInputSource {}

fn managed_fault_source(source: FaultInputSource) -> ManagedSourceRole {
    ManagedSourceRole::interaction(Box::new(source))
}

fn wait_for_worker_exit(probe: &InputLifecycleProbe) {
    probe.exit_now.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(25));
}

#[test]
fn readiness_timeout_self_rolls_back_and_late_ready_is_fenced() {
    let probe = Arc::new(InputLifecycleProbe::default());
    let source = FaultInputSource::new(
        "late_ready",
        InputWorkerFault::LateReady,
        Arc::clone(&probe),
    );
    let status = source.status.handle();
    let mut manager = InputManager::new();
    register_test_source(&mut manager, managed_fault_source(source));

    assert!(manager.start_all().is_err());
    assert_eq!(probe.stops.load(Ordering::SeqCst), 0);
    assert_eq!(probe.accepted_publications.load(Ordering::SeqCst), 0);
    assert_eq!(status.snapshot().state, SourceState::Stopped);
}

#[test]
fn worker_exit_and_panic_transition_status_before_sampling_data() {
    for fault in [
        InputWorkerFault::ExitAfterReady,
        InputWorkerFault::PanicAfterReady,
    ] {
        let probe = Arc::new(InputLifecycleProbe::default());
        let source = FaultInputSource::new("post_ready_exit", fault, Arc::clone(&probe));
        let status = source.status.handle();
        let mut manager = InputManager::new();
        register_test_source(&mut manager, managed_fault_source(source));
        manager.start_all().expect("fault worker reaches readiness");

        wait_for_worker_exit(&probe);
        manager.sample_sources(0.0);
        assert_eq!(status.snapshot().state, SourceState::Failed);
        assert!(
            manager.input_graph_handle().snapshot().slots()[0]
                .latest()
                .is_none()
        );
        manager.stop_all();
    }
}

#[test]
fn partial_graph_startup_stops_every_source_that_entered_starting() {
    let first = Arc::new(InputLifecycleProbe::default());
    let failing = Arc::new(InputLifecycleProbe::default());
    let mut manager = InputManager::new();
    register_test_source(
        &mut manager,
        managed_fault_source(FaultInputSource::new(
            "first",
            InputWorkerFault::Stable,
            Arc::clone(&first),
        )),
    );
    register_test_source(
        &mut manager,
        managed_fault_source(FaultInputSource::new(
            "failing",
            InputWorkerFault::FailStart,
            Arc::clone(&failing),
        )),
    );

    assert!(manager.start_all().is_err());
    assert_eq!(first.stops.load(Ordering::SeqCst), 1);
    assert_eq!(failing.stops.load(Ordering::SeqCst), 1);
}

#[test]
fn repeated_stop_is_idempotent_for_worker_ownership() {
    let probe = Arc::new(InputLifecycleProbe::default());
    let mut manager = InputManager::new();
    register_test_source(
        &mut manager,
        managed_fault_source(FaultInputSource::new(
            "repeat_stop",
            InputWorkerFault::Stable,
            Arc::clone(&probe),
        )),
    );
    manager.start_all().expect("fault worker starts");

    manager.stop_all();
    manager.stop_all();
    assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
}

#[test]
fn replacement_stops_worker_and_fences_every_late_publication() {
    let probe = Arc::new(InputLifecycleProbe::default());
    let source = FaultInputSource::new("replaced", InputWorkerFault::Stable, Arc::clone(&probe));
    let status = source.status.handle();
    let mut manager = InputManager::new();
    register_test_source(&mut manager, managed_fault_source(source));
    manager.start_all().expect("source starts");
    let accepted_before = probe.accepted_publications.load(Ordering::SeqCst);

    let plan = manager
        .plan_source_swap(
            ManagedSourceKey::Interaction,
            SourceSwapTarget::Present { running: false },
        )
        .expect("registered source has one exact replacement target");
    let mut replacement = Some(managed_fault_source(FaultInputSource::new(
        "replacement",
        InputWorkerFault::Stable,
        Arc::new(InputLifecycleProbe::default()),
    )));
    let mut prepared = plan
        .prepare(&mut replacement)
        .expect("replacement binds to the planned role");
    let retirement = manager
        .commit_source_swap(&mut prepared)
        .expect("replacement graph fences remain current");
    retirement.retire();
    std::thread::sleep(Duration::from_millis(20));

    assert!(status.snapshot().retired);
    assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        probe.accepted_publications.load(Ordering::SeqCst),
        accepted_before
    );
}

#[allow(clippy::similar_names)]
fn apply_led_perceptual_compensation(mut color: [f32; 3]) -> [f32; 3] {
    let max_channel = color[0].max(color[1]).max(color[2]);
    if max_channel <= f32::EPSILON {
        return color;
    }

    let min_channel = color[0].min(color[1]).min(color[2]);
    let luma = color[0].mul_add(0.2126, color[1].mul_add(0.7152, color[2] * 0.0722));
    let headroom = 1.0 - max_channel;
    if headroom <= f32::EPSILON {
        return color;
    }

    let whiteness = min_channel / max_channel;
    let colorfulness = LED_NEUTRAL_COMPENSATION_WEIGHT
        + (1.0 - LED_NEUTRAL_COMPENSATION_WEIGHT) * (1.0 - whiteness);
    let shadow_bias = 1.0 - luma;
    let headroom_weight = LED_HEADROOM_WEIGHT_FLOOR + (1.0 - LED_HEADROOM_WEIGHT_FLOOR) * headroom;
    let gain = 1.0
        + LED_PERCEPTUAL_COMPENSATION_STRENGTH
            * shadow_bias
            * shadow_bias
            * headroom_weight
            * colorfulness;
    let gain = gain.min(1.0 / max_channel);

    if gain <= 1.0 {
        return color;
    }

    color[0] = (color[0] * gain).min(1.0);
    color[1] = (color[1] * gain).min(1.0);
    color[2] = (color[2] * gain).min(1.0);
    color
}

struct RecordingBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
    writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
    fail_connect_attempts: Arc<AtomicUsize>,
}

impl RecordingBackend {
    fn new(
        expected_device_id: DeviceId,
        writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
        fail_connect_attempts: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
            writes,
            fail_connect_attempts,
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for RecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Lifecycle Recording Backend".to_owned(),
            description: "Tracks connect/write/disconnect for lifecycle tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        let remaining = self.fail_connect_attempts.load(Ordering::Relaxed);
        if remaining > 0 {
            self.fail_connect_attempts.fetch_sub(1, Ordering::Relaxed);
            return Err(DeviceError::connection(id, "simulated connect failure"));
        }
        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }
        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }
        self.writes.lock().await.push(colors.to_vec());
        Ok(())
    }
}

fn device_info(id: DeviceId, name: &str) -> DeviceInfo {
    DeviceInfo {
        id,
        name: name.to_owned(),
        vendor: "TestVendor".to_owned(),
        family: DeviceFamily::named("mock"),
        model: None,
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::native("mock", "mock", ConnectionType::Network),
        segments: vec![SegmentInfo {
            name: "Main".to_owned(),
            led_count: 4,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: 4,
            supports_direct: true,
            supports_brightness: false,
            has_display: false,
            display_resolution: None,
            max_fps: 60,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

fn make_layout(layout_device_id: &str) -> SpatialLayout {
    SpatialLayout {
        id: "lifecycle-layout".into(),
        name: "Lifecycle Layout".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![Output {
            id: "zone_main".into(),
            name: "Main".into(),
            device_id: layout_device_id.to_owned(),
            zone_name: None,
            position: NormalizedPosition { x: 0.5, y: 0.5 },
            size: NormalizedPosition { x: 1.0, y: 1.0 },
            rotation: 0.0,
            scale: 1.0,
            orientation: None,
            topology: LedTopology::Strip {
                count: 4,
                direction: hypercolor_types::spatial::StripDirection::LeftToRight,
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
    }
}

async fn apply_lifecycle_actions(
    manager: &mut BackendManager,
    lifecycle: &mut DeviceLifecycleManager,
    actions: Vec<LifecycleAction>,
) {
    let mut pending: VecDeque<LifecycleAction> = actions.into();

    while let Some(action) = pending.pop_front() {
        match action {
            LifecycleAction::Connect {
                device_id,
                backend_id,
                layout_device_id,
            } => {
                let connect_result = manager
                    .connect_device(&backend_id, device_id, &layout_device_id)
                    .await;
                let follow_up = if connect_result.is_ok() {
                    lifecycle
                        .on_connected(device_id)
                        .expect("connect transition")
                } else if lifecycle.state(device_id) == Some(DeviceState::Reconnecting) {
                    lifecycle
                        .on_reconnect_failed(device_id)
                        .expect("reconnect failure transition")
                } else {
                    lifecycle
                        .on_connect_failed(device_id)
                        .expect("connect failure transition")
                };
                pending.extend(follow_up);
            }
            LifecycleAction::Disconnect {
                device_id,
                backend_id,
            } => {
                let layout_id = lifecycle
                    .layout_device_id_for(device_id)
                    .expect("layout id should exist for disconnect")
                    .to_owned();
                let _ = manager
                    .disconnect_device(&backend_id, device_id, &layout_id)
                    .await;
            }
            LifecycleAction::Map {
                layout_device_id,
                backend_id,
                device_id,
            } => manager.map_device(layout_device_id, backend_id, device_id),
            LifecycleAction::Unmap { layout_device_id } => {
                manager.unmap_device(&layout_device_id);
            }
            LifecycleAction::SpawnReconnect { device_id, .. } => {
                if let Some(next_connect) = lifecycle.on_reconnect_attempt(device_id) {
                    pending.push_back(next_connect);
                }
            }
            LifecycleAction::CancelReconnect { .. } => {}
        }
    }
}

#[tokio::test]
async fn lifecycle_discovery_connect_and_frame_write() {
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Desk Strip");
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let fail_connect_attempts = Arc::new(AtomicUsize::new(0));

    let backend = RecordingBackend::new(device_id, Arc::clone(&writes), fail_connect_attempts);
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let mut lifecycle = DeviceLifecycleManager::new();
    let actions = lifecycle.on_discovered(
        device_id,
        &info,
        Some(&DeviceFingerprint::from_persisted(
            "mock:desk-strip".to_owned(),
        )),
    );
    apply_lifecycle_actions(&mut manager, &mut lifecycle, actions).await;

    let layout_id = lifecycle
        .layout_device_id_for(device_id)
        .expect("layout id should be derived");
    let layout = make_layout(layout_id);

    let frame = vec![ZoneColors {
        zone_id: "zone_main".into(),
        colors: vec![[255, 0, 128]; 4],
    }];
    let stats = manager.write_frame(&frame, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 4);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(40)).await;
    let writes = writes.lock().await.clone();
    assert_eq!(writes.len(), 1);
    let expected = expected_led_color([255, 0, 128]);
    assert_eq!(writes[0], vec![expected; 4]);
}

#[test]
fn deferred_discovery_waits_for_readiness_upgrade_before_connecting() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Studio Strip");
    let fingerprint = DeviceFingerprint::from_persisted("net:wled:wled-studio.local".to_owned());

    let deferred_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::Deferred,
    );
    assert!(
        deferred_actions.is_empty(),
        "placeholder discovery should not trigger an eager connect"
    );
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Known));

    let upgraded_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        upgraded_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "verified discovery should upgrade the same known device into auto-connect"
    );
}

#[test]
fn repeated_auto_discovery_suppresses_duplicate_connect_while_in_flight() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Push 2");
    let fingerprint = DeviceFingerprint::from_persisted("usb:2982:1967:001-12".to_owned());

    let first_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        first_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "initial discovery should queue the connect"
    );

    let duplicate_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        !duplicate_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "rediscovery should not queue a second connect while the first is running"
    );

    lifecycle
        .on_connect_abandoned(device_id)
        .expect("finished connect should clear the in-flight guard");
    let retry_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        retry_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "a completed attempt should allow a fresh discovery connect"
    );
}

#[test]
fn rediscovered_known_device_can_retry_stale_in_flight_connect() {
    let mut lifecycle =
        DeviceLifecycleManager::new().with_connect_in_flight_stale_after(Duration::ZERO);
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Push 2");
    let fingerprint = DeviceFingerprint::from_persisted("usb:2982:1967:001-12".to_owned());

    let first_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        first_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "initial discovery should queue the connect"
    );

    let duplicate_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        !duplicate_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "normal discovery should still suppress duplicate connects"
    );

    assert!(
        matches!(
            lifecycle.retry_stale_known_connect(device_id),
            Some(LifecycleAction::Connect { .. })
        ),
        "reappeared recovery should be able to retry a stale guard"
    );

    lifecycle
        .on_connect_abandoned(device_id)
        .expect("abandoned connect should clear the in-flight guard");
    assert!(
        lifecycle.retry_stale_known_connect(device_id).is_none(),
        "recovery should not retry without an in-flight connect guard"
    );
}

#[test]
fn repeated_reconnect_attempt_suppresses_duplicate_connect_while_in_flight() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Desk Strip");

    lifecycle.on_discovered(device_id, &info, None);
    lifecycle
        .on_connect_failed(device_id)
        .expect("connect failure should enter reconnecting");

    assert!(
        matches!(
            lifecycle.on_reconnect_attempt(device_id),
            Some(LifecycleAction::Connect { .. })
        ),
        "first reconnect tick should queue a connect"
    );
    assert!(
        lifecycle.on_reconnect_attempt(device_id).is_none(),
        "second reconnect tick should wait for the running connect"
    );

    lifecycle
        .on_reconnect_failed(device_id)
        .expect("finished reconnect should clear the in-flight guard");
    assert!(
        matches!(
            lifecycle.on_reconnect_attempt(device_id),
            Some(LifecycleAction::Connect { .. })
        ),
        "a completed reconnect attempt should allow the next scheduled tick"
    );
}

fn spawned_reconnect_delay(actions: &[LifecycleAction]) -> Duration {
    actions
        .iter()
        .find_map(|action| match action {
            LifecycleAction::SpawnReconnect { delay, .. } => Some(*delay),
            _ => None,
        })
        .expect("comm error should schedule a reconnect")
}

/// A lifecycle tracking one device that has already faulted once after a
/// long healthy run, so its next reconnect is on probation.
fn faulted_lifecycle(name: &str) -> (DeviceLifecycleManager, DeviceId) {
    let mut lifecycle = DeviceLifecycleManager::with_reconnect_policy(ReconnectPolicy {
        initial_delay: Duration::from_secs(1),
        max_delay: Duration::from_mins(1),
        backoff_factor: 2.0,
        max_attempts: Some(6),
        jitter: 0.0,
    });
    let device_id = DeviceId::new();
    let info = device_info(device_id, name);
    lifecycle.on_discovered(device_id, &info, None);
    lifecycle
        .on_connected(device_id)
        .expect("first connect should work");
    let actions = lifecycle
        .on_comm_error_at(device_id, Instant::now() + Duration::from_hours(1))
        .expect("first fault should enter reconnecting");
    assert_eq!(spawned_reconnect_delay(&actions), Duration::from_secs(1));
    (lifecycle, device_id)
}

/// Run the scheduled reconnect to success and fail the device right away.
fn flap(lifecycle: &mut DeviceLifecycleManager, device_id: DeviceId) -> Vec<LifecycleAction> {
    assert!(matches!(
        lifecycle.on_reconnect_attempt(device_id),
        Some(LifecycleAction::Connect { .. })
    ));
    lifecycle
        .on_connected(device_id)
        .expect("reconnect should succeed");
    lifecycle
        .on_comm_error(device_id)
        .expect("write failure should re-enter reconnecting")
}

#[test]
fn flapping_device_reconnect_delay_grows_across_reconnects() {
    let (mut lifecycle, device_id) = faulted_lifecycle("Nollie Hub");

    let delays = (0..4)
        .map(|_| spawned_reconnect_delay(&flap(&mut lifecycle, device_id)).as_secs())
        .collect::<Vec<_>>();

    assert_eq!(delays, vec![2, 4, 8, 16]);
    assert_eq!(lifecycle.flap_count(device_id), Some(4));
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));
}

#[test]
fn flapping_device_escalates_once() {
    let (mut lifecycle, device_id) = faulted_lifecycle("Nollie Hub");

    let mut escalations = Vec::new();
    for _ in 0..(FLAP_ESCALATION_THRESHOLD + 3) {
        flap(&mut lifecycle, device_id);
        escalations.extend(lifecycle.take_flap_escalation(device_id));
    }

    assert_eq!(escalations.len(), 1);
    assert_eq!(escalations[0].flaps, FLAP_ESCALATION_THRESHOLD);
    assert_eq!(escalations[0].next_retry, Duration::from_secs(8));
    assert!(lifecycle.is_flapping(device_id));
}

#[test]
fn device_that_stays_healthy_after_reconnect_resets_backoff() {
    let (mut lifecycle, device_id) = faulted_lifecycle("Desk Strip");
    for _ in 0..2 {
        flap(&mut lifecycle, device_id);
    }
    assert_eq!(lifecycle.flap_count(device_id), Some(2));

    assert!(lifecycle.on_reconnect_attempt(device_id).is_some());
    lifecycle
        .on_connected(device_id)
        .expect("reconnect should succeed");
    let actions = lifecycle
        .on_comm_error_at(device_id, Instant::now() + RECONNECT_STABLE_AFTER)
        .expect("a later fault should enter reconnecting");

    assert_eq!(spawned_reconnect_delay(&actions), Duration::from_secs(1));
    assert_eq!(lifecycle.flap_count(device_id), Some(0));
    assert!(!lifecycle.is_flapping(device_id));
    assert!(lifecycle.take_flap_escalation(device_id).is_none());
}

#[test]
fn driver_requested_reconnects_neither_grow_backoff_nor_count_as_flaps() {
    let (mut lifecycle, device_id) = faulted_lifecycle("OpenRGB Route");
    flap(&mut lifecycle, device_id);
    assert_eq!(lifecycle.flap_count(device_id), Some(1));

    for _ in 0..=FLAP_ESCALATION_THRESHOLD {
        assert!(lifecycle.on_reconnect_attempt(device_id).is_some());
        lifecycle
            .on_connected(device_id)
            .expect("reconnect should succeed");
        let actions = lifecycle
            .on_reconnect_requested(device_id)
            .expect("a driver may rebuild a connected session");
        assert_eq!(spawned_reconnect_delay(&actions), Duration::from_secs(1));
    }

    assert_eq!(
        lifecycle.flap_count(device_id),
        Some(1),
        "requested reconnects neither grow nor end the flap streak"
    );
    assert!(lifecycle.take_flap_escalation(device_id).is_none());
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));
}

#[test]
fn rediscovered_reconnecting_device_connects_without_waiting_for_retry_timer() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Push 2");
    let fingerprint = DeviceFingerprint::from_persisted("usb:2982:1967:001-12".to_owned());

    lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    lifecycle
        .on_connected(device_id)
        .expect("connect transition should succeed");

    let reconnect_actions = lifecycle
        .on_comm_error(device_id)
        .expect("comm error should enter reconnecting");
    assert!(
        reconnect_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::SpawnReconnect { .. })),
        "comm error should schedule a retry timer"
    );
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));

    let rediscovery_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );

    assert!(
        rediscovery_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::CancelReconnect { .. })),
        "rediscovery should retire the stale timer before connecting"
    );
    assert!(
        rediscovery_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "rediscovery should reconnect an auto-connect device immediately"
    );
    assert!(
        lifecycle.on_reconnect_attempt(device_id).is_none(),
        "the canceled timer should not queue a duplicate reconnect"
    );
}

#[test]
fn deferred_discovery_disconnects_connected_device() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Desk Strip");
    let fingerprint = DeviceFingerprint::from_persisted("mock:desk-strip".to_owned());

    let initial_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        initial_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "initial discovery should connect an auto-connect device"
    );

    lifecycle
        .on_connected(device_id)
        .expect("connected transition should succeed");
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Connected));

    let deferred_actions = lifecycle.on_discovered_with_behavior(
        device_id,
        &info,
        Some(&fingerprint),
        DiscoveryConnectBehavior::Deferred,
    );
    assert!(
        deferred_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Disconnect { .. })),
        "downgrading to deferred should disconnect a connected device"
    );
    assert!(
        deferred_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Unmap { .. })),
        "downgrading to deferred should remove routing for the device"
    );
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Known));
}

#[test]
fn connect_abandoned_cancels_scheduled_reconnect() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Push 2");

    let actions = lifecycle.on_discovered(device_id, &info, None);
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "initial discovery should request a connect"
    );

    let retry_actions = lifecycle
        .on_connect_failed(device_id)
        .expect("connect failure should schedule reconnect");
    assert!(
        retry_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::SpawnReconnect { .. })),
        "connect failure should schedule reconnect"
    );
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));

    let abandon_actions = lifecycle
        .on_connect_abandoned(device_id)
        .expect("abandoning connect should be valid");
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Known));
    assert_eq!(
        abandon_actions,
        vec![LifecycleAction::CancelReconnect { device_id }]
    );
    assert!(lifecycle.on_reconnect_attempt(device_id).is_none());
}

#[test]
fn lifecycle_uses_usb_fingerprint_for_same_name_devices() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let first_id = DeviceId::new();
    let second_id = DeviceId::new();
    let first = device_info(first_id, "PrismRGB Prism S");
    let second = device_info(second_id, "PrismRGB Prism S");

    let _ = lifecycle.on_discovered(
        first_id,
        &first,
        Some(&DeviceFingerprint::from_persisted(
            "usb:16d0:1294:1-3.3".to_owned(),
        )),
    );
    let _ = lifecycle.on_discovered(
        second_id,
        &second,
        Some(&DeviceFingerprint::from_persisted(
            "usb:16d0:1294:1-3.4".to_owned(),
        )),
    );

    assert_eq!(
        lifecycle.layout_device_id_for(first_id),
        Some("mock:16d0:1294:1-3-3")
    );
    assert_eq!(
        lifecycle.layout_device_id_for(second_id),
        Some("mock:16d0:1294:1-3-4")
    );
}

#[test]
fn lifecycle_uses_smbus_fingerprint_for_same_name_devices() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "ASUS ENE Controller");

    let _ = lifecycle.on_discovered(
        device_id,
        &info,
        Some(&DeviceFingerprint::from_persisted(
            "smbus:/dev/i2c-9:40".to_owned(),
        )),
    );

    assert_eq!(
        lifecycle.layout_device_id_for(device_id),
        Some("mock:dev-i2c-9:40")
    );
}

#[test]
fn runtime_deactivate_disconnects_without_disabling_the_device() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Desk Strip");

    let actions = lifecycle.on_discovered(
        device_id,
        &info,
        Some(&DeviceFingerprint::from_persisted(
            "mock:desk-strip".to_owned(),
        )),
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Connect { .. })),
        "discovery should still request the initial connect"
    );

    lifecycle
        .on_connected(device_id)
        .expect("connect transition should succeed");
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Connected));

    let standby_actions = lifecycle
        .on_runtime_deactivate(device_id)
        .expect("runtime standby should succeed");

    assert!(
        standby_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Disconnect { .. })),
        "standby should disconnect an already connected device"
    );
    assert!(
        standby_actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Unmap { .. })),
        "standby should remove the layout mapping"
    );
    assert_eq!(
        lifecycle.state(device_id),
        Some(DeviceState::Known),
        "standby should keep the device discovered and ready for later reconnect"
    );
}

#[tokio::test]
async fn lifecycle_comm_error_reconnects_and_resumes_frames() {
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Case Fan");
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let fail_connect_attempts = Arc::new(AtomicUsize::new(0));

    let backend = RecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&fail_connect_attempts),
    );
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let mut lifecycle = DeviceLifecycleManager::new();
    let actions = lifecycle.on_discovered(
        device_id,
        &info,
        Some(&DeviceFingerprint::from_persisted(
            "mock:case-fan".to_owned(),
        )),
    );
    apply_lifecycle_actions(&mut manager, &mut lifecycle, actions).await;

    let layout_id = lifecycle
        .layout_device_id_for(device_id)
        .expect("layout id should be available")
        .to_owned();
    let layout = make_layout(&layout_id);

    let first_frame = vec![ZoneColors {
        zone_id: "zone_main".into(),
        colors: vec![[10, 20, 30]; 4],
    }];
    manager.write_frame(&first_frame, &layout);
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Simulate one reconnect failure before eventual recovery.
    fail_connect_attempts.store(1, Ordering::Relaxed);
    let reconnect_actions = lifecycle
        .on_comm_error(device_id)
        .expect("comm error should produce reconnect actions");
    apply_lifecycle_actions(&mut manager, &mut lifecycle, reconnect_actions).await;
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Connected));

    let second_frame = vec![ZoneColors {
        zone_id: "zone_main".into(),
        colors: vec![[220, 120, 20]; 4],
    }];
    manager.write_frame(&second_frame, &layout);
    tokio::time::sleep(Duration::from_millis(40)).await;

    let writes = writes.lock().await.clone();
    assert!(
        writes.len() >= 2,
        "expected writes before and after reconnect, got {}",
        writes.len()
    );
    let expected = expected_led_color([220, 120, 20]);
    assert_eq!(
        writes.last().expect("expected last frame"),
        &vec![expected; 4]
    );
}

#[test]
fn connect_in_flight_since_tracks_the_connect_the_manager_waits_on() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "DRAM Stick");
    let fingerprint = DeviceFingerprint::from_persisted("smbus:asus:test:73".to_owned());
    assert_eq!(lifecycle.connect_in_flight_since(device_id), None);

    let actions = lifecycle.on_discovered(device_id, &info, Some(&fingerprint));
    assert!(matches!(
        actions.as_slice(),
        [LifecycleAction::Connect { .. }]
    ));
    let first = lifecycle
        .connect_in_flight_since(device_id)
        .expect("the issued connect is in flight");

    // A rediscovery while that connect is pending keeps it as the one.
    let _ = lifecycle.on_discovered(device_id, &info, Some(&fingerprint));
    assert_eq!(lifecycle.connect_in_flight_since(device_id), Some(first));

    // Retiring the device withdraws it; a later rediscovery issues anew.
    let _ = lifecycle.on_device_vanished(device_id);
    assert_eq!(lifecycle.connect_in_flight_since(device_id), None);
    std::thread::sleep(Duration::from_millis(2));
    let _ = lifecycle.on_discovered(device_id, &info, Some(&fingerprint));
    let reissued = lifecycle
        .connect_in_flight_since(device_id)
        .expect("the reissued connect is in flight");
    assert!(reissued > first);

    lifecycle
        .on_connected(device_id)
        .expect("connected transition");
    assert_eq!(lifecycle.connect_in_flight_since(device_id), None);
}

// ── Discovery misses ────────────────────────────────────────────────────────

fn connected_strip(lifecycle: &mut DeviceLifecycleManager) -> DeviceId {
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Theater Strip");
    let _ = lifecycle.on_discovered(device_id, &info, None);
    lifecycle
        .on_connected(device_id)
        .expect("a discovered device should accept the connected transition");
    device_id
}

#[test]
fn a_live_device_rides_out_its_tolerated_misses_then_retires() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let strip = connected_strip(&mut lifecycle);

    assert_eq!(
        lifecycle.on_discovery_miss(strip, 1),
        DiscoveryMiss::Tolerated
    );
    assert_eq!(
        lifecycle.state(strip),
        Some(DeviceState::Connected),
        "one missed scan leaves a streaming device streaming"
    );

    let DiscoveryMiss::Retired(actions) = lifecycle.on_discovery_miss(strip, 1) else {
        panic!("the second miss in a row should retire the device");
    };
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Disconnect { .. }))
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, LifecycleAction::Unmap { .. }))
    );
    assert_eq!(lifecycle.state(strip), Some(DeviceState::Known));
}

#[test]
fn a_scan_that_sees_a_device_starts_its_misses_over() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let strip = connected_strip(&mut lifecycle);

    assert_eq!(
        lifecycle.on_discovery_miss(strip, 1),
        DiscoveryMiss::Tolerated
    );
    lifecycle.on_discovery_seen(strip);
    assert_eq!(
        lifecycle.on_discovery_miss(strip, 1),
        DiscoveryMiss::Tolerated,
        "misses only count in a row"
    );
    assert_eq!(lifecycle.state(strip), Some(DeviceState::Connected));
}

#[test]
fn reconciling_a_tracked_device_keeps_its_misses() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let strip = connected_strip(&mut lifecycle);
    let info = device_info(strip, "Theater Strip");

    assert_eq!(
        lifecycle.on_discovery_miss(strip, 1),
        DiscoveryMiss::Tolerated
    );
    let _ = lifecycle.on_discovered_with_behavior(
        strip,
        &info,
        None,
        DiscoveryConnectBehavior::AutoConnect,
    );
    assert!(
        matches!(
            lifecycle.on_discovery_miss(strip, 1),
            DiscoveryMiss::Retired(_)
        ),
        "a layout edit is not a sighting, so the second miss still retires"
    );
}

#[test]
fn a_device_that_is_not_live_retires_on_its_first_miss() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Parked Strip");
    let _ = lifecycle.on_discovered(device_id, &info, None);
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Known));

    assert!(matches!(
        lifecycle.on_discovery_miss(device_id, 1),
        DiscoveryMiss::Retired(_)
    ));
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Known));
}

#[test]
fn a_reconnecting_device_counts_as_live_for_a_miss() {
    let mut lifecycle = DeviceLifecycleManager::new();
    let device_id = DeviceId::new();
    let info = device_info(device_id, "Flaky Strip");
    let _ = lifecycle.on_discovered(device_id, &info, None);
    lifecycle
        .on_connect_failed(device_id)
        .expect("a failed connect should move the device to reconnecting");
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));

    assert_eq!(
        lifecycle.on_discovery_miss(device_id, 1),
        DiscoveryMiss::Tolerated
    );
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Reconnecting));
}
