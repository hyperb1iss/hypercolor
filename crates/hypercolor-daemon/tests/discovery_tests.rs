//! Integration tests for daemon discovery scan scoping.

#[path = "support/rig.rs"]
mod rig;

#[path = "support/discovery_metadata.rs"]
mod discovery_metadata;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hypercolor_core::attachment::ComponentRegistry;
use hypercolor_core::bus::{HypercolorBus, TimestampedEvent};
use hypercolor_core::config::ConfigManager;
use hypercolor_core::device::{
    BackendManager, DeviceLifecycleManager, DeviceRegistry, UsbProtocolConfigStore,
};
use hypercolor_core::scene::screens::screen_zone_id;
use hypercolor_core::scene::{SceneManager, make_scene};
use hypercolor_core::session::SessionMonitor;
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_daemon::SceneTransactionQueue;
use hypercolor_daemon::attachment_profiles::ComponentProfileStore;
use hypercolor_daemon::device_settings::DeviceSettingsStore;
use hypercolor_daemon::discovery::{
    DiscoveryRuntime, DiscoveryScanResult, DiscoveryTarget, execute_discovery_scan,
    execute_discovery_scan_if_idle, schedule_discovery_scan,
};
use hypercolor_daemon::display_preferences::DisplayPreferencesStore;
use hypercolor_daemon::domain::DeviceBindingMigrationContext;
use hypercolor_daemon::domain::layout::LayoutContext;
use hypercolor_daemon::domain::scene::SceneService;
use hypercolor_daemon::domain::spatial::SpatialService;
use hypercolor_daemon::driver_inventory::{DRIVER_INVENTORY_FILENAME, DriverInventoryStore};
use hypercolor_daemon::layout_auto_exclusions::LayoutAutoExclusionKey;
use hypercolor_daemon::logical_devices::{LogicalDevice, LogicalDeviceKind};
use hypercolor_daemon::network::{self, DaemonDriverHost};
use hypercolor_daemon::output_power::OutputPower;
use hypercolor_daemon::session::SessionController;
use hypercolor_driver_api::{
    BackendInfo, CoverageGap, DeviceBackend, DiscoveredDevice, DiscoveryBatch, DiscoveryObservation,
};
use hypercolor_driver_api::{
    DiscoveryCapability, DiscoveryConnectBehavior, DiscoveryRequest, DriverConfigView,
    DriverDescriptor, DriverError, DriverHost, DriverModule, InstallationId,
};
use hypercolor_driver_support::CredentialStore;
use hypercolor_network::DriverModuleRegistry;
use hypercolor_types::config::{DriverConfigEntry, HypercolorConfig};
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceError, DeviceFamily,
    DeviceFeatures, DeviceFingerprint, DeviceId, DeviceInfo, DeviceOrigin, DeviceState,
    DeviceTopologyHint, DriverTransportKind, SegmentInfo,
};
use hypercolor_types::effect::EffectId;
use hypercolor_types::event::{
    HypercolorEvent, SceneLibraryChangeKind, ZoneChangeKind, ZoneColors,
};
use hypercolor_types::layer::{SceneLayer, SceneLayerId};
use hypercolor_types::portable::{
    PortableIdentityClaim, ReviewedSerial, SerialNormalization, SerialNormalizerRegistry,
};
use hypercolor_types::scene::{DisplayFaceTarget, Scene, SceneId, Zone, ZoneId, ZoneRole};
use hypercolor_types::session::{OffOutputBehavior, SessionConfig, SessionEvent, SleepBehavior};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use tokio::sync::{Mutex, RwLock, Semaphore};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

struct TestDiscoveryRuntime {
    runtime: DiscoveryRuntime,
    driver_host: Arc<DaemonDriverHost>,
    driver_registry: Arc<DriverModuleRegistry>,
}

async fn sync_active_layout_for_renderable_devices(
    runtime: &DiscoveryRuntime,
    limit_to_devices: Option<&HashSet<DeviceId>>,
) {
    runtime
        .layout
        .test_workflows()
        .sync_active_layout_for_renderable_devices(runtime.clone(), limit_to_devices.cloned())
        .await;
}

async fn sync_active_layout_connectivity(
    runtime: &DiscoveryRuntime,
    limit_to_devices: Option<&HashSet<DeviceId>>,
) {
    runtime
        .layout
        .test_workflows()
        .sync_connectivity(runtime.clone(), limit_to_devices.cloned())
        .await;
}

impl std::ops::Deref for TestDiscoveryRuntime {
    type Target = DiscoveryRuntime;

    fn deref(&self) -> &Self::Target {
        &self.runtime
    }
}

#[derive(Clone)]
struct CountingBackend {
    expected_device_id: DeviceId,
    connect_count: Arc<std::sync::atomic::AtomicUsize>,
    disconnect_count: Arc<std::sync::atomic::AtomicUsize>,
}

struct RefreshedTopologyBackend {
    info: Arc<StdMutex<DeviceInfo>>,
}

#[async_trait::async_trait]
impl DeviceBackend for RefreshedTopologyBackend {
    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".into(),
            name: "Topology".into(),
            description: "Topology refresh fixture".into(),
        }
    }

    async fn connected_device_info(
        &self,
        _id: &DeviceId,
    ) -> Result<Option<DeviceInfo>, DeviceError> {
        Ok(Some(self.info.lock().expect("topology lock").clone()))
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        panic!("a connected device must refresh without reconnecting")
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        panic!("a topology refresh must preserve the connection")
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        Ok(())
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "discovery fixture verifies registry, logical route, and layout together"
)]
async fn rediscovery_reconciles_live_topology_over_scanner_metadata() {
    let mut info = smbus_device_info("Topology fixture");
    info.origin.backend_id = "mock".into();
    info.segments[0].led_count = 3;
    info.capabilities.led_count = 3;
    let fingerprint = DeviceFingerprint::from_persisted("smbus:asus:topology");
    let layout_id = DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let device_id = info.id;
    let registry = DeviceRegistry::new();
    registry
        .add_with_fingerprint(info.clone(), fingerprint.clone())
        .await;
    registry.set_state(&device_id, DeviceState::Connected).await;
    let lifecycle = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    {
        let mut lifecycle = lifecycle.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, Some(&fingerprint));
        lifecycle
            .on_connected(device_id)
            .expect("connected fixture");
    }
    let live_info = Arc::new(StdMutex::new(info.clone()));
    let mut scanned_info = info;
    scanned_info.segments[0].led_count = 5;
    scanned_info.capabilities.led_count = 5;
    let mut drivers = DriverModuleRegistry::new();
    drivers
        .register(StaticAsusDiscoveryDriver {
            device: DiscoveredDevice {
                info: scanned_info,
                fingerprint,
                connect_behavior: DiscoveryConnectBehavior::AutoConnect,
                metadata: HashMap::new(),
                claim: None,
            },
        })
        .expect("register discovery");
    let temp = tempfile::tempdir().expect("temp directory");
    let mut layout = layout_with_device(&layout_id);
    layout.zones[0].id = format!("auto-{}-main", layout_id.replace(':', "-"));
    layout.zones[0].zone_name = Some("Main".into());
    let runtime = make_runtime_with_registry_and_layout(
        registry,
        lifecycle,
        temp.path().join("layouts.json"),
        temp.path().join("runtime-state.json"),
        Some(drivers),
        None,
        layout,
        HashSet::new(),
    );
    runtime
        .backend_manager
        .lock()
        .await
        .register_backend(Arc::new(RefreshedTopologyBackend {
            info: Arc::clone(&live_info),
        }));

    for expected in [3, 5] {
        {
            let mut info = live_info.lock().expect("topology lock");
            info.segments[0].led_count = expected;
            info.capabilities.led_count = expected;
        }
        let scan = execute_discovery_scan(
            runtime.runtime.clone(),
            Arc::clone(&runtime.driver_registry),
            Arc::clone(&runtime.driver_host),
            Arc::new(HypercolorConfig::default()),
            vec![DiscoveryTarget::driver("asus")],
            Duration::from_millis(50),
        );
        tokio::pin!(scan);
        let renderer = runtime.layout.layout_publication_test_executor();
        timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    _ = &mut scan => break,
                    () = tokio::time::sleep(Duration::from_millis(1)) => {
                        renderer.execute_next_layout_publication().await.expect("publish layout");
                    }
                }
            }
        })
        .await
        .expect("scan completes");
        let tracked = runtime
            .device_registry
            .get(&device_id)
            .await
            .expect("tracked device");
        assert_eq!(tracked.info.total_led_count(), expected);
        assert_eq!(tracked.state, DeviceState::Connected);
        assert_eq!(
            runtime
                .logical_devices
                .read()
                .await
                .get(&layout_id)
                .expect("logical route")
                .led_count,
            expected
        );
        assert_eq!(
            runtime.layout.current().zones[0].topology.led_count(),
            expected
        );
    }
}

struct CachePrimingBackend {
    expected_device_id: DeviceId,
    expected_fingerprint: DeviceFingerprint,
    cached: AtomicBool,
    adopt_count: Arc<std::sync::atomic::AtomicUsize>,
    connect_count: Arc<std::sync::atomic::AtomicUsize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiscoveryConfigObservation {
    generation: u64,
    mdns_enabled: bool,
    timeout: Duration,
}

struct BlockingConfigDiscoveryDriver {
    observations: Arc<StdMutex<Vec<DiscoveryConfigObservation>>>,
    started: Arc<Semaphore>,
    release_first: Arc<Semaphore>,
}

#[derive(Clone)]
struct StaticAsusDiscoveryDriver {
    device: DiscoveredDevice,
}

static STATIC_ASUS_DISCOVERY_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "asus",
    "Static ASUS Discovery",
    DriverTransportKind::Smbus,
    true,
    false,
);

impl DriverModule for StaticAsusDiscoveryDriver {
    fn descriptor(&self) -> &'static DriverDescriptor {
        &STATIC_ASUS_DISCOVERY_DRIVER
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl DiscoveryCapability for StaticAsusDiscoveryDriver {
    async fn discover(
        &self,
        _host: &dyn DriverHost,
        _request: &DiscoveryRequest,
        _config: DriverConfigView<'_>,
    ) -> Result<DiscoveryBatch, DriverError> {
        Ok(DiscoveryBatch::complete([self.device.clone()]))
    }
}

static BLOCKING_CONFIG_DISCOVERY_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "blocking_config_discovery",
    "Blocking Config Discovery",
    DriverTransportKind::Network,
    true,
    false,
);

impl DriverModule for BlockingConfigDiscoveryDriver {
    fn descriptor(&self) -> &'static DriverDescriptor {
        &BLOCKING_CONFIG_DISCOVERY_DRIVER
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl DiscoveryCapability for BlockingConfigDiscoveryDriver {
    async fn discover(
        &self,
        _host: &dyn DriverHost,
        request: &DiscoveryRequest,
        config: DriverConfigView<'_>,
    ) -> Result<DiscoveryBatch, DriverError> {
        let generation = config
            .entry
            .settings
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .expect("test discovery generation should be configured");
        let call_index = {
            let mut observations = self
                .observations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            observations.push(DiscoveryConfigObservation {
                generation,
                mdns_enabled: request.mdns_enabled,
                timeout: request.timeout,
            });
            observations.len()
        };
        self.started.add_permits(1);

        if call_index == 1 {
            Arc::clone(&self.release_first)
                .acquire_owned()
                .await
                .expect("first discovery release semaphore should stay open")
                .forget();
        }

        Ok(DiscoveryBatch::complete([]))
    }
}

#[derive(Clone)]
struct FailingDisconnectBackend {
    expected_device_id: DeviceId,
    connect_count: Arc<std::sync::atomic::AtomicUsize>,
    disconnect_count: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl DeviceBackend for CountingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Counting Backend".to_owned(),
            description: "Records connect/disconnect operations for discovery tests".to_owned(),
        }
    }

    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.connect_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.disconnect_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        let _ = (id, colors);
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for FailingDisconnectBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Failing Disconnect Backend".to_owned(),
            description: "Fails disconnect after accepting routed writes".to_owned(),
        }
    }

    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.connect_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        self.disconnect_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(DeviceError::connection(id, "simulated disconnect failure"))
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        let _ = (id, colors);
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for CachePrimingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Cache Priming Backend".to_owned(),
            description: "Requires scanner metadata before connect".to_owned(),
        }
    }

    fn adopt_device(&self, discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        self.adopt_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.cached.store(
            discovered.info.id == self.expected_device_id
                && discovered.fingerprint == self.expected_fingerprint
                && discovered
                    .metadata
                    .get("descriptor")
                    .is_some_and(|value| value == "cached"),
            Ordering::Release,
        );
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        if !self.cached.load(Ordering::Acquire) {
            return Err(DeviceError::NotAdopted { device_id: *id });
        }
        self.connect_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        if *id != self.expected_device_id {
            return Err(DeviceError::NotFound {
                device: id.to_string(),
            });
        }
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        let _ = (id, colors);
        Ok(())
    }
}

fn empty_layout() -> SpatialLayout {
    SpatialLayout {
        id: "default".into(),
        name: "Default Layout".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: Vec::new(),

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn usb_device_info() -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "USB Test Device".into(),
        vendor: "TestCorp".into(),
        family: DeviceFamily::new_static("prismrgb", "PrismRGB"),
        model: Some("test_prism".into()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("prismrgb", "usb", ConnectionType::Usb)
            .with_protocol_id("prismrgb/test-prism"),
        segments: vec![SegmentInfo {
            name: "Channel 1".into(),
            led_count: 16,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: Some("1.0.0".into()),
        capabilities: DeviceCapabilities {
            led_count: 16,
            supports_direct: true,
            supports_brightness: true,
            has_display: false,
            display_resolution: None,
            max_fps: 60,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

fn smbus_device_info(name: &str) -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: name.into(),
        vendor: "ASUS".into(),
        family: DeviceFamily::new_static("asus", "ASUS"),
        model: Some("asus_aura_smbus_dram".into()),
        connection_type: ConnectionType::SmBus,
        origin: DeviceOrigin::native("asus", "smbus", ConnectionType::SmBus)
            .with_protocol_id("asus/aura-smbus"),
        segments: vec![SegmentInfo {
            name: "Main".into(),
            led_count: 8,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: Some("AUDA0-E6K5-0101".into()),
        capabilities: DeviceCapabilities {
            led_count: 8,
            supports_direct: true,
            supports_brightness: true,
            has_display: false,
            display_resolution: None,
            max_fps: 30,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

fn prism_s_device_info_with_backend(backend_id: &str) -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "PrismRGB Prism S".to_owned(),
        vendor: "PrismRGB".to_owned(),
        family: DeviceFamily::new_static("prismrgb", "PrismRGB"),
        model: Some("prism_s".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("prismrgb", backend_id, ConnectionType::Usb)
            .with_protocol_id("prismrgb/prism-s"),
        segments: vec![
            SegmentInfo {
                name: "ATX Strimer".to_owned(),
                led_count: 120,
                topology: DeviceTopologyHint::Matrix { rows: 6, cols: 20 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "GPU Strimer".to_owned(),
                led_count: 162,
                topology: DeviceTopologyHint::Matrix { rows: 6, cols: 27 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
        ],
        firmware_version: None,
        capabilities: DeviceCapabilities::default(),
    }
}

fn mock_device_info() -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "Mock Layout Device".into(),
        vendor: "Mock".into(),
        family: DeviceFamily::named("mock"),
        model: Some("mock_layout_device".into()),
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::native("mock", "mock", ConnectionType::Network),
        segments: vec![SegmentInfo {
            name: "Main".into(),
            led_count: 16,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: Some("1.0.0".into()),
        capabilities: DeviceCapabilities {
            led_count: 16,
            supports_direct: true,
            supports_brightness: true,
            has_display: false,
            display_resolution: None,
            max_fps: 60,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

fn layout_with_device(layout_device_id: &str) -> SpatialLayout {
    SpatialLayout {
        id: "default".into(),
        name: "Default Layout".into(),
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
            display_order: 0,
            orientation: None,
            topology: LedTopology::Strip {
                count: 16,
                direction: StripDirection::LeftToRight,
            },
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: None,
            edge_behavior: None,
            shape: None,
            shape_preset: None,
            attachment: None,
            brightness: None,
        }],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn legacy_asus_dram_layout() -> SpatialLayout {
    let mut layout = layout_with_device("asus:dev-i2c-9:73");
    let output = layout
        .zones
        .first_mut()
        .expect("test layout should contain one output");
    "ASUS Aura DRAM (SMBus 0x73) · Lighting".clone_into(&mut output.name);
    output.zone_name = Some("Lighting".to_owned());
    output.topology = LedTopology::Strip {
        count: 8,
        direction: StripDirection::LeftToRight,
    };
    layout
}

fn make_runtime(
    device_registry: DeviceRegistry,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    layouts_path: std::path::PathBuf,
    runtime_state_path: std::path::PathBuf,
) -> TestDiscoveryRuntime {
    make_runtime_with_layout(
        device_registry,
        lifecycle_manager,
        layouts_path,
        runtime_state_path,
        empty_layout(),
        HashSet::new(),
    )
}

fn make_runtime_with_layout(
    device_registry: DeviceRegistry,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    layouts_path: std::path::PathBuf,
    runtime_state_path: std::path::PathBuf,
    active_layout: SpatialLayout,
    excluded_device_ids: HashSet<String>,
) -> TestDiscoveryRuntime {
    make_runtime_with_registry_and_layout(
        device_registry,
        lifecycle_manager,
        layouts_path,
        runtime_state_path,
        None,
        None,
        active_layout,
        excluded_device_ids,
    )
}

fn make_runtime_with_registry(
    device_registry: DeviceRegistry,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    layouts_path: std::path::PathBuf,
    runtime_state_path: std::path::PathBuf,
    driver_registry: Option<DriverModuleRegistry>,
    config_manager: Option<Arc<ConfigManager>>,
) -> TestDiscoveryRuntime {
    make_runtime_with_registry_and_layout(
        device_registry,
        lifecycle_manager,
        layouts_path,
        runtime_state_path,
        driver_registry,
        config_manager,
        empty_layout(),
        HashSet::new(),
    )
}

#[allow(clippy::too_many_arguments)]
fn make_runtime_with_registry_and_layout(
    device_registry: DeviceRegistry,
    lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,
    layouts_path: std::path::PathBuf,
    runtime_state_path: std::path::PathBuf,
    driver_registry: Option<DriverModuleRegistry>,
    config_manager: Option<Arc<ConfigManager>>,
    active_layout: SpatialLayout,
    excluded_device_ids: HashSet<String>,
) -> TestDiscoveryRuntime {
    let backend_manager = Arc::new(Mutex::new(BackendManager::new()));
    let reconnect_tasks = Arc::new(StdMutex::new(HashMap::new()));
    let event_bus = Arc::new(HypercolorBus::new());
    let spatial_engine = SpatialService::new(SpatialEngine::new(active_layout.clone()));
    let layouts = HashMap::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let logical_devices_path = runtime_state_path.with_file_name("logical-devices.json");
    let attachment_registry = Arc::new(RwLock::new(ComponentRegistry::new()));
    let attachment_profiles = Arc::new(RwLock::new(ComponentProfileStore::new(
        std::path::PathBuf::from("attachment-profiles.json"),
    )));
    let device_settings = OutputPower::new(DeviceSettingsStore::new(std::path::PathBuf::from(
        "device-settings.json",
    )))
    .device_settings();
    let display_preferences = Arc::new(RwLock::new(
        DisplayPreferencesStore::new(runtime_state_path.with_file_name("display-preferences.json"))
            .expect("display preference store"),
    ));
    let usb_protocol_configs = UsbProtocolConfigStore::new();
    let credential_store = Arc::new(
        CredentialStore::open_blocking(&std::env::temp_dir().join(format!(
            "hypercolor-test-credentials-{}",
            uuid::Uuid::now_v7()
        )))
        .expect("test credential store"),
    );
    let in_progress = Arc::new(AtomicBool::new(true));
    let driver_inventory = Arc::new(
        DriverInventoryStore::open(runtime_state_path.with_file_name(DRIVER_INVENTORY_FILENAME))
            .expect("test driver inventory"),
    );
    let scene_transactions = SceneTransactionQueue::default();
    let scene_manager_inner = SceneManager::with_default_layout(active_layout);
    let primary_zone_id = scene_manager_inner
        .active_scene()
        .and_then(hypercolor_types::scene::Scene::primary_zone)
        .map(|zone| zone.id)
        .expect("default scene should have a primary zone");
    let layout_auto_exclusions = if excluded_device_ids.is_empty() {
        HashMap::new()
    } else {
        HashMap::from([(
            LayoutAutoExclusionKey::zone(primary_zone_id),
            excluded_device_ids,
        )])
    };
    let scene_manager = SceneService::in_memory(scene_manager_inner, Arc::clone(&event_bus));
    let unclaimed_devices = hypercolor_core::device::UnclaimedDeviceStore::default();
    // The built-in fallback stays offline, so these tests never run its
    // scanners against the host; a registry a test brings is its own.
    let driver_registry = Arc::new(driver_registry.unwrap_or_else(|| {
        let mut config = HypercolorConfig::default();
        config.discovery.blocks_scan = false;
        config.discovery.blocks_socket_path = Some(
            runtime_state_path
                .with_file_name("blocksd.sock")
                .to_string_lossy()
                .into_owned(),
        );
        network::build_offline_driver_module_registry(
            &config,
            Arc::clone(&credential_store),
            usb_protocol_configs.clone(),
            unclaimed_devices.clone(),
        )
        .expect("test driver registry")
    }));
    let layout = LayoutContext::new_test_context(
        layouts,
        layouts_path,
        layout_auto_exclusions,
        runtime_state_path.with_file_name("layout-auto-exclusions.json"),
        spatial_engine,
        scene_manager,
        scene_transactions,
        runtime_state_path.clone(),
    );
    let runtime = DiscoveryRuntime {
        unclaimed_devices,
        bridge_output_locks: hypercolor_daemon::discovery::BridgeOutputLocks::default(),
        software_conflicts: hypercolor_core::device::SoftwareConflictStore::new(),
        probe_serializer: Arc::default(),
        device_registry: device_registry.clone(),
        backend_manager: Arc::clone(&backend_manager),
        lifecycle_manager: Arc::clone(&lifecycle_manager),
        reconnect_tasks: Arc::clone(&reconnect_tasks),
        event_bus: Arc::clone(&event_bus),
        layout: layout.clone(),
        binding_migration: Arc::new(DeviceBindingMigrationContext::new(
            layout.clone(),
            Arc::clone(&logical_devices),
            logical_devices_path.clone(),
            Arc::clone(&attachment_profiles),
            device_settings.clone(),
            display_preferences,
            runtime_state_path.with_file_name("device-binding-migration.json"),
        )),
        logical_devices: Arc::clone(&logical_devices),
        logical_devices_path,
        attachment_registry: Arc::clone(&attachment_registry),
        attachment_profiles: Arc::clone(&attachment_profiles),
        device_settings: device_settings.clone(),
        runtime_state_path: runtime_state_path.clone(),
        device_aliases_path: runtime_state_path.with_file_name("device-aliases.json"),
        usb_protocol_configs: usb_protocol_configs.clone(),
        credential_store: Arc::clone(&credential_store),
        in_progress: Arc::clone(&in_progress),
        pending_scans: Arc::default(),
        target_lanes: Arc::default(),
        task_spawner: tokio::runtime::Handle::current(),
    };
    let driver_host = Arc::new(DaemonDriverHost::new(
        runtime.clone(),
        driver_inventory,
        Arc::clone(&driver_registry),
        config_manager,
        InstallationId::new("discovery-test"),
    ));
    TestDiscoveryRuntime {
        runtime,
        driver_host,
        driver_registry,
    }
}

fn install_active_layout(
    runtime: &mut TestDiscoveryRuntime,
    active_layout: SpatialLayout,
    state_dir: &std::path::Path,
) {
    let spatial = SpatialService::new(SpatialEngine::new(active_layout.clone()));
    let scenes = SceneService::in_memory(
        SceneManager::with_default_layout(active_layout),
        Arc::clone(&runtime.event_bus),
    );
    runtime.runtime.layout = LayoutContext::new_test_context(
        HashMap::new(),
        state_dir.join("layouts.json"),
        HashMap::new(),
        state_dir.join("layout-auto-exclusions.json"),
        spatial,
        scenes,
        SceneTransactionQueue::default(),
        state_dir.join("runtime-state.json"),
    );
    runtime.runtime.binding_migration = Arc::new(DeviceBindingMigrationContext::new(
        runtime.runtime.layout.clone(),
        Arc::clone(&runtime.runtime.logical_devices),
        state_dir.join("logical-devices.json"),
        Arc::clone(&runtime.runtime.attachment_profiles),
        runtime.runtime.device_settings.clone(),
        Arc::new(RwLock::new(
            DisplayPreferencesStore::new(state_dir.join("display-preferences.json"))
                .expect("display preference store"),
        )),
        state_dir.join("device-binding-migration.json"),
    ));
}

fn discovery_config(generation: u64, mdns_enabled: bool) -> HypercolorConfig {
    let mut config = HypercolorConfig::default();
    config.discovery.mdns_enabled = mdns_enabled;
    config.drivers.insert(
        BLOCKING_CONFIG_DISCOVERY_DRIVER.id.to_owned(),
        DriverConfigEntry::enabled(BTreeMap::from([(
            "generation".to_owned(),
            serde_json::json!(generation),
        )])),
    );
    config
}

#[tokio::test]
async fn queued_scan_uses_newest_config_when_active_owner_finishes() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let config_manager = Arc::new(
        ConfigManager::new(temp_dir.path().join("config.toml"))
            .expect("test config manager should load"),
    );
    config_manager.update(discovery_config(1, false));

    let observations = Arc::new(StdMutex::new(Vec::new()));
    let started = Arc::new(Semaphore::new(0));
    let release_first = Arc::new(Semaphore::new(0));
    let mut driver_registry = DriverModuleRegistry::new();
    driver_registry
        .register(BlockingConfigDiscoveryDriver {
            observations: Arc::clone(&observations),
            started: Arc::clone(&started),
            release_first: Arc::clone(&release_first),
        })
        .expect("test discovery driver should register");

    let runtime = make_runtime_with_registry(
        DeviceRegistry::new(),
        Arc::new(Mutex::new(DeviceLifecycleManager::new())),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        Some(driver_registry),
        Some(Arc::clone(&config_manager)),
    );
    runtime.runtime.in_progress.store(false, Ordering::Release);
    let target = DiscoveryTarget::driver(BLOCKING_CONFIG_DISCOVERY_DRIVER.id);
    let initial_config = Arc::clone(&config_manager.get());

    schedule_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::clone(&initial_config),
        vec![target.clone()],
        Duration::from_secs(2),
    );
    timeout(Duration::from_secs(1), started.acquire())
        .await
        .expect("first scan should start")
        .expect("discovery start semaphore should stay open")
        .forget();

    schedule_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        initial_config,
        vec![target.clone(), target],
        Duration::from_millis(700),
    );
    config_manager.update(discovery_config(2, true));
    release_first.add_permits(1);

    timeout(Duration::from_secs(1), started.acquire())
        .await
        .expect("queued scan should start after ownership transfer")
        .expect("discovery start semaphore should stay open")
        .forget();
    timeout(Duration::from_secs(1), async {
        while runtime.runtime.in_progress.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued scan should complete and release discovery ownership");

    let observations = observations
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        observations,
        vec![
            DiscoveryConfigObservation {
                generation: 1,
                mdns_enabled: false,
                timeout: Duration::from_secs(2),
            },
            DiscoveryConfigObservation {
                generation: 2,
                mdns_enabled: true,
                timeout: Duration::from_millis(700),
            },
        ]
    );
}

#[tokio::test]
async fn execute_discovery_scan_if_idle_respects_existing_scan_owner() {
    let device_registry = DeviceRegistry::new();
    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        device_registry,
        lifecycle_manager,
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );

    runtime.runtime.in_progress.store(false, Ordering::Release);
    let result = execute_discovery_scan_if_idle(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        Vec::new(),
        Duration::from_millis(50),
    )
    .await;
    assert!(result.is_some(), "idle scan should be allowed to run");
    assert!(
        !runtime.runtime.in_progress.load(Ordering::Acquire),
        "completed scan should release the in-progress flag"
    );

    runtime.runtime.in_progress.store(true, Ordering::Release);
    let skipped = execute_discovery_scan_if_idle(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        Vec::new(),
        Duration::from_millis(50),
    )
    .await;
    assert!(skipped.is_none(), "overlapping scan should be skipped");
    assert!(
        runtime.runtime.in_progress.load(Ordering::Acquire),
        "skipped scan must not clear another caller's in-progress flag"
    );
}

#[tokio::test]
async fn wled_only_scan_does_not_vanish_connected_usb_devices() {
    let device_registry = DeviceRegistry::new();
    let info = usb_device_info();
    let device_id = device_registry.add(info.clone()).await;
    assert_eq!(device_id, info.id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Connected)
            .await,
        "device registry state should update"
    );

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("lifecycle should accept connected transition");
    }

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        device_registry.clone(),
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );

    let mut config = HypercolorConfig::default();
    config.discovery.mdns_enabled = false;

    let result = execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(config),
        vec![DiscoveryTarget::driver("wled")],
        Duration::from_millis(50),
    )
    .await;

    assert!(
        result.vanished_devices.is_empty(),
        "WLED-only scans must not treat USB devices as vanished"
    );

    let tracked = device_registry
        .get(&device_id)
        .await
        .expect("USB device should remain in the registry");
    assert_eq!(tracked.state, DeviceState::Connected);

    let lifecycle_state = lifecycle_manager.lock().await.state(device_id);
    assert_eq!(lifecycle_state, Some(DeviceState::Connected));
}

#[tokio::test]
async fn session_resume_targets_are_available_host_recovery_targets() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        DeviceRegistry::new(),
        Arc::new(Mutex::new(DeviceLifecycleManager::new())),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );
    let targets = DiscoveryTarget::session_resume_targets(
        &HypercolorConfig::default(),
        runtime.driver_registry.as_ref(),
    )
    .expect("resume targets should resolve");
    let ids = targets
        .iter()
        .map(DiscoveryTarget::as_str)
        .collect::<Vec<_>>();

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    assert_eq!(ids, vec!["smbus", "usb"]);
    #[cfg(target_os = "macos")]
    assert_eq!(ids, vec!["usb"]);
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    assert!(ids.is_empty());
    assert!(
        targets
            .iter()
            .find(|target| target.as_str() == "usb")
            .is_some_and(|target| !target.preserves_renderable_on_discovery_miss()),
        "USB resume scans should retire vanished devices after a clean scan"
    );
}

/// Stands in for a controller whose setup commands run on every connect.
struct UsbSetupBackend {
    connects: Arc<std::sync::atomic::AtomicUsize>,
    disconnected: Arc<tokio::sync::Notify>,
    setup_started: Arc<tokio::sync::Notify>,
    setup_time: Duration,
}

#[async_trait::async_trait]
impl DeviceBackend for UsbSetupBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "usb".to_owned(),
            name: "USB Setup Backend".to_owned(),
            description: "Counts the connects that run device setup".to_owned(),
        }
    }

    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        self.setup_started.notify_one();
        tokio::time::sleep(self.setup_time).await;
        self.connects.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        self.disconnected.notify_one();
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        Ok(())
    }
}

enum SessionStep {
    Report(SessionEvent),
    WaitFor(Arc<tokio::sync::Notify>),
}

/// Takes its steps in order.
struct ScriptedSessionMonitor(Vec<SessionStep>);

#[async_trait::async_trait]
impl SessionMonitor for ScriptedSessionMonitor {
    fn name(&self) -> &'static str {
        "scripted"
    }

    async fn run(
        self: Box<Self>,
        tx: tokio::sync::mpsc::Sender<SessionEvent>,
        cancel: CancellationToken,
    ) -> anyhow::Result<()> {
        for step in self.0 {
            match step {
                SessionStep::Report(event) => tx.send(event).await?,
                SessionStep::WaitFor(gate) => gate.notified().await,
            }
        }
        cancel.cancelled().await;
        Ok(())
    }
}

#[tokio::test]
async fn waking_the_host_sets_up_devices_that_stayed_on_the_bus() {
    let device_registry = DeviceRegistry::new();
    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let usb = usb_device_info();
    let network = mock_device_info();
    for info in [&usb, &network] {
        device_registry.add(info.clone()).await;
        device_registry
            .set_state(&info.id, DeviceState::Connected)
            .await;
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(info.id, info, None);
        lifecycle
            .on_connected(info.id)
            .expect("lifecycle should accept connected transition");
    }

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );
    let usb_connects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let network_disconnects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(UsbSetupBackend {
            connects: Arc::clone(&usb_connects),
            disconnected: Arc::default(),
            setup_started: Arc::default(),
            setup_time: Duration::ZERO,
        }));
        manager.register_backend(Arc::new(CountingBackend {
            expected_device_id: network.id,
            connect_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            disconnect_count: Arc::clone(&network_disconnects),
        }));
    }

    // The unlock right behind the wake cancels the wake transition, which is
    // the order a PC that wakes to its lock screen reports.
    let controller = SessionController::start(
        Arc::new(
            ConfigManager::new(temp_dir.path().join("config.toml"))
                .expect("config manager should be created"),
        ),
        Arc::clone(&runtime.event_bus),
        OutputPower::new(DeviceSettingsStore::new(
            temp_dir.path().join("device-settings.json"),
        )),
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_host),
        Arc::clone(&runtime.driver_registry),
        vec![Box::new(ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::ScreenLocked),
            SessionStep::Report(SessionEvent::Suspending),
            SessionStep::Report(SessionEvent::Resumed),
            SessionStep::Report(SessionEvent::ScreenUnlocked),
        ]))],
    );

    timeout(Duration::from_secs(10), async {
        while usb_connects.load(Ordering::SeqCst) == 0
            || lifecycle_manager.lock().await.state(usb.id) != Some(DeviceState::Connected)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a device that stayed connected through sleep should be set up again");
    assert_eq!(usb_connects.load(Ordering::SeqCst), 1);
    assert_eq!(
        network_disconnects.load(Ordering::SeqCst),
        0,
        "host sleep does not reset devices that are not attached to it"
    );
    controller.shutdown().await;
}

static STATIC_USB_BUS_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "usb",
    "Static USB Bus",
    DriverTransportKind::Usb,
    true,
    false,
);

/// One connected USB controller that a scan finds again, and a session that
/// sleeps and wakes around it.
const DEVICE_SETUP_TIME: Duration = Duration::from_millis(200);

struct WakeRig {
    temp_dir: tempfile::TempDir,
    runtime: TestDiscoveryRuntime,
    output_power: OutputPower,
    device_id: DeviceId,
    connects: Arc<std::sync::atomic::AtomicUsize>,
    disconnected: Arc<tokio::sync::Notify>,
    setup_started: Arc<tokio::sync::Notify>,
}

impl WakeRig {
    async fn new() -> Self {
        let mut device =
            driver_scoped_usb_device("asus", "Aura Motherboard", "usb:wake-setup", None);
        device.connect_behavior = DiscoveryConnectBehavior::AutoConnect;
        // With its lights unknown until it connects, no layout has to place it.
        device.info.segments.clear();
        let device_id = device.info.id;
        let device_registry = DeviceRegistry::new();
        let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
        device_registry
            .add_with_fingerprint_and_metadata(
                device.info.clone(),
                device.fingerprint.clone(),
                HashMap::new(),
            )
            .await;
        device_registry
            .set_state(&device_id, DeviceState::Connected)
            .await;
        {
            let mut lifecycle = lifecycle_manager.lock().await;
            let _ = lifecycle.on_discovered(device_id, &device.info, Some(&device.fingerprint));
            lifecycle
                .on_connected(device_id)
                .expect("lifecycle should accept connected transition");
        }

        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        let mut drivers = DriverModuleRegistry::new();
        drivers
            .register(StaticUsbDiscoveryDriver {
                descriptor: &STATIC_USB_BUS_DRIVER,
                device,
            })
            .expect("USB bus driver should register");
        let runtime = make_runtime_with_registry(
            device_registry,
            lifecycle_manager,
            temp_dir.path().join("layouts.json"),
            temp_dir.path().join("runtime-state.json"),
            Some(drivers),
            None,
        );
        runtime.runtime.in_progress.store(false, Ordering::SeqCst);
        let connects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let disconnected = Arc::new(tokio::sync::Notify::new());
        let setup_started = Arc::new(tokio::sync::Notify::new());
        runtime
            .backend_manager
            .lock()
            .await
            .register_backend(Arc::new(UsbSetupBackend {
                connects: Arc::clone(&connects),
                disconnected: Arc::clone(&disconnected),
                setup_started: Arc::clone(&setup_started),
                setup_time: DEVICE_SETUP_TIME,
            }));
        let output_power = OutputPower::new(DeviceSettingsStore::new(
            temp_dir.path().join("device-settings.json"),
        ));
        Self {
            temp_dir,
            runtime,
            output_power,
            device_id,
            connects,
            disconnected,
            setup_started,
        }
    }

    /// Put the session to sleep with its devices released, as far as output
    /// power records it. No device is disconnected yet.
    async fn sleep_released(&self) {
        let generation = self.output_power.begin_session_transition();
        assert!(
            self.output_power
                .pause_for_session(
                    &self.runtime.event_bus,
                    generation,
                    OffOutputBehavior::Release,
                    [0, 0, 0],
                )
                .await
        );
    }

    fn start(&self, session: SessionConfig, monitor: ScriptedSessionMonitor) -> SessionController {
        let config = ConfigManager::new(self.temp_dir.path().join("config.toml"))
            .expect("config manager should be created");
        config.modify(|config| config.session = session);
        SessionController::start(
            Arc::new(config),
            Arc::clone(&self.runtime.event_bus),
            self.output_power.clone(),
            self.runtime.runtime.clone(),
            Arc::clone(&self.runtime.driver_host),
            Arc::clone(&self.runtime.driver_registry),
            vec![Box::new(monitor)],
        )
    }

    async fn connected(&self) -> bool {
        let lifecycle = self.runtime.runtime.lifecycle_manager.lock().await;
        lifecycle.state(self.device_id) == Some(DeviceState::Connected)
    }

    async fn is_set_up_again(&self) -> bool {
        timeout(Duration::from_secs(10), async {
            while self.connects.load(Ordering::SeqCst) == 0 || !self.connected().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok()
    }

    /// Whether the device ends up released, with nothing left to connect it.
    async fn stays_released(&self, events: &mut SessionEvents) -> bool {
        timeout(Duration::from_secs(10), async {
            while !matches!(
                events.recv().await.expect("the bus should stay open").event,
                HypercolorEvent::DeviceDiscoveryCompleted { .. }
            ) {}
            let mut released_since = tokio::time::Instant::now();
            while released_since.elapsed() < DEVICE_SETUP_TIME * 3 {
                if self.connected().await {
                    released_since = tokio::time::Instant::now();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok()
    }
}

type SessionEvents = tokio::sync::broadcast::Receiver<TimestampedEvent>;

/// Releases devices the moment the screen locks.
fn release_on_lock() -> SessionConfig {
    SessionConfig {
        off_output_behavior: OffOutputBehavior::Release,
        on_screen_lock: SleepBehavior::Off,
        on_suspend: SleepBehavior::Ignore,
        screen_lock_fade_ms: 0,
        ..SessionConfig::default()
    }
}

#[tokio::test]
async fn an_unlock_during_device_setup_after_a_wake_does_not_strand_the_device() {
    let rig = WakeRig::new().await;
    let controller = rig.start(
        SessionConfig::default(),
        ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::ScreenLocked),
            SessionStep::Report(SessionEvent::Suspending),
            SessionStep::Report(SessionEvent::Resumed),
            SessionStep::WaitFor(Arc::clone(&rig.setup_started)),
            SessionStep::Report(SessionEvent::ScreenUnlocked),
        ]),
    );

    assert!(
        rig.is_set_up_again().await,
        "setup that an unlock interrupts should still finish"
    );
    controller.shutdown().await;
}

#[tokio::test]
async fn a_wake_sets_up_a_device_that_sleep_never_released() {
    let rig = WakeRig::new().await;
    rig.sleep_released().await;
    let controller = rig.start(
        release_on_lock(),
        ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::Suspending),
            SessionStep::Report(SessionEvent::Resumed),
        ]),
    );

    assert!(
        rig.is_set_up_again().await,
        "a device still connected when the host slept should be set up again"
    );
    controller.shutdown().await;
}

#[tokio::test]
async fn a_lock_while_released_devices_reconnect_releases_them_for_good() {
    let rig = WakeRig::new().await;
    let mut events = rig.runtime.event_bus.subscribe_all();
    let controller = rig.start(
        release_on_lock(),
        ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::ScreenLocked),
            SessionStep::WaitFor(Arc::clone(&rig.disconnected)),
            SessionStep::Report(SessionEvent::ScreenUnlocked),
            SessionStep::WaitFor(Arc::clone(&rig.setup_started)),
            SessionStep::Report(SessionEvent::ScreenLocked),
        ]),
    );

    assert!(
        rig.stays_released(&mut events).await,
        "the second lock should release a device whose setup it interrupted"
    );
    controller.shutdown().await;
}

#[tokio::test]
async fn a_lock_while_a_wake_sets_up_devices_releases_them_for_good() {
    let rig = WakeRig::new().await;
    let mut events = rig.runtime.event_bus.subscribe_all();
    let controller = rig.start(
        release_on_lock(),
        ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::Suspending),
            SessionStep::Report(SessionEvent::Resumed),
            SessionStep::WaitFor(Arc::clone(&rig.setup_started)),
            SessionStep::Report(SessionEvent::ScreenLocked),
        ]),
    );

    assert!(
        rig.stays_released(&mut events).await,
        "the lock should release a device whose setup it interrupted"
    );
    controller.shutdown().await;
}

#[tokio::test]
async fn an_unlock_behind_a_wake_does_not_look_for_released_devices_twice() {
    let rig = WakeRig::new().await;
    let mut events = rig.runtime.event_bus.subscribe_all();
    let controller = rig.start(
        release_on_lock(),
        ScriptedSessionMonitor(vec![
            SessionStep::Report(SessionEvent::ScreenLocked),
            SessionStep::WaitFor(Arc::clone(&rig.disconnected)),
            SessionStep::Report(SessionEvent::Suspending),
            SessionStep::Report(SessionEvent::Resumed),
            SessionStep::Report(SessionEvent::ScreenUnlocked),
        ]),
    );

    assert!(rig.is_set_up_again().await, "the wake should reconnect it");
    timeout(Duration::from_secs(10), async {
        while rig.output_power.snapshot().session_sleeping {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the unlock should bring output back");
    let mut scans = 0;
    while let Ok(event) = events.try_recv() {
        scans += usize::from(matches!(
            event.event,
            HypercolorEvent::DeviceDiscoveryStarted { .. }
        ));
    }
    assert_eq!(scans, 1, "output came back only after another scan");
    controller.shutdown().await;
}

#[tokio::test]
async fn smbus_scan_does_not_timeout_connected_smbus_devices_on_transient_miss() {
    let device_registry = DeviceRegistry::new();
    let info = smbus_device_info("ASUS Aura DRAM (SMBus 0x71)");
    let fingerprint = DeviceFingerprint::from_persisted("smbus:/dev/i2c-999:71".to_owned());
    let mut metadata = HashMap::new();
    metadata.insert("bus_path".to_owned(), "/dev/i2c-999".to_owned());
    metadata.insert("smbus_address".to_owned(), "0x71".to_owned());

    let device_id = device_registry
        .add_with_fingerprint_and_metadata(info.clone(), fingerprint.clone(), metadata)
        .await;
    assert_eq!(device_id, info.id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Connected)
            .await,
        "device registry state should update"
    );

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, Some(&fingerprint));
        lifecycle
            .on_connected(device_id)
            .expect("lifecycle should accept connected transition");
    }

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        device_registry.clone(),
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );

    let result = execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![DiscoveryTarget::smbus()],
        Duration::from_millis(50),
    )
    .await;

    assert!(
        !result.vanished_devices.contains(&device_id.to_string()),
        "connected SMBus devices should not be timed out by a transient miss"
    );

    let tracked = device_registry
        .get(&device_id)
        .await
        .expect("SMBus device should remain in the registry");
    assert_eq!(tracked.state, DeviceState::Connected);

    let lifecycle_state = lifecycle_manager.lock().await.state(device_id);
    assert_eq!(lifecycle_state, Some(DeviceState::Connected));
}

#[tokio::test]
async fn complete_sweep_connects_device_after_cross_host_binding_migration() {
    let mut info = smbus_device_info("ASUS Aura DRAM (SMBus 0x73)");
    info.segments[0].name = "Lighting".to_owned();
    info.origin.backend_id = "mock".to_owned();
    let fingerprint = DeviceFingerprint::from_persisted("smbus:asus:pawnio:i801:73".to_owned());
    let current_layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    assert_eq!(current_layout_device_id, "asus:pawnio:i801:73");

    let discovered = DiscoveredDevice {
        fingerprint,
        connect_behavior: DiscoveryConnectBehavior::AutoConnect,
        info,
        metadata: HashMap::new(),
        claim: None,
    };
    let device_id = discovered.info.id;
    let mut driver_registry = DriverModuleRegistry::new();
    driver_registry
        .register(StaticAsusDiscoveryDriver { device: discovered })
        .expect("static ASUS discovery driver should register");

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime_with_registry_and_layout(
        DeviceRegistry::new(),
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        Some(driver_registry),
        None,
        legacy_asus_dram_layout(),
        HashSet::new(),
    );
    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(CountingBackend {
            expected_device_id: device_id,
            connect_count: Arc::clone(&connect_count),
            disconnect_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }));
    }

    let scan = execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![DiscoveryTarget::driver("asus")],
        Duration::from_millis(50),
    );
    tokio::pin!(scan);
    let renderer = runtime.layout.layout_publication_test_executor();
    let result = timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                result = &mut scan => break result,
                () = tokio::time::sleep(Duration::from_millis(1)) => {
                    renderer
                        .execute_next_layout_publication()
                        .await
                        .expect("layout publication should succeed");
                }
            }
        }
    })
    .await
    .expect("discovery scan should not deadlock on layout publication");

    assert_eq!(result.new_devices.len(), 1);
    assert_eq!(
        runtime.layout.current().zones[0].device_id,
        current_layout_device_id,
        "the complete sweep should migrate the active layout binding"
    );
    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "the migrated active layout should connect the device in the same sweep"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Connected)
    );
}

static STATIC_PUSH2_DISCOVERY_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "push2",
    "Static Push 2 Discovery",
    DriverTransportKind::Usb,
    true,
    false,
);

static STATIC_CORSAIR_DISCOVERY_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "corsair",
    "Static Corsair Discovery",
    DriverTransportKind::Usb,
    true,
    false,
);

struct StaticUsbDiscoveryDriver {
    descriptor: &'static DriverDescriptor,
    device: DiscoveredDevice,
}

impl DriverModule for StaticUsbDiscoveryDriver {
    fn descriptor(&self) -> &'static DriverDescriptor {
        self.descriptor
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl DiscoveryCapability for StaticUsbDiscoveryDriver {
    async fn discover(
        &self,
        _host: &dyn DriverHost,
        _request: &DiscoveryRequest,
        _config: DriverConfigView<'_>,
    ) -> Result<DiscoveryBatch, DriverError> {
        Ok(DiscoveryBatch::complete([self.device.clone()]))
    }
}

fn driver_scoped_usb_device(
    driver: &str,
    name: &str,
    fingerprint: &str,
    claim: Option<PortableIdentityClaim>,
) -> DiscoveredDevice {
    let fingerprint = DeviceFingerprint::from_persisted(fingerprint.to_owned());
    let mut info = usb_device_info();
    info.id = fingerprint.stable_device_id();
    name.clone_into(&mut info.name);
    info.family = DeviceFamily::new(driver, name);
    info.model = None;
    info.origin = DeviceOrigin::native(driver, "usb", ConnectionType::Usb);
    DiscoveredDevice {
        fingerprint,
        connect_behavior: DiscoveryConnectBehavior::Deferred,
        info,
        metadata: HashMap::new(),
        claim,
    }
}

fn stable_device_id(fingerprint: &str) -> DeviceId {
    DeviceFingerprint::from_persisted(fingerprint.to_owned()).stable_device_id()
}

fn display_surface_zone(name: &str, device_id: DeviceId, layers: Vec<SceneLayer>) -> Zone {
    let mut layout = empty_layout();
    layout.id = format!("zone-{name}");
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: screen_zone_id(device_id),
        name: name.to_owned(),
        description: Some(format!("Screen surface for {name}")),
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

/// A scene event reduced to what observers act on.
#[derive(Debug, PartialEq, Eq)]
enum SceneEventShape {
    Zone(ZoneId, ZoneRole, ZoneChangeKind),
    Library(SceneLibraryChangeKind, Option<String>),
    LayerStack(ZoneId),
}

fn drain_scene_events(
    receiver: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
    scene_id: SceneId,
) -> Vec<SceneEventShape> {
    let mut seen = Vec::new();
    while let Ok(timestamped) = receiver.try_recv() {
        match timestamped.event {
            HypercolorEvent::ZoneChanged {
                scene_id: event_scene,
                zone_id,
                role,
                kind,
            } if event_scene == scene_id => seen.push(SceneEventShape::Zone(zone_id, role, kind)),
            HypercolorEvent::SceneLibraryChanged {
                scene_id: event_scene,
                kind,
                name,
            } if event_scene == scene_id => seen.push(SceneEventShape::Library(kind, name)),
            HypercolorEvent::LayerStackChanged {
                scene_id: event_scene,
                zone_id,
                ..
            } if event_scene == scene_id => seen.push(SceneEventShape::LayerStack(zone_id)),
            _ => {}
        }
    }
    seen
}

fn display_zones_targeting(scene: &Scene, device_id: DeviceId) -> Vec<&Zone> {
    scene
        .zones
        .iter()
        .filter(|zone| {
            zone.display_target
                .as_ref()
                .is_some_and(|target| target.device_id == device_id)
        })
        .collect()
}

async fn run_complete_sweep(runtime: &TestDiscoveryRuntime, targets: Vec<DiscoveryTarget>) {
    let scan = execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        targets,
        Duration::from_millis(50),
    );
    tokio::pin!(scan);
    let renderer = runtime.layout.layout_publication_test_executor();
    timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                result = &mut scan => break result,
                () = tokio::time::sleep(Duration::from_millis(1)) => {
                    renderer
                        .execute_next_layout_publication()
                        .await
                        .expect("layout publication should succeed");
                }
            }
        }
    })
    .await
    .expect("discovery scan should not deadlock on layout publication");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the fixture reproduces the whole persisted scene shape it migrates"
)]
async fn complete_sweep_moves_display_zones_off_identities_minted_before_driver_scoping() {
    // Before fingerprints carried a driver segment, these displays hashed
    // to different physical ids, while their layout ids read the same in
    // both encodings. The scene below is the shape such a rig was left in:
    // display zones authored against the old ids, the LCD's carrying its
    // face, plus empty surfaces minted for the ids discovery reports now.
    const LEGACY_PUSH2: &str = "usb:2982:1967:001-12";
    const CURRENT_PUSH2: &str = "usb:push2:2982:1967:001-12";
    const LEGACY_LCD: &str = "usb:1b1c:0c4e:A6B9T350013K7T";
    const CURRENT_LCD: &str = "usb:corsair:1b1c:0c4e:A6B9T350013K7T";

    let mut serials = SerialNormalizerRegistry::new();
    serials.register(
        0x1b1c,
        0x0c4e,
        ReviewedSerial::new(SerialNormalization::TrimmedAscii, "fixture"),
    );
    let lcd_claim =
        PortableIdentityClaim::usb_serial(0x1b1c, 0x0c4e, "A6B9T350013K7T", "1-12", &serials)
            .expect("fixture LCD serial should be claimable");
    let mut driver_registry = DriverModuleRegistry::new();
    driver_registry
        .register(StaticUsbDiscoveryDriver {
            descriptor: &STATIC_PUSH2_DISCOVERY_DRIVER,
            device: driver_scoped_usb_device("push2", "Ableton Push 2", CURRENT_PUSH2, None),
        })
        .expect("static Push 2 discovery driver should register");
    driver_registry
        .register(StaticUsbDiscoveryDriver {
            descriptor: &STATIC_CORSAIR_DISCOVERY_DRIVER,
            device: driver_scoped_usb_device(
                "corsair",
                "Corsair iCUE LINK LCD",
                CURRENT_LCD,
                Some(lcd_claim),
            ),
        })
        .expect("static Corsair discovery driver should register");

    let face = SceneLayer::from_effect(
        SceneLayerId::new(),
        EffectId::new(uuid::Uuid::from_u128(
            0x15b2_f828_b3f7_4712_9c52_3966_e2e1_9614,
        )),
        HashMap::from([(
            "heroFont".to_owned(),
            hypercolor_types::control::ControlValue::Enum("Space Grotesk".to_owned()),
        )]),
        HashMap::new(),
        None,
    );
    let face_id = face.id;
    let mut scene = make_scene("Studio Session");
    scene.zones = vec![
        display_surface_zone("Ableton Push 2", stable_device_id(LEGACY_PUSH2), Vec::new()),
        display_surface_zone(
            "Corsair iCUE LINK LCD",
            stable_device_id(LEGACY_LCD),
            vec![face],
        ),
        display_surface_zone(
            "Ableton Push 2",
            stable_device_id(CURRENT_PUSH2),
            Vec::new(),
        ),
        display_surface_zone(
            "Corsair iCUE LINK LCD",
            stable_device_id(CURRENT_LCD),
            Vec::new(),
        ),
    ];
    let scene_id = scene.id;
    let legacy_push2_zone_id = scene.zones[0].id;
    let legacy_lcd_zone_id = scene.zones[1].id;
    let current_lcd_zone_id = scene.zones[3].id;
    let mut manager = SceneManager::with_default_layout(empty_layout());
    scene.zones.extend(rig::blank_looks(manager.zone_records()));
    manager
        .create(scene)
        .expect("fixture scene should be valid");
    manager
        .activate(&scene_id, None)
        .expect("fixture scene should activate");

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let state_dir = temp_dir.path();
    let mut runtime = make_runtime_with_registry_and_layout(
        DeviceRegistry::new(),
        Arc::new(Mutex::new(DeviceLifecycleManager::new())),
        state_dir.join("layouts.json"),
        state_dir.join("runtime-state.json"),
        Some(driver_registry),
        None,
        empty_layout(),
        HashSet::new(),
    );
    let scenes = SceneService::with_temporary_store(manager, Arc::clone(&runtime.event_bus))
        .expect("durable scene store should open");
    runtime.runtime.layout = LayoutContext::new_test_context(
        HashMap::new(),
        state_dir.join("layouts.json"),
        HashMap::new(),
        state_dir.join("layout-auto-exclusions.json"),
        SpatialService::new(SpatialEngine::new(empty_layout())),
        scenes.clone(),
        SceneTransactionQueue::default(),
        state_dir.join("runtime-state.json"),
    );
    let journal_path = state_dir.join("device-binding-migration.json");
    runtime.runtime.binding_migration = Arc::new(DeviceBindingMigrationContext::new(
        runtime.runtime.layout.clone(),
        Arc::clone(&runtime.runtime.logical_devices),
        state_dir.join("logical-devices.json"),
        Arc::clone(&runtime.runtime.attachment_profiles),
        runtime.runtime.device_settings.clone(),
        Arc::new(RwLock::new(
            DisplayPreferencesStore::new(state_dir.join("display-preferences.json"))
                .expect("display preference store"),
        )),
        journal_path.clone(),
    ));
    let targets = vec![
        DiscoveryTarget::driver("push2"),
        DiscoveryTarget::driver("corsair"),
    ];
    let revision_before = scenes.revision();
    let mut events = runtime.event_bus.subscribe_all();

    run_complete_sweep(&runtime, targets.clone()).await;

    let migrated = scenes.snapshot().await;
    let scene = migrated.get(&scene_id).expect("migrated scene");
    assert!(scene.validate().is_ok(), "{:?}", scene.validate());
    assert_eq!(
        scene
            .zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Display)
            .count(),
        2,
        "one display zone per physical display"
    );
    assert!(display_zones_targeting(scene, stable_device_id(LEGACY_PUSH2)).is_empty());
    assert!(display_zones_targeting(scene, stable_device_id(LEGACY_LCD)).is_empty());
    let [lcd] = display_zones_targeting(scene, stable_device_id(CURRENT_LCD))[..] else {
        panic!("the LCD should keep exactly one display zone");
    };
    assert_eq!(
        lcd.id, current_lcd_zone_id,
        "the zone carrying the face takes the live LCD's id"
    );
    assert_eq!(
        lcd.layers.iter().map(|layer| layer.id).collect::<Vec<_>>(),
        vec![face_id],
        "the face moves to the live LCD intact"
    );
    assert_eq!(
        display_zones_targeting(scene, stable_device_id(CURRENT_PUSH2)).len(),
        1
    );
    assert_eq!(
        scenes.revision(),
        revision_before + 1,
        "the migration publishes as exactly one scene commit"
    );
    assert_eq!(
        drain_scene_events(&mut events, scene_id),
        vec![
            SceneEventShape::Zone(
                current_lcd_zone_id,
                ZoneRole::Display,
                ZoneChangeKind::Updated
            ),
            SceneEventShape::Zone(
                legacy_push2_zone_id,
                ZoneRole::Display,
                ZoneChangeKind::Removed
            ),
            SceneEventShape::Zone(
                legacy_lcd_zone_id,
                ZoneRole::Display,
                ZoneChangeKind::Removed
            ),
            SceneEventShape::Library(
                SceneLibraryChangeKind::Updated,
                Some("Studio Session".to_owned())
            ),
        ],
        "the migration commit announces every zone it moved or collapsed"
    );
    let journal: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&journal_path).expect("migration journal should be written"),
    )
    .expect("migration journal should parse");
    assert!(
        journal["remaps"].is_null(),
        "a published migration clears its journal: {journal}"
    );

    let settled_revision = scenes.revision();
    let settled = scene.clone();
    run_complete_sweep(&runtime, targets).await;

    assert_eq!(
        scenes.revision(),
        settled_revision,
        "a second sweep has nothing left to migrate"
    );
    assert_eq!(drain_scene_events(&mut events, scene_id), Vec::new());
    assert_eq!(scenes.snapshot().await.get(&scene_id), Some(&settled));
}

#[tokio::test]
async fn sync_active_layout_for_renderable_devices_skips_excluded_devices() {
    let device_registry = DeviceRegistry::new();
    let info = usb_device_info();
    let device_id = device_registry.add(info.clone()).await;
    assert_eq!(device_id, info.id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Connected)
            .await,
        "device registry state should update"
    );

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let layout_device_id = {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("lifecycle should accept connected transition");
        lifecycle
            .layout_device_id_for(device_id)
            .map(ToOwned::to_owned)
            .expect("connected device should have a canonical layout ID")
    };

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layouts_path = temp_dir.path().join("layouts.json");
    let runtime = make_runtime_with_layout(
        device_registry,
        lifecycle_manager,
        layouts_path.clone(),
        temp_dir.path().join("runtime-state.json"),
        empty_layout(),
        HashSet::from([layout_device_id.clone()]),
    );

    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.map_device(layout_device_id.clone(), "usb", device_id);
    }
    sync_active_layout_for_renderable_devices(&runtime, None).await;

    let layout = runtime.layout.current();
    assert!(
        layout.zones.is_empty(),
        "excluded devices must not be reconciled back into the active layout"
    );

    let persisted_layouts = hypercolor_daemon::layout_store::load(&layouts_path)
        .expect("persisted layouts should remain readable");
    assert!(
        persisted_layouts.is_empty(),
        "skipping excluded devices should not persist any synthetic layout changes"
    );
}

#[tokio::test]
async fn sync_active_layout_for_renderable_devices_does_not_auto_adopt_new_devices() {
    let device_registry = DeviceRegistry::new();
    let info = usb_device_info();
    let device_id = device_registry.add(info.clone()).await;
    assert_eq!(device_id, info.id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Connected)
            .await,
        "device registry state should update"
    );

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let layout_device_id = {
        let mut lifecycle = lifecycle_manager.lock().await;
        let _ = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .on_connected(device_id)
            .expect("lifecycle should accept connected transition");
        lifecycle
            .layout_device_id_for(device_id)
            .map(ToOwned::to_owned)
            .expect("connected device should have a canonical layout ID")
    };

    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layouts_path = temp_dir.path().join("layouts.json");
    let runtime = make_runtime(
        device_registry,
        lifecycle_manager,
        layouts_path.clone(),
        temp_dir.path().join("runtime-state.json"),
    );

    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.map_device(layout_device_id, "usb", device_id);
    }

    sync_active_layout_for_renderable_devices(&runtime, None).await;

    let layout = runtime.layout.current();
    assert!(
        layout.zones.is_empty(),
        "newly discovered devices must not be auto-adopted into the active layout"
    );

    let persisted_layouts = hypercolor_daemon::layout_store::load(&layouts_path)
        .expect("persisted layouts should remain readable");
    assert!(
        persisted_layouts.is_empty(),
        "discovery should not persist layout changes for unmapped devices"
    );
}

#[tokio::test]
async fn sync_active_layout_connectivity_keeps_layout_inactive_devices_disconnected() {
    let device_registry = DeviceRegistry::new();
    let info = mock_device_info();
    let fingerprint = DeviceFingerprint::from_persisted("mock:layout-device".to_owned());
    let device_id = device_registry
        .add_with_fingerprint(info.clone(), fingerprint)
        .await;
    assert_eq!(device_id, info.id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
    );

    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let disconnect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(CountingBackend {
            expected_device_id: device_id,
            connect_count: Arc::clone(&connect_count),
            disconnect_count: Arc::clone(&disconnect_count),
        }));
    }

    sync_active_layout_connectivity(&runtime, None).await;

    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "layout-inactive devices should not be connected"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Known)
    );
}

#[tokio::test]
async fn sync_active_layout_connectivity_primes_backend_from_registry_metadata() {
    let device_registry = DeviceRegistry::new();
    let info = mock_device_info();
    let fingerprint = DeviceFingerprint::from_persisted("mock:cache-primed-device".to_owned());
    let metadata = HashMap::from([("descriptor".to_owned(), "cached".to_owned())]);
    let device_id = device_registry
        .add_with_fingerprint_and_metadata(info.clone(), fingerprint.clone(), metadata)
        .await;
    assert_eq!(device_id, info.id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&layout_device_id),
        HashSet::new(),
    );

    let adopt_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(CachePrimingBackend {
            expected_device_id: device_id,
            expected_fingerprint: fingerprint.clone(),
            cached: AtomicBool::new(false),
            adopt_count: Arc::clone(&adopt_count),
            connect_count: Arc::clone(&connect_count),
        }));
    }

    sync_active_layout_connectivity(&runtime, None).await;

    assert!(
        adopt_count.load(std::sync::atomic::Ordering::Relaxed) >= 1,
        "backend should adopt canonical discovery metadata before connect"
    );
    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "primed backend should connect once"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Connected)
    );
}

/// A backend that learns how long a device's connect takes from the
/// discovery metadata it adopts, the way the USB backend finds a descriptor.
struct AdoptedPolicyBackend {
    adopted: AtomicBool,
    connect_takes: Duration,
    adopted_budget: Duration,
}

#[async_trait::async_trait]
impl DeviceBackend for AdoptedPolicyBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".to_owned(),
            name: "Adopted Policy Backend".to_owned(),
            description: "Knows its connect budget only after adoption".to_owned(),
        }
    }

    fn lifecycle_policy(
        &self,
        _device: &DeviceInfo,
    ) -> hypercolor_driver_api::DeviceLifecyclePolicy {
        let policy = hypercolor_driver_api::DeviceLifecyclePolicy::default();
        if self.adopted.load(Ordering::Acquire) {
            policy.with_connect_timeout(self.adopted_budget)
        } else {
            policy
        }
    }

    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        self.adopted.store(true, Ordering::Release);
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        tokio::time::sleep(self.connect_takes).await;
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        let _ = (id, colors);
        Ok(())
    }
}

/// The connect budget has to be the one the backend gives once it has
/// adopted the device. Read any earlier, a connect that outlasts the
/// default budget is timed out on the device's first connect.
#[tokio::test(start_paused = true)]
async fn a_first_connect_runs_under_the_budget_the_backend_gives_after_adoption() {
    let device_registry = DeviceRegistry::new();
    let info = mock_device_info();
    let fingerprint = DeviceFingerprint::from_persisted("mock:slow-first-connect".to_owned());
    let device_id = device_registry
        .add_with_fingerprint(info.clone(), fingerprint.clone())
        .await;

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&layout_device_id),
        HashSet::new(),
    );

    let default_budget = hypercolor_driver_api::DeviceLifecyclePolicy::DEFAULT_CONNECT_TIMEOUT;
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(AdoptedPolicyBackend {
            adopted: AtomicBool::new(false),
            connect_takes: default_budget + Duration::from_secs(3),
            adopted_budget: default_budget + Duration::from_secs(10),
        }));
    }

    sync_active_layout_connectivity(&runtime, None).await;

    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Connected),
        "a connect longer than the default budget finished under the adopted one"
    );
}

#[tokio::test]
async fn sync_active_layout_connectivity_disconnects_devices_removed_from_layout() {
    let device_registry = DeviceRegistry::new();
    let info = mock_device_info();
    let fingerprint = DeviceFingerprint::from_persisted("mock:layout-device".to_owned());
    let device_id = device_registry
        .add_with_fingerprint(info.clone(), fingerprint.clone())
        .await;
    assert_eq!(device_id, info.id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let mut runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&layout_device_id),
        HashSet::new(),
    );

    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let disconnect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(CountingBackend {
            expected_device_id: device_id,
            connect_count: Arc::clone(&connect_count),
            disconnect_count: Arc::clone(&disconnect_count),
        }));
    }

    sync_active_layout_connectivity(&runtime, None).await;
    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "active layout targets should connect the device"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Connected)
    );

    install_active_layout(&mut runtime, empty_layout(), temp_dir.path());

    sync_active_layout_connectivity(&runtime, None).await;
    assert_eq!(
        disconnect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "removing the device from the active layout should disconnect it"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Known)
    );
}

#[tokio::test]
async fn sync_active_layout_connectivity_cleans_logical_routes_when_disconnect_fails() {
    let device_registry = DeviceRegistry::new();
    let info = mock_device_info();
    let fingerprint = DeviceFingerprint::from_persisted("mock:segmented-device".to_owned());
    let device_id = device_registry
        .add_with_fingerprint(info.clone(), fingerprint.clone())
        .await;
    assert_eq!(device_id, info.id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let physical_layout_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let segment_layout_id = format!("{physical_layout_id}:segment");
    let mut runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&segment_layout_id),
        HashSet::new(),
    );

    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let disconnect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(FailingDisconnectBackend {
            expected_device_id: device_id,
            connect_count: Arc::clone(&connect_count),
            disconnect_count: Arc::clone(&disconnect_count),
        }));
    }

    {
        let mut logical_devices = runtime.logical_devices.write().await;
        logical_devices.insert(
            segment_layout_id.clone(),
            LogicalDevice {
                id: segment_layout_id.clone(),
                physical_device_id: device_id,
                name: "Segment".to_owned(),
                led_start: 0,
                led_count: info.total_led_count(),
                enabled: true,
                kind: LogicalDeviceKind::Segment,
            },
        );
    }
    sync_active_layout_connectivity(&runtime, None).await;

    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "active logical segment should connect the physical device"
    );

    {
        let layout = runtime.layout.current();
        let zone_colors = vec![ZoneColors {
            zone_id: "zone_main".to_owned(),
            colors: vec![[12, 34, 56]; usize::try_from(info.total_led_count()).unwrap_or_default()],
        }];
        let mut manager = runtime.backend_manager.lock().await;
        let stats = manager.write_frame(&zone_colors, &layout);
        assert_eq!(stats.devices_written, 1);
        assert_eq!(manager.mapped_device_count(), 1);
        assert_eq!(manager.debug_snapshot().queue_count, 1);
    }

    install_active_layout(&mut runtime, empty_layout(), temp_dir.path());

    sync_active_layout_connectivity(&runtime, None).await;

    assert_eq!(
        disconnect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "removing the logical segment from the active layout should disconnect the device"
    );
    assert_eq!(
        lifecycle_manager.lock().await.state(device_id),
        Some(DeviceState::Known)
    );
    {
        let manager = runtime.backend_manager.lock().await;
        assert_eq!(manager.mapped_device_count(), 0);
        assert_eq!(manager.debug_snapshot().queue_count, 0);
    }
}

#[tokio::test]
async fn sync_active_layout_connectivity_only_applies_host_attachment_profiles_for_opt_in_backends()
{
    let device_registry = DeviceRegistry::new();
    let info = prism_s_device_info_with_backend("mock");
    let fingerprint = DeviceFingerprint::from_persisted("usb:external-prism".to_owned());
    let device_id = device_registry
        .add_with_fingerprint(info.clone(), fingerprint.clone())
        .await;
    assert_eq!(device_id, info.id);

    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&layout_device_id),
        HashSet::new(),
    );

    let connect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let disconnect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let mut manager = runtime.backend_manager.lock().await;
        manager.register_backend(Arc::new(CountingBackend {
            expected_device_id: device_id,
            connect_count: Arc::clone(&connect_count),
            disconnect_count: Arc::clone(&disconnect_count),
        }));
    }

    sync_active_layout_connectivity(&runtime, None).await;

    assert_eq!(
        connect_count.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "active layout targets should still connect through the custom backend"
    );
    assert!(
        runtime
            .usb_protocol_configs
            .config(device_id)
            .await
            .is_none(),
        "HAL USB protocol config must only be applied by backends that opt in"
    );
}

thread_local! {
    /// The warnings logged on this thread. Every test runs on its own.
    static CAPTURED_WARNINGS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct ThreadWarnings;

impl std::io::Write for ThreadWarnings {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        CAPTURED_WARNINGS.with_borrow_mut(|captured| captured.extend_from_slice(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Start collecting the warnings this test logs.
///
/// One subscriber serves the whole process. With a subscriber set for this
/// thread alone, another test that reaches a log line first finds nobody
/// listening on its own thread, and tracing caches that answer for every
/// thread.
fn capture_warnings() {
    static SUBSCRIBER: std::sync::Once = std::sync::Once::new();
    SUBSCRIBER.call_once(|| {
        tracing_subscriber::fmt()
            .with_writer(|| ThreadWarnings)
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .init();
        // Lines reached while the subscriber was being installed.
        tracing::callsite::rebuild_interest_cache();
    });
    CAPTURED_WARNINGS.with_borrow_mut(Vec::clear);
}

fn captured_warnings() -> String {
    CAPTURED_WARNINGS
        .with_borrow(|captured| String::from_utf8(captured.clone()))
        .expect("captured logs should be UTF-8")
}

/// Connect a device whose backend always refuses, with `running` as the
/// host's process list (`None` leaves the store unscanned), and return the
/// warnings the attempt logged along with the store afterwards.
async fn failed_connect(
    running: Option<&[&str]>,
) -> (String, hypercolor_core::device::SoftwareConflictStore) {
    let info = mock_device_info();
    let mut backend = hypercolor_core::device::mock::MockDeviceBackend::new().with_device(
        &hypercolor_core::device::mock::MockDeviceConfig {
            name: info.name.clone(),
            led_count: 16,
            topology: LedTopology::Strip {
                count: 16,
                direction: StripDirection::LeftToRight,
            },
            id: Some(info.id),
        },
    );
    backend.fail_connect = true;

    let device_registry = DeviceRegistry::new();
    let fingerprint = DeviceFingerprint::from_persisted("mock:held-device".to_owned());
    device_registry
        .add_with_fingerprint_and_metadata(info.clone(), fingerprint.clone(), HashMap::new())
        .await;
    let lifecycle_manager = Arc::new(Mutex::new(DeviceLifecycleManager::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let layout_device_id =
        DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));
    let runtime = make_runtime_with_layout(
        device_registry,
        Arc::clone(&lifecycle_manager),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        layout_with_device(&layout_device_id),
        HashSet::new(),
    );
    runtime
        .backend_manager
        .lock()
        .await
        .register_backend(Arc::new(backend));
    if let Some(running) = running {
        runtime
            .software_conflicts
            .record(&hypercolor_types::host_software::HostInventory::Listed(
                hypercolor_types::host_software::HostSoftwareSnapshot {
                    processes: running
                        .iter()
                        .map(|name| hypercolor_types::host_software::HostProcess::named(*name))
                        .collect(),
                    services: Vec::new(),
                },
            ));
    }

    capture_warnings();
    sync_active_layout_connectivity(&runtime, None).await;
    (captured_warnings(), runtime.software_conflicts.clone())
}

async fn failed_connect_warnings(running: &[&str]) -> String {
    failed_connect(Some(running)).await.0
}

#[tokio::test]
async fn a_failed_connect_names_the_competing_software() {
    let warnings = failed_connect_warnings(&["SignalRgb.exe", "explorer.exe"]).await;
    assert!(
        warnings.contains("lifecycle connect action failed"),
        "the connect should have failed: {warnings}"
    );
    assert!(
        warnings.contains("other RGB software may be holding this device"),
        "the failure should name the rival: {warnings}"
    );
    assert!(warnings.contains("SignalRGB is running and may be holding this device"));
}

#[tokio::test]
async fn a_failed_connect_with_nothing_competing_adds_no_hint() {
    let warnings = failed_connect_warnings(&["explorer.exe"]).await;
    assert!(warnings.contains("lifecycle connect action failed"));
    assert!(!warnings.contains("other RGB software may be holding this device"));
}

#[tokio::test]
async fn a_failed_connect_before_the_first_scan_scans_inline() {
    let (warnings, store) = failed_connect(None).await;
    assert!(warnings.contains("lifecycle connect action failed"));
    assert!(
        store.status().scanned,
        "the failure path scans rather than hinting from an empty record"
    );
}

static LANE_SLOW_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "lane_slow",
    "Lane Slow Discovery",
    DriverTransportKind::Network,
    true,
    false,
);

static LANE_QUICK_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "lane_quick",
    "Lane Quick Discovery",
    DriverTransportKind::Bridge,
    true,
    false,
);

static LANE_FAILING_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "lane_failing",
    "Lane Failing Discovery",
    DriverTransportKind::Network,
    true,
    false,
);

static LANE_NETWORK_DRIVER: DriverDescriptor = DriverDescriptor::new(
    "lane_network",
    "Lane Network Discovery",
    DriverTransportKind::Network,
    true,
    false,
);

/// Discovery driver for lane tests: reports `devices`, optionally waits
/// for a release first, or fails outright.
#[derive(Clone)]
struct LaneDiscoveryDriver {
    descriptor: &'static DriverDescriptor,
    devices: Arc<StdMutex<Vec<DiscoveredDevice>>>,
    present: Arc<StdMutex<Vec<DeviceFingerprint>>>,
    gaps: Arc<StdMutex<Vec<CoverageGap>>>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    started: Arc<Semaphore>,
    release: Option<Arc<Semaphore>>,
    /// Busy-waits inside one poll, without yielding to Tokio, until set.
    spin_until: Option<Arc<AtomicBool>>,
    spun_out: Arc<AtomicBool>,
    fail: bool,
}

impl LaneDiscoveryDriver {
    fn new(descriptor: &'static DriverDescriptor) -> Self {
        Self {
            descriptor,
            devices: Arc::default(),
            present: Arc::default(),
            gaps: Arc::default(),
            calls: Arc::default(),
            started: Arc::new(Semaphore::new(0)),
            release: None,
            spin_until: None,
            spun_out: Arc::default(),
            fail: false,
        }
    }

    fn spinning(mut self) -> Self {
        self.spin_until = Some(Arc::default());
        self
    }

    fn blocking(mut self) -> Self {
        self.release = Some(Arc::new(Semaphore::new(0)));
        self
    }

    fn failing(mut self) -> Self {
        self.fail = true;
        self
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Acquire)
    }

    fn report(&self, devices: Vec<DiscoveredDevice>) {
        *self
            .devices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = devices;
    }

    fn report_present(&self, fingerprints: Vec<DeviceFingerprint>) {
        *self
            .present
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = fingerprints;
    }

    fn report_gaps(&self, gaps: Vec<CoverageGap>) {
        *self
            .gaps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = gaps;
    }

    async fn wait_started(&self) {
        timeout(Duration::from_secs(2), self.started.acquire())
            .await
            .expect("lane discovery should start")
            .expect("lane start semaphore should stay open")
            .forget();
    }
}

impl DriverModule for LaneDiscoveryDriver {
    fn descriptor(&self) -> &'static DriverDescriptor {
        self.descriptor
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl DiscoveryCapability for LaneDiscoveryDriver {
    async fn discover(
        &self,
        _host: &dyn DriverHost,
        _request: &DiscoveryRequest,
        _config: DriverConfigView<'_>,
    ) -> Result<DiscoveryBatch, DriverError> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        self.started.add_permits(1);
        if let Some(release) = &self.release {
            Arc::clone(release)
                .acquire_owned()
                .await
                .expect("lane release semaphore should stay open")
                .forget();
        }
        if let Some(release) = &self.spin_until {
            while !release.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            self.spun_out.store(true, Ordering::Release);
        }
        if self.fail {
            return Err(DriverError::discovery("scanner offline"));
        }
        let devices = self
            .devices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let present = self
            .present
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let observations = devices
            .into_iter()
            .map(DiscoveryObservation::Device)
            .chain(present.into_iter().map(DiscoveryObservation::Present))
            .collect();
        let gaps = self
            .gaps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        Ok(DiscoveryBatch::new(observations, gaps))
    }
}

fn lane_device(driver: &'static DriverDescriptor, unit: &str) -> DiscoveredDevice {
    let fingerprint = DeviceFingerprint::from_persisted(format!("bridge:{}:{unit}", driver.id));
    let mut info = mock_device_info();
    info.id = fingerprint.stable_device_id();
    info.name = format!("{} {unit}", driver.display_name);
    info.family = DeviceFamily::new(driver.id, driver.display_name);
    info.origin = DeviceOrigin::new(driver.id, driver.id, driver.transport.clone());
    DiscoveredDevice {
        fingerprint,
        connect_behavior: DiscoveryConnectBehavior::Deferred,
        info,
        metadata: HashMap::new(),
        claim: None,
    }
}

/// Track `device` as connected, as an earlier scan would have left it.
async fn track_connected(runtime: &TestDiscoveryRuntime, device: &DiscoveredDevice) -> DeviceId {
    let id = runtime.device_registry.add_discovered(device.clone()).await;
    assert!(
        runtime
            .device_registry
            .set_state(&id, DeviceState::Connected)
            .await
    );
    let mut lifecycle = runtime.lifecycle_manager.lock().await;
    let _ = lifecycle.on_discovered(id, &device.info, None);
    lifecycle
        .on_connected(id)
        .expect("lifecycle should accept the connected transition");
    id
}

fn lane_runtime(
    temp_dir: &tempfile::TempDir,
    drivers: &[&LaneDiscoveryDriver],
) -> TestDiscoveryRuntime {
    let mut driver_registry = DriverModuleRegistry::new();
    for driver in drivers {
        driver_registry
            .register((*driver).clone())
            .expect("lane driver should register");
    }
    make_runtime_with_registry(
        DeviceRegistry::new(),
        Arc::new(Mutex::new(DeviceLifecycleManager::new())),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        Some(driver_registry),
        None,
    )
}

fn disconnected_ids(
    events: &mut tokio::sync::broadcast::Receiver<hypercolor_core::bus::TimestampedEvent>,
) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let HypercolorEvent::DeviceDisconnected { device_id, .. } = event.event {
            ids.push(device_id);
        }
    }
    ids
}

#[tokio::test]
async fn driver_scoped_scan_runs_beside_a_slow_full_scan() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let slow = LaneDiscoveryDriver::new(&LANE_SLOW_DRIVER).blocking();
    let quick = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&slow, &quick]);
    runtime.in_progress.store(false, Ordering::Release);
    let mut events = runtime.event_bus.subscribe_all();

    schedule_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![
            DiscoveryTarget::driver(LANE_SLOW_DRIVER.id),
            DiscoveryTarget::driver(LANE_QUICK_DRIVER.id),
        ],
        Duration::from_secs(10),
    );
    slow.wait_started().await;
    quick.wait_started().await;

    // A block arrives while the full scan still waits on the slow driver.
    let arrival = lane_device(&LANE_QUICK_DRIVER, "arrival");
    quick.report(vec![arrival.clone()]);
    runtime
        .driver_host
        .runtime()
        .request_discovery(LANE_QUICK_DRIVER.id)
        .await
        .expect("driver-scoped discovery should be scheduled");
    timeout(Duration::from_secs(2), async {
        while runtime
            .device_registry
            .get(&arrival.info.id)
            .await
            .is_none()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the driver-scoped scan adopts the arrival before the full scan ends");
    assert!(
        runtime.in_progress.load(Ordering::Acquire),
        "the full scan is still waiting on the slow driver"
    );
    assert_eq!(quick.calls(), 2);

    // The full scan finishes with its older view of the quick driver, and
    // must not retire what the newer lane scan adopted.
    slow.release
        .as_ref()
        .expect("slow driver blocks")
        .add_permits(1);
    timeout(Duration::from_secs(2), async {
        while runtime.in_progress.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the full scan finishes");
    assert!(
        runtime
            .device_registry
            .get(&arrival.info.id)
            .await
            .is_some()
    );
    assert!(
        !disconnected_ids(&mut events).contains(&arrival.info.id.to_string()),
        "the stale full scan retired a device the lane scan adopted"
    );
}

#[tokio::test]
async fn a_failing_scanner_does_not_keep_another_drivers_departure_connected() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let failing = LaneDiscoveryDriver::new(&LANE_FAILING_DRIVER).failing();
    let quick = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&failing, &quick]);

    let departed = track_connected(&runtime, &lane_device(&LANE_QUICK_DRIVER, "departed")).await;
    let unverified =
        track_connected(&runtime, &lane_device(&LANE_FAILING_DRIVER, "unverified")).await;

    let result = execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![
            DiscoveryTarget::driver(LANE_FAILING_DRIVER.id),
            DiscoveryTarget::driver(LANE_QUICK_DRIVER.id),
        ],
        Duration::from_secs(2),
    )
    .await;

    assert_eq!(result.vanished_devices, vec![departed.to_string()]);
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(unverified),
        Some(DeviceState::Connected),
        "a failed scan cannot prove its own devices left"
    );
    assert_ne!(
        runtime.lifecycle_manager.lock().await.state(departed),
        Some(DeviceState::Connected)
    );
}

async fn scan_lane_target(
    runtime: &TestDiscoveryRuntime,
    driver: &'static DriverDescriptor,
) -> DiscoveryScanResult {
    execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![DiscoveryTarget::driver(driver.id)],
        Duration::from_secs(2),
    )
    .await
}

fn dropped_send() -> CoverageGap {
    CoverageGap::SendFailed {
        target: "192.0.2.1:9".to_owned(),
    }
}

#[tokio::test]
async fn a_complete_empty_scan_retires_what_it_did_not_see() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let departed = track_connected(&runtime, &lane_device(&LANE_QUICK_DRIVER, "departed")).await;

    let result = scan_lane_target(&runtime, &LANE_QUICK_DRIVER).await;

    assert_eq!(result.vanished_devices, vec![departed.to_string()]);
    assert_eq!(result.scanners[0].status, "ok");
    assert!(result.scanners[0].gaps.is_empty());
}

#[tokio::test]
async fn a_live_network_device_rides_out_one_missed_scan() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_NETWORK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let strip = track_connected(&runtime, &lane_device(&LANE_NETWORK_DRIVER, "strip")).await;

    let first = scan_lane_target(&runtime, &LANE_NETWORK_DRIVER).await;

    assert!(
        first.vanished_devices.is_empty(),
        "one lost probe must not retire a device that is streaming"
    );
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(strip),
        Some(DeviceState::Connected)
    );
    assert_eq!(
        runtime
            .device_registry
            .get(&strip)
            .await
            .map(|tracked| tracked.state),
        Some(DeviceState::Connected)
    );

    let second = scan_lane_target(&runtime, &LANE_NETWORK_DRIVER).await;

    assert_eq!(
        second.vanished_devices,
        vec![strip.to_string()],
        "a second miss in a row retires it"
    );
    assert_ne!(
        runtime.lifecycle_manager.lock().await.state(strip),
        Some(DeviceState::Connected)
    );
}

#[tokio::test]
async fn a_partial_empty_scan_retires_nothing() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let unverified =
        track_connected(&runtime, &lane_device(&LANE_QUICK_DRIVER, "unverified")).await;
    driver.report_gaps(vec![dropped_send()]);

    let result = scan_lane_target(&runtime, &LANE_QUICK_DRIVER).await;

    assert!(result.vanished_devices.is_empty());
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(unverified),
        Some(DeviceState::Connected),
        "a partial scan cannot prove its own devices left"
    );
    assert_eq!(result.scanners[0].status, "partial");
    assert_eq!(
        result.scanners[0].gaps,
        vec![dropped_send().to_string()],
        "the API says what the scan may have missed"
    );
    assert_eq!(result.scanners[0].error, None);
}

#[tokio::test]
async fn a_device_gap_holds_only_that_device_and_its_siblings_still_retire() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let dead = lane_device(&LANE_QUICK_DRIVER, "dead");
    let dead_fingerprint = dead.fingerprint.clone();
    let held = track_connected(&runtime, &dead).await;
    let departed = track_connected(&runtime, &lane_device(&LANE_QUICK_DRIVER, "departed")).await;
    driver.report_gaps(vec![CoverageGap::DeviceUnverified {
        fingerprint: dead_fingerprint,
        reason: "did not answer".to_owned(),
    }]);

    let result = scan_lane_target(&runtime, &LANE_QUICK_DRIVER).await;

    assert_eq!(result.vanished_devices, vec![departed.to_string()]);
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(held),
        Some(DeviceState::Connected),
        "the device nobody could verify stays held"
    );
    assert_ne!(
        runtime.lifecycle_manager.lock().await.state(departed),
        Some(DeviceState::Connected)
    );
    assert_eq!(result.scanners[0].status, "partial");
    assert_eq!(result.scanners[0].gaps.len(), 1);
}

#[tokio::test]
async fn a_partial_scan_still_applies_what_it_saw() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let unverified =
        track_connected(&runtime, &lane_device(&LANE_QUICK_DRIVER, "unverified")).await;
    let fresh = lane_device(&LANE_QUICK_DRIVER, "fresh");
    let fresh_id = fresh.info.id;
    driver.report(vec![fresh]);
    driver.report_gaps(vec![dropped_send()]);

    let result = scan_lane_target(&runtime, &LANE_QUICK_DRIVER).await;

    assert_eq!(result.new_devices.len(), 1);
    assert!(result.vanished_devices.is_empty());
    assert!(runtime.device_registry.get(&fresh_id).await.is_some());
    assert_eq!(
        runtime.lifecycle_manager.lock().await.state(unverified),
        Some(DeviceState::Connected)
    );
}

#[tokio::test]
async fn presence_renews_a_device_without_touching_what_was_verified() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&temp_dir, &[&driver]);
    let mut device = lane_device(&LANE_QUICK_DRIVER, "renewed");
    device
        .metadata
        .insert("ip".to_owned(), "192.0.2.40".to_owned());
    let fingerprint = device.fingerprint.clone();
    let renewed = track_connected(&runtime, &device).await;
    let before = runtime
        .device_registry
        .get(&renewed)
        .await
        .expect("tracked device");
    driver.report_present(vec![
        fingerprint,
        DeviceFingerprint::from_persisted("bridge:lane_quick:untracked".to_owned()),
    ]);

    let result = scan_lane_target(&runtime, &LANE_QUICK_DRIVER).await;

    assert!(
        result.vanished_devices.is_empty(),
        "a complete scan that renewed the device must not retire it"
    );
    assert_eq!(result.new_devices.len(), 0, "unknown presence adds nothing");
    let after = runtime
        .device_registry
        .get(&renewed)
        .await
        .expect("tracked device");
    assert_eq!(after.info, before.info);
    assert_eq!(after.connect_behavior, before.connect_behavior);
    assert_eq!(
        runtime.device_registry.metadata_for_id(&renewed).await,
        Some(device.metadata)
    );
}

#[tokio::test]
async fn shutdown_joins_discovery_while_restore_retains_registry_writer() {
    let directory = tempfile::tempdir().expect("test directory");
    let driver = LaneDiscoveryDriver::new(&LANE_QUICK_DRIVER);
    let runtime = lane_runtime(&directory, &[&driver]);
    let guard = runtime
        .device_registry
        .prepare_output_settings(&HashMap::new(), HashMap::new())
        .await
        .expect("restore holds registry writer");
    runtime
        .driver_host
        .runtime()
        .request_discovery(LANE_QUICK_DRIVER.id)
        .await
        .expect("schedule scan");
    let target = DiscoveryTarget::driver(LANE_QUICK_DRIVER.id);
    timeout(Duration::from_secs(2), async {
        while !runtime.target_lanes.is_busy(&target) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("scan enters target lane");
    timeout(Duration::from_secs(2), runtime.target_lanes.shut_down())
        .await
        .expect("shutdown joins workers before restore releases its writer");
    assert_eq!(
        driver.calls(),
        0,
        "scanner never passed the guarded snapshot"
    );
    drop(guard);
    assert_eq!(runtime.device_registry.len().await, 0);
}

#[tokio::test]
async fn shutdown_stops_an_active_driver_scoped_scan_and_refuses_new_ones() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let slow = LaneDiscoveryDriver::new(&LANE_SLOW_DRIVER).blocking();
    let runtime = lane_runtime(&temp_dir, &[&slow]);
    slow.report(vec![lane_device(&LANE_SLOW_DRIVER, "late")]);

    runtime
        .driver_host
        .runtime()
        .request_discovery(LANE_SLOW_DRIVER.id)
        .await
        .expect("driver-scoped discovery should be scheduled");
    slow.wait_started().await;

    timeout(Duration::from_secs(2), runtime.target_lanes.shut_down())
        .await
        .expect("shutdown cancels and joins the active lane scan");

    // A release after shutdown must not let the cancelled scan apply.
    slow.release
        .as_ref()
        .expect("slow driver blocks")
        .add_permits(1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(runtime.device_registry.len().await, 0);

    let refused = runtime
        .driver_host
        .runtime()
        .request_discovery(LANE_SLOW_DRIVER.id)
        .await
        .expect_err("discovery requests are refused after shutdown");
    assert!(refused.to_string().contains("shut down"), "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(slow.calls(), 1);
}

struct ReleaseOnDrop(Arc<AtomicBool>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_waits_for_a_scanner_that_is_mid_work() {
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let busy = LaneDiscoveryDriver::new(&LANE_SLOW_DRIVER).spinning();
    let runtime = lane_runtime(&temp_dir, &[&busy]);
    busy.report(vec![lane_device(&LANE_SLOW_DRIVER, "late")]);

    runtime
        .driver_host
        .runtime()
        .request_discovery(LANE_SLOW_DRIVER.id)
        .await
        .expect("driver-scoped discovery should be scheduled");
    busy.wait_started().await;
    // Released on any exit, so a failed assertion cannot leave the spinner
    // holding a worker thread through runtime teardown.
    let _release = ReleaseOnDrop(Arc::clone(
        busy.spin_until.as_ref().expect("busy driver spins"),
    ));

    // The scanner is inside one poll, so no abort can stop it until it
    // returns; shutdown has to wait for it rather than leave it running.
    let lanes = Arc::clone(&runtime.target_lanes);
    let shutting_down = tokio::spawn(async move { lanes.shut_down().await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !shutting_down.is_finished(),
        "shutdown returned while a scanner was still running"
    );

    busy.spin_until
        .as_ref()
        .expect("busy driver spins")
        .store(true, Ordering::Release);
    timeout(Duration::from_secs(2), shutting_down)
        .await
        .expect("shutdown finishes once the scanner stops")
        .expect("shutdown task");
    assert!(busy.spun_out.load(Ordering::Acquire));

    // What the scanner returned after shutdown began is never applied.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(runtime.device_registry.len().await, 0);
}

#[tokio::test]
async fn a_sweep_does_not_reconnect_a_device_a_newer_lane_scan_retired() {
    // The ASUS DRAM stick is laid out under the identity minted before
    // driver scoping, so only the complete sweep's binding migration would
    // connect it.
    let asus = LaneDiscoveryDriver::new(&STATIC_ASUS_DISCOVERY_DRIVER);
    let slow = LaneDiscoveryDriver::new(&LANE_SLOW_DRIVER).blocking();
    let mut info = smbus_device_info("ASUS Aura DRAM (SMBus 0x73)");
    info.segments[0].name = "Lighting".to_owned();
    info.origin.backend_id = "mock".to_owned();
    let stick = DiscoveredDevice {
        fingerprint: DeviceFingerprint::from_persisted("smbus:asus:pawnio:i801:73".to_owned()),
        connect_behavior: DiscoveryConnectBehavior::AutoConnect,
        info,
        metadata: HashMap::new(),
        claim: None,
    };
    let stick_id = stick.info.id;
    asus.report(vec![stick]);

    let mut drivers = DriverModuleRegistry::new();
    drivers.register(asus.clone()).expect("asus driver");
    drivers.register(slow.clone()).expect("slow driver");
    let temp_dir = tempfile::tempdir().expect("tempdir should be created");
    let runtime = make_runtime_with_registry_and_layout(
        DeviceRegistry::new(),
        Arc::new(Mutex::new(DeviceLifecycleManager::new())),
        temp_dir.path().join("layouts.json"),
        temp_dir.path().join("runtime-state.json"),
        Some(drivers),
        None,
        legacy_asus_dram_layout(),
        HashSet::new(),
    );
    let connects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    runtime
        .backend_manager
        .lock()
        .await
        .register_backend(Arc::new(CountingBackend {
            expected_device_id: stick_id,
            connect_count: Arc::clone(&connects),
            disconnect_count: Arc::default(),
        }));
    let publications = runtime.layout.layout_publication_test_executor();

    // The complete sweep observes the stick, then waits on the slow driver.
    let sweep = tokio::spawn(execute_discovery_scan(
        runtime.runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        Arc::new(HypercolorConfig::default()),
        vec![
            DiscoveryTarget::driver(STATIC_ASUS_DISCOVERY_DRIVER.id),
            DiscoveryTarget::driver(LANE_SLOW_DRIVER.id),
        ],
        Duration::from_secs(2),
    ));
    slow.wait_started().await;
    timeout(Duration::from_secs(5), async {
        while runtime.device_registry.get(&stick_id).await.is_none() {
            publications
                .execute_next_layout_publication()
                .await
                .expect("layout publication");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the sweep observes the stick");

    // The stick leaves, and a lane scan of the ASUS target retires it.
    asus.report(Vec::new());
    let mut events = runtime.event_bus.subscribe_all();
    runtime
        .driver_host
        .runtime()
        .request_discovery(STATIC_ASUS_DISCOVERY_DRIVER.id)
        .await
        .expect("driver-scoped discovery should be scheduled");
    timeout(Duration::from_secs(5), async {
        while !disconnected_ids(&mut events).contains(&stick_id.to_string()) {
            publications
                .execute_next_layout_publication()
                .await
                .expect("layout publication");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the lane scan retires the departed stick");

    // The sweep finishes with its older view and migrates the binding; it
    // must not reconnect the stick the newer scan retired.
    slow.release
        .as_ref()
        .expect("slow driver blocks")
        .add_permits(1);
    timeout(Duration::from_secs(5), async {
        while !sweep.is_finished() {
            publications
                .execute_next_layout_publication()
                .await
                .expect("layout publication");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the sweep finishes");
    sweep.await.expect("sweep task");
    assert_eq!(
        connects.load(Ordering::Acquire),
        0,
        "the stale sweep reconnected a device a newer scan retired"
    );
}

/// Backend whose connects run in the background, as native SMBus ones do,
/// and wait at a gate the test opens. Disconnects can be gated too.
struct GatedBackgroundBackend {
    connect_started: Semaphore,
    connect_gate: Semaphore,
    disconnect_started: Semaphore,
    disconnect_gate: Option<Semaphore>,
    connected: AtomicBool,
    connects_finished: std::sync::atomic::AtomicUsize,
    disconnects_finished: std::sync::atomic::AtomicUsize,
    /// Backend calls in completion order.
    calls: StdMutex<Vec<&'static str>>,
}

impl GatedBackgroundBackend {
    fn new(gate_disconnects: bool) -> Self {
        Self {
            connect_started: Semaphore::new(0),
            connect_gate: Semaphore::new(0),
            disconnect_started: Semaphore::new(0),
            disconnect_gate: gate_disconnects.then(|| Semaphore::new(0)),
            connected: AtomicBool::new(false),
            connects_finished: std::sync::atomic::AtomicUsize::new(0),
            disconnects_finished: std::sync::atomic::AtomicUsize::new(0),
            calls: StdMutex::new(Vec::new()),
        }
    }

    fn record(&self, call: &'static str) {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call);
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn wait(semaphore: &Semaphore, what: &str) {
        timeout(Duration::from_secs(5), semaphore.acquire())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .expect("test semaphore should stay open")
            .forget();
    }
}

#[async_trait::async_trait]
impl DeviceBackend for GatedBackgroundBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "mock".into(),
            name: "Gated Background".into(),
            description: "Connects in the background behind a gate".into(),
        }
    }

    fn lifecycle_policy(
        &self,
        _device: &DeviceInfo,
    ) -> hypercolor_driver_api::DeviceLifecyclePolicy {
        hypercolor_driver_api::DeviceLifecyclePolicy::default()
            .with_connect_execution(hypercolor_driver_api::ConnectExecution::Background)
    }

    fn adopt_device(&self, _discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        self.connect_started.add_permits(1);
        self.connect_gate
            .acquire()
            .await
            .expect("connect gate should stay open")
            .forget();
        self.connected.store(true, Ordering::Release);
        self.record("connect");
        self.connects_finished.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<(), DeviceError> {
        self.disconnect_started.add_permits(1);
        if let Some(gate) = &self.disconnect_gate {
            gate.acquire()
                .await
                .expect("disconnect gate should stay open")
                .forget();
        }
        self.connected.store(false, Ordering::Release);
        self.record("disconnect");
        self.disconnects_finished.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        Ok(())
    }
}

struct GatedMigrationScenario {
    runtime: TestDiscoveryRuntime,
    asus: LaneDiscoveryDriver,
    stick: DiscoveredDevice,
    backend: Arc<GatedBackgroundBackend>,
    publications: hypercolor_daemon::LayoutPublicationTestExecutor,
    _temp_dir: tempfile::TempDir,
}

impl GatedMigrationScenario {
    /// Run a complete sweep whose binding migration starts a background
    /// connect for the ASUS stick, and wait until that connect is at the gate.
    async fn start(gate_disconnects: bool) -> Self {
        let asus = LaneDiscoveryDriver::new(&STATIC_ASUS_DISCOVERY_DRIVER);
        let slow = LaneDiscoveryDriver::new(&LANE_SLOW_DRIVER).blocking();
        let mut info = smbus_device_info("ASUS Aura DRAM (SMBus 0x73)");
        "Lighting".clone_into(&mut info.segments[0].name);
        "mock".clone_into(&mut info.origin.backend_id);
        let stick = DiscoveredDevice {
            fingerprint: DeviceFingerprint::from_persisted("smbus:asus:pawnio:i801:73".to_owned()),
            connect_behavior: DiscoveryConnectBehavior::AutoConnect,
            info,
            metadata: HashMap::new(),
            claim: None,
        };
        asus.report(vec![stick.clone()]);

        let mut drivers = DriverModuleRegistry::new();
        drivers.register(asus.clone()).expect("asus driver");
        drivers.register(slow.clone()).expect("slow driver");
        let temp_dir = tempfile::tempdir().expect("tempdir should be created");
        let runtime = make_runtime_with_registry_and_layout(
            DeviceRegistry::new(),
            Arc::new(Mutex::new(DeviceLifecycleManager::new())),
            temp_dir.path().join("layouts.json"),
            temp_dir.path().join("runtime-state.json"),
            Some(drivers),
            None,
            legacy_asus_dram_layout(),
            HashSet::new(),
        );
        let backend = Arc::new(GatedBackgroundBackend::new(gate_disconnects));
        runtime
            .backend_manager
            .lock()
            .await
            .register_backend(Arc::clone(&backend) as Arc<dyn DeviceBackend>);
        let publications = runtime.layout.layout_publication_test_executor();

        let sweep = tokio::spawn(execute_discovery_scan(
            runtime.runtime.clone(),
            Arc::clone(&runtime.driver_registry),
            Arc::clone(&runtime.driver_host),
            Arc::new(HypercolorConfig::default()),
            vec![
                DiscoveryTarget::driver(STATIC_ASUS_DISCOVERY_DRIVER.id),
                DiscoveryTarget::driver(LANE_SLOW_DRIVER.id),
            ],
            Duration::from_secs(2),
        ));
        slow.wait_started().await;
        slow.release
            .as_ref()
            .expect("slow driver blocks")
            .add_permits(1);
        let scenario = Self {
            runtime,
            asus,
            stick,
            backend,
            publications,
            _temp_dir: temp_dir,
        };
        scenario.pump_until(|| sweep.is_finished()).await;
        sweep.await.expect("sweep task");
        GatedBackgroundBackend::wait(
            &scenario.backend.connect_started,
            "the migration's background connect",
        )
        .await;
        scenario
    }

    fn target() -> DiscoveryTarget {
        DiscoveryTarget::driver(STATIC_ASUS_DISCOVERY_DRIVER.id)
    }

    /// Drive layout publications until `done` holds.
    async fn pump_until(&self, mut done: impl FnMut() -> bool) {
        timeout(Duration::from_secs(5), async {
            while !done() {
                self.publications
                    .execute_next_layout_publication()
                    .await
                    .expect("layout publication");
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out driving layout publications");
    }

    /// Drive layout publications until the stick reports `renderable`.
    async fn pump_until_stick_renderable(&self) {
        timeout(Duration::from_secs(5), async {
            loop {
                let state = self
                    .runtime
                    .device_registry
                    .get(&self.stick.info.id)
                    .await
                    .map(|tracked| tracked.state);
                if state.as_ref().is_some_and(DeviceState::is_renderable) {
                    return;
                }
                self.publications
                    .execute_next_layout_publication()
                    .await
                    .expect("layout publication");
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out waiting for the stick to connect");
    }

    /// Report the stick gone and wait until a lane scan retires it.
    async fn retire_stick(&self) {
        self.asus.report(Vec::new());
        let mut events = self.runtime.event_bus.subscribe_all();
        self.runtime
            .driver_host
            .runtime()
            .request_discovery(STATIC_ASUS_DISCOVERY_DRIVER.id)
            .await
            .expect("driver-scoped discovery should be scheduled");
        let stick = self.stick.info.id.to_string();
        let mut retired = false;
        self.pump_until(|| {
            retired |= disconnected_ids(&mut events).contains(&stick);
            retired
        })
        .await;
    }

    async fn mappings(&self) -> usize {
        self.runtime
            .backend_manager
            .lock()
            .await
            .routing_snapshot()
            .mappings
            .len()
    }
}

#[tokio::test]
async fn a_background_connect_does_not_map_a_device_a_newer_scan_retired() {
    let scenario = GatedMigrationScenario::start(false).await;
    scenario.retire_stick().await;
    assert_eq!(scenario.mappings().await, 0);

    // The old connect finishes afterwards; its teardown is the acknowledgment
    // that it reached the fence.
    scenario.backend.connect_gate.add_permits(1);
    let disconnects = &scenario.backend.disconnects_finished;
    scenario
        .pump_until(|| disconnects.load(Ordering::Acquire) == 1)
        .await;
    assert_eq!(
        scenario.mappings().await,
        0,
        "a stale background connect mapped a device a newer scan retired"
    );
    assert!(!scenario.backend.connected.load(Ordering::Acquire));
}

#[tokio::test]
async fn a_background_connect_does_not_publish_through_a_replaced_backend() {
    let scenario = GatedMigrationScenario::start(false).await;

    // The driver's config changes while the connect waits at the gate: the
    // lifecycle still wants the device, but its backend is gone.
    let retired = {
        let mut manager = scenario.runtime.backend_manager.lock().await;
        let retired = manager.unregister_backend("mock").expect("registered");
        manager.register_backend(Arc::new(
            hypercolor_core::device::mock::MockDeviceBackend::new(),
        ));
        retired
    };
    retired.retire().await.expect("retire");

    scenario.backend.connect_gate.add_permits(1);
    let disconnects = &scenario.backend.disconnects_finished;
    scenario
        .pump_until(|| disconnects.load(Ordering::Acquire) == 1)
        .await;

    assert_eq!(
        scenario.mappings().await,
        0,
        "a connect through a replaced backend mapped its device"
    );
    assert!(!scenario.backend.connected.load(Ordering::Acquire));
}

#[tokio::test]
async fn a_background_connect_maps_a_device_that_is_still_present() {
    let scenario = GatedMigrationScenario::start(false).await;

    scenario.backend.connect_gate.add_permits(1);
    scenario.pump_until_stick_renderable().await;
    assert_eq!(scenario.mappings().await, 1);
    assert_eq!(
        scenario
            .backend
            .disconnects_finished
            .load(Ordering::Acquire),
        0
    );
}

#[tokio::test]
async fn a_stale_teardown_holds_the_lane_until_the_stale_connection_closes() {
    let scenario = GatedMigrationScenario::start(true).await;
    scenario.retire_stick().await;

    // The stale connect finishes, the fence chooses teardown, and the
    // teardown's disconnect stops at its gate.
    scenario.backend.connect_gate.add_permits(1);
    GatedBackgroundBackend::wait(
        &scenario.backend.disconnect_started,
        "the stale connect's teardown",
    )
    .await;
    assert!(
        scenario
            .runtime
            .target_lanes
            .is_busy(&GatedMigrationScenario::target()),
        "a stale teardown released the lane before closing its connection"
    );

    // The stick comes back. Its scan can only connect once the stale
    // connection is closed, so that disconnect cannot close the new one.
    scenario.asus.report(vec![scenario.stick.clone()]);
    scenario
        .runtime
        .driver_host
        .runtime()
        .request_discovery(STATIC_ASUS_DISCOVERY_DRIVER.id)
        .await
        .expect("driver-scoped discovery should be scheduled");
    scenario.backend.connect_gate.add_permits(1);
    scenario
        .backend
        .disconnect_gate
        .as_ref()
        .expect("disconnects are gated")
        .add_permits(1);
    scenario.pump_until_stick_renderable().await;

    assert!(
        scenario.backend.connected.load(Ordering::Acquire),
        "the stale teardown disconnected the reappeared stick: {:?}",
        scenario.backend.calls()
    );
    assert_eq!(
        scenario.backend.calls(),
        vec!["connect", "disconnect", "connect"]
    );
    assert_eq!(scenario.mappings().await, 1);
}
