//! Integration tests for the render thread and frame pipeline.
//!
//! These tests prove that the render thread correctly orchestrates:
//! Effect render → Spatial sample → Device push → Bus publish.

#[path = "support/rig.rs"]
mod rig;

use std::collections::{HashMap, VecDeque};
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[cfg(feature = "wgpu")]
use tokio::sync::oneshot;
use tokio::sync::{Mutex, Notify, RwLock, watch};

use hypercolor_core::asset::AssetLibrary;
use hypercolor_core::attachment::ComponentRegistry;
use hypercolor_core::bus::{CanvasFrame, DisplayZoneFrame, HypercolorBus, PreviewKind};
#[cfg(feature = "wgpu")]
use hypercolor_core::bus::{
    DisplayZoneOutputRoute, DisplayZoneViewport, ScreenBackdropRoute, ZonePreviewFrame,
};
use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{
    BackendManager, DeviceLifecycleManager, DeviceRegistry, ReconnectPolicy, UsbProtocolConfigStore,
};
use hypercolor_core::effect::{EffectRegistry, builtin::register_builtin_effects};
use hypercolor_core::engine::{FpsTier, RenderLoop};
use hypercolor_core::input::screen::consumer::{
    CaptureEpoch, CaptureSourceId, PixelExtent, ScreenCaptureDemand,
};
use hypercolor_core::input::screen::implementer::{
    CaptureColorimetry, CaptureGeometry, CapturePixelFormat, CaptureRotation, CpuReductionExecutor,
    PhysicalOrigin, ScreenBranchPayload, ScreenBranchPublisher, ScreenPublicationColorimetry,
    ScreenPublicationHealth, ScreenPublicationMetadata, ScreenSurfacePayload,
    ScreenWorkerExactLedgerBuilder, SourceScale,
};
#[cfg(all(target_os = "macos", feature = "wgpu"))]
use hypercolor_core::input::screen::implementer::{
    MacosNativeTargetManifest, PlatformGpuApi, ScreenNativeWorkPayload,
};
#[cfg(all(target_os = "macos", feature = "wgpu"))]
use hypercolor_core::input::screen::planner::{
    BoundScreenNativeTargetPreparation, ScreenColorTransformCapabilities,
    ScreenExecutorColorCapabilities, ScreenNativePreparationPayload,
    ScreenPublicationExecutorRequest,
};
use hypercolor_core::input::screen::planner::{
    CaptureBackendId, RegisteredScreenBranchDemand, ResolvedScreenBranchDemand,
    ResolvedScreenPublicationDescriptor, ResolvedScreenSource, ResolvedScreenSourceConfig,
    ScreenBackendResourceIdentity, ScreenCursorCapabilities, ScreenNativeExecutionPolicy,
    ScreenPublicationExecutor, ScreenPublicationHub, ScreenResourceApi, ScreenResourceLifetime,
    ScreenSourceReflection, ScreenSourceSelector, ScreenWorkerBinding, ScreenWorkerBindingState,
    ScreenWorkerPreparation, ScreenWorkerPreparationTicket, ScreenWorkerRetirement,
};
use hypercolor_core::input::{
    AudioSource, AudioSourceRole, InputData, InputManager, InteractionSource,
    InteractionSourceRole, ManagedSource, ManagedSourceRole, ScreenSource, ScreenSourceRole,
    SourceKind, SourceRoleBinding,
};
#[cfg(feature = "wgpu")]
use hypercolor_core::scene::interpolate_color;
use hypercolor_core::scene::screens::screen_zone_id;
use hypercolor_core::scene::{SceneManager, ZoneMetaPatch, make_scene};
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_daemon::attachment_profiles::ComponentProfileStore;
use hypercolor_daemon::device_settings::DeviceSettingsStore;
use hypercolor_daemon::display_preferences::DisplayPreferencesStore;
use hypercolor_daemon::domain::DeviceBindingMigrationContext;
use hypercolor_daemon::domain::layout::LayoutContext;
use hypercolor_daemon::domain::scene::{SceneMutation, SceneService};
use hypercolor_daemon::domain::spatial::SpatialService;
use hypercolor_driver_api::{BackendInfo, DeviceBackend, Frame, Submission};
use hypercolor_driver_support::CredentialStore;
use hypercolor_types::audio::AudioData;
#[cfg(feature = "wgpu")]
use hypercolor_types::canvas::Rgb;
use hypercolor_types::canvas::Rgba;
use hypercolor_types::config::RenderAccelerationMode;
use hypercolor_types::control::ControlValue;
#[cfg(feature = "wgpu")]
use hypercolor_types::device::DisplayFrameFormat;
use hypercolor_types::device::{DeviceError, DeviceId, DeviceInfo, DeviceState};
use hypercolor_types::effect::{EffectId, EffectMetadata};
use hypercolor_types::event::{
    EffectStopReason, FrameData, HypercolorEvent, InputButtonState, InputEvent, TimedInputEvent,
};
use hypercolor_types::layer::{SceneLayer, SceneLayerId};
use hypercolor_types::library::PresetId;
use hypercolor_types::scene::{
    DisplayFaceTarget, Scene, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneRole,
};
use hypercolor_types::session::OffOutputBehavior;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};

use hypercolor_daemon::SceneTransactionQueue;
#[cfg(feature = "wgpu")]
use hypercolor_daemon::canvas_capture::{CanvasCaptureRequest, CanvasImageFormat, capture_canvas};
use hypercolor_daemon::discovery::DiscoveryRuntime;
use hypercolor_daemon::domain::diagnostics::render_thread_check;
use hypercolor_daemon::logical_devices::LogicalDevice;
use hypercolor_daemon::output_power::{OutputOverride, OutputPower, OutputPowerState};
use hypercolor_daemon::performance::PerformanceTracker;
#[cfg(feature = "wgpu")]
use hypercolor_daemon::preview_runtime::ZonePreviewFrameReceiver;
use hypercolor_daemon::preview_runtime::{
    PreviewPixelFormat, PreviewRuntime, PreviewStreamDemand, ZonePreviewSelection,
};
#[cfg(feature = "wgpu")]
use hypercolor_daemon::render_thread::gpu_errors::gpu_error_totals;
use hypercolor_daemon::render_thread::supervision::{InjectedRenderFault, RENDER_FAILURE_FILE};
use hypercolor_daemon::render_thread::{
    CanvasDims, InputPublicationConsumer, InputPublicationDemand,
    InputPublicationDemandRegistration, RenderFailureKind, RenderFailureRecord,
    RenderRecoveryAction, RenderRestartPolicy, RenderSupervision, RenderSupervisionSnapshot,
    RenderThread, RenderThreadPhase, RenderThreadState,
};

// ── Helpers ─────────────────────────────────────────────────────────────────

fn test_layout(zones: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "test".into(),
        name: "Test Layout".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones,

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn test_discovery_runtime(
    device_registry: DeviceRegistry,
    backend_manager: Arc<Mutex<BackendManager>>,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    event_bus: Arc<HypercolorBus>,
    spatial: SpatialService,
) -> DiscoveryRuntime {
    let state_dir = std::env::temp_dir().join(format!(
        "hypercolor-render-discovery-{}",
        uuid::Uuid::now_v7()
    ));
    let scene_transactions = SceneTransactionQueue::default();
    let scene_manager =
        SceneService::with_temporary_store(SceneManager::with_default(), Arc::clone(&event_bus))
            .expect("temporary scene store should open");
    let layout = LayoutContext::new_test_context(
        HashMap::new(),
        state_dir.join("layouts.json"),
        HashMap::new(),
        state_dir.join("layout-auto-exclusions.json"),
        spatial,
        scene_manager,
        scene_transactions,
        state_dir.join("runtime-state.json"),
    );
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let attachment_profiles = Arc::new(RwLock::new(ComponentProfileStore::new(
        state_dir.join("attachment-profiles.json"),
    )));
    let device_settings = OutputPower::new(DeviceSettingsStore::new(
        state_dir.join("device-settings.json"),
    ))
    .device_settings();
    DiscoveryRuntime {
        device_registry,
        backend_manager,
        lifecycle_manager,
        reconnect_tasks: Arc::new(StdMutex::new(HashMap::new())),
        event_bus,
        layout: layout.clone(),
        binding_migration: Arc::new(DeviceBindingMigrationContext::new(
            layout,
            Arc::clone(&logical_devices),
            state_dir.join("logical-devices.json"),
            Arc::clone(&attachment_profiles),
            device_settings.clone(),
            Arc::new(RwLock::new(
                DisplayPreferencesStore::new(state_dir.join("display-preferences.json"))
                    .expect("display preference store"),
            )),
            state_dir.join("device-binding-migration.json"),
        )),
        logical_devices,
        logical_devices_path: state_dir.join("logical-devices.json"),
        attachment_registry: Arc::new(RwLock::new(ComponentRegistry::new())),
        attachment_profiles,
        device_settings,
        runtime_state_path: state_dir.join("runtime-state.json"),
        device_aliases_path: state_dir.join("device-aliases.json"),
        usb_protocol_configs: UsbProtocolConfigStore::new(),
        unclaimed_devices: hypercolor_core::device::UnclaimedDeviceStore::new(),
        bridge_output_locks: hypercolor_daemon::discovery::BridgeOutputLocks::default(),
        software_conflicts: hypercolor_core::device::SoftwareConflictStore::new(),
        probe_serializer: Arc::default(),
        credential_store: Arc::new(
            CredentialStore::open_blocking(&state_dir).expect("test credential store"),
        ),
        in_progress: Arc::new(AtomicBool::new(false)),
        pending_scans: Arc::default(),
        target_lanes: Arc::default(),
        task_spawner: tokio::runtime::Handle::current(),
    }
}

fn demand_input(
    render_thread: &RenderThread,
    consumer: InputPublicationConsumer,
    source: SourceKind,
) -> InputPublicationDemandRegistration {
    let demand = if source == SourceKind::Screen {
        InputPublicationDemand::default().with_screen(
            60,
            PixelExtent::new(320, 200).expect("test screen extent should be non-empty"),
        )
    } else {
        InputPublicationDemand::default().with_source(source, 60)
    };
    render_thread
        .input_publication_demands()
        .register(consumer, demand)
}

fn strip_zone(id: &str, device_id: &str, led_count: u32) -> Output {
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

fn point_zone(id: &str, device_id: &str, x: f32, y: f32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: device_id.into(),
        zone_name: None,

        position: NormalizedPosition { x, y },
        size: NormalizedPosition { x: 0.2, y: 0.2 },
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Point,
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

fn assert_canvas_zone_frame(
    frame: &DisplayZoneFrame,
    width: u32,
    height: u32,
    first_pixel: [u8; 4],
) {
    let DisplayZoneFrame::Canvas(frame) = frame else {
        panic!("test display zone frame should be a canvas");
    };
    assert_eq!(frame.width, width);
    assert_eq!(frame.height, height);
    assert_eq!(&frame.rgba_bytes()[0..4], first_pixel.as_slice());
}

fn builtin_effect_registry() -> EffectRegistry {
    let mut registry = EffectRegistry::new(Vec::new());
    register_builtin_effects(&mut registry);
    registry
}

fn test_asset_library() -> Arc<RwLock<AssetLibrary>> {
    let asset_tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    let asset_dir = asset_tempdir.path().join("assets");
    Arc::new(RwLock::new(
        AssetLibrary::open(asset_dir).expect("test asset library should open"),
    ))
}

fn builtin_effect_id(registry: &EffectRegistry, stem: &str) -> EffectId {
    registry
        .iter()
        .find_map(|(id, entry)| (entry.metadata.source.source_stem() == Some(stem)).then_some(*id))
        .expect("builtin effect should exist")
}

fn builtin_effect_metadata(registry: &EffectRegistry, stem: &str) -> EffectMetadata {
    registry
        .iter()
        .find_map(|(_, entry)| {
            (entry.metadata.source.source_stem() == Some(stem)).then_some(entry.metadata.clone())
        })
        .expect("builtin effect should exist")
}

struct SlowDisconnectFailBackend {
    info: DeviceInfo,
    disconnect_started: Arc<Notify>,
    disconnect_delay: Duration,
    connected: AtomicBool,
}

struct FencedRecoveryBackend {
    device_id: DeviceId,
    attempts: AtomicUsize,
    allow_success: Notify,
    disconnects: AtomicUsize,
}

impl FencedRecoveryBackend {
    fn new(info: DeviceInfo) -> Self {
        Self {
            device_id: info.id,
            attempts: AtomicUsize::new(0),
            allow_success: Notify::new(),
            disconnects: AtomicUsize::new(0),
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for FencedRecoveryBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "fenced".to_owned(),
            name: "Fenced Recovery Backend".to_owned(),
            description: "Controls failure and success ordering for lifecycle tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.disconnects.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        if *id != self.device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        let attempt = self.attempts.fetch_add(1, Ordering::AcqRel);
        if attempt == 0 {
            return Err(DeviceError::write(id, "failure before newer success"));
        }

        self.allow_success.notified().await;
        Ok(())
    }
}

impl SlowDisconnectFailBackend {
    fn new(info: DeviceInfo, disconnect_started: Arc<Notify>, disconnect_delay: Duration) -> Self {
        Self {
            info,
            disconnect_started,
            disconnect_delay,
            connected: AtomicBool::new(true),
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for SlowDisconnectFailBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Slow Disconnect Mock".to_owned(),
            description: "Fails writes and delays disconnect for render loop tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.info.id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.info.id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.disconnect_started.notify_waiters();
        tokio::time::sleep(self.disconnect_delay).await;
        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }
        Err(DeviceError::write(id, "forced async write failure"))
    }
}

/// Backend whose deliveries fail the way the USB actor reports a write it
/// survives: a transient acknowledgement, until `failures_left` runs out.
struct TransientWriteFailureBackend {
    device_id: DeviceId,
    failures_left: Arc<AtomicUsize>,
    deliveries: Arc<AtomicUsize>,
    /// Deliveries seen when the lifecycle first tore the session down.
    deliveries_at_disconnect: Arc<StdMutex<Option<usize>>>,
}

#[async_trait::async_trait]
impl DeviceBackend for TransientWriteFailureBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Transient Write Failure Mock".to_owned(),
            description: "Acknowledges deliveries as transient failures for lifecycle tests"
                .to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        self.deliveries_at_disconnect
            .lock()
            .expect("disconnect probe lock should not be poisoned")
            .get_or_insert(self.deliveries.load(Ordering::SeqCst));
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        Err(DeviceError::protocol(
            id,
            "transient failure mock only answers tracked deliveries",
        ))
    }

    async fn submit_frame(&self, device_id: &DeviceId, frame: Frame) -> Submission {
        let (_, attempt) = frame.into_parts();
        let transmission = attempt.start();
        self.deliveries.fetch_add(1, Ordering::SeqCst);
        if *device_id == self.device_id
            && self
                .failures_left
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        {
            return transmission
                .failed_transient(DeviceError::write(
                    device_id,
                    "hid write reported a short count",
                ))
                .into();
        }
        transmission.written().into()
    }
}

#[derive(Clone)]
struct ActiveEffectSeed {
    metadata: Option<EffectMetadata>,
    controls: HashMap<String, ControlValue>,
    preset_id: Option<PresetId>,
}

fn idle_effect() -> ActiveEffectSeed {
    ActiveEffectSeed {
        metadata: None,
        controls: HashMap::new(),
        preset_id: None,
    }
}

fn active_builtin_effect(stem: &str, controls: HashMap<String, ControlValue>) -> ActiveEffectSeed {
    let registry = builtin_effect_registry();
    let metadata = builtin_effect_metadata(&registry, stem);
    ActiveEffectSeed {
        metadata: Some(metadata),
        controls,
        preset_id: None,
    }
}

fn solid_color_controls(r: u8, g: u8, b: u8) -> HashMap<String, ControlValue> {
    HashMap::from([(
        "color".into(),
        ControlValue::linear_color([
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ]),
    )])
}

fn primary_zone(
    effect_id: EffectId,
    controls: HashMap<String, ControlValue>,
    layout: SpatialLayout,
) -> Zone {
    let layers = vec![SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        controls.clone(),
        HashMap::new(),
        None,
    )];
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: "Primary".into(),
        description: None,
        layers,
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Primary,
        controls_version: 0,
        layers_version: 0,
    }
}

fn custom_zone(
    name: &str,
    effect_id: EffectId,
    controls: HashMap<String, ControlValue>,
    layout: SpatialLayout,
) -> Zone {
    let layers = vec![SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        controls.clone(),
        HashMap::new(),
        None,
    )];
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: name.into(),
        description: None,
        layers,
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Custom,
        controls_version: 0,
        layers_version: 0,
    }
}

fn display_zone(
    device_id: DeviceId,
    effect_id: EffectId,
    controls: HashMap<String, ControlValue>,
    layout: SpatialLayout,
) -> Zone {
    let layers = vec![SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        controls.clone(),
        HashMap::new(),
        None,
    )];
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: screen_zone_id(device_id),
        name: "Display".into(),
        description: None,
        layers,
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: Some(DisplayFaceTarget::new(device_id)),
        role: ZoneRole::Display,
        controls_version: 0,
        layers_version: 0,
    }
}

/// Pixel feed driving an [`ExactScreenSource`].
enum ScreenFeed {
    Fixed(Vec<u8>),
    #[cfg(feature = "wgpu")]
    Sequence {
        pending: VecDeque<Vec<u8>>,
        last: Vec<u8>,
        advance: Arc<AtomicBool>,
    },
    Stallable {
        pixels: Vec<u8>,
        stalled: Arc<AtomicBool>,
    },
}

impl ScreenFeed {
    fn next(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Fixed(pixels) => Some(pixels.clone()),
            #[cfg(feature = "wgpu")]
            Self::Sequence {
                pending,
                last,
                advance,
            } => {
                if advance.load(Ordering::Acquire) {
                    Some(pending.pop_front().unwrap_or_else(|| last.clone()))
                } else {
                    Some(pending.front().cloned().unwrap_or_else(|| last.clone()))
                }
            }
            Self::Stallable { pixels, stalled } => {
                (!stalled.load(Ordering::Acquire)).then(|| pixels.clone())
            }
        }
    }
}

struct ExactScreenAllocation {
    binding: ScreenWorkerBinding,
    descriptors: Vec<ResolvedScreenPublicationDescriptor>,
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    native: Vec<MacosNativeBranch>,
    _lifetimes: Box<[ScreenResourceLifetime]>,
}

/// One daemon-prepared Metal target bound to a fixture branch.
#[cfg(all(target_os = "macos", feature = "wgpu"))]
struct MacosNativeBranch {
    descriptor: ResolvedScreenPublicationDescriptor,
    bound: BoundScreenNativeTargetPreparation,
    capture_lifetime: ScreenResourceLifetime,
}

#[derive(Default)]
struct ExactScreenShared {
    hub: StdMutex<Option<Arc<ScreenPublicationHub>>>,
    allocations: StdMutex<Vec<ExactScreenAllocation>>,
    feed: StdMutex<Option<ScreenFeed>>,
    demand_active: AtomicBool,
    stop: AtomicBool,
}

/// Exact CPU screen source for render-thread tests.
///
/// The source resolves CPU branches against a fixed-extent synthetic
/// display, acknowledges worker tickets with an exact ledger, and publishes
/// its pixel feed into the committed hub branches from a worker thread at
/// roughly the daemon's screen cadence, mirroring a capture backend without
/// any native acquisition.
struct ExactScreenSource {
    running: bool,
    capture_demand: ScreenCaptureDemand,
    transitions: Option<Arc<StdMutex<Vec<bool>>>>,
    source: ResolvedScreenSource,
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    metal_source: StdMutex<Option<ResolvedScreenSource>>,
    shared: Arc<ExactScreenShared>,
    worker: Option<std::thread::JoinHandle<()>>,
}

const EXACT_SCREEN_WIDTH: u32 = 320;
const EXACT_SCREEN_HEIGHT: u32 = 200;

/// Left half `left`, right half `right`, at the exact source extent.
fn split_screen_pixels(left: [u8; 3], right: [u8; 3]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((EXACT_SCREEN_WIDTH * EXACT_SCREEN_HEIGHT * 4) as usize);
    for _ in 0..EXACT_SCREEN_HEIGHT {
        for x in 0..EXACT_SCREEN_WIDTH {
            let rgb = if x < EXACT_SCREEN_WIDTH / 2 {
                left
            } else {
                right
            };
            pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    pixels
}

/// Wrap RGBA fixture pixels in an IOSurface-backed BGRA capture frame the
/// daemon's Metal importer accepts.
#[cfg(all(target_os = "macos", feature = "wgpu"))]
fn macos_fixture_surface(
    rgba: &[u8],
    sequence: u64,
) -> anyhow::Result<hypercolor_core::input::screen::implementer::PlatformGpuSurface> {
    use hypercolor_macos_capture::{
        MacosCaptureColorimetry, MacosCaptureFrame, MacosCaptureGeometry, MacosCapturePixelFormat,
        MacosCaptureSurface, MacosColorPrimaries, MacosColorRange, MacosPixelExtent,
        MacosPixelRect, MacosPointRect, MacosScale, MacosTransferFunction,
    };
    let mut bgra = rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let extent = MacosPixelExtent::new(EXACT_SCREEN_WIDTH, EXACT_SCREEN_HEIGHT)?;
    let (surface, plane) = MacosCaptureSurface::new_native_bgra_fixture(extent, &bgra)?;
    let width = f64::from(EXACT_SCREEN_WIDTH);
    let height = f64::from(EXACT_SCREEN_HEIGHT);
    let frame = MacosCaptureFrame {
        epoch: 1,
        sequence,
        display_time: sequence,
        storage_extent: extent,
        planes: Arc::from([plane]),
        pixel_format: MacosCapturePixelFormat::Bgra8,
        color: MacosCaptureColorimetry {
            primaries: MacosColorPrimaries::Srgb,
            transfer: MacosTransferFunction::Srgb,
            matrix: None,
            range: MacosColorRange::Full,
            chroma_location: None,
        },
        geometry: MacosCaptureGeometry {
            display_scale_factor: MacosScale::display(1.0)?,
            content_scale: MacosScale::new(1.0)?,
            content_rect_points: MacosPointRect::new(0.0, 0.0, width, height)?,
            content_rect_pixels: MacosPixelRect::new(
                0,
                0,
                EXACT_SCREEN_WIDTH,
                EXACT_SCREEN_HEIGHT,
            )?,
            screen_rect_points: None,
            bounding_rect_points: None,
            bounding_rect_pixels: None,
        },
        damage: Arc::from([]),
        cursor_composed: false,
        surface,
    };
    let iosurface_id = u64::from(frame.surface.iosurface_id);
    Ok(
        hypercolor_core::input::screen::implementer::PlatformGpuSurface::new(
            PlatformGpuApi::Metal,
            iosurface_id,
            PixelExtent::new(EXACT_SCREEN_WIDTH, EXACT_SCREEN_HEIGHT)?,
            CapturePixelFormat::Bgra8,
            Arc::new(frame),
        )?,
    )
}

/// Screen effects on macOS publish only through the renderer's Metal target,
/// so screen pipeline tests run the GPU compositor there.
fn configure_screen_acceleration(state: &mut RenderThreadState) {
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    {
        state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    }
    #[cfg(not(all(target_os = "macos", feature = "wgpu")))]
    {
        let _ = state;
    }
}

impl ExactScreenSource {
    fn new(pixels: Vec<u8>) -> Self {
        Self::with_feed(ScreenFeed::Fixed(pixels))
    }

    #[cfg(feature = "wgpu")]
    fn sequenced(frames: Vec<Vec<u8>>, advance: Arc<AtomicBool>) -> Self {
        let pending: VecDeque<_> = frames.into();
        let last = pending
            .back()
            .cloned()
            .expect("sequenced exact screen source requires at least one frame");
        Self::with_feed(ScreenFeed::Sequence {
            pending,
            last,
            advance,
        })
    }

    fn stallable(pixels: Vec<u8>, stalled: Arc<AtomicBool>) -> Self {
        Self::with_feed(ScreenFeed::Stallable { pixels, stalled })
    }

    fn with_transitions(mut self, transitions: Arc<StdMutex<Vec<bool>>>) -> Self {
        self.transitions = Some(transitions);
        self
    }

    fn with_feed(feed: ScreenFeed) -> Self {
        let extent = PixelExtent::new(EXACT_SCREEN_WIDTH, EXACT_SCREEN_HEIGHT)
            .expect("exact screen fixture extent is non-empty");
        let geometry = CaptureGeometry::new(
            PhysicalOrigin::default(),
            extent,
            extent,
            CaptureRotation::Identity,
            None,
            SourceScale::ONE,
        )
        .expect("exact screen fixture geometry is valid");
        let source = ResolvedScreenSource::new(
            ScreenSourceSelector::Configured,
            CaptureEpoch {
                source_id: CaptureSourceId::new("synthetic:render-thread-screen")
                    .expect("exact screen fixture id is non-empty"),
                topology_generation: 1,
                session_generation: 1,
            },
            ResolvedScreenSourceConfig::new_with_cursor_capabilities(
                geometry,
                extent,
                ScreenSourceReflection::None,
                CapturePixelFormat::Rgba8,
                CaptureColorimetry::SRGB,
                ScreenCursorCapabilities::clean_with_separate_cursor(),
                ScreenBackendResourceIdentity::new(
                    CaptureBackendId::Synthetic,
                    ScreenResourceApi::Cpu,
                    1,
                    1,
                ),
            ),
        );
        let shared = Arc::new(ExactScreenShared::default());
        *shared.feed.lock().expect("exact screen feed lock") = Some(feed);
        Self {
            running: false,
            capture_demand: ScreenCaptureDemand::Inactive,
            transitions: None,
            source,
            #[cfg(all(target_os = "macos", feature = "wgpu"))]
            metal_source: StdMutex::new(None),
            shared,
            worker: None,
        }
    }

    /// Production macOS publishes only through the renderer's Metal target,
    /// so the fixture mirrors a ScreenCaptureKit source on that device.
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    fn metal_source_for(
        &self,
        target: &hypercolor_core::input::screen::planner::ScreenNativeExecutionTarget,
    ) -> ResolvedScreenSource {
        let mut slot = self
            .metal_source
            .lock()
            .expect("exact screen metal source lock");
        if let Some(source) = slot.as_ref() {
            return source.clone();
        }
        let extent = PixelExtent::new(EXACT_SCREEN_WIDTH, EXACT_SCREEN_HEIGHT)
            .expect("exact screen fixture extent is non-empty");
        let geometry = CaptureGeometry::new(
            PhysicalOrigin::default(),
            extent,
            extent,
            CaptureRotation::Identity,
            None,
            SourceScale::ONE,
        )
        .expect("exact screen fixture geometry is valid");
        let source = ResolvedScreenSource::new(
            ScreenSourceSelector::Configured,
            self.source.epoch().clone(),
            ResolvedScreenSourceConfig::new_with_cursor_capabilities(
                geometry,
                extent,
                ScreenSourceReflection::None,
                CapturePixelFormat::Bgra8,
                CaptureColorimetry::SRGB,
                ScreenCursorCapabilities::clean_with_separate_cursor(),
                ScreenBackendResourceIdentity::new_with_physical_gpu_device(
                    CaptureBackendId::ScreenCaptureKit,
                    ScreenResourceApi::PlatformGpu(PlatformGpuApi::Metal),
                    target.physical_gpu_device().clone(),
                    1,
                    1,
                ),
            ),
        );
        *slot = Some(source.clone());
        source
    }

    fn run_publisher(shared: &ExactScreenShared) {
        let mut sequence = 0_u64;
        while !shared.stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(8));
            if !shared.demand_active.load(Ordering::Acquire) {
                continue;
            }
            let Some(hub) = shared.hub.lock().expect("exact screen hub lock").clone() else {
                continue;
            };
            let pixels = shared
                .feed
                .lock()
                .expect("exact screen feed lock")
                .as_mut()
                .and_then(ScreenFeed::next);
            let Some(pixels) = pixels else {
                continue;
            };
            sequence += 1;
            let allocations = shared
                .allocations
                .lock()
                .expect("exact screen allocation lock");
            for allocation in allocations.iter() {
                let metadata_for = |publisher: &ScreenBranchPublisher| {
                    let now = std::time::Instant::now();
                    ScreenPublicationMetadata::try_new(
                        publisher.descriptor().source_epoch().clone(),
                        publisher.plan_generation(),
                        std::num::NonZeroU64::new(sequence)
                            .expect("exact screen sequence starts at one"),
                        now,
                        now,
                        now + Duration::from_secs(1),
                        ScreenPublicationHealth::Healthy,
                    )
                    .expect("exact screen publication timeline is valid")
                };
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                for branch in &allocation.native {
                    let Ok(publisher) = hub.publisher(&branch.descriptor, &allocation.binding)
                    else {
                        continue;
                    };
                    let Ok(surface) = macos_fixture_surface(&pixels, sequence) else {
                        continue;
                    };
                    let Ok(surface) = branch.bound.retain_on_surface_with_capture_allocation(
                        surface,
                        branch.capture_lifetime.clone(),
                    ) else {
                        continue;
                    };
                    let payload = ScreenNativeWorkPayload::new(
                        ScreenPublicationColorimetry::new(branch.descriptor.source_colorimetry()),
                        &surface,
                    );
                    let _ = hub.publish(
                        &publisher,
                        ScreenBranchPayload::NativeWork(payload),
                        &metadata_for(&publisher),
                    );
                }
                for descriptor in &allocation.descriptors {
                    if !matches!(descriptor.executor(), ScreenPublicationExecutor::Cpu) {
                        continue;
                    }
                    let Ok(publisher) = hub.publisher(descriptor, &allocation.binding) else {
                        continue;
                    };
                    let payload = ScreenSurfacePayload::try_new(
                        descriptor.geometry().output_extent(),
                        CapturePixelFormat::Rgba8,
                        ScreenPublicationColorimetry::new(
                            descriptor.physical().color_pipeline().output(),
                        ),
                        &pixels,
                    )
                    .expect("exact screen fixture pixels match the resolved branch");
                    let _ = hub.publish(
                        &publisher,
                        ScreenBranchPayload::Surface(payload),
                        &metadata_for(&publisher),
                    );
                }
            }
        }
    }
}

impl Drop for ExactScreenSource {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl ManagedSource for ExactScreenSource {
    fn name(&self) -> &'static str {
        "exact_screen"
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.running = true;
        if self.worker.is_none() {
            let shared = Arc::clone(&self.shared);
            self.worker = Some(std::thread::spawn(move || {
                ExactScreenSource::run_publisher(&shared);
            }));
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.running = false;
        self.capture_demand = ScreenCaptureDemand::Inactive;
        self.shared.demand_active.store(false, Ordering::Release);
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        Ok(InputData::None)
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

impl SourceRoleBinding for ExactScreenSource {
    type Role = ScreenSourceRole;
}

impl ScreenSource for ExactScreenSource {
    fn screen_capture_demand(&self) -> ScreenCaptureDemand {
        self.capture_demand
    }

    fn set_screen_capture_demand(&mut self, demand: ScreenCaptureDemand) -> anyhow::Result<()> {
        self.capture_demand = demand;
        self.shared
            .demand_active
            .store(demand.is_active(), Ordering::Release);
        if let Some(transitions) = &self.transitions {
            transitions
                .lock()
                .expect("transition log should lock")
                .push(demand.is_active());
        }
        Ok(())
    }

    fn set_screen_publication_hub(&mut self, hub: Arc<ScreenPublicationHub>) {
        *self.shared.hub.lock().expect("exact screen hub lock") = Some(hub);
    }

    /// The fixture stands in for ScreenCaptureKit when the Metal path is
    /// compiled, so it carries the same native-only execution policy.
    fn native_execution_policy(&self) -> ScreenNativeExecutionPolicy {
        if cfg!(all(target_os = "macos", feature = "wgpu")) {
            ScreenNativeExecutionPolicy::Required
        } else {
            ScreenNativeExecutionPolicy::Preferred
        }
    }

    fn resolve_screen_publication_branch(
        &self,
        demand: &RegisteredScreenBranchDemand,
    ) -> anyhow::Result<Option<ResolvedScreenBranchDemand>> {
        #[cfg(all(target_os = "macos", feature = "wgpu"))]
        if let ScreenPublicationExecutorRequest::SourceNative(target)
        | ScreenPublicationExecutorRequest::SourceNativeRequired(target) =
            demand.request().executor()
        {
            let source = self.metal_source_for(target);
            return Ok(Some(demand.resolve_with_executor_capabilities(
                &source,
                ScreenExecutorColorCapabilities::new(
                    ScreenColorTransformCapabilities::NONE,
                    target.color_capabilities(),
                ),
            )?));
        }
        let capabilities = CpuReductionExecutor::new(NonZeroUsize::MIN, NonZeroU32::MIN)
            .expect("exact screen fixture CPU reducer builds")
            .capabilities();
        Ok(Some(demand.resolve_with_color_capabilities(
            &self.source,
            capabilities,
        )?))
    }

    fn owns_screen_publication_source(&self, source_id: &CaptureSourceId) -> bool {
        self.source.epoch().source_id == *source_id
    }

    fn begin_screen_publication_preparation(
        &mut self,
        ticket: ScreenWorkerPreparationTicket,
    ) -> anyhow::Result<ScreenWorkerPreparation> {
        let shared = Arc::clone(&self.shared);
        let abort_shared = Arc::clone(&self.shared);
        let source_id = self.source.epoch().source_id.clone();
        Ok(ScreenWorkerPreparation::with_abort(
            async move {
                let mut ledger = ScreenWorkerExactLedgerBuilder::new(ticket)?;
                let descriptors = ledger
                    .ticket()
                    .candidate_plan()
                    .branches()
                    .iter()
                    .map(|branch| branch.descriptor().clone())
                    .filter(|descriptor| descriptor.source_epoch().source_id == source_id)
                    .collect::<Vec<_>>();
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                let mut native_preparations = Vec::new();
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                for (index, descriptor) in descriptors.iter().enumerate() {
                    let ScreenPublicationExecutor::SourceNative(target) = descriptor.executor()
                    else {
                        continue;
                    };
                    let manifest = MacosNativeTargetManifest::new(descriptor)?;
                    let payload = ScreenNativePreparationPayload::new(
                        descriptor,
                        ledger.ticket().plan_generation(),
                        Arc::new(manifest),
                    );
                    let target_name: Arc<str> = Arc::from(format!("fixture-native-target-{index}"));
                    let capture_name: Arc<str> = Arc::from(format!("fixture-capture-plan-{index}"));
                    let prepared = ledger.prepare_native_target(
                        target,
                        descriptor,
                        &payload,
                        Arc::clone(&target_name),
                        "worker-runtime-total",
                    )?;
                    let capture_bytes = u64::from(EXACT_SCREEN_WIDTH * EXACT_SCREEN_HEIGHT * 4);
                    ledger.preflight_additional_bytes(capture_bytes)?;
                    ledger.report_scoped(&capture_name, "worker-runtime-total", capture_bytes)?;
                    native_preparations.push((
                        descriptor.clone(),
                        prepared,
                        target_name,
                        capture_name,
                    ));
                }
                let reports = ledger
                    .ticket()
                    .required_minimums()
                    .iter()
                    .map(|minimum| (Arc::clone(minimum.name()), minimum.minimum_bytes()))
                    .collect::<Vec<_>>();
                for (name, bytes) in reports {
                    ledger.report(&name, bytes)?;
                }
                let exact = ledger.finish()?;
                let binding = exact.token().binding().clone();
                let (token, lifetimes) = exact.into_parts();
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                let native = native_preparations
                    .into_iter()
                    .map(|(descriptor, prepared, target_name, capture_name)| {
                        let find = |name: &Arc<str>| {
                            lifetimes
                                .iter()
                                .find(|lifetime| lifetime.resource().name() == name)
                                .cloned()
                        };
                        let target_lifetime = find(&target_name)
                            .ok_or_else(|| anyhow::anyhow!("native target lifetime missing"))?;
                        let shared_lifetime = prepared
                            .shared_resource_name()
                            .cloned()
                            .and_then(|name| find(&name));
                        let capture_lifetime = find(&capture_name)
                            .ok_or_else(|| anyhow::anyhow!("capture lifetime missing"))?;
                        let bound = prepared.bind_with_shared(target_lifetime, shared_lifetime)?;
                        Ok::<_, anyhow::Error>(MacosNativeBranch {
                            descriptor,
                            bound,
                            capture_lifetime,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                shared
                    .allocations
                    .lock()
                    .expect("exact screen allocation lock")
                    .push(ExactScreenAllocation {
                        binding,
                        descriptors,
                        #[cfg(all(target_os = "macos", feature = "wgpu"))]
                        native,
                        _lifetimes: lifetimes,
                    });
                Ok(token)
            },
            move || {
                abort_shared
                    .allocations
                    .lock()
                    .expect("exact screen allocation lock")
                    .retain(|allocation| {
                        allocation.binding.state() != ScreenWorkerBindingState::Aborted
                    });
            },
        ))
    }

    fn begin_screen_publication_retirement(&mut self) -> Option<ScreenWorkerRetirement> {
        let shared = Arc::clone(&self.shared);
        Some(ScreenWorkerRetirement::new(async move {
            shared
                .allocations
                .lock()
                .expect("exact screen allocation lock")
                .retain(|allocation| {
                    allocation.binding.state() != ScreenWorkerBindingState::Retired
                });
            Ok(())
        }))
    }
}

struct MockAudioSource {
    running: bool,
    audio: AudioData,
}

impl MockAudioSource {
    fn new(audio: AudioData) -> Self {
        Self {
            running: false,
            audio,
        }
    }
}

impl ManagedSource for MockAudioSource {
    fn name(&self) -> &'static str {
        "mock_audio"
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.running = false;
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        if !self.running {
            return Ok(InputData::None);
        }

        Ok(InputData::Audio(self.audio.clone()))
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

impl SourceRoleBinding for MockAudioSource {
    type Role = AudioSourceRole;
}

impl AudioSource for MockAudioSource {}

struct DemandGatedMockAudioSource {
    running: bool,
    capture_active: bool,
    audio: AudioData,
    transitions: Arc<StdMutex<Vec<bool>>>,
}

impl DemandGatedMockAudioSource {
    fn new(audio: AudioData, transitions: Arc<StdMutex<Vec<bool>>>) -> Self {
        Self {
            running: false,
            capture_active: false,
            audio,
            transitions,
        }
    }
}

impl ManagedSource for DemandGatedMockAudioSource {
    fn name(&self) -> &'static str {
        "demand_gated_audio"
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.running = false;
        self.capture_active = false;
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        if !self.running {
            return Ok(InputData::None);
        }
        if !self.capture_active {
            return Ok(InputData::Audio(AudioData::silence()));
        }

        Ok(InputData::Audio(self.audio.clone()))
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

impl SourceRoleBinding for DemandGatedMockAudioSource {
    type Role = AudioSourceRole;
}

impl AudioSource for DemandGatedMockAudioSource {
    fn set_audio_capture_active(&mut self, active: bool) -> anyhow::Result<()> {
        self.capture_active = active;
        self.transitions
            .lock()
            .expect("transition log should lock")
            .push(active);
        Ok(())
    }
}

struct EventOnlySource {
    running: bool,
    events: Vec<TimedInputEvent>,
    release_events: Arc<AtomicBool>,
}

impl EventOnlySource {
    fn new(events: Vec<InputEvent>, release_events: Arc<AtomicBool>) -> Self {
        Self {
            running: false,
            events: events
                .into_iter()
                .map(|event| TimedInputEvent {
                    event,
                    at_ms: 0,
                    seq: 0,
                    physical_code: None,
                    repeat_count: 1,
                })
                .collect(),
            release_events,
        }
    }
}

impl ManagedSource for EventOnlySource {
    fn name(&self) -> &'static str {
        "event_only"
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.running = false;
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        Ok(InputData::None)
    }

    fn is_running(&self) -> bool {
        self.running
    }

    fn drain_events(&mut self) -> Vec<TimedInputEvent> {
        if self.release_events.load(Ordering::Acquire) {
            std::mem::take(&mut self.events)
        } else {
            Vec::new()
        }
    }
}

impl SourceRoleBinding for EventOnlySource {
    type Role = InteractionSourceRole;
}

impl InteractionSource for EventOnlySource {}

/// Assert a demand-gated source was switched on exactly once and left off.
///
/// The input publication worker reconciles capture demand as soon as it
/// starts, before the first frame has published the scene's authoritative
/// demand. When that first reconcile wins the race it applies "inactive" to
/// a source whose cached demand was cleared by `start_all`, logging a leading
/// `false`; when the first frame wins, the first application is already
/// `true`. Both orderings are correct, so the contract is the shape of the
/// real transitions, not the presence of the startup no-op.
fn assert_capture_toggled_once(transitions: &[bool]) {
    assert_capture_transitions(
        transitions,
        &[true, false],
        "capture should activate once for the reactive scene and deactivate after it",
    );
}

/// Assert the demand transitions after the optional startup no-op.
fn assert_capture_transitions(transitions: &[bool], expected: &[bool], context: &str) {
    let real = match transitions {
        [false, rest @ ..] => rest,
        rest => rest,
    };
    assert_eq!(real, expected, "{context}; saw {transitions:?}");
}

async fn wait_for_audio_capture_transition(transitions: &Arc<StdMutex<Vec<bool>>>, expected: bool) {
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            let seen = transitions
                .lock()
                .expect("transition log should lock")
                .last()
                .copied();
            if seen == Some(expected) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected audio capture transition");
}

async fn wait_for_screen_capture_transition(
    transitions: &Arc<StdMutex<Vec<bool>>>,
    expected: bool,
) {
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            let seen = transitions
                .lock()
                .expect("transition log should lock")
                .last()
                .copied();
            if seen == Some(expected) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected screen capture transition");
}

async fn wait_for_next_frame(
    rx: &mut watch::Receiver<FrameData>,
    previous_frame_number: u32,
) -> FrameData {
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            rx.changed()
                .await
                .expect("frame sender should remain connected");
            let frame = rx.borrow().clone();
            if frame.frame_number > previous_frame_number {
                break frame;
            }
        }
    })
    .await
    .expect("expected the next frame in time")
}

/// Deadline for liveness waits. Generous on purpose: these bound
/// hangs, they do not assert latency, and 2-second versions flaked
/// whenever the machine was loaded (CI Windows runners, parallel
/// local suites).
const WAIT_DEADLINE: Duration = Duration::from_secs(10);

async fn wait_until<F>(description: &str, condition: F)
where
    F: Fn() -> bool,
{
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"));
}

#[cfg(feature = "wgpu")]
async fn wait_for_next_frame_with_watchdog<F>(
    rx: &mut watch::Receiver<FrameData>,
    previous_frame_number: u32,
    on_timeout: F,
) -> FrameData
where
    F: Fn(&FrameData) -> String,
{
    let (deadline_tx, mut deadline_rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT_DEADLINE);
        let _ = deadline_tx.send(());
    });

    let mut latest_frame = rx.borrow().clone();
    loop {
        tokio::select! {
            changed = rx.changed() => {
                changed.expect("frame sender should remain connected");
                let frame = rx.borrow().clone();
                latest_frame = frame.clone();
                if frame.frame_number > previous_frame_number {
                    return frame;
                }
            }
            _ = &mut deadline_rx => {
                panic!("{}", on_timeout(&latest_frame));
            }
        }
    }
}

async fn wait_for_frame_where<F>(rx: &mut watch::Receiver<FrameData>, predicate: F) -> FrameData
where
    F: Fn(&FrameData) -> bool,
{
    // The matching frame may already be latched; waiting for a fresh
    // publication first would hang on a quiescent channel.
    let current = rx.borrow_and_update().clone();
    if predicate(&current) {
        return current;
    }
    let mut last_frame = None;
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            rx.changed()
                .await
                .expect("frame sender should remain connected");
            let frame = rx.borrow().clone();
            last_frame = Some(frame.clone());
            if predicate(&frame) {
                break frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        let details = last_frame.as_ref().map_or_else(
            || "no frame observed".to_owned(),
            |frame| {
                let zone_ids = frame
                    .zones
                    .iter()
                    .map(|zone| format!("{}={:?}", zone.zone_id, zone.colors.first()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "last frame_number={} zone_ids=[{}]",
                    frame.frame_number, zone_ids
                )
            },
        );
        panic!("expected a matching frame in time: {details}");
    })
}

fn frame_has_zone_colors(frame: &FrameData, left: [u8; 3], right: [u8; 3]) -> bool {
    let zone_color = |zone_id: &str| {
        frame
            .zones
            .iter()
            .find(|zone| zone.zone_id == zone_id)
            .and_then(|zone| zone.colors.first().copied())
    };
    zone_color("zone_left") == Some(left) && zone_color("zone_right") == Some(right)
}

async fn wait_for_canvas_where<F>(
    rx: &mut watch::Receiver<CanvasFrame>,
    predicate: F,
) -> CanvasFrame
where
    F: Fn(&CanvasFrame) -> bool,
{
    // The matching canvas may already be latched; see wait_for_frame_where.
    let current = rx.borrow_and_update().clone();
    if predicate(&current) {
        return current;
    }
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            rx.changed()
                .await
                .expect("canvas sender should remain connected");
            let frame = rx.borrow().clone();
            if predicate(&frame) {
                break frame;
            }
        }
    })
    .await
    .expect("expected a matching canvas in time")
}

#[cfg(feature = "wgpu")]
async fn wait_for_render_loop_frame_number(
    state: &RenderThreadState,
    minimum_frame_number: u64,
) -> u64 {
    let start = std::time::Instant::now();
    loop {
        let frame_number = {
            let render_loop = state.render_loop.read().await;
            render_loop.frame_number()
        };
        if frame_number >= minimum_frame_number {
            return frame_number;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "expected render loop frame_number to reach {minimum_frame_number} within 2 seconds, got {frame_number}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn make_render_state(
    active_effect: ActiveEffectSeed,
    spatial_engine: SpatialEngine,
    backend_manager: BackendManager,
) -> RenderThreadState {
    let (_, power_state) = watch::channel(OutputPowerState::default());
    let event_bus = Arc::new(HypercolorBus::new());
    let mut scene_manager = SceneManager::with_default();
    if let Some(metadata) = active_effect.metadata.as_ref() {
        scene_manager.sync_primary_zone_layout(spatial_engine.layout().as_ref());
        scene_manager
            .upsert_primary_zone(
                metadata,
                active_effect.controls.clone(),
                active_effect.preset_id,
                spatial_engine.layout().as_ref().clone(),
            )
            .expect("test render state should seed a default primary zone");
    }
    let scene_manager = SceneService::with_temporary_store(scene_manager, Arc::clone(&event_bus))
        .expect("temporary scene store should open");
    let scene_plan = scene_manager.plan_reader();
    RenderThreadState {
        effect_registry: Arc::new(RwLock::new(builtin_effect_registry())),
        asset_library: test_asset_library(),
        spatial_engine: SpatialService::new(spatial_engine),
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: DeviceRegistry::new(),
        performance: Arc::new(RwLock::new(PerformanceTracker::default())),
        discovery_runtime: None,
        event_bus: Arc::clone(&event_bus),
        preview_runtime: Arc::new(PreviewRuntime::new(event_bus)),
        zone_layout_previews: Arc::new(
            hypercolor_daemon::zone_layout_preview::ZoneLayoutPreviewStore::default(),
        ),
        render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
        scene_manager,
        scene_plan,
        input_manager: InputManager::new(),
        interaction_routing:
            hypercolor_daemon::interaction_routing::InteractionRoutingControl::default(),
        power_state,
        scene_transactions: SceneTransactionQueue::default(),
        screen_capture_configured: false,
        canvas_dims: CanvasDims::new(320, 200),
        render_acceleration_mode: RenderAccelerationMode::Cpu,
        #[cfg(feature = "wgpu")]
        render_gpu_device: None,
        configured_max_fps_tier: FpsTier::Full.into(),
        face_fps_cap: 30,
    }
}

fn render_layout_context(state: &RenderThreadState) -> LayoutContext {
    let state_dir =
        std::env::temp_dir().join(format!("hypercolor-render-layout-{}", uuid::Uuid::now_v7()));
    LayoutContext::new_test_context(
        HashMap::new(),
        state_dir.join("layouts.json"),
        HashMap::new(),
        state_dir.join("layout-auto-exclusions.json"),
        state.spatial_engine.clone(),
        state.scene_manager.clone(),
        state.scene_transactions.clone(),
        state_dir.join("runtime-state.json"),
    )
}

async fn publish_layout(state: &RenderThreadState, layout: SpatialLayout) {
    render_layout_context(state)
        .test_workflows()
        .publish(layout)
        .await
        .expect("layout authority should publish the update");
}

async fn commit_render_mutation(state: &RenderThreadState, mutation: SceneMutation) {
    state
        .scene_manager
        .commit_mutation(mutation)
        .await
        .expect("render scene mutation should commit");
}

async fn install_render_scenes(
    state: &RenderThreadState,
    scenes: impl IntoIterator<Item = Scene>,
    active_scene_id: SceneId,
) {
    let active = scenes
        .into_iter()
        .find(|scene| scene.id == active_scene_id)
        .expect("the active scene is one of the test's");
    activate_render_scene(state, &active).await;
}

async fn activate_render_scene(state: &RenderThreadState, scene: &Scene) {
    let mut mutation = state.scene_manager.begin_mutation().await;
    rig::show_scene(&mut mutation, scene);
    commit_render_mutation(state, mutation).await;
}

async fn install_render_effect(
    state: &RenderThreadState,
    metadata: &EffectMetadata,
    controls: HashMap<String, ControlValue>,
    layout: SpatialLayout,
) {
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation.realign_primary_layout(&layout);
    mutation
        .upsert_primary_zone(
            metadata,
            controls,
            None,
            layout,
            hypercolor_types::event::ChangeTrigger::System,
            None,
        )
        .expect("render effect should install");
    commit_render_mutation(state, mutation).await;
}

async fn wait_for_device_state(
    lifecycle_manager: &Arc<Mutex<DeviceLifecycleManager>>,
    device_id: DeviceId,
    expected: DeviceState,
    timeout: Duration,
) {
    let result = tokio::time::timeout(timeout, async {
        loop {
            let state = {
                let lifecycle = lifecycle_manager.lock().await;
                lifecycle.state(device_id)
            };
            if state == Some(expected.clone()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    assert!(
        result.is_ok(),
        "expected device {device_id} to reach {expected:?} within {timeout:?}"
    );
}

// ── Render Thread Lifecycle Tests ───────────────────────────────────────────

#[tokio::test]
async fn render_thread_exits_when_loop_not_started() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    // Render loop is in Created state (not started) — thread should exit immediately.
    let mut rt = RenderThread::spawn(state);

    // Give it a moment to start and exit.
    tokio::time::sleep(Duration::from_millis(100)).await;

    rt.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn render_thread_try_spawn_returns_runtime_builder_errors() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let Err(error) = RenderThread::try_spawn_with_runtime_builder(state, || {
        Err(anyhow::anyhow!("injected render runtime failure"))
    }) else {
        panic!("runtime builder failure should be returned");
    };
    assert!(format!("{error:#}").contains("injected render runtime failure"));
}

#[cfg(not(feature = "wgpu"))]
#[tokio::test]
async fn render_thread_try_spawn_rejects_explicit_gpu_without_feature() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let Err(error) = RenderThread::try_spawn(state) else {
        panic!("explicit gpu mode should fail before the render thread starts");
    };
    assert!(format!("{error:#}").contains("rebuild hypercolor-daemon with the `wgpu` feature"));
}

#[tokio::test]
async fn render_thread_exits_on_stop() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    // Start the render loop, then stop it.
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    // Let it run a few frames.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Stop the render loop — thread should exit.
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }

    rt.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn render_thread_publishes_discrete_input_events() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let release_events = Arc::new(AtomicBool::new(false));
    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::interaction(Box::new(
                EventOnlySource::new(
                    vec![InputEvent::Key {
                        source_id: "host:/dev/input/event4".into(),
                        key: "a".into(),
                        state: InputButtonState::Pressed,
                    }],
                    Arc::clone(&release_events),
                ),
            )))
            .expect("event-only interaction source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut event_rx = state.event_bus.subscribe_all();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::Diagnostic,
        SourceKind::Interaction,
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    release_events.store(true, Ordering::Release);

    let input_event = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            match event_rx.recv().await {
                Ok(timestamped) => {
                    if let HypercolorEvent::InputEventReceived { event } = timestamped.event {
                        break event;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("event bus closed before input event arrived");
                }
            }
        }
    })
    .await
    .expect("timed out waiting for input event");

    assert_eq!(
        input_event.event,
        InputEvent::Key {
            source_id: "host:/dev/input/event4".into(),
            key: "a".into(),
            state: InputButtonState::Pressed,
        }
    );
    assert!(input_event.seq > 0);
    assert_eq!(input_event.physical_code, None);
    assert_eq!(input_event.repeat_count, 1);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }

    rt.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn render_thread_publishes_audio_level_updates_for_active_effects() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Audio Strip".into(),
        led_count: 10,
        topology: LedTopology::Strip {
            count: 10,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(backend));
    backend_manager.map_device("mock:audio-strip", "mock", device_id);

    let layout = test_layout(vec![strip_zone("zone_audio", "mock:audio-strip", 10)]);

    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(32, 64, 255)),
        SpatialEngine::new(layout),
        backend_manager,
    );

    let mut audio = AudioData::silence();
    audio.rms_level = 0.42;
    audio.beat_detected = true;
    audio.beat_confidence = 0.9;
    for value in &mut audio.spectrum[..40] {
        *value = 0.8;
    }
    for value in &mut audio.spectrum[40..130] {
        *value = 0.4;
    }
    for value in &mut audio.spectrum[130..] {
        *value = 0.2;
    }

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(MockAudioSource::new(
                audio,
            ))))
            .expect("mock audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut event_rx = state.event_bus.subscribe_all();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(&rt, InputPublicationConsumer::Diagnostic, SourceKind::Audio);

    let audio_event = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            match event_rx.recv().await {
                Ok(timestamped) => {
                    if let HypercolorEvent::AudioLevelUpdate {
                        level,
                        bass,
                        mid,
                        treble,
                        beat,
                    } = timestamped.event
                    {
                        break (level, bass, mid, treble, beat);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("event bus closed before audio level update");
                }
            }
        }
    })
    .await
    .expect("expected audio level update in time");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let (level, bass, mid, treble, beat) = audio_event;
    assert!((level - 0.42).abs() < f32::EPSILON);
    assert!(bass > mid);
    assert!(mid > treble);
    assert!(beat);
}

#[tokio::test]
async fn render_thread_gates_audio_capture_to_audio_reactive_effects() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(24, 32, 48)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut audio = AudioData::silence();
    audio.rms_level = 0.7;
    // A parked loop also withdraws capture demand. Holding a consumer keeps
    // the loop rendering, so the transitions are the effect-driven ones.
    let _frame_consumer = state.event_bus.frame_receiver();
    let transitions = Arc::new(StdMutex::new(Vec::new()));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(
                DemandGatedMockAudioSource::new(audio, Arc::clone(&transitions)),
            )))
            .expect("demand-gated audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    wait_for_audio_capture_transition(&transitions, false).await;

    {
        let metadata = {
            let registry = state.effect_registry.read().await;
            builtin_effect_metadata(&registry, "audio_pulse")
        };
        install_render_effect(&state, &metadata, HashMap::new(), test_layout(Vec::new())).await;
    }

    wait_for_audio_capture_transition(&transitions, true).await;

    {
        let metadata = {
            let registry = state.effect_registry.read().await;
            builtin_effect_metadata(&registry, "solid_color")
        };
        install_render_effect(
            &state,
            &metadata,
            solid_color_controls(8, 16, 24),
            test_layout(Vec::new()),
        )
        .await;
    }

    wait_for_audio_capture_transition(&transitions, false).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let transitions = transitions
        .lock()
        .expect("transition log should lock")
        .clone();
    assert_capture_toggled_once(&transitions);
}

#[tokio::test]
async fn output_sleep_keeps_reactive_input_capture_live() {
    let mut state = make_render_state(
        active_builtin_effect("audio_pulse", HashMap::new()),
        SpatialEngine::new(test_layout(vec![strip_zone("zone_0", "mock:strip", 8)])),
        BackendManager::new(),
    );
    let (power_tx, power_state) = watch::channel(OutputPowerState::default());
    state.power_state = power_state;
    let frame_rx = state.event_bus.frame_receiver();

    let transitions = Arc::new(StdMutex::new(Vec::new()));
    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(
                DemandGatedMockAudioSource::new(AudioData::silence(), Arc::clone(&transitions)),
            )))
            .expect("demand-gated audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.start();
    }
    let mut render_thread = RenderThread::spawn(state.clone());
    wait_for_audio_capture_transition(&transitions, true).await;
    wait_until("initial populated output frame", || {
        !frame_rx.borrow().zones.is_empty()
    })
    .await;

    power_tx.send_replace(OutputPowerState {
        session_sleeping: true,
        session_brightness: 0.0,
        off_output_behavior: OffOutputBehavior::Release,
        ..OutputPowerState::default()
    });
    wait_until("release sleep to clear output", || {
        frame_rx.borrow().zones.is_empty()
    })
    .await;
    assert_capture_transitions(
        &transitions.lock().expect("transition log should lock"),
        &[true],
        "output policy must not disable a live input consumer",
    );

    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.stop();
    }
    render_thread.shutdown().await.expect("shutdown");

    assert_capture_toggled_once(&transitions.lock().expect("transition log should lock"));
}

// ── Frame Pipeline Tests ────────────────────────────────────────────────────

#[tokio::test]
async fn pipeline_publishes_frame_events() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    // Subscribe to events before starting.
    let mut rx = state.event_bus.subscribe_all();

    // Start render loop.
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    // Wait for at least one frame.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Stop and collect events.
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    // Check that FrameRendered events were published.
    let mut frame_events = 0;
    while let Ok(event) = rx.try_recv() {
        if matches!(event.event, HypercolorEvent::FrameRendered { .. }) {
            frame_events += 1;
        }
    }
    assert!(
        frame_events > 0,
        "expected at least one FrameRendered event"
    );
}

#[tokio::test]
async fn render_thread_advances_active_scene_transitions() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(vec![strip_zone("zone_0", "mock:strip", 8)])),
        BackendManager::new(),
    );
    let mut canvas_rx = state.event_bus.canvas_receiver();

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene_a = make_scene("Scene A");
    scene_a.transition.duration_ms = 0;
    scene_a.zones = vec![primary_zone(
        solid_id,
        solid_color_controls(255, 0, 0),
        test_layout(vec![strip_zone("zone_0", "mock:strip", 8)]),
    )];
    let mut scene_b = make_scene("Scene B");
    scene_b.transition.duration_ms = 60_000;
    scene_b.zones = vec![primary_zone(
        solid_id,
        solid_color_controls(0, 0, 255),
        test_layout(vec![strip_zone("zone_0", "mock:strip", 8)]),
    )];
    // The scenes share the rig's one zone, as any two scenes do.
    scene_b.zones[0].id = scene_a.zones[0].id;
    install_render_scenes(&state, vec![scene_a.clone(), scene_b.clone()], scene_a.id).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    tokio::time::timeout(WAIT_DEADLINE, canvas_rx.changed())
        .await
        .expect("timed out waiting for initial canvas")
        .expect("canvas sender should remain connected");
    let initial_canvas = canvas_rx.borrow().clone();
    assert_eq!(&initial_canvas.rgba_bytes()[0..4], [255, 0, 0, 255]);

    activate_render_scene(&state, &scene_b).await;
    let blended_canvas = wait_for_canvas_where(&mut canvas_rx, |frame| {
        let pixel = &frame.rgba_bytes()[0..4];
        frame.frame_number > initial_canvas.frame_number
            && pixel != [255, 0, 0, 255].as_slice()
            && pixel != [0, 0, 255, 255].as_slice()
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let scene_manager = state.scene_manager.snapshot().await;
    let plan = scene_manager
        .transition_plan()
        .expect("scene activation should retain its immutable transition plan");
    assert_eq!(plan.from_scene, scene_a.id);
    assert_eq!(plan.to_scene, scene_b.id);
    assert_eq!(scene_manager.active_scene_id(), Some(&scene_b.id));
    let blended_pixel = &blended_canvas.rgba_bytes()[0..4];
    assert_ne!(blended_pixel, [255, 0, 0, 255].as_slice());
    assert_ne!(blended_pixel, [0, 0, 255, 255].as_slice());
}

#[tokio::test]
async fn pipeline_renders_active_scene_zones_without_global_effect_engine() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut frame_rx = state.event_bus.frame_receiver();

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Zoneed Scene");
    scene.zones = vec![
        custom_zone(
            "Left",
            solid_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
            )]),
            test_layout(vec![point_zone("zone_left", "mock:left", 0.25, 0.5)]),
        ),
        custom_zone(
            "Right",
            solid_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
            )]),
            test_layout(vec![point_zone("zone_right", "mock:right", 0.75, 0.5)]),
        ),
    ];
    scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(&state, vec![scene.clone()], scene.id).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    let frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame.zones.iter().any(|zone| zone.zone_id == "zone_left")
            && frame.zones.iter().any(|zone| zone.zone_id == "zone_right")
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let left_zone = frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .expect("left zone zone should be rendered");
    let right_zone = frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .expect("right zone zone should be rendered");

    assert_eq!(left_zone.colors.first().copied(), Some([255, 0, 0]));
    assert_eq!(right_zone.colors.first().copied(), Some([0, 0, 255]));
}

#[tokio::test]
async fn multi_zone_scene_publishes_authoritative_canvas_and_scene_canvas() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut canvas_rx = state.event_bus.canvas_receiver();
    let mut scene_canvas_rx = state.event_bus.scene_canvas_receiver();

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Zoneed Canvas Scene");
    scene.zones = vec![
        custom_zone(
            "Left",
            solid_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
            )]),
            test_layout(vec![point_zone("zone_left", "mock:left", 0.25, 0.5)]),
        ),
        custom_zone(
            "Right",
            solid_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
            )]),
            test_layout(vec![point_zone("zone_right", "mock:right", 0.75, 0.5)]),
        ),
    ];
    scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(&state, vec![scene.clone()], scene.id).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, canvas_rx.changed())
        .await
        .expect("expected zoneed scene canvas in time")
        .expect("canvas sender should remain connected");
    tokio::time::timeout(WAIT_DEADLINE, scene_canvas_rx.changed())
        .await
        .expect("expected zoneed scene authoritative scene canvas in time")
        .expect("scene canvas sender should remain connected");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let canvas = canvas_rx.borrow().clone();
    let scene_canvas = scene_canvas_rx.borrow().clone();

    for frame in [&canvas, &scene_canvas] {
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 200);
        assert_eq!(
            frame.surface().get_pixel(80, 100),
            Rgba::new(255, 0, 0, 255)
        );
        assert_eq!(
            frame.surface().get_pixel(240, 100),
            Rgba::new(0, 0, 255, 255)
        );
        assert_eq!(frame.surface().get_pixel(160, 100), Rgba::new(0, 0, 0, 255));
    }
}

/// Two zones whose outputs sit at the same scene position each keep their
/// own color on the GPU compositor: LEDs sample each zone's own texture, not
/// the composited scene (Spec 86, Spec 64 §2.3).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_scene_samples_overlapping_zones_from_their_own_textures() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Overlapping Zones");
    scene.zones = overlapping_zones(solid_id);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let frame = wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert_eq!(zone_led(&frame, "zone_red"), Some([255, 0, 0]));
    assert_eq!(zone_led(&frame, "zone_blue"), Some([0, 0, 255]));
}

/// A zone with an effect but no members yet, the way Studio creates one,
/// places nothing in the scene. On the GPU compositor it must not black
/// out the rest of the scene: the placed zones keep their LEDs and their
/// boxes in the scene canvas, and the new zone paints nothing there.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_memberless_zone_keeps_the_rest_of_the_scene_lit() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let mut canvas_rx = state.event_bus.canvas_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Memberless Zone");
    scene.zones = vec![
        custom_zone(
            "Left",
            solid_id,
            solid_color_controls(255, 0, 0),
            test_layout(vec![point_zone("zone_left", "mock:left", 0.25, 0.5)]),
        ),
        custom_zone(
            "Right",
            solid_id,
            solid_color_controls(0, 0, 255),
            test_layout(vec![point_zone("zone_right", "mock:right", 0.75, 0.5)]),
        ),
        custom_zone(
            "New Zone",
            solid_id,
            solid_color_controls(255, 255, 0),
            test_layout(Vec::new()),
        ),
    ];
    scene.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let frame = wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_left") == Some([255, 0, 0])
            && zone_led(frame, "zone_right") == Some([0, 0, 255])
    })
    .await;
    let canvas = wait_for_canvas_where(&mut canvas_rx, |canvas| {
        canvas.surface().get_pixel(80, 100) == Rgba::new(255, 0, 0, 255)
            && canvas.surface().get_pixel(240, 100) == Rgba::new(0, 0, 255, 255)
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert_eq!(zone_led(&frame, "zone_left"), Some([255, 0, 0]));
    assert_eq!(zone_led(&frame, "zone_right"), Some([0, 0, 255]));
    let yellow = canvas
        .rgba_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| **pixel == [255, 255, 0, 255])
        .count();
    assert_eq!(yellow, 0, "a memberless zone paints nothing in the scene");
}

/// A transition out of a multi-zone scene blends every LED from its own old
/// color, even where zones overlap: the red zone's LED fades toward green
/// without passing through the blue zone composited over it (Spec 86 §4.1).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color() {
    assert_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color(
        RenderAccelerationMode::Gpu,
    )
    .await;
}

/// The CPU backend samples the incoming zone on the CPU and blends the same
/// way, instead of holding the outgoing LEDs until the fade ends.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn cpu_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color() {
    assert_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color(
        RenderAccelerationMode::Cpu,
    )
    .await;
}

#[cfg(feature = "wgpu")]
async fn assert_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color(
    mode: RenderAccelerationMode,
) {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = mode;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut zoned = make_scene("Overlapping Zones");
    zoned.transition.duration_ms = 0;
    zoned.zones = overlapping_zones(solid_id);
    zoned.unassigned_behavior = UnassignedBehavior::Off;
    let mut single = make_scene("Single Zone");
    single.transition.duration_ms = 60_000;
    single.zones = vec![primary_zone(
        solid_id,
        solid_color_controls(0, 255, 0),
        test_layout(vec![
            point_zone("zone_red", "mock:red", 0.5, 0.5),
            point_zone("zone_blue", "mock:blue", 0.5, 0.5),
        ]),
    )];
    single.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![zoned.clone(), single.clone()], zoned.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    })
    .await;

    activate_render_scene(&state, &single).await;
    let blended = wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red").is_some_and(|color| color[1] > 0 && color != [0, 255, 0])
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    let red = zone_led(&blended, "zone_red").expect("the red zone's LED should publish");
    let blue = zone_led(&blended, "zone_blue").expect("the blue zone's LED should publish");
    assert_eq!(
        red[2], 0,
        "the red zone's LED blended through blue: {red:?}"
    );
    assert!(
        red[0] > 0,
        "the red zone's LED lost its own base color: {red:?}"
    );
    assert_eq!(
        blue[0], 0,
        "the blue zone's LED blended through red: {blue:?}"
    );
}

/// A transition out of overlapping zones into a single zone whose layers
/// compose on the GPU blends each LED from its own color too. The incoming
/// texture's first LED sample is still in flight when the fade starts, so
/// that frame holds the published LEDs; holding them must not forget they
/// were sampled per zone and fall back to the overlap-baked crossfade.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_out_of_overlapping_zones_into_a_gpu_scene_blends_each_led_from_its_own_color()
 {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut zoned = make_scene("Overlapping Zones");
    zoned.transition.duration_ms = 0;
    zoned.zones = overlapping_zones(solid_id);
    zoned.unassigned_behavior = UnassignedBehavior::Off;
    let mut primary = primary_zone(
        solid_id,
        solid_color_controls(0, 255, 0),
        test_layout(vec![
            point_zone("zone_red", "mock:red", 0.5, 0.5),
            point_zone("zone_blue", "mock:blue", 0.5, 0.5),
        ]),
    );
    primary.layers.push(SceneLayer::from_effect(
        SceneLayerId::new(),
        solid_id,
        solid_color_controls(0, 255, 0),
        HashMap::new(),
        None,
    ));
    let mut single = make_scene("Single GPU Zone");
    single.transition.duration_ms = 60_000;
    single.zones = vec![primary];
    single.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![zoned.clone(), single.clone()], zoned.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    })
    .await;

    activate_render_scene(&state, &single).await;
    let blended = wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red").is_some_and(|color| color[1] > 0 && color != [0, 255, 0])
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    let red = zone_led(&blended, "zone_red").expect("the red zone's LED should publish");
    let blue = zone_led(&blended, "zone_blue").expect("the blue zone's LED should publish");
    assert_eq!(
        red[2], 0,
        "the red zone's LED blended through blue: {red:?}"
    );
    assert!(
        red[0] > 0,
        "the red zone's LED lost its own base color: {red:?}"
    );
    assert_eq!(
        blue[0], 0,
        "the blue zone's LED blended through red: {blue:?}"
    );
}

/// A transition into a multi-zone scene whose content holds still blends
/// every LED from its own old color toward its own new color on the GPU.
/// Frames that reuse the retained scene keep no zone colors of their own,
/// because a zone set's colors resolve on the GPU after the scene renders;
/// blending from those empty colors would fade every LED toward black and
/// pop back when the transition ends (Spec 86 §4.1, §4.2).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_into_a_still_multi_zone_scene_keeps_every_led_lit() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut first = make_scene("Red And Blue");
    first.transition.duration_ms = 0;
    first.zones = overlapping_zones(solid_id);
    first.unassigned_behavior = UnassignedBehavior::Off;
    let mut second = make_scene("Green And Yellow");
    second.transition.duration_ms = 1_500;
    second.zones = vec![
        custom_zone(
            "Green",
            solid_id,
            solid_color_controls(0, 255, 0),
            test_layout(vec![point_zone("zone_red", "mock:red", 0.5, 0.5)]),
        ),
        custom_zone(
            "Yellow",
            solid_id,
            solid_color_controls(255, 255, 0),
            test_layout(vec![point_zone("zone_blue", "mock:blue", 0.5, 0.5)]),
        ),
    ];
    second.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![first.clone(), second.clone()], first.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    })
    .await;

    activate_render_scene(&state, &second).await;
    let mut darkest = [255_u8; 2];
    let mut saw_blend = false;
    let mut trace = Vec::new();
    let settled = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow_and_update().clone();
            let red = zone_led(&frame, "zone_red");
            let blue = zone_led(&frame, "zone_blue");
            trace.push(format!("frame {}: {red:?} {blue:?}", frame.frame_number));
            for (darkest, led) in darkest.iter_mut().zip([red, blue]) {
                let brightest_channel = led.map_or(0, |color| color.into_iter().max().unwrap_or(0));
                *darkest = (*darkest).min(brightest_channel);
            }
            saw_blend |= red.is_some_and(|color| color != [255, 0, 0] && color != [0, 255, 0]);
            if red == Some([0, 255, 0]) && blue == Some([255, 255, 0]) {
                break;
            }
        }
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        settled.is_ok(),
        "the LEDs never reached the second scene's colors:\n{}",
        trace.join("\n")
    );
    assert!(
        saw_blend,
        "no frame showed the transition between the two scenes:\n{}",
        trace.join("\n")
    );
    assert!(
        darkest.iter().all(|channel| *channel >= 96),
        "an LED dimmed to {darkest:?} at its darkest during the transition:\n{}",
        trace.join("\n")
    );
}

/// A mock device mapped to the router with no layout output of its own, so
/// every scene leaves its LEDs unassigned.
#[cfg(feature = "wgpu")]
async fn unplaced_mock_device(
    led_count: u32,
) -> (Arc<MockDeviceBackend>, DeviceId, BackendManager) {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Unplaced Strip".into(),
        led_count,
        topology: LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };
    let backend = Arc::new(MockDeviceBackend::new().with_device(&mock_config));
    backend.connect(&device_id).await.expect("connect");
    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(backend.clone());
    backend_manager.map_device_with_segment(
        "mock:unplaced",
        "mock",
        device_id,
        Some(hypercolor_core::device::SegmentRange::new(
            0,
            usize::try_from(led_count).expect("LED count fits usize"),
        )),
    );
    (backend, device_id, backend_manager)
}

/// Render `scene` until the unplaced device receives `expected` on every LED.
#[cfg(feature = "wgpu")]
async fn assert_unplaced_device_shows(
    mode: RenderAccelerationMode,
    scene: impl FnOnce(EffectId) -> (hypercolor_types::scene::Scene, ZoneId),
    expected: [u8; 3],
) {
    let (backend, device_id, backend_manager) = unplaced_mock_device(4).await;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = mode;
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let (mut scene, fallback_zone) = scene(solid_id);
    scene.unassigned_behavior = UnassignedBehavior::Fallback(fallback_zone);
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let unplaced_shows_expected = || {
        backend
            .last_colors(&device_id)
            .is_some_and(|colors| colors == vec![expected; 4])
    };
    tokio::time::timeout(WAIT_DEADLINE, async {
        while !unplaced_shows_expected() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the unplaced device never showed {expected:?}; last write was {:?}",
            backend.last_colors(&device_id)
        )
    });

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// `Fallback(zone)` on a GPU multi-zone scene samples the unassigned outputs
/// from that zone's own texture in the LED dispatch: the unplaced device
/// shows the red zone even though the blue zone composites over it in the
/// scene canvas (Spec 86 §4.3).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_fallback_samples_unassigned_outputs_from_the_fallback_zone() {
    assert_unplaced_device_shows(
        RenderAccelerationMode::Gpu,
        |solid_id| {
            let mut scene = make_scene("Fallback Zones");
            scene.zones = overlapping_zones(solid_id);
            let red_zone = scene.zones[0].id;
            (scene, red_zone)
        },
        [255, 0, 0],
    )
    .await;
}

/// The CPU backend gives the same unassigned output for the same scene.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn cpu_multi_zone_fallback_samples_unassigned_outputs_from_the_fallback_zone() {
    assert_unplaced_device_shows(
        RenderAccelerationMode::Cpu,
        |solid_id| {
            let mut scene = make_scene("Fallback Zones");
            scene.zones = overlapping_zones(solid_id);
            let red_zone = scene.zones[0].id;
            (scene, red_zone)
        },
        [255, 0, 0],
    )
    .await;
}

/// A single zone whose two layers compose on the GPU, so its frame is a
/// texture rather than a canvas; the top layer's color wins.
#[cfg(feature = "wgpu")]
fn gpu_composed_primary_zone(solid_id: EffectId, top: (u8, u8, u8)) -> Zone {
    let mut zone = primary_zone(
        solid_id,
        solid_color_controls(0, 0, 255),
        test_layout(vec![strip_zone("zone_main", "mock:main", 4)]),
    );
    zone.layers.push(SceneLayer::from_effect(
        SceneLayerId::new(),
        solid_id,
        solid_color_controls(top.0, top.1, top.2),
        HashMap::new(),
        None,
    ));
    zone
}

/// A single-zone scene whose layers compose on the GPU publishes a texture,
/// not a canvas; its fallback outputs ride the same LED dispatch.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_single_zone_fallback_samples_unassigned_outputs_from_its_texture() {
    assert_unplaced_device_shows(
        RenderAccelerationMode::Gpu,
        |solid_id| {
            let zone = gpu_composed_primary_zone(solid_id, (0, 255, 0));
            let zone_id = zone.id;
            let mut scene = make_scene("Fallback Single Zone");
            scene.zones = vec![zone];
            (scene, zone_id)
        },
        [0, 255, 0],
    )
    .await;
}

/// A single-zone scene fading in samples its fallback outputs from its own
/// texture for the whole transition, as the CPU backend samples its canvas,
/// instead of leaving them dark until the fade ends.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_single_zone_fallback_samples_through_a_scene_transition() {
    let (backend, device_id, backend_manager) = unplaced_mock_device(4).await;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut outgoing = make_scene("Outgoing");
    outgoing.transition.duration_ms = 0;
    outgoing.zones = vec![gpu_composed_primary_zone(solid_id, (255, 0, 0))];
    outgoing.unassigned_behavior = UnassignedBehavior::Off;
    let incoming_zone = gpu_composed_primary_zone(solid_id, (0, 255, 0));
    let incoming_zone_id = incoming_zone.id;
    let mut incoming = make_scene("Incoming");
    incoming.transition.duration_ms = 60_000;
    incoming.zones = vec![incoming_zone];
    incoming.unassigned_behavior = UnassignedBehavior::Fallback(incoming_zone_id);
    install_render_scenes(
        &state,
        vec![outgoing.clone(), incoming.clone()],
        outgoing.id,
    )
    .await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_main") == Some([255, 0, 0])
    })
    .await;

    activate_render_scene(&state, &incoming).await;
    let reached_green = tokio::time::timeout(WAIT_DEADLINE, async {
        while backend.last_colors(&device_id) != Some(vec![[0, 255, 0]; 4]) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let still_fading = frame_rx
        .borrow()
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_main")
        .and_then(|zone| zone.colors.first().copied())
        .is_some_and(|color| color != [0, 255, 0]);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        reached_green.is_ok(),
        "the unplaced device never showed the incoming zone during the fade; last write was {:?}",
        backend.last_colors(&device_id)
    );
    assert!(still_fading, "the scene transition should still be running");
}

/// A fade between two multi-zone scenes blends in LED space, and the
/// incoming scene keeps animating through it: an unplaced device on the
/// incoming rainbow zone's fallback keeps changing color mid-fade instead of
/// freezing on its first sample (Spec 86 §4.1, §4.3).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_fallback_keeps_animating_through_a_led_space_fade() {
    let (backend, device_id, backend_manager) = unplaced_mock_device(4).await;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let (solid_id, rainbow_id) = {
        let registry = state.effect_registry.read().await;
        (
            builtin_effect_id(&registry, "solid_color"),
            builtin_effect_id(&registry, "rainbow"),
        )
    };

    let mut outgoing = make_scene("Outgoing Zones");
    outgoing.transition.duration_ms = 0;
    outgoing.zones = overlapping_zones(solid_id);
    outgoing.unassigned_behavior = UnassignedBehavior::Off;
    let rainbow_zone = custom_zone(
        "Rainbow",
        rainbow_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_rainbow", "mock:rainbow", 0.5, 0.5)]),
    );
    let rainbow_zone_id = rainbow_zone.id;
    let mut incoming = make_scene("Incoming Zones");
    incoming.transition.duration_ms = 60_000;
    incoming.zones = vec![
        rainbow_zone,
        custom_zone(
            "Green",
            solid_id,
            solid_color_controls(0, 255, 0),
            test_layout(vec![point_zone("zone_green", "mock:green", 0.5, 0.5)]),
        ),
    ];
    incoming.unassigned_behavior = UnassignedBehavior::Fallback(rainbow_zone_id);
    install_render_scenes(
        &state,
        vec![outgoing.clone(), incoming.clone()],
        outgoing.id,
    )
    .await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([255, 0, 0])
            && zone_led(frame, "zone_blue") == Some([0, 0, 255])
    })
    .await;

    activate_render_scene(&state, &incoming).await;
    let lit = || {
        backend
            .last_colors(&device_id)
            .filter(|colors| colors.iter().any(|color| *color != [0, 0, 0]))
    };
    let first_lit = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if let Some(colors) = lit() {
                break colors;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    // A live fallback follows the rainbow; a frozen one repeats its first
    // sample. Wait for fifteen distinct fallback colors under a deadline
    // rather than a frame count, since a slow GPU publishes several frames
    // per fresh sample.
    let mut seen = first_lit.iter().cloned().collect::<Vec<_>>();
    let observed_frames = tokio::time::timeout(WAIT_DEADLINE, async {
        while seen.len() < 15 {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            frame_rx.borrow_and_update();
            if let Some(colors) = lit()
                && !seen.contains(&colors)
            {
                seen.push(colors);
            }
        }
    })
    .await;
    let animated = observed_frames.is_ok();
    let still_fading = frame_rx
        .borrow()
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_green")
        .and_then(|zone| zone.colors.first().copied())
        .is_some_and(|color| color != [0, 255, 0]);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        first_lit.is_ok(),
        "the fallback device never lit during the fade"
    );
    assert!(
        animated,
        "the fallback device froze during the fade: {} distinct colors within {WAIT_DEADLINE:?}",
        seen.len()
    );
    assert!(still_fading, "the scene transition should still be running");
}

/// A transition that interrupts a fade into overlapping zones starts from
/// the per-zone blend the LEDs were showing, not from the composited
/// crossfade: going single to multi to single, the red zone's LED never
/// picks up the blue zone composited over it, even though no multi-zone
/// frame ever settled (Spec 86 §4.1).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_interrupted_fade_through_overlapping_zones_keeps_each_led_its_own() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let single_zone_scene = |name: &str| {
        let mut scene = make_scene(name);
        scene.zones = vec![primary_zone(
            solid_id,
            solid_color_controls(0, 255, 0),
            test_layout(vec![
                point_zone("zone_red", "mock:red", 0.5, 0.5),
                point_zone("zone_blue", "mock:blue", 0.5, 0.5),
            ]),
        )];
        scene.unassigned_behavior = UnassignedBehavior::Off;
        scene
    };

    let mut settled = single_zone_scene("Settled");
    settled.transition.duration_ms = 0;
    let mut zoned = make_scene("Overlapping Zones");
    zoned.transition.duration_ms = 60_000;
    zoned.zones = overlapping_zones(solid_id);
    zoned.unassigned_behavior = UnassignedBehavior::Off;
    let mut interrupting = single_zone_scene("Interrupting");
    interrupting.transition.duration_ms = 60_000;
    install_render_scenes(
        &state,
        vec![settled.clone(), zoned.clone(), interrupting.clone()],
        settled.id,
    )
    .await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([0, 255, 0])
    })
    .await;

    activate_render_scene(&state, &zoned).await;
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red").is_some_and(|color| color[0] > 0)
            && zone_led(frame, "zone_blue").is_some_and(|color| color[2] > 0)
    })
    .await;

    activate_render_scene(&state, &interrupting).await;
    let mut observed = Vec::new();
    let collected = tokio::time::timeout(WAIT_DEADLINE, async {
        while observed.len() < 30 {
            if frame_rx.changed().await.is_err() {
                break;
            }
            let frame = frame_rx.borrow_and_update().clone();
            if let (Some(red), Some(blue)) =
                (zone_led(&frame, "zone_red"), zone_led(&frame, "zone_blue"))
            {
                observed.push((red, blue));
            }
        }
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        collected.is_ok(),
        "the interrupting fade stopped publishing frames"
    );
    for (red, blue) in &observed {
        assert_eq!(red[2], 0, "the red zone's LED picked up blue: {observed:?}");
        assert_eq!(
            blue[0], 0,
            "the blue zone's LED picked up red: {observed:?}"
        );
    }
}

fn overlapping_zones(solid_id: EffectId) -> Vec<Zone> {
    vec![
        custom_zone(
            "Red",
            solid_id,
            solid_color_controls(255, 0, 0),
            test_layout(vec![point_zone("zone_red", "mock:red", 0.5, 0.5)]),
        ),
        custom_zone(
            "Blue",
            solid_id,
            solid_color_controls(0, 0, 255),
            test_layout(vec![point_zone("zone_blue", "mock:blue", 0.5, 0.5)]),
        ),
    ]
}

#[cfg(feature = "wgpu")]
fn zone_led(frame: &FrameData, zone_id: &str) -> Option<[u8; 3]> {
    frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == zone_id)
        .and_then(|zone| zone.colors.first().copied())
}

#[cfg(feature = "wgpu")]
fn zone_leds(frame: &FrameData, zone_id: &str) -> Option<Vec<[u8; 3]>> {
    frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == zone_id)
        .map(|zone| zone.colors.clone())
}

/// A four-LED strip across an output rectangle `0.4` wide centered on `x`.
#[cfg(feature = "wgpu")]
fn overlapping_strip(id: &str, device_id: &str, x: f32) -> Output {
    let mut output = point_zone(id, device_id, x, 0.5);
    output.size = NormalizedPosition { x: 0.4, y: 0.2 };
    output.topology = LedTopology::Strip {
        count: 4,
        direction: StripDirection::LeftToRight,
    };
    output
}

/// Three zones whose output rectangles overlap each other each keep their
/// own color on every LED, including the LEDs that sit inside another
/// zone's rectangle. Each zone samples its own texture; sampling the
/// composited scene would hand every overlapped LED to whichever zone
/// composited last (Spec 86 §8 criterion 1).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_scene_samples_three_overlapping_zones_from_their_own_textures() {
    const HELD_FRAMES: usize = 20;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let expected = [
        ("zone_red", [255, 0, 0], 0.35),
        ("zone_green", [0, 255, 0], 0.5),
        ("zone_blue", [0, 0, 255], 0.65),
    ];
    let mut scene = make_scene("Three Overlapping Zones");
    scene.zones = expected
        .iter()
        .map(|(output_id, color, x)| {
            custom_zone(
                output_id,
                solid_id,
                solid_color_controls(color[0], color[1], color[2]),
                test_layout(vec![overlapping_strip(output_id, output_id, *x)]),
            )
        })
        .collect();
    scene.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let shows_own_colors = |frame: &FrameData| {
        expected
            .iter()
            .all(|(output_id, color, _)| zone_leds(frame, output_id) == Some(vec![*color; 4]))
    };
    let first = wait_for_frame_where(&mut frame_rx, shows_own_colors).await;
    let mut last_frame = first.frame_number;
    let mut violations = Vec::new();
    for _ in 0..HELD_FRAMES {
        let frame = wait_for_next_frame(&mut frame_rx, last_frame).await;
        last_frame = frame.frame_number;
        if !shows_own_colors(&frame) {
            violations.push(format!(
                "frame {}: {:?}",
                frame.frame_number,
                expected
                    .iter()
                    .map(|(output_id, _, _)| zone_leds(&frame, output_id))
                    .collect::<Vec<_>>()
            ));
        }
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        violations.is_empty(),
        "overlapped LEDs lost their own zone's color:\n{}",
        violations.join("\n")
    );
}

/// A transition from a single-zone scene into overlapping zones blends
/// every LED in LED space from its own old color toward its own new one:
/// the red zone's LED fades from green toward red without passing through
/// the blue zone composited over it, the blue zone's LED fades toward blue
/// without passing through red, and the fade shows blended frames on the
/// way rather than cutting over (Spec 86 §4.1, §8 criterion 5). The
/// opposite direction is
/// `gpu_transition_out_of_overlapping_zones_blends_each_led_from_its_own_color`.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_into_overlapping_zones_blends_each_led_toward_its_own_color() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut single = make_scene("Single Zone");
    single.transition.duration_ms = 0;
    single.zones = vec![primary_zone(
        solid_id,
        solid_color_controls(0, 255, 0),
        test_layout(vec![
            point_zone("zone_red", "mock:red", 0.5, 0.5),
            point_zone("zone_blue", "mock:blue", 0.5, 0.5),
        ]),
    )];
    single.unassigned_behavior = UnassignedBehavior::Off;
    let mut zoned = make_scene("Overlapping Zones");
    zoned.transition.duration_ms = 2_000;
    zoned.zones = overlapping_zones(solid_id);
    zoned.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![single.clone(), zoned.clone()], single.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some([0, 255, 0])
            && zone_led(frame, "zone_blue") == Some([0, 255, 0])
    })
    .await;

    activate_render_scene(&state, &zoned).await;
    // The scene's own blend path dips a step or two into the third channel
    // (Oklab between pure green and pure red is not perfectly blue-free);
    // blending through the other zone's color would go far past it.
    let interpolation = &zoned.transition.color_interpolation;
    let red_path_blue = blend_path_peak([0, 255, 0], [255, 0, 0], 2, interpolation);
    let blue_path_red = blend_path_peak([0, 255, 0], [0, 0, 255], 0, interpolation);
    let mut trace = Vec::new();
    let mut violations = Vec::new();
    // Frames that mix each LED's old green with its own new color.
    let mut blended = [0_u32; 2];
    let settled = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow_and_update().clone();
            let red = zone_led(&frame, "zone_red");
            let blue = zone_led(&frame, "zone_blue");
            trace.push(format!("frame {}: {red:?} {blue:?}", frame.frame_number));
            match red {
                Some(red) if red[2] > red_path_blue => violations.push(format!(
                    "frame {}: the red zone's LED blended through blue: {red:?}",
                    frame.frame_number
                )),
                Some(red) if red[0] > 0 && red[1] > 0 => blended[0] += 1,
                Some(_) => {}
                None => violations.push(format!(
                    "frame {}: the red zone's LED was not published",
                    frame.frame_number
                )),
            }
            match blue {
                Some(blue) if blue[0] > blue_path_red => violations.push(format!(
                    "frame {}: the blue zone's LED blended through red: {blue:?}",
                    frame.frame_number
                )),
                Some(blue) if blue[1] > 0 && blue[2] > 0 => blended[1] += 1,
                Some(_) => {}
                None => violations.push(format!(
                    "frame {}: the blue zone's LED was not published",
                    frame.frame_number
                )),
            }
            if red == Some([255, 0, 0]) && blue == Some([0, 0, 255]) {
                break;
            }
        }
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(
        settled.is_ok(),
        "the LEDs never reached the overlapping zones' own colors:\n{}",
        trace.join("\n")
    );
    assert!(
        violations.is_empty(),
        "{}\ntrace:\n{}",
        violations.join("\n"),
        trace.join("\n")
    );
    assert!(
        blended.iter().all(|frames| *frames > 0),
        "the transition cut over without a blended frame ({blended:?} blended frames for the \
         red and blue LEDs):\n{}",
        trace.join("\n")
    );
}

/// One zone whose two LEDs sit at the same canvas point and see different
/// layers: red everywhere, and blue on `zone_blue` alone. The zone has two
/// scope classes, so each LED samples its own class's frame.
#[cfg(feature = "wgpu")]
fn two_class_zone(solid_id: EffectId) -> Zone {
    let mut zone = primary_zone(
        solid_id,
        solid_color_controls(255, 0, 0),
        test_layout(vec![
            point_zone("zone_red", "mock:red", 0.5, 0.5),
            point_zone("zone_blue", "mock:blue", 0.5, 0.5),
        ]),
    );
    let mut overlay = SceneLayer::from_effect(
        SceneLayerId::new(),
        solid_id,
        solid_color_controls(0, 0, 255),
        HashMap::new(),
        None,
    );
    overlay.blend = hypercolor_types::layer::BlendMode::Replace;
    overlay.scope = Some(hypercolor_types::layer::LayerScope {
        outputs: vec!["zone_blue".to_owned()],
    });
    zone.layers.push(overlay);
    zone
}

/// Run a transition between a scene whose one zone has one scope class
/// (green on both LEDs) and a scene whose one zone has two (red on one LED,
/// blue on the other, at the same canvas point), and hold every published
/// frame to an LED-space blend: each LED goes between its own two colors
/// and never through the other LED's, and the fade shows blended frames.
#[cfg(feature = "wgpu")]
async fn assert_scope_class_transition_blends_in_led_space(
    mode: RenderAccelerationMode,
    into_classes: bool,
) {
    const GREEN: [u8; 3] = [0, 255, 0];
    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = mode;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut plain = make_scene("One Class");
    plain.zones = vec![primary_zone(
        solid_id,
        solid_color_controls(0, 255, 0),
        test_layout(vec![
            point_zone("zone_red", "mock:red", 0.5, 0.5),
            point_zone("zone_blue", "mock:blue", 0.5, 0.5),
        ]),
    )];
    plain.unassigned_behavior = UnassignedBehavior::Off;
    let mut classed = make_scene("Two Classes");
    classed.zones = vec![two_class_zone(solid_id)];
    classed.unassigned_behavior = UnassignedBehavior::Off;
    let (first, second) = if into_classes {
        (&mut plain, &mut classed)
    } else {
        (&mut classed, &mut plain)
    };
    first.transition.duration_ms = 0;
    second.transition.duration_ms = 2_000;
    let first_id = first.id;
    let second = second.clone();
    let interpolation = second.transition.color_interpolation.clone();
    // What each LED shows before and after, in `zone_red`, `zone_blue` order.
    let (from, to) = if into_classes {
        ([GREEN, GREEN], [RED, BLUE])
    } else {
        ([RED, BLUE], [GREEN, GREEN])
    };
    install_render_scenes(&state, vec![plain.clone(), classed.clone()], first_id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());
    wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_red") == Some(from[0])
            && zone_led(frame, "zone_blue") == Some(from[1])
    })
    .await;

    activate_render_scene(&state, &second).await;
    // The red LED's own path never needs blue, and the blue LED's never
    // needs red, beyond the step or two Oklab puts there.
    let red_path_blue = blend_path_peak(from[0], to[0], 2, &interpolation);
    let blue_path_red = blend_path_peak(from[1], to[1], 0, &interpolation);
    let mut trace = Vec::new();
    let mut violations = Vec::new();
    let mut blended = [0_u32; 2];
    let settled = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow_and_update().clone();
            let red = zone_led(&frame, "zone_red");
            let blue = zone_led(&frame, "zone_blue");
            trace.push(format!("frame {}: {red:?} {blue:?}", frame.frame_number));
            match red {
                Some(red) if red[2] > red_path_blue => violations.push(format!(
                    "frame {}: the red LED blended through blue: {red:?}",
                    frame.frame_number
                )),
                Some(red) if red[0] > 0 && red[1] > 0 => blended[0] += 1,
                Some(_) => {}
                None => violations.push(format!(
                    "frame {}: the red LED was not published",
                    frame.frame_number
                )),
            }
            match blue {
                Some(blue) if blue[0] > blue_path_red => violations.push(format!(
                    "frame {}: the blue LED blended through red: {blue:?}",
                    frame.frame_number
                )),
                Some(blue) if blue[1] > 0 && blue[2] > 0 => blended[1] += 1,
                Some(_) => {}
                None => violations.push(format!(
                    "frame {}: the blue LED was not published",
                    frame.frame_number
                )),
            }
            if red == Some(to[0]) && blue == Some(to[1]) {
                break;
            }
        }
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    let what = format!("{mode:?}, into the two-class scene: {into_classes}");
    assert!(
        settled.is_ok(),
        "{what}: the LEDs never reached their own colors:\n{}",
        trace.join("\n")
    );
    assert!(
        violations.is_empty(),
        "{what}: {}\ntrace:\n{}",
        violations.join("\n"),
        trace.join("\n")
    );
    assert!(
        blended.iter().all(|frames| *frames > 0),
        "{what}: the transition cut over without a blended frame ({blended:?} blended \
         frames for the red and blue LEDs):\n{}",
        trace.join("\n")
    );
}

/// A transition into a zone with two scope classes blends in LED space: the
/// zone is one zone, and it is two sampling sources (Spec 95 §5.4).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_into_a_zone_with_scope_classes_blends_in_led_space() {
    assert_scope_class_transition_blends_in_led_space(RenderAccelerationMode::Gpu, true).await;
}

/// The opposite direction: out of a zone with two scope classes.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_transition_out_of_a_zone_with_scope_classes_blends_in_led_space() {
    assert_scope_class_transition_blends_in_led_space(RenderAccelerationMode::Gpu, false).await;
}

/// Scope classes sample per class on the CPU backend too, so its
/// transitions blend in LED space both ways.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn cpu_transitions_across_scope_classes_blend_in_led_space() {
    assert_scope_class_transition_blends_in_led_space(RenderAccelerationMode::Cpu, true).await;
    assert_scope_class_transition_blends_in_led_space(RenderAccelerationMode::Cpu, false).await;
}

/// The most a transition blend from `from` to `to` in `interpolation` ever
/// puts into `channel` over the whole fade.
#[cfg(feature = "wgpu")]
fn blend_path_peak(
    from: [u8; 3],
    to: [u8; 3],
    channel: usize,
    interpolation: &hypercolor_types::scene::ColorInterpolation,
) -> u8 {
    let from = Rgb::new(from[0], from[1], from[2]).to_linear();
    let to = Rgb::new(to[0], to[1], to[2]).to_linear();
    (0..=1_000_u16)
        .map(|step| {
            let mixed = interpolate_color(&from, &to, f32::from(step) / 1_000.0, interpolation)
                .to_encoded();
            [mixed.r, mixed.g, mixed.b][channel]
        })
        .max()
        .unwrap_or(0)
}

/// What an unplaced device shows once a multi-zone scene whose unassigned
/// behavior is `behavior` replaces a scene whose `Fallback(zone)` lit it red.
#[cfg(feature = "wgpu")]
async fn unplaced_device_after_switching_to(
    mode: RenderAccelerationMode,
    behavior: UnassignedBehavior,
) -> Option<Vec<[u8; 3]>> {
    const SETTLE_FRAMES: u32 = 10;
    let (backend, device_id, backend_manager) = unplaced_mock_device(4).await;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = mode;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let mut lit = make_scene("Fallback Zones");
    lit.transition.duration_ms = 0;
    lit.zones = overlapping_zones(solid_id);
    lit.unassigned_behavior = UnassignedBehavior::Fallback(lit.zones[0].id);
    let mut next = make_scene("Unassigned Zones");
    next.transition.duration_ms = 0;
    next.zones = vec![
        custom_zone(
            "Green",
            solid_id,
            solid_color_controls(0, 255, 0),
            test_layout(vec![point_zone("zone_green", "mock:green", 0.5, 0.5)]),
        ),
        custom_zone(
            "Yellow",
            solid_id,
            solid_color_controls(255, 255, 0),
            test_layout(vec![point_zone("zone_yellow", "mock:yellow", 0.5, 0.5)]),
        ),
    ];
    next.unassigned_behavior = behavior;
    install_render_scenes(&state, vec![lit.clone(), next.clone()], lit.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, async {
        while backend.last_colors(&device_id) != Some(vec![[255, 0, 0]; 4]) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "{mode:?}: the fallback never lit the unplaced device; last write was {:?}",
            backend.last_colors(&device_id)
        )
    });
    activate_render_scene(&state, &next).await;
    let switched = wait_for_frame_where(&mut frame_rx, |frame| {
        zone_led(frame, "zone_green") == Some([0, 255, 0])
            && zone_led(frame, "zone_yellow") == Some([255, 255, 0])
    })
    .await;
    wait_for_frame_where(&mut frame_rx, |frame| {
        frame.frame_number >= switched.frame_number + SETTLE_FRAMES
    })
    .await;
    let shown = backend.last_colors(&device_id);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    shown
}

/// `Off` and `Hold` on a GPU multi-zone scene leave unassigned outputs the
/// way the CPU backend does: `Off` turns an unplaced device black and
/// `Hold` keeps the colors an earlier scene's fallback gave it, on both
/// backends (Spec 86 §4.3, §8 criterion 6). `Fallback(zone)` parity is
/// `gpu_multi_zone_fallback_samples_unassigned_outputs_from_the_fallback_zone`.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_off_and_hold_match_the_cpu_backend() {
    for (behavior, expected) in [
        (UnassignedBehavior::Off, vec![[0, 0, 0]; 4]),
        (UnassignedBehavior::Hold, vec![[255, 0, 0]; 4]),
    ] {
        let gpu =
            unplaced_device_after_switching_to(RenderAccelerationMode::Gpu, behavior.clone()).await;
        let cpu =
            unplaced_device_after_switching_to(RenderAccelerationMode::Cpu, behavior.clone()).await;
        assert_eq!(
            gpu, cpu,
            "{behavior:?}: the GPU backend left unassigned outputs unlike the CPU backend"
        );
        assert_eq!(gpu, Some(expected), "{behavior:?}");
    }
}

/// A one-layer zone stack filling its zone with `rgba` (linear).
#[cfg(feature = "wgpu")]
fn color_fill_layers(rgba: [f32; 4]) -> Vec<SceneLayer> {
    vec![SceneLayer {
        id: SceneLayerId::new(),
        name: None,
        source: hypercolor_types::layer::LayerSource::ColorFill { rgba },
        blend: hypercolor_types::layer::BlendMode::Replace,
        opacity: 1.0,
        transform: hypercolor_types::layer::LayerTransform::default(),
        adjust: hypercolor_types::layer::LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    }]
}

/// The pixel at `(x, y)` of a captured PNG frame.
#[cfg(feature = "wgpu")]
fn captured_pixel(
    frame: &hypercolor_daemon::canvas_capture::CapturedCanvasFrame,
    x: u32,
    y: u32,
) -> [u8; 4] {
    image::load_from_memory(&frame.bytes)
        .expect("captured canvas should decode")
        .to_rgba8()
        .get_pixel(x, y)
        .0
}

/// A Gaussian zone beside a Bilinear zone reaches every scene consumer of a
/// GPU multi-zone scene, including consumers that arrive late: the UI scene
/// preview, a canvas capture, and a blended display face first subscribe
/// after the Gaussian zone has settled into reusing its held composition,
/// and subscribe again after its color changed while nothing watched the
/// scene (Spec 86 §5.1, §8 criterion 13 as amended by §11.1).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_gaussian_zone_reaches_scene_consumers_that_arrive_late() {
    const PREVIEW_SIZE: (u32, u32) = (160, 100);
    const SETTLE_FRAMES: u32 = 10;
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let display_id = DeviceId::new();
    // A color fill has a stable identity, so once composed the Gaussian zone
    // reuses its held composition on every frame.
    let mut ambient = custom_zone(
        "Ambient",
        solid_id,
        HashMap::new(),
        test_layout(vec![region_zone(
            "zone_ambient",
            "mock:ambient",
            (0.25, 0.5),
            (0.5, 1.0),
        )]),
    );
    ambient.layers = color_fill_layers([0.0, 1.0, 0.0, 1.0]);
    ambient.layout.default_sampling_mode = SamplingMode::GaussianArea {
        sigma: 2.0,
        radius: 3,
    };
    let mut accent = custom_zone(
        "Accent",
        solid_id,
        solid_color_controls(0, 0, 255),
        test_layout(vec![region_zone(
            "zone_accent",
            "mock:accent",
            (0.75, 0.5),
            (0.5, 1.0),
        )]),
    );
    accent.layout.canvas_width = 160;
    accent.layout.canvas_height = 100;
    let face_id = screen_zone_id(display_id);
    let mut face_layout = test_layout(Vec::new());
    face_layout.canvas_width = 480;
    face_layout.canvas_height = 480;
    let mut face = display_zone(
        display_id,
        solid_id,
        solid_color_controls(0, 0, 255),
        face_layout,
    );
    face.layers[0].blend = hypercolor_types::layer::BlendMode::Alpha;
    let target = face
        .display_target
        .as_mut()
        .expect("display zone should carry a display target");
    target.blend_mode = hypercolor_types::layer::BlendMode::Alpha;
    target.opacity = 0.5;
    let mut scene = make_scene("Gaussian Beside Bilinear");
    scene.transition.duration_ms = 0;
    scene.zones = vec![ambient, accent, face];
    place_screen_in_zone(&mut scene.zones[0], display_id);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let blue = Rgba::new(0, 0, 255, 255);
    for (phase, ambient_led, ambient_fill) in [
        ("after settling", [0, 255, 0], None),
        (
            "after changing with no consumer",
            [255, 0, 0],
            Some([1.0, 0.0, 0.0, 1.0]),
        ),
    ] {
        if let Some(rgba) = ambient_fill {
            let mut changed = scene.clone();
            changed.zones[0].layers = color_fill_layers(rgba);
            let mut mutation = state.scene_manager.begin_mutation().await;
            mutation
                .update_scene(changed)
                .expect("the Gaussian zone's color should update");
            commit_render_mutation(&state, mutation).await;
        }
        let ambient = Rgba::new(ambient_led[0], ambient_led[1], ambient_led[2], 255);
        // No consumer watches the scene while its LEDs settle.
        let lit = wait_for_frame_where(&mut frame_rx, |frame| {
            zone_led(frame, "zone_ambient") == Some(ambient_led)
                && zone_led(frame, "zone_accent") == Some([0, 0, 255])
        })
        .await;
        wait_for_frame_where(&mut frame_rx, |frame| {
            frame.frame_number >= lit.frame_number + SETTLE_FRAMES
        })
        .await;

        let mut preview_rx = state.preview_runtime.canvas_receiver();
        preview_rx.update_demand(PreviewStreamDemand {
            fps: 30,
            format: PreviewPixelFormat::Rgb,
            width: PREVIEW_SIZE.0,
            height: PREVIEW_SIZE.1,
        });
        let mut last_preview = None;
        let preview = tokio::time::timeout(WAIT_DEADLINE, async {
            loop {
                {
                    let frame = preview_rx.borrow_and_update();
                    if (frame.width, frame.height) == PREVIEW_SIZE {
                        let pixels = (
                            rgba_at(&frame, PREVIEW_SIZE.0 / 4, PREVIEW_SIZE.1 / 2),
                            rgba_at(&frame, PREVIEW_SIZE.0 * 3 / 4, PREVIEW_SIZE.1 / 2),
                        );
                        if pixels == (ambient, blue) {
                            break pixels;
                        }
                        last_preview = Some(pixels);
                    }
                }
                preview_rx
                    .changed()
                    .await
                    .expect("scene preview stream should stay open");
            }
        })
        .await;
        assert!(
            preview.is_ok(),
            "{phase}: the scene preview never showed the Gaussian zone's {ambient:?} beside \
             the Bilinear zone; last (left, right) was {last_preview:?}"
        );

        let native = (state.canvas_dims.width(), state.canvas_dims.height());
        let capture = capture_canvas(
            &state.preview_runtime,
            CanvasCaptureRequest::single(CanvasImageFormat::Png),
        )
        .await
        .expect("canvas capture should succeed while the scene runs");
        let captured = capture.first().expect("capture should return a frame");
        assert!(captured.fresh, "{phase}: expected a new canvas frame");
        assert_eq!(
            (captured.source_width, captured.source_height),
            native,
            "{phase}"
        );
        assert_eq!(
            (
                captured_pixel(captured, 80, 100),
                captured_pixel(captured, 240, 100)
            ),
            (
                [ambient_led[0], ambient_led[1], ambient_led[2], 255],
                [0, 0, 255, 255]
            ),
            "{phase}: the canvas capture should show both zones"
        );

        state
            .event_bus
            .upsert_display_zone_output_route(face_id, left_half_face_route(display_id));
        route_screen(&state, display_id);
        let mut face_rx = state.event_bus.zone_canvas_sender(face_id).subscribe();
        // The face mixes its blue half and half over the Gaussian zone,
        // the zone that places its screen.
        let backdrop_channel = usize::from(ambient_led[1] > 0);
        let other_channel = 1 - backdrop_channel;
        let mut last_center = None;
        let face_center = tokio::time::timeout(WAIT_DEADLINE, async {
            loop {
                let center = display_center(&face_rx.borrow_and_update());
                if let Some(center) = center
                    && center[backdrop_channel] > 24
                    && center[other_channel] <= 24
                    && center[2] > 24
                {
                    break center;
                }
                last_center = center;
                face_rx
                    .changed()
                    .await
                    .expect("face stream should stay open");
            }
        })
        .await;
        assert!(
            face_center.is_ok(),
            "{phase}: the blended face never showed the Gaussian zone behind it; last center \
             was {last_center:?}"
        );

        // Every consumer leaves before the scene changes again.
        drop(preview_rx);
        drop(face_rx);
        state.event_bus.remove_display_zone_output_route(face_id);
        state
            .event_bus
            .replace_screen_backdrop_routes(HashMap::new());
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// A zone-preview subscriber that selects one zone of a multi-zone scene
/// gets only that zone, and publication never carries, and so never copies,
/// the zone nobody selected. Widening the selection brings the other zone
/// back (Spec 86 §5.2).
#[tokio::test]
async fn zone_previews_publish_only_the_selected_zones() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let (solid_id, animated_id) = {
        let registry = state.effect_registry.read().await;
        (
            builtin_effect_id(&registry, "solid_color"),
            builtin_effect_id(&registry, "rainbow"),
        )
    };
    let mut scene = make_scene("Selected Zone Previews");
    let blue = custom_zone(
        "Blue",
        solid_id,
        solid_color_controls(0, 0, 255),
        test_layout(vec![point_zone("zone_blue", "mock:blue", 0.5, 0.5)]),
    );
    // Identical solid surfaces publish once. Use a changing zone to check
    // the selection across multiple distinct previews.
    let animated = custom_zone(
        "Animated",
        animated_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_animated", "mock:animated", 0.5, 0.5)]),
    );
    let blue_zone = blue.id;
    let animated_zone = animated.id;
    scene.zones = vec![blue, animated];
    scene.unassigned_behavior = UnassignedBehavior::Off;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let mut previews_rx = state.preview_runtime.zone_preview_receiver();
    previews_rx.update_demand(PreviewStreamDemand {
        fps: 30,
        format: PreviewPixelFormat::Rgb,
        width: 0,
        height: 0,
    });
    previews_rx.update_selection(&ZonePreviewSelection::from_zone_ids([animated_zone]));
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, async {
        let mut previous = None;
        let mut publications = 0;
        loop {
            {
                let previews = previews_rx.borrow_and_update();
                if !previews.is_empty() {
                    assert_eq!(previews.len(), 1);
                    assert_eq!(previews[0].zone_id, animated_zone);
                    let pixel = previews[0].frame.surface().get_pixel(0, 0);
                    if previous != Some(pixel) {
                        previous = Some(pixel);
                        publications += 1;
                        if publications >= 3 {
                            break;
                        }
                    }
                }
            }
            previews_rx
                .changed()
                .await
                .expect("zone preview stream should stay open");
        }
    })
    .await
    .expect("the selected zone's previews should publish within timeout");

    previews_rx.update_selection(&ZonePreviewSelection::All);
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            {
                let previews = previews_rx.borrow_and_update();
                if previews.len() == 2 {
                    assert!(
                        previews
                            .iter()
                            .any(|preview| preview.zone_id == animated_zone)
                    );
                    let blue = previews
                        .iter()
                        .find(|preview| preview.zone_id == blue_zone)
                        .expect("the static zone should join the animated zone");
                    assert_eq!(
                        blue.frame.surface().get_pixel(0, 0),
                        Rgba::new(0, 0, 255, 255)
                    );
                    break;
                }
            }
            previews_rx
                .changed()
                .await
                .expect("zone preview stream should stay open");
        }
    })
    .await
    .expect("selecting every zone brings the other zone back");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// Start a multi-zone scene whose zone previews follow one zone, with the
/// output power under the test's control. Returns once the followed zone's
/// live frame has arrived.
async fn sleeping_zone_preview_fixture(
    name: &str,
) -> (
    RenderThreadState,
    RenderThread,
    watch::Sender<OutputPowerState>,
    hypercolor_daemon::preview_runtime::ZonePreviewFrameReceiver,
    SceneId,
    ZoneId,
    ZoneId,
) {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let (power_tx, power_state) = watch::channel(OutputPowerState::default());
    state.power_state = power_state;
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let mut scene = make_scene(name);
    scene.zones = overlapping_zones(solid_id);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let red_zone = scene.zones[0].id;
    let blue_zone = scene.zones[1].id;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let mut previews_rx = state.preview_runtime.zone_preview_receiver();
    previews_rx.update_demand(PreviewStreamDemand {
        fps: 30,
        format: PreviewPixelFormat::Rgb,
        width: 0,
        height: 0,
    });
    previews_rx.update_selection(&ZonePreviewSelection::from_zone_ids([blue_zone]));
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let rt = RenderThread::spawn(state.clone());
    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, Rgba::new(0, 0, 255, 255)).await;
    (
        state,
        rt,
        power_tx,
        previews_rx,
        scene.id,
        red_zone,
        blue_zone,
    )
}

async fn wait_for_zone_preview_pixel(
    previews_rx: &mut hypercolor_daemon::preview_runtime::ZonePreviewFrameReceiver,
    zone_id: ZoneId,
    expected: Rgba,
) {
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            {
                let previews = previews_rx.borrow_and_update();
                if previews.iter().any(|preview| {
                    preview.zone_id == zone_id
                        && preview.frame.surface().get_pixel(0, 0) == expected
                }) {
                    break;
                }
            }
            previews_rx
                .changed()
                .await
                .expect("zone preview stream should stay open");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("zone {zone_id} preview never showed {expected:?}"));
}

/// Pausing output puts the off color on every output, and a zone preview
/// shows what its outputs show: the followed zone's preview turns the off
/// color instead of holding its last live frame. A subscriber that only
/// arrives during the hold, when nothing renders, still finds its zone dark.
#[tokio::test]
async fn paused_output_shows_the_off_color_in_zone_previews() {
    let (state, mut rt, power_tx, mut previews_rx, _, red_zone, blue_zone) =
        sleeping_zone_preview_fixture("Paused Zone Previews").await;
    let off = [10, 20, 30];
    power_tx.send_replace(OutputPowerState {
        output_override: OutputOverride::Paused,
        manual_off_output_color: off,
        ..OutputPowerState::default()
    });
    let off_pixel = Rgba::new(off[0], off[1], off[2], 255);
    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, off_pixel).await;

    let mut late_rx = state.preview_runtime.zone_preview_receiver();
    late_rx.update_selection(&ZonePreviewSelection::from_zone_ids([red_zone]));
    assert!(
        late_rx.borrow().iter().any(|preview| {
            preview.zone_id == red_zone && preview.frame.surface().get_pixel(0, 0) == off_pixel
        }),
        "a zone selected during the pause should already hold the off color"
    );

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// Release sleep clears every output, so the followed zone's preview goes
/// black with them rather than holding its last live frame or vanishing.
#[tokio::test]
async fn release_sleep_clears_zone_previews_to_black() {
    let (state, mut rt, power_tx, mut previews_rx, _, _, blue_zone) =
        sleeping_zone_preview_fixture("Released Zone Previews").await;
    power_tx.send_replace(OutputPowerState {
        session_sleeping: true,
        session_brightness: 0.0,
        off_output_behavior: OffOutputBehavior::Release,
        ..OutputPowerState::default()
    });
    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, Rgba::new(0, 0, 0, 255)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// A zone that stops rendering (paused here; a zone with no enabled layers
/// is skipped the same way) previews dark while the rest of the scene keeps
/// rendering, so a preview following it never holds its last live frame.
#[tokio::test]
async fn a_followed_zone_that_stops_rendering_previews_dark() {
    let (state, mut rt, _power_tx, mut previews_rx, scene_id, _, blue_zone) =
        sleeping_zone_preview_fixture("Paused Zone").await;
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation
        .update_zone_meta(
            scene_id,
            blue_zone,
            ZoneMetaPatch {
                enabled: Some(false),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("the followed zone should pause");
    commit_render_mutation(&state, mutation).await;
    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, Rgba::new(0, 0, 0, 255)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

async fn patch_render_zone_brightness(
    state: &RenderThreadState,
    scene_id: SceneId,
    zone_id: ZoneId,
    brightness: f32,
) {
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation
        .update_zone_meta(
            scene_id,
            zone_id,
            ZoneMetaPatch {
                brightness: Some(brightness),
                ..ZoneMetaPatch::default()
            },
        )
        .expect("the zone brightness should patch");
    commit_render_mutation(state, mutation).await;
}

/// Wait until `device` shows colors that satisfy `predicate`, and return
/// them; on timeout, panic with the last write it saw.
async fn wait_for_device_colors<F>(
    backend: &MockDeviceBackend,
    device: DeviceId,
    description: &str,
    predicate: F,
) -> Vec<[u8; 3]>
where
    F: Fn(&[[u8; 3]]) -> bool,
{
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if let Some(colors) = backend
                .last_colors(&device)
                .filter(|colors| predicate(colors))
            {
                break colors;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "timed out waiting for {description}; last write was {:?}",
            backend.last_colors(&device)
        )
    })
}

/// A zone's brightness reaches the LEDs of that zone and no others.
/// Dimming one zone of a two-zone scene scales the bytes routed to its
/// device while the other zone's device keeps its bytes, and the dimming
/// follows the master brightness curve: the zone at half brightness under
/// a full master shows exactly what it shows at full brightness under a
/// half master.
async fn assert_zone_brightness_scales_only_that_zones_outputs(mode: RenderAccelerationMode) {
    let (backend, devices, backend_manager) = mock_strips(&["red", "blue"]).await;
    let (red_device, blue_device) = (devices[0], devices[1]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = mode;
    let (power_tx, power_state) = watch::channel(OutputPowerState::default());
    state.power_state = power_state;
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let mut scene = make_scene("Zone Brightness");
    scene.transition.duration_ms = 0;
    scene.unassigned_behavior = UnassignedBehavior::Off;
    scene.zones = vec![
        custom_zone(
            "Red",
            solid_id,
            solid_color_controls(200, 120, 60),
            test_layout(vec![strip_zone("zone_red", "mock:red", 4)]),
        ),
        custom_zone(
            "Blue",
            solid_id,
            solid_color_controls(60, 120, 200),
            test_layout(vec![strip_zone("zone_blue", "mock:blue", 4)]),
        ),
    ];
    let red_zone = scene.zones[0].id;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let lit = |colors: &[[u8; 3]]| colors.len() == 4 && colors.iter().all(|led| *led != [0, 0, 0]);
    let red_full = wait_for_device_colors(&backend, red_device, "the red zone to light", lit).await;
    let blue_full =
        wait_for_device_colors(&backend, blue_device, "the blue zone to light", lit).await;

    patch_render_zone_brightness(&state, scene.id, red_zone, 0.5).await;
    let red_dimmed =
        wait_for_device_colors(&backend, red_device, "the red zone to dim", |colors| {
            colors != red_full.as_slice()
        })
        .await;
    let blue_after = backend.last_colors(&blue_device);

    // The same dimming through the master brightness instead of the zone.
    // The device shows full red in between, so the dimmed bytes it is held
    // to below can only come from the master brightness.
    patch_render_zone_brightness(&state, scene.id, red_zone, 1.0).await;
    wait_for_device_colors(
        &backend,
        red_device,
        "the red zone to return to full brightness",
        |colors| colors == red_full.as_slice(),
    )
    .await;
    power_tx.send_replace(OutputPowerState {
        global_brightness: 0.5,
        ..OutputPowerState::default()
    });
    let red_on_master = tokio::time::timeout(WAIT_DEADLINE, async {
        while backend.last_colors(&red_device).as_ref() != Some(&red_dimmed) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let red_last = backend.last_colors(&red_device);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert!(
        every_channel(&red_dimmed, &red_full, |dimmed, full| dimmed < full),
        "{mode:?}: every red channel should dim: {red_dimmed:?} against {red_full:?}"
    );
    assert_eq!(
        blue_after,
        Some(blue_full),
        "{mode:?}: dimming the red zone must leave the blue zone's bytes alone"
    );
    assert!(
        red_on_master.is_ok(),
        "{mode:?}: the red zone at half brightness showed {red_dimmed:?}, but a half \
         master brightness shows {red_last:?}"
    );
}

#[tokio::test]
async fn cpu_zone_brightness_scales_only_that_zones_outputs() {
    assert_zone_brightness_scales_only_that_zones_outputs(RenderAccelerationMode::Cpu).await;
}

/// The GPU-sampled path routes through the same table. It opens a wgpu
/// adapter like every other GPU render test here.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_zone_brightness_scales_only_that_zones_outputs() {
    assert_zone_brightness_scales_only_that_zones_outputs(RenderAccelerationMode::Gpu).await;
}

/// One four-LED mock strip per name, each mapped as `mock:<name>`.
async fn mock_strips(names: &[&str]) -> (Arc<MockDeviceBackend>, Vec<DeviceId>, BackendManager) {
    let devices = names.iter().map(|_| DeviceId::new()).collect::<Vec<_>>();
    let backend = Arc::new(names.iter().zip(&devices).fold(
        MockDeviceBackend::new(),
        |backend, (name, id)| {
            backend.with_device(&MockDeviceConfig {
                name: format!("{name} strip"),
                led_count: 4,
                topology: LedTopology::Strip {
                    count: 4,
                    direction: StripDirection::LeftToRight,
                },
                id: Some(*id),
            })
        },
    ));
    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(backend.clone());
    for (name, info) in names.iter().zip(backend.device_infos()) {
        backend.connect(&info.id).await.expect("connect");
        let layout_id = format!("mock:{name}");
        backend_manager.map_device(&layout_id, "mock", info.id);
        assert!(backend_manager.set_device_zone_segments(&layout_id, info));
    }
    (backend, devices, backend_manager)
}

/// Whether `check` holds for every channel of `left` against `right`.
fn every_channel(left: &[[u8; 3]], right: &[[u8; 3]], check: impl Fn(u8, u8) -> bool) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.iter().zip(right).all(|(l, r)| check(*l, *r)))
}

/// A transition into a scene whose zone is dimmer fades the zone's
/// brightness with the colors instead of snapping on the first frame, and
/// an output only the old scene holds fades out from its own brightness
/// instead of flashing to full. Sampled on the first transition frame,
/// halfway through, and once it has settled.
async fn assert_zone_brightness_crossfades_with_the_scene(mode: RenderAccelerationMode) {
    const FADE: Duration = Duration::from_millis(4_000);
    let (backend, devices, backend_manager) = mock_strips(&["room", "old", "new"]).await;
    let (room, old, new) = (devices[0], devices[1], devices[2]);
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        backend_manager,
    );
    state.render_acceleration_mode = mode;
    let mut frame_rx = state.event_bus.frame_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let lit_zone = |name: &str, output: &str, brightness: f32| {
        let mut zone = custom_zone(
            name,
            solid_id,
            solid_color_controls(200, 120, 60),
            test_layout(vec![strip_zone(output, &format!("mock:{name}"), 4)]),
        );
        zone.brightness = brightness;
        zone
    };
    let mut bright = make_scene("Bright");
    bright.transition.duration_ms = 0;
    bright.unassigned_behavior = UnassignedBehavior::Off;
    bright.zones = vec![
        lit_zone("room", "zone_room", 1.0),
        lit_zone("old", "zone_old", 0.4),
    ];
    let mut dim = make_scene("Dim");
    dim.transition.duration_ms = 4_000;
    dim.unassigned_behavior = UnassignedBehavior::Off;
    dim.zones = vec![
        lit_zone("room", "zone_room", 0.2),
        lit_zone("new", "zone_new", 0.6),
    ];
    install_render_scenes(&state, vec![bright.clone(), dim.clone()], bright.id).await;
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let lit = |colors: &[[u8; 3]]| colors.len() == 4 && colors.iter().all(|led| *led != [0, 0, 0]);
    let room_full = wait_for_device_colors(&backend, room, "the room to light", lit).await;
    let old_steady = wait_for_device_colors(&backend, old, "the old zone to light", lit).await;

    activate_render_scene(&state, &dim).await;
    let started = tokio::time::Instant::now();
    wait_for_frame_where(&mut frame_rx, |frame| {
        frame.zones.iter().any(|zone| zone.zone_id == "zone_new")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let room_first = backend.last_colors(&room).unwrap_or_default();
    let old_first = backend.last_colors(&old).unwrap_or_default();

    tokio::time::sleep_until(started + FADE / 2).await;
    let room_middle = backend.last_colors(&room).unwrap_or_default();
    let new_middle = backend.last_colors(&new).unwrap_or_default();

    // The fade runs from the dim scene's first colors, not from activation,
    // so its end is waited for and then given time to settle.
    wait_for_device_colors(&backend, old, "the old strip to fade to black", |colors| {
        colors.iter().all(|led| *led == [0, 0, 0])
    })
    .await;
    tokio::time::sleep(Duration::from_millis(750)).await;
    let room_last = backend.last_colors(&room).unwrap_or_default();
    let old_last = backend.last_colors(&old).unwrap_or_default();
    let new_last = backend.last_colors(&new).unwrap_or_default();

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let trace = format!(
        "{mode:?}: room full {room_full:?}, first {room_first:?}, middle {room_middle:?}, \
         last {room_last:?}; old steady {old_steady:?}, first {old_first:?}, last \
         {old_last:?}; new middle {new_middle:?}, last {new_last:?}"
    );
    // A snap lands the first frame on the dim scene's brightness. How far a
    // real fade has moved by the first sampled frame depends on how long
    // the runner took to deliver it, so the frame is held to the nearer end
    // of the fade, not to a fixed distance from the start.
    let room_first_nearer_full = room_first.len() == room_full.len()
        && room_first.len() == room_last.len()
        && room_first
            .iter()
            .zip(&room_full)
            .zip(&room_last)
            .all(|((first, full), last)| {
                (0..3).all(|channel| {
                    let first = i32::from(first[channel]);
                    i32::from(full[channel]) - first < first - i32::from(last[channel])
                })
            });
    assert!(
        room_first_nearer_full,
        "the room snapped dim on the first transition frame: {trace}"
    );
    assert!(
        every_channel(&old_first, &old_steady, |first, steady| first <= steady + 2),
        "the old scene's output flashed brighter as it began to fade: {trace}"
    );
    assert!(
        every_channel(&room_middle, &room_full, |middle, full| middle + 5 < full)
            && every_channel(&room_middle, &room_last, |middle, last| middle > last + 5),
        "halfway through, the room should sit between its two brightnesses: {trace}"
    );
    assert!(
        every_channel(&room_last, &room_full, |last, full| last < full),
        "the room should settle at the dim scene's brightness: {trace}"
    );
    assert_eq!(
        old_last,
        vec![[0, 0, 0]; 4],
        "the old strip should fade to black: {trace}"
    );
    assert!(
        every_channel(&new_middle, &new_last, |middle, last| middle <= last)
            && new_last.iter().all(|led| *led != [0, 0, 0]),
        "the new scene's output should fade in to its own brightness: {trace}"
    );
}

#[tokio::test]
async fn cpu_zone_brightness_crossfades_with_the_scene() {
    assert_zone_brightness_crossfades_with_the_scene(RenderAccelerationMode::Cpu).await;
}

#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_zone_brightness_crossfades_with_the_scene() {
    assert_zone_brightness_crossfades_with_the_scene(RenderAccelerationMode::Gpu).await;
}

fn canvas_frame_is_dark(frame: &CanvasFrame) -> bool {
    frame.width > 0
        && frame
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[..3] == [0, 0, 0])
}

async fn wait_for_preview_where<F>(
    rx: &mut hypercolor_daemon::preview_runtime::PreviewFrameReceiver,
    description: &str,
    predicate: F,
) where
    F: Fn(&CanvasFrame) -> bool,
{
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if predicate(&rx.borrow_and_update()) {
                break;
            }
            rx.changed()
                .await
                .expect("preview stream should stay open");
        }
    })
    .await
    .unwrap_or_else(|_| {
        let frame = rx.borrow();
        panic!(
            "timed out waiting for {description}; the stream holds frame {} ({}x{}, first pixel {:?})",
            frame.frame_number,
            frame.width,
            frame.height,
            frame.rgba_bytes().get(..4),
        )
    });
}

/// When the last zone stops, the loop renders one idle frame and then
/// publishes nothing until something renders again. Every preview here is
/// paced at 1 fps and the whole run stays inside the first cadence slot
/// (render time stops while the loop is paused), so that idle frame is
/// never preview-due: only a publication outside the cadence can show it.
/// The scene canvas, the `canvas` topic, and the followed zone all go dark
/// with the outputs, and a zone selected only once the loop idles finds
/// its zone dark too.
#[tokio::test]
async fn the_frame_that_enters_idle_darkens_every_preview_outside_the_cadence() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let mut scene = make_scene("Idle Previews");
    scene.zones = overlapping_zones(solid_id);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    // No fade in, so the first frame already shows the zones themselves.
    scene.transition.duration_ms = 0;
    let red_zone = scene.zones[0].id;
    let blue_zone = scene.zones[1].id;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let one_fps = PreviewStreamDemand {
        fps: 1,
        format: PreviewPixelFormat::Rgb,
        width: 0,
        height: 0,
    };
    let mut canvas_rx = state.preview_runtime.canvas_receiver();
    canvas_rx.update_demand(one_fps);
    let mut scene_rx = state.preview_runtime.scene_canvas_receiver();
    scene_rx.update_demand(one_fps);
    let mut previews_rx = state.preview_runtime.zone_preview_receiver();
    previews_rx.update_demand(one_fps);
    previews_rx.update_selection(&ZonePreviewSelection::from_zone_ids([blue_zone]));
    {
        // Start paused so the render thread's own startup stays out of
        // render time, and with it out of the first cadence slot.
        let mut rl = state.render_loop.write().await;
        rl.start();
        rl.pause();
    }
    let mut rt = RenderThread::spawn(state.clone());
    state.render_loop.write().await.resume();

    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, Rgba::new(0, 0, 255, 255)).await;
    wait_for_preview_where(&mut canvas_rx, "a live canvas preview", |frame| {
        frame.width > 0 && !canvas_frame_is_dark(frame)
    })
    .await;
    wait_for_preview_where(&mut scene_rx, "a live scene canvas", |frame| {
        frame.width > 0 && !canvas_frame_is_dark(frame)
    })
    .await;

    // Stop both zones while render time stands still, so the very next
    // frame enters idle in the slot the live previews already used.
    state.render_loop.write().await.pause();
    let mut mutation = state.scene_manager.begin_mutation().await;
    for zone_id in [red_zone, blue_zone] {
        mutation
            .update_zone_meta(
                scene.id,
                zone_id,
                ZoneMetaPatch {
                    enabled: Some(false),
                    ..ZoneMetaPatch::default()
                },
            )
            .expect("the zone should pause");
    }
    commit_render_mutation(&state, mutation).await;
    state.render_loop.write().await.resume();

    wait_for_preview_where(
        &mut canvas_rx,
        "a dark canvas preview",
        canvas_frame_is_dark,
    )
    .await;
    wait_for_preview_where(&mut scene_rx, "a dark scene canvas", canvas_frame_is_dark).await;
    wait_for_zone_preview_pixel(&mut previews_rx, blue_zone, Rgba::new(0, 0, 0, 255)).await;
    let mut late_rx = state.preview_runtime.zone_preview_receiver();
    late_rx.update_selection(&ZonePreviewSelection::from_zone_ids([red_zone]));
    // Nothing renders once the loop idles, so only the idle entry frame can
    // have published this zone's preview.
    wait_for_zone_preview_pixel(&mut late_rx, red_zone, Rgba::new(0, 0, 0, 255)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// Release sleep clears the outputs, publishes its black frame once, and
/// then renders nothing until output wakes. The scene canvas and the
/// `canvas` topic are paced at 1 fps here and the run stays inside the
/// first cadence slot, so the sleep frame is never preview-due: both have
/// to take it outside the cadence or keep the last live picture.
#[tokio::test]
async fn release_sleep_darkens_the_scene_previews_outside_the_cadence() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let (power_tx, power_state) = watch::channel(OutputPowerState::default());
    state.power_state = power_state;
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let mut scene = make_scene("Released Scene Previews");
    scene.zones = overlapping_zones(solid_id);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    scene.transition.duration_ms = 0;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let one_fps = PreviewStreamDemand {
        fps: 1,
        format: PreviewPixelFormat::Rgb,
        width: 0,
        height: 0,
    };
    let mut canvas_rx = state.preview_runtime.canvas_receiver();
    canvas_rx.update_demand(one_fps);
    let mut scene_rx = state.preview_runtime.scene_canvas_receiver();
    scene_rx.update_demand(one_fps);
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
        rl.pause();
    }
    let mut rt = RenderThread::spawn(state.clone());
    state.render_loop.write().await.resume();
    let live = |frame: &CanvasFrame| frame.width > 0 && !canvas_frame_is_dark(frame);
    wait_for_preview_where(&mut canvas_rx, "a live canvas preview", live).await;
    wait_for_preview_where(&mut scene_rx, "a live scene canvas", live).await;

    state.render_loop.write().await.pause();
    power_tx.send_replace(OutputPowerState {
        session_sleeping: true,
        session_brightness: 0.0,
        off_output_behavior: OffOutputBehavior::Release,
        ..OutputPowerState::default()
    });
    state.render_loop.write().await.resume();

    wait_for_preview_where(
        &mut canvas_rx,
        "a dark canvas preview",
        canvas_frame_is_dark,
    )
    .await;
    wait_for_preview_where(&mut scene_rx, "a dark scene canvas", canvas_frame_is_dark).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// Publish a hold's black frame on the preview lanes the way
/// `OutputContext::publish_static_snapshot` does: the scene canvas, every
/// zone of the live scene, then the `canvas` topic.
fn publish_black_hold_frame(state: &RenderThreadState) {
    let mut canvas = hypercolor_types::canvas::Canvas::new(
        state.canvas_dims.width(),
        state.canvas_dims.height(),
    );
    canvas.fill(Rgba::new(0, 0, 0, 255));
    let frame_number = state.event_bus.frame_lane().borrow().frame_number + 1;
    let frame = CanvasFrame::from_canvas(&canvas, frame_number, 0);
    state
        .event_bus
        .scene_canvas_lane()
        .send_replace(frame.clone());
    let plan = state.scene_plan.load();
    state
        .preview_runtime
        .publish_static_zone_previews(plan.active_scene_id, &plan.zones, &frame);
    state.event_bus.canvas_lane().send_replace(frame);
}

/// A stop pauses the loop, marks output stopped, and then leaves one black
/// frame on every output and preview (`quiesce_after_effect_stop`). A frame
/// the render thread had already rendered when the stop began can still
/// publish after that black frame, and the paused loop renders nothing to
/// replace it. Here the whole stop lands while such a frame waits in front
/// of its publication; the frame has to end on the stop's black frame on
/// the scene canvas, the `canvas` topic, and every zone preview.
#[tokio::test]
async fn a_frame_in_flight_when_output_stops_ends_on_the_stop_frame() {
    let (state, mut rt, power_tx, _previews_rx, _, red_zone, blue_zone) =
        sleeping_zone_preview_fixture("Stopped Mid-Frame").await;
    // Receivers that register no demand make every frame preview-due, so
    // the held frame publishes on every lane.
    let mut canvas_rx = state.event_bus.canvas_receiver();
    let mut scene_rx = state.event_bus.scene_canvas_receiver();
    let zones_rx = state.event_bus.zone_preview_receiver();
    let live = |frame: &CanvasFrame| frame.width > 0 && !canvas_frame_is_dark(frame);
    wait_for_canvas_where(&mut canvas_rx, live).await;
    wait_for_canvas_where(&mut scene_rx, live).await;

    let mut held = state.preview_runtime.hold_next_frame_publication();
    tokio::time::timeout(WAIT_DEADLINE, held.reached())
        .await
        .expect("a live frame should reach its publication");
    let held_frame_number = state.render_loop.read().await.frame_number();

    state.render_loop.write().await.pause();
    power_tx.send_replace(OutputPowerState {
        output_override: OutputOverride::Stopped,
        ..OutputPowerState::default()
    });
    publish_black_hold_frame(&state);
    held.release();
    wait_until("the held frame to finish", || {
        state
            .render_loop
            .try_read()
            .is_ok_and(|render_loop| render_loop.frame_number() > held_frame_number)
    })
    .await;

    assert!(
        canvas_frame_is_dark(&canvas_rx.borrow()),
        "the canvas preview should end on the stop's black frame"
    );
    assert!(
        canvas_frame_is_dark(&scene_rx.borrow()),
        "the scene canvas should end on the stop's black frame"
    );
    let previews = zones_rx.borrow().clone();
    for zone_id in [red_zone, blue_zone] {
        let preview = previews
            .iter()
            .find(|preview| preview.zone_id == zone_id)
            .unwrap_or_else(|| panic!("zone {zone_id} should hold a preview"));
        assert!(
            canvas_frame_is_dark(&preview.frame),
            "zone {zone_id} should preview the stop's black frame"
        );
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

/// Studio's zone previews of a GPU multi-zone scene arrive at the demanded
/// size with each zone's own pixels, scaled from that zone's GPU texture
/// rather than materialized on the CPU (Spec 86 §5.2).
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_scene_publishes_zone_previews_at_the_demanded_size() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Zone Previews");
    scene.zones = overlapping_zones(solid_id);
    scene.zones[1].layout.canvas_width = 160;
    scene.zones[1].layout.canvas_height = 100;
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let red_zone = scene.zones[0].id;
    let blue_zone = scene.zones[1].id;
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let mut previews_rx = state.preview_runtime.zone_preview_receiver();
    previews_rx.update_demand(PreviewStreamDemand {
        fps: 30,
        format: PreviewPixelFormat::Rgb,
        width: 32,
        height: 20,
    });
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let previews = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            {
                let previews = previews_rx.borrow_and_update();
                if previews.len() == 2
                    && previews
                        .iter()
                        .all(|preview| (preview.frame.width, preview.frame.height) == (32, 20))
                {
                    break previews.clone();
                }
            }
            previews_rx
                .changed()
                .await
                .expect("zone preview stream should stay open");
        }
    })
    .await
    .expect("GPU zone previews should publish within timeout");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    for (zone_id, color) in [
        (red_zone, Rgba::new(255, 0, 0, 255)),
        (blue_zone, Rgba::new(0, 0, 255, 255)),
    ] {
        let preview = previews
            .iter()
            .find(|preview| preview.zone_id == zone_id)
            .expect("every LED zone should publish a preview");
        assert_eq!(preview.scene_id, scene.id);
        assert_eq!((preview.frame.width, preview.frame.height), (32, 20));
        assert_eq!(preview.frame.surface().get_pixel(0, 0), color);
        assert_eq!(preview.frame.surface().get_pixel(31, 19), color);
    }
}

/// Watch every frame this receiver observes until `stop` fires, recording
/// each one in which a zone's LED shows anything but its own color.
#[cfg(feature = "wgpu")]
fn spawn_zone_color_watch(
    mut frame_rx: watch::Receiver<FrameData>,
    expected: Vec<(&'static str, [u8; 3])>,
    stop: Arc<Notify>,
) -> tokio::task::JoinHandle<(u32, Vec<String>)> {
    tokio::spawn(async move {
        let mut observed = 0_u32;
        let mut violations = Vec::new();
        loop {
            tokio::select! {
                () = stop.notified() => break,
                changed = frame_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let frame = frame_rx.borrow_and_update().clone();
                    observed += 1;
                    for (zone_id, color) in &expected {
                        let actual = zone_led(&frame, zone_id);
                        if actual != Some(*color) {
                            violations.push(format!(
                                "frame {}: {zone_id} showed {actual:?}, expected {color:?}",
                                frame.frame_number
                            ));
                        }
                    }
                }
            }
        }
        (observed, violations)
    })
}

/// Wait for a zone preview of every zone in `zones` published after
/// `after_frame` at `size`.
#[cfg(feature = "wgpu")]
/// Wait until every zone in `expected` publishes a preview newer than
/// `after_frame` at its expected extent. A sized demand scales each zone
/// uniformly, so zones of different shapes land at different extents.
async fn wait_for_zone_previews_after(
    previews_rx: &mut ZonePreviewFrameReceiver,
    after_frame: u32,
    expected: &[(ZoneId, (u32, u32))],
) -> Arc<[ZonePreviewFrame]> {
    let mut last_seen = String::from("no zone previews observed");
    let landed = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            {
                let previews = previews_rx.borrow_and_update();
                let fresh = |(zone_id, size): &(ZoneId, (u32, u32))| {
                    previews.iter().any(|preview| {
                        preview.zone_id == *zone_id
                            && preview.frame.frame_number > after_frame
                            && (preview.frame.width, preview.frame.height) == *size
                    })
                };
                if expected.iter().all(fresh) {
                    break Arc::clone(&previews);
                }
                last_seen = previews
                    .iter()
                    .map(|preview| {
                        format!(
                            "{} {}x{} at frame {}",
                            preview.zone_id,
                            preview.frame.width,
                            preview.frame.height,
                            preview.frame.frame_number
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            previews_rx
                .changed()
                .await
                .expect("zone preview stream should stay open");
        }
    })
    .await;
    landed.unwrap_or_else(|_| {
        panic!("zone previews after frame {after_frame} never landed at {expected:?}: {last_seen}")
    })
}

/// A zone-preview subscriber asking for `size` at 30 fps.
#[cfg(feature = "wgpu")]
fn sized_zone_preview_receiver(
    state: &RenderThreadState,
    size: (u32, u32),
) -> ZonePreviewFrameReceiver {
    let mut previews_rx = state.preview_runtime.zone_preview_receiver();
    previews_rx.update_demand(PreviewStreamDemand {
        fps: 30,
        format: PreviewPixelFormat::Rgb,
        width: size.0,
        height: size.1,
    });
    previews_rx
}

/// A live canvas resize while a GPU multi-zone scene runs keeps every zone
/// sampling its own texture: each zone's LEDs hold their own colors on
/// every frame across and after two resizes (overlapping zones would read
/// each other's colors if they sampled the scene canvas), the scene canvas
/// comes back at each new size, and fresh zone previews still arrive scaled
/// on the GPU, which only GPU-resident zones publish (Spec 86 §8 criterion
/// 16).
///
/// Resize through the canvas authority workflow used by live render config
/// changes. Publishing geometry alone must not change the configured size.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_scene_keeps_every_zone_sampling_across_live_canvas_resizes() {
    const PREVIEW_SIZE: (u32, u32) = (32, 20);
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let mut scene_canvas_rx = state.event_bus.scene_canvas_receiver();
    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };

    let mut scene = make_scene("Resized Zones");
    // Activate without a transition so every frame shows the zones' own
    // colors; transitions have their own coverage.
    scene.transition.duration_ms = 0;
    scene.zones = overlapping_zones(solid_id);
    scene.zones[1].layout.canvas_width = 160;
    scene.zones[1].layout.canvas_height = 100;
    let mut green = custom_zone(
        "Green",
        solid_id,
        solid_color_controls(0, 255, 0),
        test_layout(vec![point_zone("zone_green", "mock:green", 0.2, 0.5)]),
    );
    green.layout.canvas_width = 480;
    green.layout.canvas_height = 270;
    scene.zones.push(green);
    scene.unassigned_behavior = UnassignedBehavior::Off;
    let led_zones = scene.zones.iter().map(|zone| zone.id).collect::<Vec<_>>();
    let zone_colors = [
        Rgba::new(255, 0, 0, 255),
        Rgba::new(0, 0, 255, 255),
        Rgba::new(0, 255, 0, 255),
    ];
    install_render_scenes(&state, vec![scene.clone()], scene.id).await;
    let mut previews_rx = sized_zone_preview_receiver(&state, PREVIEW_SIZE);
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    let expected = vec![
        ("zone_red", [255, 0, 0]),
        ("zone_blue", [0, 0, 255]),
        ("zone_green", [0, 255, 0]),
    ];
    let shows_every_zone = |frame: &FrameData| {
        expected
            .iter()
            .all(|(zone_id, color)| zone_led(frame, zone_id) == Some(*color))
    };
    let settled = wait_for_frame_where(&mut frame_rx, shows_every_zone).await;
    // Before the configured resize each zone keeps the canvas it was built
    // with, and a 32 x 20 demand scales each uniformly: the 16:10 zones land
    // at 32 x 20, the 16:9 green zone at 36 x 20.
    let initial_extents = led_zones
        .iter()
        .copied()
        .zip([PREVIEW_SIZE, PREVIEW_SIZE, (36, 20)])
        .collect::<Vec<_>>();
    wait_for_zone_previews_after(&mut previews_rx, 0, &initial_extents).await;

    let stop = Arc::new(Notify::new());
    let color_watch = spawn_zone_color_watch(
        state.event_bus.frame_receiver(),
        expected.clone(),
        Arc::clone(&stop),
    );
    let mut last_frame = settled.frame_number;
    let layout_context = render_layout_context(&state);
    // A configured resize puts every LED zone on the new canvas, so after
    // each resize all three zones share its shape: 640 x 400 previews at
    // 32 x 20, and 200 x 120 at 33 x 20.
    for ((width, height), extent) in [((640, 400), PREVIEW_SIZE), ((200, 120), (33, 20))] {
        drop(previews_rx);
        wait_until("zone previews to clear without a subscriber", || {
            state.event_bus.zone_preview_lane().borrow().is_empty()
        })
        .await;
        assert!(
            layout_context
                .test_workflows()
                .resize_active_canvas(width, height)
                .await
                .expect("configured canvas resize should commit")
        );
        assert_eq!(
            (state.canvas_dims.width(), state.canvas_dims.height()),
            (width, height),
            "the render thread commits the configured resize before its workflow returns"
        );
        let resized_frame = wait_for_frame_where(&mut frame_rx, |frame| {
            frame.frame_number > last_frame && shows_every_zone(frame)
        })
        .await;
        last_frame = resized_frame.frame_number;

        let blue = Rgba::new(0, 0, 255, 255);
        let green = Rgba::new(0, 255, 0, 255);
        wait_for_canvas_where(&mut scene_canvas_rx, |canvas| {
            (canvas.width, canvas.height) == (width, height)
                && canvas.surface().get_pixel(width / 2, height / 2) == blue
                && canvas.surface().get_pixel(width / 5, height / 2) == green
        })
        .await;

        previews_rx = sized_zone_preview_receiver(&state, PREVIEW_SIZE);
        let resized_extents = led_zones
            .iter()
            .map(|zone_id| (*zone_id, extent))
            .collect::<Vec<_>>();
        let previews =
            wait_for_zone_previews_after(&mut previews_rx, last_frame, &resized_extents).await;
        for (zone_id, color) in led_zones.iter().zip(zone_colors) {
            let preview = previews
                .iter()
                .find(|preview| preview.zone_id == *zone_id)
                .expect("every LED zone should publish a preview");
            assert_eq!(
                preview.frame.surface().get_pixel(0, 0),
                color,
                "zone {zone_id} previews its own texture after the {width}x{height} resize"
            );
        }
    }
    stop.notify_one();
    let (observed, violations) = color_watch
        .await
        .expect("the zone color watch should finish cleanly");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
    assert!(observed > 0, "the zone color watch saw no frames");
    assert!(
        violations.is_empty(),
        "{} of {observed} observed frames lost a zone's own color across the resizes:\n{}",
        violations.len(),
        violations.join("\n")
    );
}

/// An output covering a `size` region of its zone canvas centered on
/// `position`, with one LED sampling the middle of it.
#[cfg(feature = "wgpu")]
fn region_zone(id: &str, device_id: &str, position: (f32, f32), size: (f32, f32)) -> Output {
    let mut output = point_zone(id, device_id, position.0, position.1);
    output.size = NormalizedPosition {
        x: size.0,
        y: size.1,
    };
    output
}

/// A GPU multi-zone scene beside a blended LCD face: a solid left zone at
/// the scene's size, a rainbow right zone at half size, and a green face
/// whose layer blends (so it composes on the shared compositor at its own
/// 480x480 extent every frame) and whose display target mixes it half and
/// half over the scene backdrop.
#[cfg(feature = "wgpu")]
fn blended_face_scene(
    name: &str,
    solid_id: EffectId,
    rainbow_id: EffectId,
    left: [u8; 3],
    display_id: DeviceId,
) -> (Scene, ZoneId) {
    let mut left_zone = custom_zone(
        "Left",
        solid_id,
        solid_color_controls(left[0], left[1], left[2]),
        test_layout(vec![region_zone(
            "zone_left",
            "mock:left",
            (0.25, 0.5),
            (0.5, 1.0),
        )]),
    );
    left_zone.layout.canvas_width = 320;
    left_zone.layout.canvas_height = 200;
    place_screen_in_zone(&mut left_zone, display_id);
    let mut right_zone = custom_zone(
        "Right",
        rainbow_id,
        HashMap::new(),
        test_layout(vec![region_zone(
            "zone_right",
            "mock:right",
            (0.75, 0.5),
            (0.5, 1.0),
        )]),
    );
    right_zone.layout.canvas_width = 160;
    right_zone.layout.canvas_height = 100;
    let face_id = screen_zone_id(display_id);
    let mut face_layout = test_layout(Vec::new());
    face_layout.canvas_width = 480;
    face_layout.canvas_height = 480;
    let mut face = display_zone(
        display_id,
        solid_id,
        solid_color_controls(0, 255, 0),
        face_layout,
    );
    face.layers[0].blend = hypercolor_types::layer::BlendMode::Alpha;
    let target = face
        .display_target
        .as_mut()
        .expect("display zone should carry a display target");
    target.blend_mode = hypercolor_types::layer::BlendMode::Alpha;
    target.opacity = 0.5;

    let mut scene = make_scene(name);
    scene.zones = vec![left_zone, right_zone, face];
    scene.unassigned_behavior = UnassignedBehavior::Off;
    (scene, face_id)
}

/// A finalized face route that shows the left half of its zone's canvas
/// behind the face.
#[cfg(feature = "wgpu")]
fn left_half_face_route(display_id: DeviceId) -> DisplayZoneOutputRoute {
    DisplayZoneOutputRoute {
        device_id: display_id,
        width: 240,
        height: 240,
        circular: false,
        brightness: 1.0,
        frame_format: DisplayFrameFormat::Rgb,
        viewport: DisplayZoneViewport {
            position: NormalizedPosition { x: 0.25, y: 0.5 },
            size: NormalizedPosition { x: 0.5, y: 1.0 },
            rotation: 0.0,
            scale: 1.0,
            edge_behavior: EdgeBehavior::Clamp,
        },
    }
}

/// The layout id these tests give a screen's device.
#[cfg(feature = "wgpu")]
fn screen_layout_id(display_id: DeviceId) -> String {
    format!("screen:{display_id}")
}

/// Have `zone` place the screen on `display_id` over the left half of its
/// canvas.
#[cfg(feature = "wgpu")]
fn place_screen_in_zone(zone: &mut Zone, display_id: DeviceId) {
    let mut output = region_zone(
        "screen",
        &screen_layout_id(display_id),
        (0.25, 0.5),
        (0.5, 1.0),
    );
    output.zone_name = Some(hypercolor_core::spatial::DISPLAY_ZONE_NAME.to_owned());
    zone.layout.zones.push(output);
}

/// Route the screen the way the display output thread does: by its device's
/// layout ids and its surface. Which zone places it is the render thread's
/// to read from the scene it renders.
#[cfg(feature = "wgpu")]
fn route_screen(state: &RenderThreadState, display_id: DeviceId) {
    let mut output = left_half_face_route(display_id);
    output.viewport.position = NormalizedPosition { x: 0.5, y: 0.5 };
    output.viewport.size = NormalizedPosition { x: 1.0, y: 1.0 };
    state
        .event_bus
        .replace_screen_backdrop_routes(HashMap::from([(
            display_id,
            ScreenBackdropRoute {
                layout_device_ids: vec![screen_layout_id(display_id)],
                has_led_segments: false,
                output,
                target_fps: 15,
            },
        )]));
}

#[cfg(feature = "wgpu")]
fn rgba_at(frame: &CanvasFrame, x: u32, y: u32) -> Rgba {
    frame.surface().get_pixel(x, y)
}

#[cfg(feature = "wgpu")]
fn display_center(frame: &DisplayZoneFrame) -> Option<[u8; 4]> {
    let DisplayZoneFrame::Canvas(frame) = frame else {
        return None;
    };
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let pixel = frame.surface().get_pixel(frame.width / 2, frame.height / 2);
    Some([pixel.r, pixel.g, pixel.b, pixel.a])
}

#[cfg(feature = "wgpu")]
/// Mixes red and blue the way a frame partway through a red-to-blue
/// transition does.
fn mid_red_to_blue(r: u8, b: u8) -> bool {
    r > 24 && b > 24
}

/// Counts of what one observation window received.
#[cfg(feature = "wgpu")]
#[derive(Default, Debug)]
struct PreviewCadence {
    render_frames: u32,
    scene_previews: u32,
    scene_previews_mid_transition: u32,
    zone_previews: u32,
    face_frames: u32,
    face_frames_mid_transition: u32,
    failures: Vec<String>,
}

/// Studio zone previews, the UI scene preview, canvas captures, and a
/// blended display face of a GPU multi-zone scene hold their cadence while
/// the face and the zones compose at three sizes on the shared compositor
/// every frame, and the scene preview and the face backdrop are lit and
/// show a multi-zone to multi-zone transition as it runs (Spec 86 §8
/// criterion 9).
///
/// Real GPU timing decides whether a preview readback finishes inside its
/// own frame, so this test cannot force one to land late; the render-zone
/// test `late_scene_preview_readbacks_still_land_while_zones_resize_the_compositor`
/// does that with a GPU that runs a frame behind.
#[cfg(feature = "wgpu")]
#[tokio::test]
async fn gpu_multi_zone_previews_hold_their_cadence_through_a_transition_beside_a_blended_face() {
    const SCENE_PREVIEW_SIZE: (u32, u32) = (160, 100);
    const ZONE_PREVIEW_SIZE: (u32, u32) = (32, 20);
    const PREVIEW_FPS: u32 = 30;
    const WINDOW: Duration = Duration::from_millis(1500);
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    let mut frame_rx = state.event_bus.frame_receiver();
    let (solid_id, rainbow_id) = {
        let registry = state.effect_registry.read().await;
        (
            builtin_effect_id(&registry, "solid_color"),
            builtin_effect_id(&registry, "rainbow"),
        )
    };
    let display_id = DeviceId::new();
    let (red_scene, red_face) =
        blended_face_scene("Red Zones", solid_id, rainbow_id, [255, 0, 0], display_id);
    let (mut blue_scene, blue_face) =
        blended_face_scene("Blue Zones", solid_id, rainbow_id, [0, 0, 255], display_id);
    blue_scene.transition.duration_ms = 6_000;
    let blue_zones = blue_scene.zones[..2]
        .iter()
        .map(|zone| zone.id)
        .collect::<Vec<_>>();
    // The display output worker publishes a route for each live face; the
    // render thread prunes the routes of faces whose scene is not live. The
    // screen is placed by each scene's solid left zone.
    state
        .event_bus
        .upsert_display_zone_output_route(red_face, left_half_face_route(display_id));
    route_screen(&state, display_id);
    install_render_scenes(
        &state,
        vec![red_scene.clone(), blue_scene.clone()],
        red_scene.id,
    )
    .await;

    let mut preview_rx = state.preview_runtime.canvas_receiver();
    preview_rx.update_demand(PreviewStreamDemand {
        fps: PREVIEW_FPS,
        format: PreviewPixelFormat::Rgb,
        width: SCENE_PREVIEW_SIZE.0,
        height: SCENE_PREVIEW_SIZE.1,
    });
    let mut zone_previews_rx = sized_zone_preview_receiver(&state, ZONE_PREVIEW_SIZE);
    let mut red_face_rx = state.event_bus.zone_canvas_sender(red_face).subscribe();
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    // The settled red scene: a lit, transport-sized scene preview and a face
    // that shows the red zone through its half-transparent green.
    let preview = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            {
                let frame = preview_rx.borrow_and_update();
                if (frame.width, frame.height) == SCENE_PREVIEW_SIZE
                    && rgba_at(&frame, SCENE_PREVIEW_SIZE.0 / 4, SCENE_PREVIEW_SIZE.1 / 2)
                        == Rgba::new(255, 0, 0, 255)
                {
                    break frame.clone();
                }
            }
            preview_rx
                .changed()
                .await
                .expect("scene preview stream should stay open");
        }
    })
    .await
    .expect("the scaled scene preview should show the red zone");
    assert_ne!(
        rgba_at(
            &preview,
            SCENE_PREVIEW_SIZE.0 * 3 / 4,
            SCENE_PREVIEW_SIZE.1 / 2
        ),
        Rgba::new(0, 0, 0, 255),
        "the rainbow zone should light the right half of the scene preview"
    );
    let red_face_center = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if let Some(center) = display_center(&red_face_rx.borrow_and_update())
                && center[0] > 24
                && center[1] > 24
            {
                break center;
            }
            red_face_rx
                .changed()
                .await
                .expect("face stream should stay open");
        }
    })
    .await
    .expect("the blended face should show the red zone behind its green");
    assert_eq!(
        red_face_center[2], 0,
        "the face backdrop should be the red zone, not the blue one: {red_face_center:?}"
    );

    // The red face's stream closes once its scene leaves; the blue face's
    // stream opens when its scene goes live.
    drop(red_face_rx);
    activate_render_scene(&state, &blue_scene).await;
    let mut blue_face_rx = state.event_bus.zone_canvas_sender(blue_face).subscribe();
    tokio::time::timeout(WAIT_DEADLINE, blue_face_rx.changed())
        .await
        .expect("the blue face should go live")
        .expect("face stream should stay open");
    state
        .event_bus
        .upsert_display_zone_output_route(blue_face, left_half_face_route(display_id));
    route_screen(&state, display_id);
    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if display_center(&blue_face_rx.borrow_and_update())
                .is_some_and(|center| center[0] > 24 && center[1] < 250)
            {
                break;
            }
            blue_face_rx
                .changed()
                .await
                .expect("face stream should stay open");
        }
    })
    .await
    .expect("the blue face should finalize over the transitioning backdrop");
    let blue_extents = blue_zones
        .iter()
        .map(|zone_id| (*zone_id, ZONE_PREVIEW_SIZE))
        .collect::<Vec<_>>();
    wait_for_zone_previews_after(&mut zone_previews_rx, 0, &blue_extents).await;

    let start_frame = frame_rx.borrow_and_update().frame_number;
    let started = std::time::Instant::now();
    let mut cadence = PreviewCadence::default();
    let window = tokio::time::sleep(WINDOW);
    tokio::pin!(window);
    loop {
        tokio::select! {
            () = &mut window => break,
            changed = preview_rx.changed() => {
                changed.expect("scene preview stream should stay open");
                let frame = preview_rx.borrow_and_update().clone();
                cadence.scene_previews += 1;
                if (frame.width, frame.height) != SCENE_PREVIEW_SIZE {
                    cadence.failures.push(format!(
                        "scene preview {} arrived at {}x{}",
                        frame.frame_number, frame.width, frame.height
                    ));
                    continue;
                }
                let left = rgba_at(&frame, SCENE_PREVIEW_SIZE.0 / 4, SCENE_PREVIEW_SIZE.1 / 2);
                if left == Rgba::new(0, 0, 0, 255) {
                    cadence.failures.push(format!("scene preview {} went black", frame.frame_number));
                }
                if mid_red_to_blue(left.r, left.b) {
                    cadence.scene_previews_mid_transition += 1;
                }
            }
            changed = zone_previews_rx.changed() => {
                changed.expect("zone preview stream should stay open");
                let previews = Arc::clone(&zone_previews_rx.borrow_and_update());
                cadence.zone_previews += 1;
                for preview in previews.iter().filter(|preview| blue_zones.contains(&preview.zone_id)) {
                    if (preview.frame.width, preview.frame.height) != ZONE_PREVIEW_SIZE {
                        cadence.failures.push(format!(
                            "zone {} previewed at {}x{}",
                            preview.zone_id, preview.frame.width, preview.frame.height
                        ));
                    }
                }
            }
            changed = blue_face_rx.changed() => {
                changed.expect("face stream should stay open");
                let center = display_center(&blue_face_rx.borrow_and_update());
                cadence.face_frames += 1;
                match center {
                    Some(center) if center[0] <= 24 && center[2] <= 24 => cadence.failures.push(
                        format!("the face lost its backdrop: center {center:?}"),
                    ),
                    Some(center) if mid_red_to_blue(center[0], center[2]) => {
                        cadence.face_frames_mid_transition += 1;
                    }
                    Some(_) => {}
                    None => cadence.failures.push("the face published an empty frame".to_owned()),
                }
            }
        }
    }
    let elapsed = started.elapsed();
    cadence.render_frames = frame_rx
        .borrow_and_update()
        .frame_number
        .saturating_sub(start_frame);

    let capture = capture_canvas(
        &state.preview_runtime,
        CanvasCaptureRequest {
            frames: 6,
            interval: Duration::from_millis(50),
            width: 0,
            height: 0,
            format: CanvasImageFormat::Png,
        },
    )
    .await
    .expect("canvas capture should succeed while the scene runs");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert!(
        cadence.failures.is_empty(),
        "previews went wrong during the transition: {:#?}",
        cadence
    );
    let window_ms = u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX);
    // What each lane's throttle can deliver from the frames that actually
    // rendered, so a loaded machine that slows the render loop lowers the
    // ask instead of failing the test. The previews publish once per 1/30 s
    // slot that a rendered frame lands in. The face publishes once 1/30 s
    // has passed since its last frame, which a loop at or under its 60 fps
    // ceiling allows at least every second rendered frame; between 30 and
    // 60 fps that is fewer chances than the previews get.
    let window_demand = window_ms * PREVIEW_FPS / 1000;
    let slot_demand = window_demand.min(cadence.render_frames);
    let face_demand = window_demand.min(cadence.render_frames / 2);
    // Three quarters of that absorbs the window's edges and render jitter
    // that lands two frames in one slot, and still fails a lane that loses
    // every other frame, as the readback cancellations of Spec 86 §11.2 did;
    // a bound of one half accepted a lane at half rate.
    for (lane, delivered, demanded) in [
        ("scene preview", cadence.scene_previews, slot_demand),
        ("zone preview", cadence.zone_previews, slot_demand),
        ("blended face", cadence.face_frames, face_demand),
    ] {
        assert!(
            delivered * 4 >= demanded * 3,
            "the {lane} delivered {delivered} frames where its cadence asks for {demanded} \
             over {} rendered frames: {cadence:#?}",
            cadence.render_frames
        );
    }
    assert!(
        cadence.scene_previews_mid_transition > 0,
        "no scene preview showed the red-to-blue transition: {cadence:#?}"
    );
    assert!(
        cadence.face_frames_mid_transition > 0,
        "no face frame showed the transition behind it: {cadence:#?}"
    );
    assert_eq!(
        capture.len(),
        6,
        "a canvas capture burst should not stop early"
    );
    for frame in &capture {
        assert!(
            frame.fresh,
            "capture frame {} was stale",
            frame.frame_number
        );
        assert_eq!((frame.source_width, frame.source_height), (320, 200));
    }
    assert!(
        capture
            .windows(2)
            .all(|pair| pair[1].frame_number > pair[0].frame_number),
        "capture frames should advance: {:?}",
        capture
            .iter()
            .map(|frame| frame.frame_number)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn late_zone_canvas_subscribers_see_last_display_face_frame() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut frame_rx = state.event_bus.frame_receiver();

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let display_id = DeviceId::new();
    let zone_id = screen_zone_id(display_id);

    let mut scene = make_scene("Display Face Scene");
    scene.zones = vec![display_zone(
        display_id,
        solid_id,
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
        )]),
        test_layout(Vec::new()),
    )];
    scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(&state, vec![scene.clone()], scene.id).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let zone_canvas_sender = state.event_bus.zone_canvas_sender(zone_id);
    let mut rt = RenderThread::spawn(state.clone());
    let mut published_zone_rx = zone_canvas_sender.subscribe();
    let _ = wait_for_next_frame(&mut frame_rx, 0).await;
    tokio::time::timeout(WAIT_DEADLINE, published_zone_rx.changed())
        .await
        .expect("display face canvas should publish within timeout")
        .expect("display face canvas stream should stay open");
    let zone_rx = zone_canvas_sender.subscribe();
    let frame = zone_rx.borrow().clone();
    assert_canvas_zone_frame(&frame, 320, 200, [0, 0, 255, 255]);
    let (_, published_targets) = state.event_bus.display_zone_targets_snapshot();
    let published_target = published_targets
        .get(&zone_id)
        .expect("display zone target metadata should publish with the face frame");
    assert_eq!(published_target.device_id, display_id);
    // The fixture zone carries the seed target, which defaults to the
    // blended composition; the published metadata must mirror it.
    assert_eq!(
        published_target.blend_mode,
        hypercolor_types::layer::BlendMode::Alpha
    );
    assert_eq!(published_target.opacity, 1.0);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[cfg(feature = "wgpu")]
#[tokio::test]
async fn blended_display_faces_publish_authoritative_scene_canvas_on_gpu() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let display_id = DeviceId::new();
    let zone_id = screen_zone_id(display_id);

    let mut face_zone = display_zone(
        display_id,
        solid_id,
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
        )]),
        test_layout(Vec::new()),
    );
    face_zone
        .display_target
        .as_mut()
        .expect("display zone should carry a display target")
        .blend_mode = hypercolor_types::layer::BlendMode::Difference;

    let mut scene = make_scene("GPU Display Face Scene");
    scene.zones = vec![
        custom_zone(
            "Primary",
            solid_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
            )]),
            test_layout(Vec::new()),
        ),
        face_zone,
    ];
    scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(&state, vec![scene.clone()], scene.id).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut scene_canvas_rx = state.event_bus.scene_canvas_receiver();
    let zone_canvas_sender = state.event_bus.zone_canvas_sender(zone_id);
    let mut zone_canvas_rx = zone_canvas_sender.subscribe();
    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, scene_canvas_rx.changed())
        .await
        .expect("authoritative scene canvas should publish within timeout")
        .expect("scene canvas stream should stay open");
    tokio::time::timeout(WAIT_DEADLINE, zone_canvas_rx.changed())
        .await
        .expect("display face canvas should publish within timeout")
        .expect("display face canvas stream should stay open");

    let scene_frame = scene_canvas_rx.borrow().clone();
    let face_frame = zone_canvas_rx.borrow().clone();

    assert_eq!(scene_frame.width, 320);
    assert_eq!(scene_frame.height, 200);
    assert_eq!(
        scene_frame.surface().get_pixel(160, 100),
        Rgba::new(255, 0, 0, 255)
    );
    assert_canvas_zone_frame(&face_frame, 320, 200, [0, 0, 255, 255]);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn render_thread_prunes_stale_zone_canvas_streams_when_face_zones_change() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut frame_rx = state.event_bus.frame_receiver();

    let solid_id = {
        let registry = state.effect_registry.read().await;
        builtin_effect_id(&registry, "solid_color")
    };
    let (first_display, second_display) = (DeviceId::new(), DeviceId::new());
    let first_zone_id = screen_zone_id(first_display);
    let second_zone_id = screen_zone_id(second_display);

    let mut first_scene = make_scene("Face Scene A");
    first_scene.zones = vec![display_zone(
        first_display,
        solid_id,
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
        )]),
        test_layout(Vec::new()),
    )];
    first_scene.unassigned_behavior = UnassignedBehavior::Off;

    let mut second_scene = make_scene("Face Scene B");
    second_scene.zones = vec![display_zone(
        second_display,
        solid_id,
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
        )]),
        test_layout(Vec::new()),
    )];
    second_scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(
        &state,
        vec![first_scene.clone(), second_scene.clone()],
        first_scene.id,
    )
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let first_frame = wait_for_next_frame(&mut frame_rx, 0).await;
    assert!(first_frame.frame_number > 0);
    // Zone canvas streams and display targets register as the render loop
    // publishes them, on channels separate from the lighting frame above, so
    // wait for convergence instead of racing the first iteration.
    wait_until("first zone canvas stream", || {
        state.event_bus.zone_canvas_stream_count() == 1
    })
    .await;
    wait_until("first display zone target", || {
        let (_, targets) = state.event_bus.display_zone_targets_snapshot();
        state.event_bus.display_zone_target_count() == 1 && targets.contains_key(&first_zone_id)
    })
    .await;

    activate_render_scene(&state, &second_scene).await;

    let second_frame = wait_for_next_frame(&mut frame_rx, first_frame.frame_number).await;
    assert!(second_frame.frame_number > first_frame.frame_number);
    wait_until("stale zone stream pruned", || {
        let (_, targets) = state.event_bus.display_zone_targets_snapshot();
        state.event_bus.zone_canvas_stream_count() == 1
            && state.event_bus.display_zone_target_count() == 1
            && !targets.contains_key(&first_zone_id)
            && targets.contains_key(&second_zone_id)
    })
    .await;

    wait_until("stale zone canvas cleared", || {
        let stale_rx = state.event_bus.zone_canvas_receiver(first_zone_id);
        let stale_frame = stale_rx.borrow().clone();
        stale_frame.width() == 0 && stale_frame.height() == 0
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn audio_capture_enabled_when_any_active_zone_is_reactive() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    // A parked loop also withdraws capture demand. Holding a consumer keeps
    // the loop rendering, so the transitions are the effect-driven ones.
    let _frame_consumer = state.event_bus.frame_receiver();
    let transitions = Arc::new(StdMutex::new(Vec::new()));

    let mut audio = AudioData::silence();
    audio.rms_level = 0.7;
    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(
                DemandGatedMockAudioSource::new(audio, Arc::clone(&transitions)),
            )))
            .expect("demand-gated audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let (audio_pulse_id, solid_id) = {
        let registry = state.effect_registry.read().await;
        (
            builtin_effect_id(&registry, "audio_pulse"),
            builtin_effect_id(&registry, "solid_color"),
        )
    };

    let mut audio_scene = make_scene("Audio Scene");
    audio_scene.zones = vec![primary_zone(
        audio_pulse_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_audio", "mock:audio", 0.5, 0.5)]),
    )];
    audio_scene.unassigned_behavior = UnassignedBehavior::Off;

    let mut solid_scene = make_scene("Solid Scene");
    solid_scene.zones = vec![primary_zone(
        solid_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_audio", "mock:audio", 0.5, 0.5)]),
    )];
    solid_scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(
        &state,
        vec![audio_scene.clone(), solid_scene.clone()],
        audio_scene.id,
    )
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    wait_for_audio_capture_transition(&transitions, true).await;

    activate_render_scene(&state, &solid_scene).await;

    wait_for_audio_capture_transition(&transitions, false).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let transitions = transitions
        .lock()
        .expect("transition log should lock")
        .clone();
    assert_capture_toggled_once(&transitions);
}

#[tokio::test]
async fn render_thread_gates_screen_capture_to_screen_reactive_scene_groups() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    configure_screen_acceleration(&mut state);
    // A parked loop also withdraws capture demand. Holding a consumer keeps
    // the loop rendering, so the transitions are the effect-driven ones.
    let _frame_consumer = state.event_bus.frame_receiver();
    let transitions = Arc::new(StdMutex::new(Vec::new()));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(
                ExactScreenSource::new(split_screen_pixels([255, 0, 0], [0, 255, 0]))
                    .with_transitions(Arc::clone(&transitions)),
            )))
            .expect("demand-gated exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let (screen_cast_id, solid_id) = {
        let registry = state.effect_registry.read().await;
        (
            builtin_effect_id(&registry, "screen_cast"),
            builtin_effect_id(&registry, "solid_color"),
        )
    };

    let mut screen_scene = make_scene("Screen Scene");
    screen_scene.zones = vec![primary_zone(
        screen_cast_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_screen", "mock:screen", 0.5, 0.5)]),
    )];
    screen_scene.unassigned_behavior = UnassignedBehavior::Off;

    let mut solid_scene = make_scene("Solid Scene");
    solid_scene.zones = vec![primary_zone(
        solid_id,
        HashMap::new(),
        test_layout(vec![point_zone("zone_screen", "mock:screen", 0.5, 0.5)]),
    )];
    solid_scene.unassigned_behavior = UnassignedBehavior::Off;

    install_render_scenes(
        &state,
        vec![screen_scene.clone(), solid_scene.clone()],
        screen_scene.id,
    )
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    wait_for_screen_capture_transition(&transitions, true).await;

    activate_render_scene(&state, &solid_scene).await;

    wait_for_screen_capture_transition(&transitions, false).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let transitions = transitions
        .lock()
        .expect("transition log should lock")
        .clone();
    assert_capture_toggled_once(&transitions);
}

#[tokio::test]
async fn screen_source_added_during_live_demand_is_activated_once() {
    let mut state = make_render_state(
        active_builtin_effect("screen_cast", HashMap::new()),
        SpatialEngine::new(test_layout(vec![point_zone(
            "zone_screen",
            "mock:screen",
            0.5,
            0.5,
        )])),
        BackendManager::new(),
    );
    configure_screen_acceleration(&mut state);
    // A parked loop also withdraws capture demand. Holding a consumer keeps
    // the loop rendering, so the transitions are the effect-driven ones.
    let _frame_consumer = state.event_bus.frame_receiver();
    let transitions = Arc::new(StdMutex::new(Vec::new()));

    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.start();
    }
    let mut render_thread = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if state.input_manager.screen_capture_demand().is_active() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial empty-graph demand should reconcile");

    // Publish one running source. A separate start_all would invalidate
    // capture demand again after the pump could already have applied it.
    let mut source = ExactScreenSource::new(split_screen_pixels([255, 0, 0], [0, 255, 0]))
        .with_transitions(Arc::clone(&transitions));
    source.start().expect("new screen source should start");
    state
        .input_manager
        .add_source(ManagedSourceRole::screen(Box::new(source)))
        .expect("demand-gated exact screen source should register");

    wait_for_screen_capture_transition(&transitions, true).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        transitions
            .lock()
            .expect("transition log should lock")
            .iter()
            .filter(|active| **active)
            .count(),
        1,
        "stable graph generations must not reapply live demand"
    );

    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.stop();
    }
    render_thread.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn pipeline_publishes_frame_data_via_watch() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();

    // Start render loop.
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    // Wait for frame data to arrive.
    let result = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;
    assert!(result.is_ok(), "expected frame data within 1 second");

    // Stop.
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn pipeline_keeps_latest_frame_hot_for_late_subscribers() {
    let layout = test_layout(vec![point_zone("zone_main", "mock:main", 0.5, 0.5)]);
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;

    let frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let frame_data = frame_rx.borrow().clone();
    assert!(
        frame_data.timestamp_ms > 0 || frame_data.frame_number > 0,
        "late subscribers should see the current frame immediately"
    );
    let zone = frame_data
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_main")
        .expect("late subscriber should see sampled zones");
    assert_eq!(zone.colors.first().copied(), Some([255, 0, 0]));
}

#[tokio::test]
async fn pipeline_publishes_canvas_data_via_watch() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut canvas_rx = state.event_bus.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    let result = tokio::time::timeout(Duration::from_secs(1), canvas_rx.changed()).await;
    assert!(result.is_ok(), "expected canvas data within 1 second");
    let canvas = canvas_rx.borrow().clone();
    assert_eq!(canvas.width, 320);
    assert_eq!(canvas.height, 200);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn pipeline_publishes_canvas_data_via_preview_runtime() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut canvas_rx = state.preview_runtime.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    let result = tokio::time::timeout(Duration::from_secs(1), canvas_rx.changed()).await;
    assert!(
        result.is_ok(),
        "expected preview runtime canvas data within 1 second"
    );
    let canvas = canvas_rx.borrow().clone();
    assert_eq!(canvas.width, 320);
    assert_eq!(canvas.height, 200);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn effect_engine_removal_does_not_break_single_zone_fast_path() {
    // Set up a mock device.
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Test Strip".into(),
        led_count: 10,
        topology: LedTopology::Strip {
            count: 10,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(backend));
    backend_manager.map_device("mock:strip", "mock", device_id);

    // Set up spatial layout with one zone.
    let layout = test_layout(vec![strip_zone("zone_0", "mock:strip", 10)]);
    let spatial_engine = SpatialEngine::new(layout);

    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        spatial_engine,
        backend_manager,
    );

    // Start.
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    // Subscribe to frame data before spawning.
    let mut frame_rx = state.event_bus.frame_receiver();

    let mut rt = RenderThread::spawn(state.clone());

    // Wait for at least one frame to be published.
    let _ = tokio::time::timeout(Duration::from_secs(2), frame_rx.changed()).await;

    // Let a few more frames run.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Stop.
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    // Verify the watch channel received frame data (zones may be present
    // depending on spatial sampling, but the frame should exist).
    let frame_data = frame_rx.borrow().clone();
    // The frame_number is zero-indexed and read before frame_complete increments,
    // so even frame_number==0 means one frame was rendered.
    assert!(
        frame_data.timestamp_ms > 0 || frame_data.frame_number > 0,
        "expected frames to have been rendered"
    );
}

#[tokio::test]
async fn primary_zone_canvas_published_to_canvas_channel() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut canvas_rx = state.event_bus.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, canvas_rx.changed())
        .await
        .expect("expected active-effect canvas in time")
        .expect("canvas sender should remain connected");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let canvas = canvas_rx.borrow().clone();
    assert_eq!(canvas.width, 320);
    assert_eq!(canvas.height, 200);
    assert!(
        canvas.surface().generation() > 0,
        "active effect canvas should come from the render surface pool"
    );
}

#[tokio::test]
async fn pipeline_keeps_slot_backed_canvas_when_recent_frames_are_retained() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut canvas_rx = state.event_bus.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let mut retained_frames = VecDeque::new();

    for _ in 0..6 {
        tokio::time::timeout(WAIT_DEADLINE, canvas_rx.changed())
            .await
            .expect("expected retained-frame canvas in time")
            .expect("canvas sender should remain connected");

        let canvas = canvas_rx.borrow().clone();
        assert!(
            canvas.surface().generation() > 0,
            "active effect canvas should stay slot-backed even when recent frames are retained"
        );
        retained_frames.push_back(canvas);
        if retained_frames.len() > 4 {
            let _ = retained_frames.pop_front();
        }
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn pipeline_keeps_slot_backed_canvas_with_multiple_receivers() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    let mut primary_canvas_rx = state.event_bus.canvas_receiver();
    let mut secondary_canvas_rx = state.event_bus.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let mut primary_retained_frames = VecDeque::new();
    let mut secondary_retained_frames = VecDeque::new();

    for _ in 0..8 {
        tokio::time::timeout(WAIT_DEADLINE, primary_canvas_rx.changed())
            .await
            .expect("expected primary receiver canvas in time")
            .expect("primary canvas sender should remain connected");
        tokio::time::timeout(WAIT_DEADLINE, secondary_canvas_rx.changed())
            .await
            .expect("expected secondary receiver canvas in time")
            .expect("secondary canvas sender should remain connected");

        let primary_canvas = primary_canvas_rx.borrow().clone();
        let secondary_canvas = secondary_canvas_rx.borrow().clone();
        assert!(
            primary_canvas.surface().generation() > 0,
            "primary receiver should keep receiving slot-backed canvases"
        );
        assert!(
            secondary_canvas.surface().generation() > 0,
            "secondary receiver should keep receiving slot-backed canvases"
        );

        primary_retained_frames.push_back(primary_canvas);
        secondary_retained_frames.push_back(secondary_canvas);
        if primary_retained_frames.len() > 3 {
            let _ = primary_retained_frames.pop_front();
        }
        if secondary_retained_frames.len() > 3 {
            let _ = secondary_retained_frames.pop_front();
        }
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "this integration test exercises the full reconnect flow through render, write failure detection, and lifecycle recovery"
)]
async fn pipeline_async_write_failures_enter_reconnect_flow() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Failing Strip".into(),
        led_count: 8,
        topology: LedTopology::Strip {
            count: 8,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let mut backend = MockDeviceBackend::new().with_device(&mock_config);
    let info = backend
        .device_infos()
        .first()
        .cloned()
        .expect("mock backend should expose one device");
    let layout_device_id = DeviceLifecycleManager::layout_device_id(&info);

    backend.connect(&device_id).await.expect("connect");
    backend.fail_write = true;

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(backend));
    backend_manager.map_device(&layout_device_id, "mock", device_id);
    let backend_manager = Arc::new(Mutex::new(backend_manager));

    let device_registry = DeviceRegistry::new();
    let registered_id = device_registry.add(info.clone()).await;
    assert_eq!(registered_id, device_id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::with_reconnect_policy(
        ReconnectPolicy {
            initial_delay: Duration::from_secs(5),
            ..ReconnectPolicy::default()
        },
    )));
    {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("connected state should be valid");
        lifecycle
            .on_frame_success(device_id)
            .expect("frame success should move device to active");
    }

    let layout = test_layout(vec![strip_zone("zone_0", &layout_device_id, 8)]);
    let spatial_engine = SpatialService::new(SpatialEngine::new(layout.clone()));
    let event_bus = Arc::new(HypercolorBus::new());
    let discovery_runtime = test_discovery_runtime(
        device_registry.clone(),
        Arc::clone(&backend_manager),
        Arc::clone(&lifecycle_manager),
        Arc::clone(&event_bus),
        spatial_engine.clone(),
    );

    let effect_seed = active_builtin_effect("solid_color", solid_color_controls(255, 0, 0));
    let mut scene_manager = SceneManager::with_default();
    let metadata = effect_seed
        .metadata
        .clone()
        .expect("builtin effect should expose metadata");
    scene_manager.sync_primary_zone_layout(&layout);
    scene_manager
        .upsert_primary_zone(
            &metadata,
            effect_seed.controls.clone(),
            effect_seed.preset_id,
            layout.clone(),
        )
        .expect("failing-device test should seed a primary zone");
    let scene_manager = SceneService::with_temporary_store(scene_manager, Arc::clone(&event_bus))
        .expect("temporary scene store should open");
    let scene_plan = scene_manager.plan_reader();

    let (_, power_state) = watch::channel(OutputPowerState::default());
    let state = RenderThreadState {
        effect_registry: Arc::new(RwLock::new(builtin_effect_registry())),
        asset_library: test_asset_library(),
        spatial_engine,
        backend_manager,
        device_registry: DeviceRegistry::new(),
        performance: Arc::new(RwLock::new(PerformanceTracker::default())),
        discovery_runtime: Some(discovery_runtime.clone()),
        event_bus: Arc::clone(&event_bus),
        preview_runtime: Arc::new(PreviewRuntime::new(Arc::clone(&event_bus))),
        zone_layout_previews: Arc::new(
            hypercolor_daemon::zone_layout_preview::ZoneLayoutPreviewStore::default(),
        ),
        render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
        scene_manager,
        scene_plan,
        input_manager: InputManager::new(),
        interaction_routing:
            hypercolor_daemon::interaction_routing::InteractionRoutingControl::default(),
        power_state,
        scene_transactions: SceneTransactionQueue::default(),
        screen_capture_configured: false,
        canvas_dims: CanvasDims::new(320, 200),
        render_acceleration_mode: RenderAccelerationMode::Cpu,
        #[cfg(feature = "wgpu")]
        render_gpu_device: None,
        configured_max_fps_tier: FpsTier::Full.into(),
        face_fps_cap: 30,
    };

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    wait_for_device_state(
        &lifecycle_manager,
        device_id,
        DeviceState::Reconnecting,
        Duration::from_millis(750),
    )
    .await;

    let registry_state = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let tracked = device_registry
                .get(&device_id)
                .await
                .expect("device should remain in registry");
            if tracked.state == DeviceState::Reconnecting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        registry_state.is_ok(),
        "expected registry state to sync to reconnecting"
    );

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let reconnect_tasks = {
        let mut tasks = discovery_runtime
            .reconnect_tasks
            .lock()
            .expect("reconnect task map lock poisoned");
        tasks.drain().map(|(_, handle)| handle).collect::<Vec<_>>()
    };
    for handle in reconnect_tasks {
        handle.abort();
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "this acceptance test wires queue delivery identity through the contended lifecycle handoff"
)]
async fn newer_success_fences_deferred_async_failure_recovery() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Fenced Recovery Strip".into(),
        led_count: 8,
        topology: LedTopology::Strip {
            count: 8,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };
    let info = MockDeviceBackend::new()
        .with_device(&mock_config)
        .device_infos()
        .first()
        .cloned()
        .expect("mock backend should expose one device");
    let layout_device_id = DeviceLifecycleManager::layout_device_id(&info);
    let backend = Arc::new(FencedRecoveryBackend::new(info.clone()));

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(backend.clone());
    backend_manager.map_device(&layout_device_id, "fenced", device_id);

    let device_registry = DeviceRegistry::new();
    assert_eq!(device_registry.add(info.clone()).await, device_id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::with_reconnect_policy(
        ReconnectPolicy {
            initial_delay: Duration::from_secs(5),
            ..ReconnectPolicy::default()
        },
    )));
    {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("connected state should be valid");
        lifecycle
            .on_frame_success(device_id)
            .expect("frame success should move device to active");
    }

    let layout = test_layout(vec![strip_zone("zone_0", &layout_device_id, 8)]);
    let mut state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(layout),
        backend_manager,
    );
    let backend_manager = Arc::clone(&state.backend_manager);
    let event_bus = Arc::clone(&state.event_bus);
    let discovery_runtime = test_discovery_runtime(
        device_registry.clone(),
        Arc::clone(&backend_manager),
        Arc::clone(&lifecycle_manager),
        Arc::clone(&event_bus),
        state.spatial_engine.clone(),
    );
    state.discovery_runtime = Some(discovery_runtime.clone());

    let lifecycle_guard = lifecycle_manager.lock().await;
    let mut event_rx = event_bus.subscribe_all();
    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.start();
    }
    let mut render_thread = RenderThread::spawn(state.clone());

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if backend_manager
                .lock()
                .await
                .device_output_statistics()
                .first()
                .is_some_and(|stats| stats.transport_failed == 1)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("delivery N should fail while lifecycle ownership is contended");

    loop {
        match event_rx.try_recv() {
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                panic!("render event channel closed")
            }
        }
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match event_rx.recv().await {
                Ok(event) if matches!(event.event, HypercolorEvent::FrameRendered { .. }) => break,
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("render event channel closed")
                }
            }
        }
    })
    .await
    .expect("a later frame should defer failure N behind the lifecycle lock");

    backend.allow_success.notify_one();
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if backend_manager
                .lock()
                .await
                .device_output_statistics()
                .first()
                .is_some_and(|stats| {
                    stats.last_transport_completed_sequence > stats.last_transport_failed_sequence
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("delivery N+1 should succeed before lifecycle ownership is released");

    drop(lifecycle_guard);
    let lifecycle = lifecycle_manager.lock().await;
    assert_eq!(lifecycle.state(device_id), Some(DeviceState::Active));
    drop(lifecycle);

    assert_eq!(backend.disconnects.load(Ordering::Relaxed), 0);
    assert_eq!(backend_manager.lock().await.mapped_device_count(), 1);
    assert!(
        discovery_runtime
            .reconnect_tasks
            .lock()
            .expect("reconnect task map lock poisoned")
            .is_empty()
    );

    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.stop();
    }
    render_thread.shutdown().await.expect("shutdown");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "this regression test wires the real render thread, output queue, and lifecycle handoff"
)]
async fn pipeline_keeps_rendering_while_async_write_failure_disconnects() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Slow Disconnect Strip".into(),
        led_count: 8,
        topology: LedTopology::Strip {
            count: 8,
            direction: StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let mock_backend = MockDeviceBackend::new().with_device(&mock_config);
    let info = mock_backend
        .device_infos()
        .first()
        .cloned()
        .expect("mock backend should expose one device");
    let layout_device_id = DeviceLifecycleManager::layout_device_id(&info);
    let disconnect_started = Arc::new(Notify::new());

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(SlowDisconnectFailBackend::new(
        info.clone(),
        Arc::clone(&disconnect_started),
        Duration::from_millis(650),
    )));
    backend_manager.map_device(&layout_device_id, "mock", device_id);

    let device_registry = DeviceRegistry::new();
    let registered_id = device_registry.add(info.clone()).await;
    assert_eq!(registered_id, device_id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::with_reconnect_policy(
        ReconnectPolicy {
            initial_delay: Duration::from_secs(5),
            ..ReconnectPolicy::default()
        },
    )));
    {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("connected state should be valid");
        lifecycle
            .on_frame_success(device_id)
            .expect("frame success should move device to active");
    }

    let layout = test_layout(vec![strip_zone("zone_0", &layout_device_id, 8)]);
    let mut state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(255, 0, 0)),
        SpatialEngine::new(layout),
        backend_manager,
    );
    let backend_manager = Arc::clone(&state.backend_manager);
    let event_bus = Arc::clone(&state.event_bus);
    let discovery_runtime = test_discovery_runtime(
        device_registry.clone(),
        Arc::clone(&backend_manager),
        Arc::clone(&lifecycle_manager),
        Arc::clone(&event_bus),
        state.spatial_engine.clone(),
    );
    state.discovery_runtime = Some(discovery_runtime.clone());

    let mut event_rx = event_bus.subscribe_all();
    // The disconnect unmaps the only device, which would leave nothing
    // consuming frames and park the loop. A frame subscriber keeps output
    // demand alive, so the frames below prove the loop is not blocked on
    // the disconnect I/O rather than that it parked.
    let _frame_consumer = event_bus.frame_receiver();
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(Duration::from_secs(1), disconnect_started.notified())
        .await
        .expect("async failure should start slow disconnect");

    tokio::time::timeout(Duration::from_millis(100), async {
        loop {
            if backend_manager.lock().await.mapped_device_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("disconnect should unmap before backend I/O finishes");

    loop {
        match event_rx.try_recv() {
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                panic!("render event channel closed")
            }
        }
    }

    let frame_after_disconnect_started = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            match event_rx.recv().await {
                Ok(event) if matches!(event.event, HypercolorEvent::FrameRendered { .. }) => break,
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("render event channel closed")
                }
            }
        }
    })
    .await;
    assert!(
        frame_after_disconnect_started.is_ok(),
        "render thread should keep publishing frames while lifecycle disconnect I/O is in flight"
    );

    wait_for_device_state(
        &lifecycle_manager,
        device_id,
        DeviceState::Reconnecting,
        Duration::from_millis(250),
    )
    .await;

    tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            if backend_manager.lock().await.mapped_device_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("slow disconnect should eventually unmap the failed device");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let reconnect_tasks = {
        let mut tasks = discovery_runtime
            .reconnect_tasks
            .lock()
            .expect("reconnect task map lock poisoned");
        tasks.drain().map(|(_, handle)| handle).collect::<Vec<_>>()
    };
    for handle in reconnect_tasks {
        handle.abort();
    }
}

struct TransientFailurePipeline {
    state: RenderThreadState,
    render_thread: RenderThread,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    discovery_runtime: DiscoveryRuntime,
    device_id: DeviceId,
    deliveries: Arc<AtomicUsize>,
    failures_left: Arc<AtomicUsize>,
    deliveries_at_disconnect: Arc<StdMutex<Option<usize>>>,
}

impl TransientFailurePipeline {
    /// Render a solid color to one active device whose first `failures`
    /// deliveries fail transiently.
    async fn spawn(failures: usize) -> Self {
        let device_id = DeviceId::new();
        let mock_config = MockDeviceConfig {
            name: "Transient Strip".into(),
            led_count: 8,
            topology: LedTopology::Strip {
                count: 8,
                direction: StripDirection::LeftToRight,
            },
            id: Some(device_id),
        };
        let info = MockDeviceBackend::new()
            .with_device(&mock_config)
            .device_infos()
            .first()
            .cloned()
            .expect("mock backend should expose one device");
        let layout_device_id = DeviceLifecycleManager::layout_device_id(&info);

        let deliveries = Arc::new(AtomicUsize::new(0));
        let failures_left = Arc::new(AtomicUsize::new(failures));
        let deliveries_at_disconnect = Arc::new(StdMutex::new(None));
        let mut backend_manager = BackendManager::new();
        backend_manager.register_backend(Arc::new(TransientWriteFailureBackend {
            device_id,
            failures_left: Arc::clone(&failures_left),
            deliveries: Arc::clone(&deliveries),
            deliveries_at_disconnect: Arc::clone(&deliveries_at_disconnect),
        }));
        backend_manager.map_device(&layout_device_id, "mock", device_id);
        let backend_manager = Arc::new(Mutex::new(backend_manager));

        let device_registry = DeviceRegistry::new();
        assert_eq!(device_registry.add(info.clone()).await, device_id);

        let lifecycle_manager = Arc::new(Mutex::new(
            DeviceLifecycleManager::with_reconnect_policy(ReconnectPolicy {
                initial_delay: Duration::from_secs(5),
                ..ReconnectPolicy::default()
            }),
        ));
        {
            let mut lifecycle = lifecycle_manager.lock().await;
            let _ = lifecycle.on_discovered(device_id, &info, None);
            lifecycle
                .on_connected(device_id)
                .expect("connected state should be valid");
            lifecycle
                .on_frame_success(device_id)
                .expect("frame success should move device to active");
        }

        let layout = test_layout(vec![strip_zone("zone_0", &layout_device_id, 8)]);
        let spatial_engine = SpatialService::new(SpatialEngine::new(layout.clone()));
        let event_bus = Arc::new(HypercolorBus::new());
        let discovery_runtime = test_discovery_runtime(
            device_registry,
            Arc::clone(&backend_manager),
            Arc::clone(&lifecycle_manager),
            Arc::clone(&event_bus),
            spatial_engine.clone(),
        );

        let effect_seed = active_builtin_effect("solid_color", solid_color_controls(0, 255, 0));
        let metadata = effect_seed
            .metadata
            .clone()
            .expect("builtin effect should expose metadata");
        let mut scene_manager = SceneManager::with_default();
        scene_manager.sync_primary_zone_layout(&layout);
        scene_manager
            .upsert_primary_zone(
                &metadata,
                effect_seed.controls.clone(),
                effect_seed.preset_id,
                layout,
            )
            .expect("transient-failure test should seed a primary zone");
        let scene_manager =
            SceneService::with_temporary_store(scene_manager, Arc::clone(&event_bus))
                .expect("temporary scene store should open");
        let scene_plan = scene_manager.plan_reader();

        let (_, power_state) = watch::channel(OutputPowerState::default());
        let state = RenderThreadState {
            effect_registry: Arc::new(RwLock::new(builtin_effect_registry())),
            asset_library: test_asset_library(),
            spatial_engine,
            backend_manager,
            device_registry: DeviceRegistry::new(),
            performance: Arc::new(RwLock::new(PerformanceTracker::default())),
            discovery_runtime: Some(discovery_runtime.clone()),
            event_bus: Arc::clone(&event_bus),
            preview_runtime: Arc::new(PreviewRuntime::new(Arc::clone(&event_bus))),
            zone_layout_previews: Arc::new(
                hypercolor_daemon::zone_layout_preview::ZoneLayoutPreviewStore::default(),
            ),
            render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
            scene_manager,
            scene_plan,
            input_manager: InputManager::new(),
            interaction_routing:
                hypercolor_daemon::interaction_routing::InteractionRoutingControl::default(),
            power_state,
            scene_transactions: SceneTransactionQueue::default(),
            screen_capture_configured: false,
            canvas_dims: CanvasDims::new(320, 200),
            render_acceleration_mode: RenderAccelerationMode::Cpu,
            #[cfg(feature = "wgpu")]
            render_gpu_device: None,
            configured_max_fps_tier: FpsTier::Full.into(),
            face_fps_cap: 30,
        };
        state.render_loop.write().await.start();
        let render_thread = RenderThread::spawn(state.clone());

        Self {
            state,
            render_thread,
            lifecycle_manager,
            discovery_runtime,
            device_id,
            deliveries,
            failures_left,
            deliveries_at_disconnect,
        }
    }

    async fn wait_for_deliveries(&self, count: usize, timeout: Duration) {
        let reached = tokio::time::timeout(timeout, async {
            while self.deliveries.load(Ordering::SeqCst) < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            reached.is_ok(),
            "expected {count} deliveries within {timeout:?}, saw {}",
            self.deliveries.load(Ordering::SeqCst)
        );
    }

    async fn state(&self) -> Option<DeviceState> {
        self.lifecycle_manager.lock().await.state(self.device_id)
    }

    async fn shutdown(mut self) {
        self.state.render_loop.write().await.stop();
        self.render_thread.shutdown().await.expect("shutdown");
        let reconnect_tasks = self
            .discovery_runtime
            .reconnect_tasks
            .lock()
            .expect("reconnect task map lock poisoned")
            .drain()
            .map(|(_, handle)| handle)
            .collect::<Vec<_>>();
        for handle in reconnect_tasks {
            handle.abort();
        }
    }
}

#[tokio::test]
async fn pipeline_rides_out_a_single_transient_write_failure() {
    let pipeline = TransientFailurePipeline::spawn(1).await;

    // The failed frame is retried on the next tick and lands, so the lane
    // recovers without the lifecycle tearing the session down.
    pipeline
        .wait_for_deliveries(2, Duration::from_millis(750))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(pipeline.failures_left.load(Ordering::SeqCst), 0);
    assert_eq!(pipeline.state().await, Some(DeviceState::Active));
    assert!(
        pipeline
            .state
            .backend_manager
            .lock()
            .await
            .async_write_failures()
            .is_empty(),
        "the later success should clear the transient failure"
    );

    pipeline.shutdown().await;
}

#[tokio::test]
async fn pipeline_reconnects_after_a_streak_of_transient_write_failures() {
    let pipeline = TransientFailurePipeline::spawn(usize::MAX).await;

    wait_for_device_state(
        &pipeline.lifecycle_manager,
        pipeline.device_id,
        DeviceState::Reconnecting,
        Duration::from_millis(750),
    )
    .await;
    // Once a failure is acknowledged the queue stops resending the frame,
    // so reconnecting on the first failure would disconnect after one or two
    // deliveries. Waiting for the streak takes at least three.
    let disconnect_probe = tokio::time::timeout(Duration::from_millis(750), async {
        loop {
            let seen = *pipeline
                .deliveries_at_disconnect
                .lock()
                .expect("disconnect probe lock should not be poisoned");
            if let Some(seen) = seen {
                break seen;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the lifecycle should disconnect the failing session");
    assert!(
        disconnect_probe >= 3,
        "the lifecycle should wait for a streak of transient failures before reconnecting, \
         disconnected after {disconnect_probe} deliveries"
    );

    pipeline.shutdown().await;
}

#[tokio::test]
async fn pipeline_with_no_effect_produces_black_canvas() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();

    // Start render loop.
    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    // Wait for at least one frame.
    let _ = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;

    // Stop.
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    // With no active zones and no zones, the idle pipeline stays black.
    let frame_data = frame_rx.borrow().clone();
    assert!(frame_data.zones.is_empty());
}

#[cfg(not(all(target_os = "macos", feature = "wgpu")))]
#[tokio::test]
async fn lone_screen_socket_streams_while_device_output_stays_parked() {
    use axum::extract::ws::Message;
    use hypercolor_daemon::{api::local::TrustedLocalApi, app_state::AppState};
    use hypercolor_leptos_ext::ws::{PreviewFrame, PreviewFrameChannel};

    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );
    // Only the requested branch receives pixels. A bus receiver, second
    // subscription or output device would independently wake the renderer.
    let pixels = [23, 87, 147, 255].repeat(160 * 100);
    state
        .input_manager
        .add_source(ManagedSourceRole::screen(Box::new(ExactScreenSource::new(
            pixels.clone(),
        ))))
        .expect("screen source should register");
    state.input_manager.start_all().expect("start input");
    state.render_loop.write().await.start();
    let mut rt = RenderThread::spawn(state.clone());
    wait_until("initial park", || {
        state
            .performance
            .try_read()
            .is_ok_and(|tracker| tracker.output_demand_telemetry().parked_since.is_some())
    })
    .await;
    let parked_frame = state.render_loop.read().await.frame_number();

    let mut app = AppState::new();
    app.event_bus = Arc::clone(&state.event_bus);
    app.preview_runtime = Arc::clone(&state.preview_runtime);
    app.input_publication_demands = rt.input_publication_demands();
    let api = TrustedLocalApi::new(Arc::new(app));
    let mut socket = api.open_websocket("/api/v1/ws").expect("open socket");
    socket
        .send(Message::Text(
            serde_json::json!({
                "type": "subscribe",
                "topics": [{"topic": "screen_canvas", "config": {
                    "width": 160, "height": 100, "fps": 60, "format": "rgba"
                }}]
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("subscribe to the screen");

    tokio::time::timeout(WAIT_DEADLINE, async {
        let mut previous = None;
        loop {
            let Message::Binary(bytes) = socket.recv().await.expect("socket stays open") else {
                continue;
            };
            let frame = PreviewFrame::decode_bytes(&bytes).expect("decode preview");
            assert_eq!(frame.channel, PreviewFrameChannel::ScreenCanvas);
            assert_eq!((frame.width, frame.height), (160, 100));
            assert_eq!(frame.payload.as_ref(), pixels.as_slice());
            if let Some((first, timestamp)) = previous {
                assert!(frame.frame_number > first);
                assert!(frame.timestamp_ms > timestamp);
                break;
            }
            previous = Some((frame.frame_number, frame.timestamp_ms));
        }
    })
    .await
    .expect("screen socket alone should deliver advancing frames");
    let demand = state.performance.read().await.output_demand_telemetry();
    assert!(demand.parked_since.is_some());
    assert_eq!(demand.consumers.demand_holds, 0);
    assert_eq!(demand.consumers.stream_receivers, 0);
    assert_eq!(state.render_loop.read().await.frame_number(), parked_frame);
    let preview = state
        .preview_runtime
        .snapshot()
        .preview(PreviewKind::ScreenCanvas);
    assert!(preview.frames_published >= 2);
    assert!(preview.latest_frame_number >= 2);
    assert!(preview.latest_timestamp_ms > 0);

    socket.shutdown().await;
    wait_until("capture release after disconnect", || {
        rt.input_publication_demands()
            .requested_hz(SourceKind::Screen)
            == 0
            && state.preview_runtime.screen_canvas_receiver_count() == 0
    })
    .await;
    assert_eq!(state.event_bus.output_demand().hold_count(), 0);
    state.render_loop.write().await.stop();
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn pipeline_uses_screen_input_canvas_when_available() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(ExactScreenSource::new(
                split_screen_pixels([255, 0, 0], [0, 255, 0]),
            ))))
            .expect("exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::Diagnostic,
        SourceKind::Screen,
    );
    let frame_data = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let left_zone = frame_data
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .expect("left zone should be sampled");
    let right_zone = frame_data
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .expect("right zone should be sampled");

    assert_eq!(left_zone.colors.first().copied(), Some([255, 0, 0]));
    assert_eq!(right_zone.colors.first().copied(), Some([0, 255, 0]));
}

#[tokio::test]
async fn pipeline_reuses_screen_preview_surface_for_canvas_and_screen_watch() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);

    let source_pixels = split_screen_pixels([255, 0, 0], [0, 255, 0]);

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(ExactScreenSource::new(
                source_pixels.clone(),
            ))))
            .expect("exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();
    let mut canvas_rx = state.event_bus.canvas_receiver();
    let mut screen_canvas_rx = state.event_bus.screen_canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let frame_data = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    let published_canvas = wait_for_canvas_where(&mut canvas_rx, |frame| {
        frame.rgba_bytes() == source_pixels.as_slice()
    })
    .await;
    let published_screen = wait_for_canvas_where(&mut screen_canvas_rx, |frame| {
        frame.rgba_bytes() == source_pixels.as_slice()
    })
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let left_zone = frame_data
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .expect("left zone should be sampled");
    let right_zone = frame_data
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .expect("right zone should be sampled");
    assert_eq!(left_zone.colors.first().copied(), Some([255, 0, 0]));
    assert_eq!(right_zone.colors.first().copied(), Some([0, 255, 0]));

    // The exact surface passes through the compositor unchanged and the
    // canvas and screen watches share one published surface.
    assert_eq!(published_canvas.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(published_screen.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(
        published_canvas.rgba_bytes().as_ptr(),
        published_screen.rgba_bytes().as_ptr()
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "End-to-end screen preview retention coverage needs full pipeline setup"
)]
#[tokio::test]
async fn pipeline_retains_screen_preview_surface_when_input_stalls() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);

    let source_pixels = split_screen_pixels([255, 0, 0], [0, 255, 0]);
    let source_stalled = Arc::new(AtomicBool::new(false));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(
                ExactScreenSource::stallable(source_pixels.clone(), Arc::clone(&source_stalled)),
            )))
            .expect("stallable exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();
    let mut canvas_rx = state.event_bus.canvas_receiver();
    let mut screen_canvas_rx = state.event_bus.screen_canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    let initial_canvas = wait_for_canvas_where(&mut canvas_rx, |frame| {
        frame.rgba_bytes() == source_pixels.as_slice()
    })
    .await;
    let initial_screen = wait_for_canvas_where(&mut screen_canvas_rx, |frame| {
        frame.rgba_bytes() == source_pixels.as_slice()
    })
    .await;

    source_stalled.store(true, Ordering::Release);
    let retained_frame = wait_for_next_frame(&mut frame_rx, initial_frame.frame_number).await;
    // The exact fixture publishes a fresh native frame every tick until the
    // stall lands, and each one legitimately republishes the previews. The
    // retention contract is about the window after the stall, so mark the
    // watches seen once the first retained frame has been composed.
    let _ = canvas_rx.borrow_and_update();
    let _ = screen_canvas_rx.borrow_and_update();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let canvas_changed = canvas_rx
        .has_changed()
        .expect("canvas watch should remain connected");
    let screen_canvas_changed = screen_canvas_rx
        .has_changed()
        .expect("screen canvas watch should remain connected");
    let retained_canvas = canvas_rx.borrow().clone();
    let retained_screen = screen_canvas_rx.borrow().clone();
    let preview_snapshot = state.preview_runtime.snapshot();

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let initial_left = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial left sample should exist");
    let initial_right = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial right sample should exist");
    let retained_left = retained_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("retained left sample should exist");
    let retained_right = retained_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("retained right sample should exist");

    assert_eq!(initial_left, [255, 0, 0]);
    assert_eq!(initial_right, [0, 255, 0]);
    assert_eq!(retained_left, [255, 0, 0]);
    assert_eq!(retained_right, [0, 255, 0]);
    // The CPU compositor reuses the retained publication without
    // republishing it; GPU retention keeps advancing the watches with the
    // same colors, which the GPU retained-screen test pins separately.
    if state.render_acceleration_mode == RenderAccelerationMode::Cpu {
        assert!(
            !canvas_changed,
            "expected retained preview surfaces to stop republishing metadata-only canvas updates"
        );
        assert!(
            !screen_canvas_changed,
            "expected retained preview surfaces to stop republishing metadata-only screen preview updates"
        );
    }
    assert_eq!(initial_canvas.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(retained_canvas.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(initial_screen.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(retained_screen.rgba_bytes(), source_pixels.as_slice());
    assert_eq!(
        retained_canvas.rgba_bytes().as_ptr(),
        retained_screen.rgba_bytes().as_ptr()
    );
    assert!(
        preview_snapshot
            .preview(PreviewKind::Canvas)
            .latest_frame_number
            > initial_canvas.frame_number
    );
    assert!(
        preview_snapshot
            .preview(PreviewKind::ScreenCanvas)
            .latest_frame_number
            > initial_screen.frame_number
    );
}

#[cfg(feature = "wgpu")]
#[tokio::test]
async fn pipeline_gpu_retained_screen_preview_advances_frame_watch_when_input_stalls() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let source_pixels = split_screen_pixels([255, 0, 0], [0, 255, 0]);
    let source_stalled = Arc::new(AtomicBool::new(false));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(
                ExactScreenSource::stallable(source_pixels.clone(), Arc::clone(&source_stalled)),
            )))
            .expect("stallable exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    source_stalled.store(true, Ordering::Release);
    let retained_frame = wait_for_next_frame_with_watchdog(
        &mut frame_rx,
        initial_frame.frame_number,
        |latest_frame| {
        let loop_frame_number = state
            .render_loop
            .try_read()
            .map_or(u64::MAX, |render_loop| render_loop.frame_number());
            format!(
            "expected the next GPU retained frame in time: render_loop.frame_number={} latest_watch_frame_number={} latest_watch_zone_count={}",
            loop_frame_number,
            latest_frame.frame_number,
            latest_frame.zones.len()
        )
        },
    )
    .await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    let (deadline_tx, mut deadline_rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT_DEADLINE);
        let _ = deadline_tx.send(());
    });
    tokio::select! {
        shutdown = rt.shutdown() => shutdown.expect("shutdown"),
        _ = &mut deadline_rx => panic!("render thread should stop in time"),
    }

    let initial_left = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial left sample should exist");
    let initial_right = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial right sample should exist");
    let retained_left = retained_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("retained left sample should exist");
    let retained_right = retained_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("retained right sample should exist");

    assert!(retained_frame.frame_number > initial_frame.frame_number);
    assert_eq!(initial_left, [255, 0, 0]);
    assert_eq!(initial_right, [0, 255, 0]);
    assert_eq!(retained_left, [255, 0, 0]);
    assert_eq!(retained_right, [0, 255, 0]);
}

#[cfg(feature = "wgpu")]
#[allow(
    clippy::too_many_lines,
    reason = "fresh GPU deferred-sampling coverage needs full render-thread setup"
)]
#[tokio::test]
async fn pipeline_gpu_fresh_screen_preview_does_not_publish_stale_colors_while_sampling_defers() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let source_pixels = split_screen_pixels([255, 0, 0], [0, 255, 0]);

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(ExactScreenSource::new(
                source_pixels.clone(),
            ))))
            .expect("exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    let loop_frame_number = wait_for_render_loop_frame_number(&state, 2).await;
    let current_frame = frame_rx.borrow().clone();

    if current_frame.frame_number == initial_frame.frame_number {
        assert!(
            !frame_rx
                .has_changed()
                .expect("frame sender should remain connected"),
            "expected fresh deferred GPU sampling to keep frame watch quiet while render_loop.frame_number advanced to {loop_frame_number}"
        );
    }

    let current_left = current_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("current left sample should exist");
    let current_right = current_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("current right sample should exist");
    assert_eq!(
        current_left,
        [255, 0, 0],
        "expected deferred GPU sampling to avoid publishing a stale left-zone color while render_loop.frame_number advanced to {loop_frame_number}"
    );
    assert_eq!(
        current_right,
        [0, 255, 0],
        "expected deferred GPU sampling to avoid publishing a stale right-zone color while render_loop.frame_number advanced to {loop_frame_number}"
    );

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    let (deadline_tx, mut deadline_rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT_DEADLINE);
        let _ = deadline_tx.send(());
    });
    tokio::select! {
        shutdown = rt.shutdown() => shutdown.expect("shutdown"),
        _ = &mut deadline_rx => panic!("render thread should stop in time"),
    }
}

#[cfg(feature = "wgpu")]
#[expect(
    clippy::too_many_lines,
    reason = "fresh GPU latest-wins coverage needs full render-thread setup"
)]
#[tokio::test]
async fn pipeline_gpu_fresh_screen_preview_publishes_latest_colors_after_deferred_sampling() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let initial_screen = split_screen_pixels([255, 0, 0], [0, 255, 0]);
    let intermediate_screen = split_screen_pixels([0, 0, 255], [255, 255, 0]);
    let latest_screen = split_screen_pixels([0, 255, 255], [255, 0, 255]);
    let advance_sequence = Arc::new(AtomicBool::new(false));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(
                ExactScreenSource::sequenced(
                    vec![initial_screen, intermediate_screen, latest_screen],
                    Arc::clone(&advance_sequence),
                ),
            )))
            .expect("sequenced exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    advance_sequence.store(true, Ordering::Release);
    wait_for_render_loop_frame_number(&state, 3).await;
    let expected_left = [0, 255, 255];
    let expected_right = [255, 0, 255];

    let latest_frame = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow().clone();
            let left = frame
                .zones
                .iter()
                .find(|zone| zone.zone_id == "zone_left")
                .and_then(|zone| zone.colors.first().copied());
            let right = frame
                .zones
                .iter()
                .find(|zone| zone.zone_id == "zone_right")
                .and_then(|zone| zone.colors.first().copied());
            if frame.frame_number > initial_frame.frame_number
                && left == Some(expected_left)
                && right == Some(expected_right)
            {
                break frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        let loop_frame_number = state
            .render_loop
            .try_read()
            .map_or(0, |render_loop| render_loop.frame_number());
        let performance_debug = state
            .performance
            .try_read()
            .map(|metrics| format!("{metrics:?}"))
            .unwrap_or_else(|_| "unavailable".to_owned());
        let last_frame = frame_rx.borrow().clone();
        panic!(
            "expected deferred GPU sampling to publish the newest screen colors in time: render_loop.frame_number={} last_watch_frame_number={} last_watch_zone_count={} performance={}",
            loop_frame_number,
            last_frame.frame_number,
            last_frame.zones.len(),
            performance_debug,
        );
    });

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    let (deadline_tx, mut deadline_rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT_DEADLINE);
        let _ = deadline_tx.send(());
    });
    tokio::select! {
        shutdown = rt.shutdown() => shutdown.expect("shutdown"),
        _ = &mut deadline_rx => panic!("render thread should stop in time"),
    }

    let initial_left = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial left sample should exist");
    let initial_right = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial right sample should exist");
    let latest_left = latest_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("latest left sample should exist");
    let latest_right = latest_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("latest right sample should exist");

    assert_eq!(initial_left, [255, 0, 0]);
    assert_eq!(initial_right, [0, 255, 0]);
    assert_eq!(latest_left, [0, 255, 255]);
    assert_eq!(latest_right, [255, 0, 255]);
}

#[cfg(feature = "wgpu")]
#[expect(
    clippy::too_many_lines,
    reason = "sustained fresh-frame GPU latest-wins coverage needs full render-thread setup"
)]
#[tokio::test]
async fn pipeline_gpu_fresh_screen_preview_keeps_latest_wins_under_sustained_updates() {
    let layout = test_layout(vec![
        point_zone("zone_left", "mock:left", 0.25, 0.5),
        point_zone("zone_right", "mock:right", 0.75, 0.5),
    ]);

    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(layout),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;

    let screens = vec![
        split_screen_pixels([255, 0, 0], [0, 255, 0]),
        split_screen_pixels([0, 0, 255], [255, 255, 0]),
        split_screen_pixels([0, 255, 255], [255, 0, 255]),
        split_screen_pixels([255, 128, 0], [0, 128, 255]),
        split_screen_pixels([32, 224, 96], [224, 32, 160]),
        split_screen_pixels([255, 255, 255], [16, 32, 48]),
    ];
    let advance_sequence = Arc::new(AtomicBool::new(false));

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(
                ExactScreenSource::sequenced(screens, Arc::clone(&advance_sequence)),
            )))
            .expect("sequenced exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame_has_zone_colors(frame, [255, 0, 0], [0, 255, 0])
    })
    .await;
    advance_sequence.store(true, Ordering::Release);
    wait_for_render_loop_frame_number(&state, 6).await;
    let expected_left = [255, 255, 255];
    let expected_right = [16, 32, 48];

    let latest_frame = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow().clone();
            let left = frame
                .zones
                .iter()
                .find(|zone| zone.zone_id == "zone_left")
                .and_then(|zone| zone.colors.first().copied());
            let right = frame
                .zones
                .iter()
                .find(|zone| zone.zone_id == "zone_right")
                .and_then(|zone| zone.colors.first().copied());
            if frame.frame_number > initial_frame.frame_number
                && left == Some(expected_left)
                && right == Some(expected_right)
            {
                break frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        let loop_frame_number = state
            .render_loop
            .try_read()
            .map_or(0, |render_loop| render_loop.frame_number());
        let last_frame = frame_rx.borrow().clone();
        panic!(
            "expected sustained deferred GPU sampling to publish the newest screen colors in time: render_loop.frame_number={} last_watch_frame_number={} last_watch_zone_count={}",
            loop_frame_number,
            last_frame.frame_number,
            last_frame.zones.len(),
        );
    });

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    let (deadline_tx, mut deadline_rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT_DEADLINE);
        let _ = deadline_tx.send(());
    });
    tokio::select! {
        shutdown = rt.shutdown() => shutdown.expect("shutdown"),
        _ = &mut deadline_rx => panic!("render thread should stop in time"),
    }

    let initial_left = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial left sample should exist");
    let initial_right = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial right sample should exist");
    let latest_left = latest_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_left")
        .and_then(|zone| zone.colors.first().copied())
        .expect("latest left sample should exist");
    let latest_right = latest_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_right")
        .and_then(|zone| zone.colors.first().copied())
        .expect("latest right sample should exist");

    assert_eq!(initial_left, [255, 0, 0]);
    assert_eq!(initial_right, [0, 255, 0]);
    assert_eq!(latest_left, expected_left);
    assert_eq!(latest_right, expected_right);
}

#[tokio::test]
async fn pipeline_applies_queued_layout_changes_on_the_next_frame() {
    let mut state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(vec![point_zone(
            "zone_sample",
            "mock:sample",
            0.25,
            0.5,
        )])),
        BackendManager::new(),
    );
    state.screen_capture_configured = true;
    configure_screen_acceleration(&mut state);

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::screen(Box::new(ExactScreenSource::new(
                split_screen_pixels([255, 0, 0], [0, 255, 0]),
            ))))
            .expect("exact screen source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::Diagnostic,
        SourceKind::Screen,
    );

    let initial_frame = wait_for_frame_where(&mut frame_rx, |frame| {
        frame
            .zones
            .iter()
            .find(|zone| zone.zone_id == "zone_sample")
            .and_then(|zone| zone.colors.first().copied())
            == Some([255, 0, 0])
    })
    .await;
    let initial_color = initial_frame
        .zones
        .iter()
        .find(|zone| zone.zone_id == "zone_sample")
        .and_then(|zone| zone.colors.first().copied())
        .expect("initial sampled color should exist");
    assert_eq!(initial_color, [255, 0, 0]);

    publish_layout(
        &state,
        test_layout(vec![point_zone("zone_sample", "mock:sample", 0.75, 0.5)]),
    )
    .await;

    let updated_color = tokio::time::timeout(WAIT_DEADLINE, async {
        loop {
            frame_rx
                .changed()
                .await
                .expect("frame sender should remain connected");
            let frame = frame_rx.borrow().clone();
            let color = frame
                .zones
                .iter()
                .find(|zone| zone.zone_id == "zone_sample")
                .and_then(|zone| zone.colors.first().copied())
                .expect("updated sampled color should exist");
            if color != initial_color {
                break color;
            }
        }
    })
    .await
    .expect("expected queued layout update in time");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert_eq!(updated_color, [0, 255, 0]);
}

#[tokio::test]
async fn pipeline_retires_layout_updates_while_the_render_loop_is_paused() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(32, 64, 255)),
        SpatialEngine::new(test_layout(vec![point_zone(
            "zone_sample",
            "mock:sample",
            0.25,
            0.5,
        )])),
        BackendManager::new(),
    );

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }
    let mut frame_rx = state.event_bus.frame_receiver();
    let mut rt = RenderThread::spawn(state.clone());

    wait_for_frame_where(&mut frame_rx, |frame| {
        frame.zones.iter().any(|zone| zone.zone_id == "zone_sample")
    })
    .await;

    // A paused loop draws no frames, but its transaction queue still has to be
    // retired. The caller holds the layout update lock while waiting, so a
    // queue serviced only on rendered frames wedges the daemon.
    {
        let mut rl = state.render_loop.write().await;
        rl.pause();
    }
    // Leave the rendered effect slot live while the authoritative scene
    // becomes effectless, matching the two-phase layout activation boundary.
    let zone_id = state
        .scene_manager
        .snapshot()
        .await
        .resolved_zones()
        .first()
        .expect("the active effect should own a zone")
        .id;
    let mut mutation = state.scene_manager.begin_mutation().await;
    mutation
        .clear_zone_effect(zone_id, None, EffectStopReason::Stopped)
        .expect("the active effect should clear");
    commit_render_mutation(&state, mutation).await;
    let updated_layout = test_layout(vec![point_zone("zone_sample", "mock:sample", 0.75, 0.5)]);
    tokio::time::timeout(
        Duration::from_secs(5),
        publish_layout(&state, updated_layout.clone()),
    )
    .await
    .expect("a paused render loop must still retire layout transactions");

    let active_layout = state.spatial_engine.layout();
    assert_eq!(active_layout.id, updated_layout.id);
    assert_eq!(active_layout.zones[0].position.x, 0.75);

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn idle_pipeline_throttles_even_with_watch_receivers() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();
    let _canvas_rx = state.event_bus.canvas_receiver();
    let _spectrum_rx = state.event_bus.spectrum_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let first_frame = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;
    assert!(
        first_frame.is_ok(),
        "expected initial black frame before idle throttling"
    );
    let _ = frame_rx.borrow_and_update();

    tokio::time::sleep(Duration::from_millis(300)).await;
    let got_extra_frame = frame_rx
        .has_changed()
        .expect("frame watch should remain connected");
    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert!(
        !got_extra_frame,
        "expected idle pipeline to stop publishing repeated frames"
    );
}

#[tokio::test]
async fn idle_pipeline_skips_spectrum_publication_without_receivers() {
    let mut audio = AudioData::silence();
    audio.rms_level = 0.42;
    audio.beat_detected = true;
    audio.beat_confidence = 0.9;
    for value in &mut audio.spectrum[..40] {
        *value = 0.8;
    }
    for value in &mut audio.spectrum[40..130] {
        *value = 0.4;
    }
    for value in &mut audio.spectrum[130..] {
        *value = 0.2;
    }

    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();
    assert_eq!(state.event_bus.spectrum_receiver_count(), 0);

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(MockAudioSource::new(
                audio,
            ))))
            .expect("mock audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let first_frame = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;
    assert!(
        first_frame.is_ok(),
        "expected initial frame before idle throttling"
    );
    let _ = frame_rx.borrow_and_update();

    tokio::time::sleep(Duration::from_millis(200)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let published_spectrum = state.event_bus.spectrum_lane().borrow().clone();
    assert_eq!(published_spectrum.timestamp_ms, 0);
    assert!(published_spectrum.level.abs() <= f32::EPSILON);
    assert_eq!(published_spectrum.bins.len(), 0);
}

#[tokio::test]
async fn render_thread_reuses_published_spectrum_bins_between_frames() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(24, 32, 48)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut audio = AudioData::silence();
    audio.rms_level = 0.42;
    audio.beat_detected = true;
    audio.beat_confidence = 0.9;
    for value in &mut audio.spectrum[..40] {
        *value = 0.8;
    }
    for value in &mut audio.spectrum[40..130] {
        *value = 0.4;
    }
    for value in &mut audio.spectrum[130..] {
        *value = 0.2;
    }

    {
        let input_manager = &state.input_manager;
        input_manager
            .add_source(ManagedSourceRole::audio(Box::new(MockAudioSource::new(
                audio,
            ))))
            .expect("mock audio source should register");
        input_manager
            .start_all()
            .expect("input manager should start");
    }

    let mut spectrum_rx = state.event_bus.spectrum_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());
    let _input_demand = demand_input(
        &rt,
        InputPublicationConsumer::PassiveStream,
        SourceKind::Audio,
    );

    tokio::time::timeout(Duration::from_secs(1), spectrum_rx.changed())
        .await
        .expect("expected first spectrum frame within 1 second")
        .expect("spectrum watch should remain connected");
    let first_ptr = {
        let first = spectrum_rx.borrow_and_update();
        assert_eq!(first.bins.len(), 200);
        first.bins.as_ptr()
    };

    tokio::time::timeout(Duration::from_secs(1), spectrum_rx.changed())
        .await
        .expect("expected second spectrum frame within 1 second")
        .expect("spectrum watch should remain connected");
    let second_ptr = {
        let second = spectrum_rx.borrow_and_update();
        assert_eq!(second.bins.len(), 200);
        second.bins.as_ptr()
    };

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert_eq!(first_ptr, second_ptr);
}

#[tokio::test]
async fn idle_pipeline_does_not_republish_empty_screen_canvas_frames() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();
    let mut screen_canvas_rx = state.event_bus.screen_canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    let first_frame = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;
    assert!(
        first_frame.is_ok(),
        "expected initial black frame before idle throttling"
    );
    let _ = frame_rx.borrow_and_update();

    tokio::time::sleep(Duration::from_millis(300)).await;
    if screen_canvas_rx
        .has_changed()
        .expect("screen canvas watch should remain connected")
    {
        let _ = screen_canvas_rx.borrow_and_update();
    }

    tokio::time::sleep(Duration::from_millis(300)).await;
    let screen_canvas_changed = screen_canvas_rx
        .has_changed()
        .expect("screen canvas watch should remain connected");

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    assert!(
        !screen_canvas_changed,
        "expected idle pipeline to stop republishing identical empty screen preview frames"
    );
}

#[tokio::test]
async fn idle_pipeline_skips_canvas_publication_without_receivers() {
    let state = make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(64, 32, 255)),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut frame_rx = state.event_bus.frame_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    let first_frame = tokio::time::timeout(Duration::from_secs(1), frame_rx.changed()).await;
    assert!(
        first_frame.is_ok(),
        "expected initial frame before idle throttling"
    );
    let _ = frame_rx.borrow_and_update();

    tokio::time::sleep(Duration::from_millis(200)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let published_canvas = state.event_bus.canvas_lane().borrow().clone();
    let preview_snapshot = state.preview_runtime.snapshot();
    assert_eq!(published_canvas.width, 0);
    assert_eq!(published_canvas.height, 0);
    let canvas_preview = preview_snapshot.preview(PreviewKind::Canvas);
    assert_eq!(canvas_preview.frames_published, 0);
    assert!(canvas_preview.latest_frame_number > 0);
}

#[tokio::test]
async fn pipeline_throttles_canvas_preview_publication_to_tracked_receiver_fps() {
    let state = make_render_state(
        active_builtin_effect("rainbow", HashMap::new()),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    let mut preview_rx = state.preview_runtime.canvas_receiver();
    preview_rx.update_demand(PreviewStreamDemand {
        fps: 5,
        format: PreviewPixelFormat::Jpeg,
        width: 640,
        height: 360,
    });

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(Duration::from_secs(1), preview_rx.changed())
        .await
        .expect("expected initial preview publication within 1 second")
        .expect("preview sender should remain connected");
    let _ = preview_rx.borrow_and_update();

    tokio::time::sleep(Duration::from_millis(450)).await;

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let preview_snapshot = state.preview_runtime.snapshot();
    assert!(
        preview_snapshot
            .preview(PreviewKind::Canvas)
            .frames_published
            <= 3,
        "expected low-fps preview demand to gate source publication, got {} canvas publications",
        preview_snapshot
            .preview(PreviewKind::Canvas)
            .frames_published
    );
    assert!(
        preview_snapshot
            .preview(PreviewKind::Canvas)
            .latest_frame_number
            > preview_snapshot
                .preview(PreviewKind::Canvas)
                .frames_published as u32,
        "expected preview telemetry to keep advancing even when source publication is throttled"
    );
}

#[test]
fn preview_runtime_receivers_share_event_bus_canvas_channel() {
    let state = make_render_state(
        idle_effect(),
        SpatialEngine::new(test_layout(Vec::new())),
        BackendManager::new(),
    );

    assert_eq!(state.event_bus.canvas_receiver_count(), 0);
    assert_eq!(state.preview_runtime.canvas_receiver_count(), 0);
    assert_eq!(state.preview_runtime.tracked_canvas_receiver_count(), 0);

    let _direct_rx = state.event_bus.canvas_receiver();
    assert_eq!(state.event_bus.canvas_receiver_count(), 1);
    assert_eq!(state.preview_runtime.canvas_receiver_count(), 0);
    assert_eq!(state.preview_runtime.tracked_canvas_receiver_count(), 0);

    let _preview_rx = state.preview_runtime.canvas_receiver();
    assert_eq!(state.event_bus.canvas_receiver_count(), 2);
    assert_eq!(state.preview_runtime.canvas_receiver_count(), 1);

    let _internal_preview_rx =
        state
            .preview_runtime
            .internal_canvas_receiver(PreviewStreamDemand {
                fps: 30,
                format: PreviewPixelFormat::Rgba,
                width: 0,
                height: 0,
            });
    assert_eq!(state.event_bus.canvas_receiver_count(), 3);
    assert_eq!(state.preview_runtime.canvas_receiver_count(), 1);
    assert_eq!(state.preview_runtime.tracked_canvas_receiver_count(), 2);
}

// On Windows CI runners the render loop intermittently goes silent
// after its first frames: the instrumented wait observed one populated
// publication after the sleep flip and then nothing for the full
// deadline, so the cleared publish never ran at all. RenderLoop::tick
// only yields false when the running flag drops, which means something
// is stopping or pausing the loop itself; that cannot be diagnosed
// from CI logs and does not reproduce on Linux under any contention
// (0 failures in 100+ starved runs). Skipped on Windows until the
// flake sidequest reproduces it on real Windows hardware with
// loop-state diagnostics; every other platform still enforces the pin.
#[cfg_attr(
    windows,
    ignore = "render loop goes silent on Windows CI; see flake sidequest"
)]
#[tokio::test]
async fn release_sleep_clears_published_frame_and_canvas_once() {
    let layout = test_layout(vec![strip_zone("zone_0", "mock:strip", 8)]);
    let effect_seed = active_builtin_effect("solid_color", solid_color_controls(255, 0, 0));
    let mut scene_manager = SceneManager::with_default();
    let metadata = effect_seed
        .metadata
        .clone()
        .expect("builtin effect should expose metadata");
    scene_manager.sync_primary_zone_layout(&layout);
    scene_manager
        .upsert_primary_zone(
            &metadata,
            effect_seed.controls.clone(),
            effect_seed.preset_id,
            layout.clone(),
        )
        .expect("release-sleep test should seed a primary zone");

    let (power_tx, power_state) = watch::channel(OutputPowerState::default());
    let event_bus = Arc::new(HypercolorBus::new());
    let scene_manager = SceneService::with_temporary_store(scene_manager, Arc::clone(&event_bus))
        .expect("temporary scene store should open");
    let scene_plan = scene_manager.plan_reader();
    let state = RenderThreadState {
        effect_registry: Arc::new(RwLock::new(builtin_effect_registry())),
        asset_library: test_asset_library(),
        spatial_engine: SpatialService::new(SpatialEngine::new(layout)),
        backend_manager: Arc::new(Mutex::new(BackendManager::new())),
        device_registry: DeviceRegistry::new(),
        performance: Arc::new(RwLock::new(PerformanceTracker::default())),
        discovery_runtime: None,
        event_bus: Arc::clone(&event_bus),
        preview_runtime: Arc::new(PreviewRuntime::new(event_bus)),
        zone_layout_previews: Arc::new(
            hypercolor_daemon::zone_layout_preview::ZoneLayoutPreviewStore::default(),
        ),
        render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
        scene_manager,
        scene_plan,
        input_manager: InputManager::new(),
        interaction_routing:
            hypercolor_daemon::interaction_routing::InteractionRoutingControl::default(),
        power_state,
        scene_transactions: SceneTransactionQueue::default(),
        screen_capture_configured: false,
        canvas_dims: CanvasDims::new(320, 200),
        render_acceleration_mode: RenderAccelerationMode::Cpu,
        #[cfg(feature = "wgpu")]
        render_gpu_device: None,
        configured_max_fps_tier: FpsTier::Full.into(),
        face_fps_cap: 30,
    };

    let mut frame_rx = state.event_bus.frame_receiver();
    let mut canvas_rx = state.event_bus.canvas_receiver();

    {
        let mut rl = state.render_loop.write().await;
        rl.start();
    }

    let mut rt = RenderThread::spawn(state.clone());

    tokio::time::timeout(WAIT_DEADLINE, frame_rx.changed())
        .await
        .expect("timed out waiting for initial frame")
        .expect("frame sender should remain connected");
    tokio::time::timeout(WAIT_DEADLINE, canvas_rx.changed())
        .await
        .expect("timed out waiting for initial canvas")
        .expect("canvas sender should remain connected");

    assert!(
        !frame_rx.borrow().zones.is_empty(),
        "initial render should publish sampled zone colors"
    );

    power_tx.send_replace(OutputPowerState {
        session_sleeping: true,
        session_brightness: 0.0,
        off_output_behavior: OffOutputBehavior::Release,
        ..OutputPowerState::default()
    });

    // Frames already in flight when the power state flips can land
    // ahead of the cleared publication, so a single `changed()` may
    // resolve on a still-populated frame. Wait for the STATE, not for
    // one notification. On timeout, dump what WAS observed: this test
    // has failed on CI runners in ways that never reproduce locally,
    // and a bare timeout message cannot distinguish "cleared frame
    // never published" from "publications stopped entirely".
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    let mut frame_changes = 0_u32;
    loop {
        let (empty, frame_number, zone_count) = {
            let frame = frame_rx.borrow_and_update();
            (
                frame.zones.is_empty(),
                frame.frame_number,
                frame.zones.len(),
            )
        };
        if empty {
            break;
        }
        let Ok(changed) = tokio::time::timeout_at(deadline, frame_rx.changed()).await else {
            panic!(
                "timed out waiting for cleared frame: observed {frame_changes} \
                 changes since the sleep flip, last frame_number={frame_number} \
                 with {zone_count} zones still populated"
            )
        };
        changed.expect("frame sender should remain connected");
        frame_changes += 1;
    }
    let mut canvas_changes = 0_u32;
    loop {
        let (blank, frame_number, lit_pixels) = {
            let canvas = canvas_rx.borrow_and_update();
            let lit = canvas
                .rgba_bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
                .count();
            (lit == 0, canvas.frame_number, lit)
        };
        if blank {
            break;
        }
        let Ok(changed) = tokio::time::timeout_at(deadline, canvas_rx.changed()).await else {
            panic!(
                "timed out waiting for cleared canvas: observed {canvas_changes} \
                 canvas changes since the sleep flip, last frame_number=\
                 {frame_number} with {lit_pixels} lit pixels"
            )
        };
        changed.expect("canvas sender should remain connected");
        canvas_changes += 1;
    }

    {
        let mut rl = state.render_loop.write().await;
        rl.stop();
    }
    rt.shutdown().await.expect("shutdown");

    let cleared_frame = frame_rx.borrow().clone();
    assert!(
        cleared_frame.zones.is_empty(),
        "release sleep should clear the published zone frame"
    );

    let cleared_canvas = canvas_rx.borrow().clone();
    assert_eq!(cleared_canvas.width, 320);
    assert_eq!(cleared_canvas.height, 200);
    assert!(
        cleared_canvas
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0),
        "release sleep should publish a blank canvas instead of the stale preview"
    );
}

// ── Render Thread Supervision Tests ─────────────────────────────────────────

/// Error and warning logs from every thread, captured once per test binary
/// so assertions can prove a failure was logged.
fn captured_logs() -> Arc<StdMutex<Vec<u8>>> {
    static LOGS: std::sync::OnceLock<Arc<StdMutex<Vec<u8>>>> = std::sync::OnceLock::new();
    Arc::clone(LOGS.get_or_init(|| {
        let logs: Arc<StdMutex<Vec<u8>>> = Arc::default();
        let sink = Arc::clone(&logs);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || CapturedLogWriter(Arc::clone(&sink)))
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("only the supervision tests install a global subscriber");
        logs
    }))
}

struct CapturedLogWriter(Arc<StdMutex<Vec<u8>>>);

impl std::io::Write for CapturedLogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether one captured log line contains every needle.
fn logs_contain_line(logs: &Arc<StdMutex<Vec<u8>>>, needles: &[&str]) -> bool {
    let logs = logs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    String::from_utf8_lossy(&logs)
        .lines()
        .any(|line| needles.iter().all(|needle| line.contains(needle)))
}

fn fast_restart_policy(max_restarts: u32) -> RenderRestartPolicy {
    RenderRestartPolicy {
        max_restarts,
        window: Duration::from_secs(60),
        initial_backoff: Duration::from_millis(20),
        max_backoff: Duration::from_millis(80),
        stable_uptime: Duration::from_secs(60),
    }
}

/// A one-strip scene with no output device. Callers hold a frame receiver
/// so the loop has a consumer and keeps rendering instead of parking.
fn solid_strip_state() -> RenderThreadState {
    make_render_state(
        active_builtin_effect("solid_color", solid_color_controls(0, 255, 0)),
        SpatialEngine::new(test_layout(vec![strip_zone("zone_0", "mock:strip", 8)])),
        BackendManager::new(),
    )
}

async fn wait_for_render_frames(state: &RenderThreadState, minimum_frame_number: u64) {
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    loop {
        let frame_number = state.render_loop.read().await.frame_number();
        if frame_number >= minimum_frame_number {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected render frame {minimum_frame_number}, still at {frame_number}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn wait_for_supervision<F>(
    supervision: &RenderSupervision,
    what: &str,
    predicate: F,
) -> RenderSupervisionSnapshot
where
    F: Fn(&RenderSupervisionSnapshot) -> bool,
{
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    loop {
        let snapshot = supervision.snapshot();
        if predicate(&snapshot) {
            return snapshot;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: phase={:?}, restarts_total={}, last_failure={:?}",
            snapshot.phase,
            snapshot.restarts_total,
            snapshot.last_failure
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn read_failure_record(path: &std::path::Path) -> RenderFailureRecord {
    serde_json::from_slice(&std::fs::read(path).expect("render failure record should exist"))
        .expect("render failure record should parse")
}

#[tokio::test]
async fn injected_render_panic_is_logged_recorded_and_the_pipeline_resumes() {
    hypercolor_daemon::panic_hook::install();
    let logs = captured_logs();
    let state_dir = tempfile::tempdir().expect("state tempdir should be created");
    let record_path = state_dir.path().join(RENDER_FAILURE_FILE);
    let supervision = RenderSupervision::new(fast_restart_policy(3), Some(record_path.clone()));
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 3).await;

    supervision.inject_fault(InjectedRenderFault::Panic(
        "injected panic for the logged and recorded restart",
    ));

    let snapshot = wait_for_supervision(&supervision, "the restarted pipeline", |snapshot| {
        snapshot.restarts_total == 1 && snapshot.phase == RenderThreadPhase::Running
    })
    .await;
    let resumed_from = state.render_loop.read().await.frame_number();
    wait_for_render_frames(&state, resumed_from + 5).await;

    let failure = snapshot
        .last_failure
        .expect("the restart should keep the failure that caused it");
    assert!(snapshot.last_failure_in_this_process);
    assert_eq!(failure.kind, RenderFailureKind::Panic);
    assert_eq!(
        failure.message,
        "injected panic for the logged and recorded restart"
    );
    assert_eq!(failure.action, RenderRecoveryAction::Restart);
    assert_eq!(failure.thread.as_deref(), Some("hypercolor-render"));
    assert!(
        failure
            .location
            .as_deref()
            .is_some_and(|location| location.contains("pipeline_driver.rs")),
        "{failure:?}"
    );
    assert!(
        failure
            .backtrace
            .as_deref()
            .is_some_and(|backtrace| backtrace.contains("pipeline_driver")),
        "the record should carry the backtrace captured at the panic: {failure:?}"
    );
    assert_eq!(
        rt.supervision().failure_record_path(),
        Some(record_path.as_path())
    );
    let persisted = read_failure_record(&record_path);
    assert_eq!(persisted.kind, RenderFailureKind::Panic);
    assert_eq!(persisted.action, RenderRecoveryAction::Restart);
    assert_eq!(persisted.restarts_total, 1);
    assert_eq!(persisted.pid, std::process::id());
    assert!(persisted.backtrace.is_some());
    assert!(logs_contain_line(
        &logs,
        &[
            "render pipeline failed; restarting it with fresh GPU and render state",
            "injected panic for the logged and recorded restart",
        ]
    ));
    assert!(logs_contain_line(
        &logs,
        &[
            "thread panicked",
            "injected panic for the logged and recorded restart"
        ]
    ));

    state.render_loop.write().await.stop();
    rt.shutdown()
        .await
        .expect("a recovered render thread should shut down cleanly");
    assert_eq!(supervision.phase(), RenderThreadPhase::Stopped);
}

#[tokio::test]
async fn repeated_render_panics_exhaust_the_restart_budget_and_request_termination() {
    hypercolor_daemon::panic_hook::install();
    let state_dir = tempfile::tempdir().expect("state tempdir should be created");
    let record_path = state_dir.path().join(RENDER_FAILURE_FILE);
    let supervision = RenderSupervision::new(fast_restart_policy(2), Some(record_path.clone()));
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 1).await;

    for _ in 0..3 {
        supervision.inject_fault(InjectedRenderFault::Panic("injected crash loop panic"));
    }

    let record = tokio::time::timeout(WAIT_DEADLINE, supervision.terminated())
        .await
        .expect("the third panic should exhaust a two-restart budget");
    assert_eq!(record.kind, RenderFailureKind::Panic);
    assert_eq!(record.action, RenderRecoveryAction::TerminateProcess);
    assert_eq!(record.restart_attempt, 3);
    assert_eq!(record.restarts_total, 2);
    assert_eq!(supervision.phase(), RenderThreadPhase::Terminating);
    let persisted = read_failure_record(&record_path);
    assert_eq!(persisted.action, RenderRecoveryAction::TerminateProcess);
    let error = rt
        .shutdown()
        .await
        .expect_err("a render thread that gave up should end with an error");
    assert!(format!("{error:#}").contains("cannot recover"), "{error:#}");
}

#[tokio::test]
async fn lost_compositor_device_terminates_without_an_in_process_restart() {
    let supervision = RenderSupervision::new(fast_restart_policy(5), None);
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 1).await;

    supervision.inject_compositor_device_lost("injected driver reset");

    let record = tokio::time::timeout(WAIT_DEADLINE, supervision.terminated())
        .await
        .expect("a lost compositor device should end the render thread");
    assert_eq!(record.kind, RenderFailureKind::GpuDeviceLost);
    assert_eq!(record.action, RenderRecoveryAction::TerminateProcess);
    assert!(
        record.message.contains("injected driver reset"),
        "{record:?}"
    );
    assert_eq!(record.restarts_total, 0);
    assert!(rt.shutdown().await.is_err());
}

#[cfg(feature = "wgpu")]
#[tokio::test]
async fn injected_uncaptured_wgpu_error_is_logged_and_counted_without_killing_the_render_thread() {
    let logs = captured_logs();
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let mut state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_acceleration_mode = RenderAccelerationMode::Gpu;
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised GPU render thread should spawn");
    wait_for_render_frames(&state, 3).await;
    let before = gpu_error_totals();

    supervision.inject_fault(InjectedRenderFault::GpuValidationError);

    let snapshot = wait_for_supervision(&supervision, "the counted validation error", |snapshot| {
        snapshot.gpu_errors.validation > before.validation
    })
    .await;
    let counted_at = state.render_loop.read().await.frame_number();
    wait_for_render_frames(&state, counted_at + 5).await;

    assert_eq!(snapshot.phase, RenderThreadPhase::Running);
    assert_eq!(supervision.snapshot().restarts_total, 0);
    let last = snapshot
        .gpu_errors
        .last
        .expect("the latest uncaptured error should be kept");
    assert_eq!(last.kind, "validation");
    assert_eq!(last.device, "SparkleFlinger GPU compositor");
    assert!(logs_contain_line(
        &logs,
        &["uncaptured wgpu error", "injected validation error"]
    ));

    state.render_loop.write().await.stop();
    rt.shutdown()
        .await
        .expect("a render thread that only logged a GPU error should shut down cleanly");
}

async fn render_thread_check_now(
    state: &RenderThreadState,
    supervision: &RenderSupervision,
    stall_after: Duration,
) -> hypercolor_types::api::diagnose::DiagnoseCheck {
    let loop_state = state.render_loop.read().await.state();
    // Diagnose reads the park from the performance telemetry, not from the
    // render loop's flag; the two differ briefly around a wake.
    let parked = state
        .performance
        .read()
        .await
        .output_demand_telemetry()
        .parked_since
        .is_some();
    render_thread_check(&supervision.snapshot(), loop_state, parked, stall_after)
}

async fn wait_for_render_thread_check(
    state: &RenderThreadState,
    supervision: &RenderSupervision,
    stall_after: Duration,
    expected: &str,
) -> hypercolor_types::api::diagnose::DiagnoseCheck {
    wait_for_render_thread_check_where(state, supervision, stall_after, |check| {
        check.status == expected
    })
    .await
}

async fn wait_for_render_thread_check_where<F>(
    state: &RenderThreadState,
    supervision: &RenderSupervision,
    stall_after: Duration,
    accept: F,
) -> hypercolor_types::api::diagnose::DiagnoseCheck
where
    F: Fn(&hypercolor_types::api::diagnose::DiagnoseCheck) -> bool,
{
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    loop {
        let check = render_thread_check_now(state, supervision, stall_after).await;
        if accept(&check) {
            return check;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "render_thread check never reached the expected state: {} ({})",
            check.status,
            check.detail
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn render_thread_check_fails_while_frames_stall_and_passes_after_recovery() {
    let stall_after = Duration::from_millis(300);
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 3).await;
    wait_for_render_thread_check(&state, &supervision, stall_after, "pass").await;

    supervision.inject_fault(InjectedRenderFault::Stall(Duration::from_millis(1_500)));

    let stalled = wait_for_render_thread_check(&state, &supervision, stall_after, "fail").await;
    assert!(
        stalled.detail.contains("has not completed a frame"),
        "{}",
        stalled.detail
    );
    wait_for_render_thread_check(&state, &supervision, stall_after, "pass").await;
    assert_eq!(supervision.snapshot().restarts_total, 0);

    state.render_loop.write().await.stop();
    rt.shutdown().await.expect("shutdown after a stall");
}

#[tokio::test]
async fn render_thread_check_fails_while_the_pipeline_restarts_and_passes_after() {
    let stall_after = Duration::from_millis(300);
    let supervision = RenderSupervision::new(
        RenderRestartPolicy {
            initial_backoff: Duration::from_millis(600),
            max_backoff: Duration::from_millis(600),
            ..fast_restart_policy(3)
        },
        None,
    );
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 3).await;

    supervision.inject_fault(InjectedRenderFault::Panic(
        "injected panic for the restarting check",
    ));

    // The panic hook symbolizes a backtrace on the render thread, which can
    // outlast the stall threshold, so a stall failure may come first.
    wait_for_render_thread_check_where(&state, &supervision, stall_after, |check| {
        check.status == "fail" && check.detail.contains("restarting")
    })
    .await;
    let recovered = wait_for_render_thread_check(&state, &supervision, stall_after, "pass").await;
    assert!(
        recovered.detail.contains("restarts=1"),
        "{}",
        recovered.detail
    );
    let resumed_from = state.render_loop.read().await.frame_number();
    wait_for_render_frames(&state, resumed_from + 3).await;

    state.render_loop.write().await.stop();
    rt.shutdown()
        .await
        .expect("shutdown after a recovered restart");
}

#[tokio::test]
async fn a_parked_loop_keeps_its_supervisor_heartbeat_fresh() {
    let stall_after = Duration::from_millis(2_500);
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let state = solid_strip_state();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");

    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    while !state.render_loop.read().await.is_parked() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a loop with no consumer should park"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Longer than the stall threshold: only the park wait's heartbeat can
    // keep the check passing, since no frame completes while parked.
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert!(state.render_loop.read().await.is_parked());
    let check = render_thread_check_now(&state, &supervision, stall_after).await;
    assert_eq!(check.status, "pass", "{}", check.detail);
    assert!(
        check.detail.contains("parked with no output consumers"),
        "{}",
        check.detail
    );
    assert!(supervision.watchdog_healthy());

    state.render_loop.write().await.stop();
    rt.shutdown().await.expect("shutdown while parked");
}

#[tokio::test]
async fn a_new_pipeline_never_inherits_a_park_it_did_not_enter() {
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    {
        let mut render_loop = state.render_loop.write().await;
        render_loop.start();
        // A park left behind by a pipeline that died while parked.
        render_loop.park();
    }
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");

    wait_for_render_frames(&state, 3).await;
    assert!(
        !state.render_loop.read().await.is_parked(),
        "a consumed loop must render unparked so effect time advances"
    );

    state.render_loop.write().await.stop();
    rt.shutdown()
        .await
        .expect("shutdown after clearing a stale park");
}

#[tokio::test]
async fn a_loop_resumed_from_a_long_pause_is_not_reported_as_stalled() {
    let stall_after = Duration::from_millis(1_000);
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let state = solid_strip_state();
    let _frame_consumer = state.event_bus.frame_receiver();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");
    wait_for_render_frames(&state, 3).await;

    state.render_loop.write().await.pause();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    state.render_loop.write().await.resume();

    // Read before the render thread can notice the resume: the last frame is
    // a whole pause old, but frames have only been due since the last poll.
    let check = render_thread_check_now(&state, &supervision, stall_after).await;
    assert_eq!(check.status, "pass", "{}", check.detail);
    let resumed_from = state.render_loop.read().await.frame_number();
    wait_for_render_frames(&state, resumed_from + 3).await;
    let check = render_thread_check_now(&state, &supervision, stall_after).await;
    assert_eq!(check.status, "pass", "{}", check.detail);

    state.render_loop.write().await.stop();
    rt.shutdown().await.expect("shutdown after a long pause");
}

#[tokio::test]
async fn a_loop_woken_from_a_long_park_is_not_reported_as_stalled() {
    let stall_after = Duration::from_millis(1_000);
    let supervision = RenderSupervision::new(fast_restart_policy(3), None);
    let state = solid_strip_state();
    state.render_loop.write().await.start();
    let mut rt = RenderThread::try_spawn_supervised(state.clone(), supervision.clone())
        .expect("supervised render thread should spawn");

    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    while !state.render_loop.read().await.is_parked() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a loop with no consumer should park"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(1_500)).await;

    let parked_frame = state.render_loop.read().await.frame_number();
    let _frame_consumer = state.event_bus.frame_receiver();
    // Sample across the wake, including the first frame whose gate ends the
    // park before that frame completes.
    let deadline = tokio::time::Instant::now() + WAIT_DEADLINE;
    loop {
        let check = render_thread_check_now(&state, &supervision, stall_after).await;
        assert_eq!(check.status, "pass", "{}", check.detail);
        if state.render_loop.read().await.frame_number() >= parked_frame + 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the woken loop should render"
        );
        tokio::task::yield_now().await;
    }

    state.render_loop.write().await.stop();
    rt.shutdown().await.expect("shutdown after a long park");
}
