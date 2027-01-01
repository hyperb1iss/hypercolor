//! Integration tests for daemon startup orchestration.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::Message;
use axum::response::Response;
use axum::{Router, body::to_bytes, routing::get};
use hypercolor_core::config::paths::IsolatedUserDirs;
use hypercolor_core::config::{BootConfig, ConfigManager};
use hypercolor_core::device::manager::{
    BackendRoutingDebugSnapshot, LayoutRoutingDebugEntry, OrphanedQueueDebugEntry,
};
use hypercolor_core::engine::RenderLoopState;
use hypercolor_daemon::api::extract::ApiWebSocketUpgrade;
use hypercolor_daemon::api::system::get_status;
use hypercolor_daemon::app_state::AppState;
use hypercolor_daemon::daemon::{
    DaemonRunOptions, bind_api_listener, effective_bind_target, effective_bind_targets,
    effective_startup_bind_targets, serve_api_listeners_with_shutdown_timeout,
    validate_network_bind_auth,
};
use hypercolor_daemon::display_preferences::{DisplayPreference, DisplayPreferencesStore};
use hypercolor_daemon::library::{JsonLibraryStore, LibraryStore};
#[cfg(unix)]
use hypercolor_daemon::startup::install_signal_handlers_with_parent_claim;
use hypercolor_daemon::startup::{
    DaemonState, HostPorts, ParentLifetime, collect_unmapped_driver_layout_targets,
    collect_unmapped_prefixed_layout_targets, config_sources, default_config,
    install_signal_handlers, parse_config_toml,
};
use hypercolor_daemon::{layout_store, runtime_state};
use hypercolor_driver_api::{BackendInfo, DeviceBackend, OutputPolicy};
use hypercolor_types::canvas::{DEFAULT_CANVAS_HEIGHT, DEFAULT_CANVAS_WIDTH};
use hypercolor_types::config::{
    CURRENT_SCHEMA_VERSION, EffectErrorFallbackPolicy, HypercolorConfig, InteractionRoutePolicy,
    NetworkAccessMode, RenderAccelerationMode,
};
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceError, DeviceFamily,
    DeviceFeatures, DeviceFingerprint, DeviceId, DeviceInfo, DeviceOrigin, DeviceTopologyHint,
    SegmentInfo, SegmentLayoutHint,
};
use hypercolor_types::effect::{EffectId, EffectSource};
use hypercolor_types::event::{EffectStopReason, HypercolorEvent};
use hypercolor_types::identity::LayoutId;
use hypercolor_types::layer::{BlendMode, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{SceneId, Zone, ZoneId, ZoneRole};
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection, ZoneShape,
};
use serde_json::Value;
use tempfile::NamedTempFile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

type Result<T> = std::result::Result<T, DeviceError>;

macro_rules! bail {
    ($($arg:tt)*) => {
        return Err(DeviceError::protocol("test backend", format!($($arg)*)))
    };
}

/// Minimal TOML content that `ConfigManager` can parse.
const MINIMAL_TOML: &str = "schema_version = 5\n";

fn write_scene_store(
    path: &Path,
    scenes: impl IntoIterator<Item = hypercolor_types::scene::Scene>,
) {
    std::fs::create_dir_all(
        path.parent()
            .expect("scene store path should have a parent"),
    )
    .expect("scene store directory should build");
    let scenes = scenes
        .into_iter()
        .map(|scene| (scene.id.to_string(), scene))
        .collect::<std::collections::HashMap<_, _>>();
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 2,
            "scenes": scenes,
        }))
        .expect("scene store should serialize"),
    )
    .expect("scene store should write");
}

struct SeededEffectIdentity {
    effect_root: PathBuf,
    legacy_id: EffectId,
    device_id: DeviceId,
    scene_id: SceneId,
}

/// Write a session the way v0.10.0 did, at schema 1.
fn write_old_session(path: &Path, session: &runtime_state::ZonedSession) {
    let mut document = serde_json::to_value(session).expect("session should serialize");
    document["schema_version"] = serde_json::json!(1);
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("directory should exist");
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&document).expect("session should serialize"),
    )
    .expect("session should write");
}

fn deterministic_html_effect_id(path: &Path) -> EffectId {
    let mut hash: u128 = 0x6c62_69f0_7bb0_14d9_8d4f_1283_7ec6_3b8b;
    for byte in format!("hypercolor:html:{}", path.display()).bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    let mut bytes = hash.to_be_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    EffectId::new(uuid::Uuid::from_bytes(bytes))
}

async fn seed_effect_identity_stores(
    guard: &TestDataDirGuard,
    builtin_id: &str,
) -> SeededEffectIdentity {
    let effect_root = guard.data_dir.join("startup-effects");
    let effect_path = effect_root.join(format!("{builtin_id}.html"));
    std::fs::create_dir_all(&effect_root).expect("effect root should build");
    std::fs::write(
        &effect_path,
        format!("<head><title>{builtin_id}</title><meta builtin-id=\"{builtin_id}\" /></head>"),
    )
    .expect("effect port should write");
    let effect_path = std::fs::canonicalize(effect_path).expect("effect path should canonicalize");
    let legacy_id = deterministic_html_effect_id(&effect_path);

    let mut named_scene = hypercolor_core::scene::make_scene("Legacy identity");
    let scene_id = named_scene.id;
    let mut zone = hypercolor_core::scene::default_primary_zone(SpatialLayout {
        id: "identity-test".into(),
        name: "Identity Test".to_owned(),
        description: None,
        canvas_width: DEFAULT_CANVAS_WIDTH,
        canvas_height: DEFAULT_CANVAS_HEIGHT,
        zones: Vec::new(),
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    });
    zone.layers = vec![SceneLayer::from_effect(
        SceneLayerId::new(),
        legacy_id,
        HashMap::new(),
        HashMap::new(),
        None,
    )];
    named_scene.zones.push(zone);
    write_scene_store(&guard.scenes_path(), [named_scene.clone()]);

    write_old_session(
        &guard.legacy_state_path("runtime-state.json"),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            default_scene_zones: named_scene.zones.clone(),
            active_layout_id: None,
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: None,
        },
    );
    // An older session is replaced at the end of a start. These tests look at
    // the files before that, so they begin on ones of this release.
    guard.upgrade_rig();

    let device_id = DeviceId::new();
    let mut display =
        DisplayPreferencesStore::new(guard.legacy_state_path("display-preferences.json"))
            .expect("display store should open");
    display
        .set(
            device_id,
            DisplayPreference {
                effect_id: legacy_id,
                controls: HashMap::new(),
                blend_mode: BlendMode::Alpha,
                opacity: 1.0,
            },
        )
        .expect("display identity should persist");

    let library = JsonLibraryStore::open(guard.data_dir.join("library.json"))
        .expect("library store should open");
    library
        .upsert_favorite(legacy_id, 1)
        .await
        .expect("library identity should persist");

    SeededEffectIdentity {
        effect_root,
        legacy_id,
        device_id,
        scene_id,
    }
}

async fn registry_effect_id(state: &DaemonState, source_stem: &str) -> EffectId {
    state
        .effect_registry
        .read()
        .await
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some(source_stem))
        .map(|(effect_id, _)| *effect_id)
        .unwrap_or_else(|| panic!("registry should contain {source_stem}"))
}

async fn assert_effect_identity_everywhere(
    state: &DaemonState,
    guard: &TestDataDirGuard,
    seeded: &SeededEffectIdentity,
    expected_id: EffectId,
) {
    let manager = state.scene_manager.snapshot().await;
    let scene_ids = manager
        .get(&seeded.scene_id)
        .expect("seeded scene should load")
        .zones
        .iter()
        .flat_map(Zone::effect_ids)
        .collect::<Vec<_>>();
    assert_eq!(scene_ids, vec![expected_id]);

    let runtime = runtime_state::load(&guard.runtime_state_path())
        .expect("runtime state should load")
        .expect("runtime state should exist");
    assert_eq!(
        runtime
            .default_looks
            .values()
            .flat_map(|look| &look.layers)
            .filter_map(SceneLayer::effect_id)
            .collect::<Vec<_>>(),
        vec![expected_id]
    );

    let scenes = hypercolor_daemon::scene_store::load(&guard.scenes_path())
        .expect("scene store should load");
    assert_eq!(
        scenes
            .list()
            .flat_map(|scene| &scene.zones)
            .flat_map(Zone::effect_ids)
            .collect::<Vec<_>>(),
        vec![expected_id]
    );

    assert_eq!(
        state
            .display_preferences
            .read()
            .await
            .get(seeded.device_id)
            .map(|preference| preference.effect_id),
        Some(expected_id)
    );
    let display = DisplayPreferencesStore::load(&guard.state_path("display-preferences.json"))
        .expect("display store should reopen");
    assert_eq!(
        display
            .get(seeded.device_id)
            .map(|preference| preference.effect_id),
        Some(expected_id)
    );

    assert_eq!(
        state.library_store().list_favorites().await[0].effect_id,
        expected_id
    );
    let library = JsonLibraryStore::open(guard.data_dir.join("library.json"))
        .expect("library store should reopen");
    assert_eq!(library.list_favorites().await[0].effect_id, expected_id);
}

fn write_layout_store_fixture(
    path: &Path,
    layouts: &std::collections::HashMap<String, SpatialLayout>,
) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("layout fixture directory should exist");
    }
    let mut entries = layouts.values().collect::<Vec<_>>();
    entries.sort_by(|left, right| left.id.cmp(&right.id));
    let payload = serde_json::to_vec_pretty(&entries).expect("layout fixture should serialize");
    std::fs::write(path, payload).expect("layout fixture should write");
}

#[derive(Clone)]
struct StuckHandlerState {
    entered: Arc<tokio::sync::Notify>,
}

struct ShutdownCleanupBackend {
    expected_device_id: DeviceId,
    disconnects: Arc<AtomicUsize>,
    connected: AtomicBool,
}

struct StaticHoldRecordingBackend {
    writes: Arc<AtomicUsize>,
    write_notify: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl DeviceBackend for StaticHoldRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "static-hold-test".to_owned(),
            name: "Static Hold Test Backend".to_owned(),
            description: "Records paused late-connect output".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, colors: &[[u8; 3]]) -> Result<()> {
        if colors.iter().any(|color| *color != [0, 0, 0]) {
            bail!("static hold emitted a non-black color");
        }
        self.writes.fetch_add(1, Ordering::Release);
        self.write_notify.notify_waiters();
        Ok(())
    }

    fn output_policy(&self, _id: &DeviceId) -> Option<OutputPolicy> {
        Some(OutputPolicy::from_fps(60).with_replay_after(Duration::from_millis(20)))
    }
}

impl ShutdownCleanupBackend {
    fn new(expected_device_id: DeviceId, disconnects: Arc<AtomicUsize>) -> Self {
        Self {
            expected_device_id,
            disconnects,
            connected: AtomicBool::new(false),
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for ShutdownCleanupBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "cleanup".to_owned(),
            name: "Shutdown Cleanup Backend".to_owned(),
            description: "Tracks daemon shutdown disconnect cleanup".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            bail!("disconnect called while backend was not connected");
        }
        self.connected.store(false, Ordering::Release);
        self.disconnects.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        Ok(())
    }
}

/// Every user directory a test daemon touches, claimed inside a tempdir.
///
/// Field order matters: the claim clears its overrides before the
/// directory it pointed at is removed.
struct TestDataDirGuard {
    dirs: Arc<IsolatedUserDirs>,
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    state_dir: PathBuf,
}

impl TestDataDirGuard {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir should be created");
        let dirs = IsolatedUserDirs::claim(dir.path());
        let data_dir = dirs.paths().data.clone();
        let state_dir = dirs.paths().state.clone();
        Self {
            dirs,
            _dir: dir,
            data_dir,
            state_dir,
        }
    }

    fn host(&self) -> HostPorts {
        HostPorts::isolated(&self.dirs)
    }

    fn layouts_path(&self) -> PathBuf {
        self.data_dir.join("layouts.json")
    }

    fn runtime_state_path(&self) -> PathBuf {
        self.state_dir.join("runtime-state.json")
    }

    fn legacy_state_path(&self, file_name: &str) -> PathBuf {
        self.data_dir.join(file_name)
    }

    fn state_path(&self, file_name: &str) -> PathBuf {
        self.state_dir.join(file_name)
    }

    fn scenes_path(&self) -> PathBuf {
        self.data_dir.join("scenes.json")
    }

    /// Bring the scene store and the session to this release, as the first
    /// start on them does, without starting.
    fn upgrade_rig(&self) {
        let rig = hypercolor_daemon::stored_rig::open(
            &hypercolor_daemon::stored_rig::RigSource {
                scenes: &self.scenes_path(),
                session: &self.runtime_state_path(),
                legacy_session: &self.legacy_state_path("runtime-state.json"),
                profiles: &self.data_dir.join("profiles.json"),
                layouts: &HashMap::new(),
                default_layout: &empty_layout(),
                effect_ids: &HashMap::new(),
            },
            hypercolor_daemon::stored_rig::Access::Update,
        )
        .expect("the rig upgrades");
        runtime_state::save(
            &self.runtime_state_path(),
            rig.session.as_ref().expect("a session"),
        )
        .expect("the session saves");
    }
}

/// The layout of a rig that has none yet.
fn empty_layout() -> SpatialLayout {
    SpatialLayout {
        id: "default".to_owned(),
        name: "Default Layout".to_owned(),
        description: None,
        canvas_width: DEFAULT_CANVAS_WIDTH,
        canvas_height: DEFAULT_CANVAS_HEIGHT,
        zones: Vec::new(),
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

#[tokio::test]
async fn daemon_initialization_relocates_machine_state_out_of_data() {
    let guard = TestDataDirGuard::new();
    std::fs::create_dir_all(&guard.data_dir).expect("legacy data directory should be created");

    let legacy_documents = [
        (
            "driver-inventory.json",
            serde_json::json!({"schema_version": 1, "drivers": {}}),
        ),
        ("display-preferences.json", serde_json::json!({})),
        (
            "device-settings.json",
            serde_json::json!({
                "schema_version": 3,
                "global_brightness": 0.42,
                "devices": {},
                "driver_controls": {},
            }),
        ),
        (
            "runtime-state.json",
            serde_json::to_value(runtime_state::ZonedSession::default())
                .expect("runtime snapshot should serialize"),
        ),
        (
            "device-aliases.json",
            serde_json::json!({
                "schema_version": 2,
                "aliases": {},
                "quarantined_keys": [],
                "collisions": [],
            }),
        ),
    ];
    for (file_name, document) in &legacy_documents {
        std::fs::write(
            guard.legacy_state_path(file_name),
            serde_json::to_vec_pretty(document).expect("legacy document should serialize"),
        )
        .expect("legacy document should be written");
    }

    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("state migration should succeed");

    assert_eq!(state.runtime_state_path, guard.runtime_state_path());
    assert_eq!(
        state.device_aliases_path,
        guard.state_path("device-aliases.json")
    );
    assert_eq!(
        state.driver_host().driver_inventory().path(),
        guard.state_path("driver-inventory.json")
    );
    assert_eq!(state.output_power.global_brightness(), 0.42);
    for (file_name, _) in &legacy_documents {
        assert!(guard.state_path(file_name).exists());
        assert!(!guard.legacy_state_path(file_name).exists());
    }
}

/// Create a temp file pre-populated with valid minimal TOML config.
/// A boot config for a test that synthesized its own settings.
///
/// Initialization consumes the boot config, so each call mints one.
fn boot_config(config: &HypercolorConfig) -> BootConfig {
    BootConfig::from_config_unchecked(config.clone())
}

/// A config manager whose live snapshot is exactly the config under test.
///
/// The daemon's own manager comes from the load pipeline; tests that
/// synthesize a config in memory materialize one over the same path the
/// daemon would persist to.
fn config_manager_for(config: &HypercolorConfig, path: &Path) -> Arc<ConfigManager> {
    Arc::new(ConfigManager::from_config_unchecked(
        path.to_path_buf(),
        config.clone(),
    ))
}

fn temp_config_file() -> NamedTempFile {
    let mut f = NamedTempFile::new().expect("failed to create temp file");
    f.write_all(MINIMAL_TOML.as_bytes())
        .expect("failed to write temp config");
    f.flush().expect("failed to flush temp config");
    f
}

async fn stuck_handler(State(state): State<StuckHandlerState>) -> &'static str {
    state.entered.notify_one();
    std::future::pending::<&'static str>().await
}

/// Answer every client text frame with two frames written back to back,
/// the way a WebSocket session sends an event and then a command response.
async fn burst_ws_handler(ApiWebSocketUpgrade(upgrade): ApiWebSocketUpgrade) -> Response {
    upgrade.on_upgrade(|mut socket| async move {
        while let Some(Ok(Message::Text(_))) = socket.recv().await {
            for reply in ["first", "second"] {
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    return;
                }
            }
        }
    })
}

async fn raw_ws_connect(addr: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect to the API listener");
    let request = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write the upgrade request");
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.expect("read the upgrade response"));
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "expected 101 Switching Protocols, got {}",
        String::from_utf8_lossy(&head)
    );
    stream
}

/// Write one masked client text frame carrying a payload under 126 bytes.
async fn raw_ws_send_text(stream: &mut TcpStream, payload: &str) {
    let mask = [0x1F_u8, 0x2E, 0x3D, 0x4C];
    let len = u8::try_from(payload.len()).expect("short test payload");
    assert!(len < 126, "short test payload");
    let mut frame = vec![0x81, 0x80 | len];
    frame.extend_from_slice(&mask);
    frame.extend(
        payload
            .bytes()
            .zip(mask.iter().cycle())
            .map(|(byte, key)| byte ^ key),
    );
    stream.write_all(&frame).await.expect("write a text frame");
}

/// Read one unmasked server text frame carrying a payload under 126 bytes.
async fn raw_ws_recv_text(stream: &mut TcpStream) -> String {
    let mut header = [0_u8; 2];
    stream
        .read_exact(&mut header)
        .await
        .expect("read a frame header");
    assert_eq!(header[0], 0x81, "expected one final text frame");
    let mut payload = vec![0_u8; usize::from(header[1] & 0x7F)];
    stream
        .read_exact(&mut payload)
        .await
        .expect("read a frame payload");
    String::from_utf8(payload).expect("text frame payload is UTF-8")
}

fn compact_perimeter_layout_hint() -> SegmentLayoutHint {
    SegmentLayoutHint::custom_grid(
        6,
        2,
        &[
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 0),
            (0, 1),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 1),
            (5, 1),
        ],
    )
    .with_size(NormalizedPosition::new(0.2, 0.08))
    .with_shape(ZoneShape::Rectangle)
}

fn shutdown_cleanup_device_info(id: DeviceId) -> DeviceInfo {
    DeviceInfo {
        id,
        name: "Shutdown Device".to_owned(),
        vendor: "TestVendor".to_owned(),
        family: DeviceFamily::named("cleanup"),
        model: None,
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::native("cleanup", "cleanup", ConnectionType::Network),
        segments: vec![SegmentInfo {
            name: "Main".to_owned(),
            led_count: 8,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: Some(compact_perimeter_layout_hint()),
        }],
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: 8,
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

// ── Config Loading ──────────────────────────────────────────────────────────

#[tokio::test]
async fn load_config_falls_back_to_defaults_when_no_file() {
    let _guard = TestDataDirGuard::new();

    // When no explicit path is provided and no file exists at the default
    // location, the pipeline succeeds with defaults.
    let config = ConfigManager::load_with_sources(config_sources(None, None, None))
        .expect("default config should load")
        .boot;
    assert_eq!(config.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(config.daemon.target_fps, 60);
    assert_eq!(config.daemon.port, 9420);
}

#[tokio::test]
async fn load_config_reads_toml_file() {
    let toml_content = r#"
schema_version = 5

[daemon]
target_fps = 45
port = 8080
listen_address = "0.0.0.0"
"#;

    let mut temp = NamedTempFile::new().expect("failed to create temp file");
    temp.write_all(toml_content.as_bytes())
        .expect("failed to write temp config");

    let loaded = ConfigManager::load_with_sources(config_sources(
        Some(temp.path().to_path_buf()),
        None,
        None,
    ))
    .expect("config should load from file");

    assert_eq!(loaded.boot.daemon.target_fps, 45);
    assert_eq!(loaded.boot.daemon.port, 8080);
    assert_eq!(loaded.boot.daemon.listen_address, "0.0.0.0");
    assert_eq!(loaded.manager.path(), temp.path());
}

#[cfg(not(feature = "wgpu"))]
#[tokio::test]
async fn initialize_rejects_explicit_gpu_render_acceleration_without_wgpu_feature() {
    let guard = TestDataDirGuard::new();
    let temp = temp_config_file();
    let mut config = default_config();
    config.effect_engine.compositor_acceleration_mode = RenderAccelerationMode::Gpu;

    let Err(error) = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    ) else {
        panic!("gpu render acceleration should fail explicitly without wgpu support");
    };

    assert!(format!("{error:#}").contains("rebuild hypercolor-daemon with the `wgpu` feature"));
}

#[tokio::test]
async fn initialize_rejects_a_corrupt_scene_store_without_overwriting_it() {
    let guard = TestDataDirGuard::new();
    std::fs::create_dir_all(&guard.data_dir).expect("test data directory should exist");
    let corrupt = "{ definitely not scene json";
    std::fs::write(guard.scenes_path(), corrupt).expect("corrupt scene store should write");
    let temp = temp_config_file();
    let config = default_config();

    let Err(error) = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    ) else {
        panic!("corrupt scene persistence must prevent startup");
    };

    assert!(
        format!("{error:#}").contains("failed to load scenes"),
        "the startup error identifies scene persistence: {error:#}"
    );
    assert_eq!(
        std::fs::read_to_string(guard.scenes_path())
            .expect("corrupt scene store should remain readable"),
        corrupt,
        "startup must not replace corrupt scene persistence"
    );
}

#[cfg(not(feature = "wgpu"))]
#[tokio::test]
async fn status_reports_auto_render_acceleration_cpu_fallback_without_wgpu_feature() {
    let guard = TestDataDirGuard::new();
    let temp = temp_config_file();
    let mut config = default_config();
    config.effect_engine.compositor_acceleration_mode = RenderAccelerationMode::Auto;

    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("auto render acceleration should initialize with CPU fallback");
    state
        .start()
        .await
        .expect("subsystems should start before the API reads live state");
    let response = get_status(State(Arc::new(AppState::from_daemon_state(&state)))).await;
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("status body should read");
    let json: Value = serde_json::from_slice(&body).expect("status should serialize");

    assert_eq!(
        json["data"]["compositor_acceleration"]["requested_mode"],
        "auto"
    );
    assert_eq!(
        json["data"]["compositor_acceleration"]["effective_mode"],
        "cpu"
    );
    assert!(
        json["data"]["compositor_acceleration"]["fallback_reason"]
            .as_str()
            .expect("auto fallback reason should be present")
            .contains("built without the `wgpu` feature")
    );
    assert!(json["data"]["compositor_acceleration"]["gpu_probe"].is_null());
}

#[cfg(feature = "wgpu")]
#[tokio::test]
async fn initialize_handles_explicit_gpu_render_acceleration_when_wgpu_is_enabled() {
    let guard = TestDataDirGuard::new();
    let temp = temp_config_file();
    let mut config = default_config();
    config.effect_engine.compositor_acceleration_mode = RenderAccelerationMode::Gpu;

    match DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    ) {
        Ok(daemon) => drop(daemon),
        Err(error) => {
            assert!(format!("{error:#}").contains("gpu compositor acceleration is unavailable"));
        }
    }
}

#[test]
fn load_config_errors_on_explicit_missing_path() {
    let missing = PathBuf::from("/tmp/hypercolor_does_not_exist_xyz.toml");
    let result = ConfigManager::load_with_sources(config_sources(Some(missing), None, None));
    assert!(
        result.is_err(),
        "should error when explicit path is missing"
    );
}

// ── Config Parsing ──────────────────────────────────────────────────────────

#[test]
fn parse_config_toml_minimal() {
    let config = parse_config_toml(MINIMAL_TOML).expect("minimal config should parse");
    // Parsing a string runs the same migrate and normalize a file load
    // runs, so an old schema comes back migrated forward.
    assert_eq!(config.schema_version, CURRENT_SCHEMA_VERSION);
    // All sections should have serde defaults.
    assert_eq!(config.daemon.target_fps, 60);
    assert!(config.audio.enabled);
}

#[test]
fn parse_config_toml_with_overrides() {
    let toml_str = r#"
schema_version = 5

[daemon]
target_fps = 45
canvas_width = 640
canvas_height = 400

[audio]
enabled = false
fft_size = 2048

[drivers.wled]
default_protocol = "e131"
known_ips = ["192.168.1.50"]
realtime_http_enabled = false
dedup_threshold = 0

[features]
wasm_plugins = true
"#;

    let config = parse_config_toml(toml_str).expect("config with overrides should parse");
    assert_eq!(config.daemon.target_fps, 45);
    assert_eq!(config.daemon.canvas_width, 640);
    assert_eq!(config.daemon.canvas_height, 400);
    assert!(!config.audio.enabled);
    assert_eq!(config.audio.fft_size, 2048);
    assert_eq!(config.drivers["wled"].settings["default_protocol"], "e131");
    assert_eq!(
        config.drivers["wled"].settings["known_ips"],
        serde_json::json!(["192.168.1.50"])
    );
    assert_eq!(
        config.drivers["wled"].settings["realtime_http_enabled"],
        false
    );
    assert_eq!(config.drivers["wled"].settings["dedup_threshold"], 0);
    assert!(config.drivers["nollie"].enabled);
}

#[test]
fn parse_config_toml_runs_the_shared_normalize_and_seed() {
    let config = parse_config_toml("schema_version = 5\n[audio]\ndevice = \"Auto\"\n")
        .expect("current-schema config should parse");

    // Normalization: audio device aliases canonicalize.
    assert_eq!(config.audio.device, "default");
    // Seeding: the builtin driver entries are installed.
    assert!(config.drivers.contains_key("wled"));
    assert_eq!(config.input.preview_route, InteractionRoutePolicy::Browser);
}

#[test]
fn parse_config_toml_refuses_an_outdated_schema() {
    let error = parse_config_toml("schema_version = 3\n")
        .expect_err("an outdated schema must be refused, not migrated");
    let rendered = format!("{error:#}");

    assert!(rendered.contains("schema_version 3"), "{rendered}");
    assert!(rendered.contains("schema_version = 4"), "{rendered}");
    assert!(rendered.contains(r#"daemon_route = "merge""#), "{rendered}");
    assert!(
        rendered.contains(r#"preview_route = "browser""#),
        "{rendered}"
    );
}

#[test]
fn parse_config_toml_refuses_a_newer_schema() {
    let error = parse_config_toml("schema_version = 8\n")
        .expect_err("a future schema must be refused, not read");
    let rendered = format!("{error:#}");

    assert!(rendered.contains("schema_version 8"), "{rendered}");
    assert!(rendered.contains("newer hypercolor"), "{rendered}");
}

#[test]
fn loaded_config_and_manager_agree_after_one_load() {
    let dir = tempfile::tempdir().expect("tempdir should be created");
    let path = dir.path().join("hypercolor.toml");
    std::fs::write(
        &path,
        "schema_version = 5\n[audio]\ndevice = \"Microphone\"\n[daemon]\nport = 9421\n",
    )
    .expect("config file should write");

    let loaded = ConfigManager::load_with_sources(config_sources(Some(path), None, None))
        .expect("config should load");
    let live = loaded.manager.live();

    // One materialization: the boot config and the retained manager are
    // the same normalized, seeded document.
    assert_eq!(loaded.boot.audio.device, "microphone");
    assert_eq!(live.audio.device, "microphone");
    assert_eq!(live.daemon.port, 9421);
    assert!(live.drivers.contains_key("wled"));
    assert_eq!(loaded.boot.drivers, live.drivers);
}

#[test]
fn parse_config_toml_rejects_invalid_toml() {
    let bad_toml = "this is not valid toml {{{}}}";
    let result = parse_config_toml(bad_toml);
    assert!(result.is_err(), "invalid TOML should fail");
}

// ── Default Config ──────────────────────────────────────────────────────────

#[test]
fn default_config_has_sane_values() {
    let config = default_config();
    assert_eq!(config.schema_version, 7);
    assert_eq!(config.daemon.target_fps, 60);
    assert_eq!(config.daemon.port, 9420);
    assert_eq!(config.daemon.listen_address, "127.0.0.1");
    assert_eq!(config.daemon.canvas_width, DEFAULT_CANVAS_WIDTH);
    assert_eq!(config.daemon.canvas_height, DEFAULT_CANVAS_HEIGHT);
    assert!(config.drivers["wled"].enabled);
    assert!(config.drivers["wled"].settings.is_empty());
    assert!(config.drivers["asus"].enabled);
    assert!(config.drivers["nollie"].enabled);
    assert!(config.extensions.is_empty());
}

#[test]
fn effective_bind_target_keeps_localhost_default() {
    let config = default_config();
    let options = DaemonRunOptions::default();

    assert_eq!(effective_bind_target(&options, &config), "127.0.0.1:9420");
}

#[test]
fn effective_bind_targets_include_ipv6_loopback_default() {
    let config = default_config();
    let options = DaemonRunOptions::default();

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["127.0.0.1:9420", "[::1]:9420"]
    );
}

#[test]
fn effective_bind_target_accepts_all_interface_aliases() {
    let mut config = default_config();
    config.daemon.listen_address = "all".to_owned();
    config.daemon.port = 9431;
    config.network.access_mode = NetworkAccessMode::Custom;
    let options = DaemonRunOptions::default();

    assert_eq!(effective_bind_target(&options, &config), "0.0.0.0:9431");
    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["0.0.0.0:9431", "[::]:9431"]
    );
}

#[test]
fn effective_bind_target_supports_cli_listen_shortcuts() {
    let mut config = default_config();
    config.daemon.port = 9432;

    let all = DaemonRunOptions {
        listen_all: true,
        ..DaemonRunOptions::default()
    };
    assert_eq!(effective_bind_target(&all, &config), "0.0.0.0:9432");
    assert_eq!(
        effective_bind_targets(&all, &config),
        vec!["0.0.0.0:9432", "[::]:9432"]
    );

    let custom = DaemonRunOptions {
        listen_address: Some("192.168.1.42".to_owned()),
        ..DaemonRunOptions::default()
    };
    assert_eq!(effective_bind_target(&custom, &config), "192.168.1.42:9432");

    let ipv6_loopback = DaemonRunOptions {
        listen_address: Some("::1".to_owned()),
        ..DaemonRunOptions::default()
    };
    assert_eq!(effective_bind_target(&ipv6_loopback, &config), "[::1]:9432");

    let bracketed_ipv6_loopback = DaemonRunOptions {
        listen_address: Some("[::1]".to_owned()),
        ..DaemonRunOptions::default()
    };
    assert_eq!(
        effective_bind_target(&bracketed_ipv6_loopback, &config),
        "[::1]:9432"
    );
}

#[test]
fn effective_bind_target_normalizes_bind_alias_with_port() {
    let config = default_config();
    let options = DaemonRunOptions {
        bind: Some("all:9444".to_owned()),
        ..DaemonRunOptions::default()
    };

    assert_eq!(effective_bind_target(&options, &config), "0.0.0.0:9444");
    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["0.0.0.0:9444", "[::]:9444"]
    );
}

#[test]
fn effective_bind_targets_expand_ipv4_loopback_bind_with_port() {
    let config = default_config();
    let options = DaemonRunOptions {
        bind: Some("127.0.0.1:9444".to_owned()),
        ..DaemonRunOptions::default()
    };

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["127.0.0.1:9444", "[::1]:9444"]
    );
}

#[test]
fn effective_bind_targets_expand_localhost_bind_with_port() {
    let config = default_config();
    let options = DaemonRunOptions {
        bind: Some("localhost:9444".to_owned()),
        ..DaemonRunOptions::default()
    };

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["127.0.0.1:9444", "[::1]:9444"]
    );
}

#[test]
fn effective_bind_target_brackets_ipv6_bind_with_port() {
    let config = default_config();
    let options = DaemonRunOptions {
        bind: Some("[::1]:9444".to_owned()),
        ..DaemonRunOptions::default()
    };

    assert_eq!(effective_bind_target(&options, &config), "[::1]:9444");
}

#[test]
fn network_bind_auth_allows_localhost_without_control_key() {
    let config = default_config();
    let options = DaemonRunOptions::default();
    let bind = effective_bind_target(&options, &config)
        .parse::<SocketAddr>()
        .expect("default bind target should parse as a socket address");

    validate_network_bind_auth(bind, false, false).expect("localhost should not require API key");
}

#[test]
fn network_bind_auth_allows_ipv6_loopback_without_control_key() {
    let bind = "[::1]:9420"
        .parse::<SocketAddr>()
        .expect("IPv6 loopback bind target should parse as a socket address");

    validate_network_bind_auth(bind, false, false)
        .expect("IPv6 localhost should not require API key");
}

#[test]
fn network_bind_auth_rejects_listen_all_without_control_key() {
    let config = default_config();
    let options = DaemonRunOptions {
        listen_all: true,
        ..DaemonRunOptions::default()
    };
    let bind = effective_bind_target(&options, &config)
        .parse::<SocketAddr>()
        .expect("listen-all bind target should parse as a socket address");

    let error =
        validate_network_bind_auth(bind, false, false).expect_err("listen-all should require auth");
    let message = error.to_string();
    assert!(message.contains("0.0.0.0:9420"));
    assert!(message.contains("HYPERCOLOR_API_KEY"));
}

#[test]
fn network_bind_auth_rejects_ipv6_all_without_control_key() {
    let bind = "[::]:9420"
        .parse::<SocketAddr>()
        .expect("IPv6 all-interface bind target should parse as a socket address");

    let error = validate_network_bind_auth(bind, false, false)
        .expect_err("IPv6 all-interface bind should require auth");
    let message = error.to_string();
    assert!(message.contains("[::]:9420"));
    assert!(message.contains("HYPERCOLOR_API_KEY"));
}

#[test]
fn network_bind_auth_rejects_remote_access_without_control_key() {
    let mut config = default_config();
    config.network.remote_access = true;
    let options = DaemonRunOptions::default();
    let bind = effective_bind_target(&options, &config)
        .parse::<SocketAddr>()
        .expect("remote-access bind target should parse as a socket address");

    let error = validate_network_bind_auth(bind, false, false)
        .expect_err("remote access should require auth");
    assert!(error.to_string().contains("HYPERCOLOR_API_KEY"));
}

#[test]
fn network_bind_auth_allows_network_bind_with_control_key() {
    let config = default_config();
    let options = DaemonRunOptions {
        listen_address: Some("192.168.1.42".to_owned()),
        ..DaemonRunOptions::default()
    };
    let bind = effective_bind_target(&options, &config)
        .parse::<SocketAddr>()
        .expect("custom bind target should parse as a socket address");

    validate_network_bind_auth(bind, true, false)
        .expect("control API key should allow network bind");
}

#[test]
fn network_bind_auth_allows_network_bind_with_explicit_unauthenticated_access() {
    let bind = "0.0.0.0:9420"
        .parse::<SocketAddr>()
        .expect("all-interface bind target should parse as a socket address");

    validate_network_bind_auth(bind, false, true)
        .expect("explicit unauthenticated access should allow network bind");
}

#[test]
fn startup_bind_targets_fall_back_to_loopback_for_config_remote_access_without_control_key() {
    let mut config = default_config();
    config.network.remote_access = true;
    let options = DaemonRunOptions::default();

    let (targets, fell_back) = effective_startup_bind_targets(&options, &config, false, false);

    assert!(fell_back);
    assert_eq!(targets, vec!["127.0.0.1:9420", "[::1]:9420"]);
}

#[test]
fn startup_bind_targets_keep_config_remote_access_with_control_key() {
    let mut config = default_config();
    config.network.remote_access = true;
    let options = DaemonRunOptions::default();

    let (targets, fell_back) = effective_startup_bind_targets(&options, &config, true, false);

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9420", "[::]:9420"]);
}

#[test]
fn startup_bind_targets_keep_config_remote_access_with_explicit_unauthenticated_access() {
    let mut config = default_config();
    config.network.remote_access = true;
    config.network.allow_unauthenticated_remote_access = true;
    let options = DaemonRunOptions::default();

    let (targets, fell_back) = effective_startup_bind_targets(&options, &config, false, true);

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9420", "[::]:9420"]);
}

#[test]
fn startup_bind_targets_keep_explicit_listen_all_for_auth_validation() {
    let config = default_config();
    let options = DaemonRunOptions {
        listen_all: true,
        ..DaemonRunOptions::default()
    };

    let (targets, fell_back) = effective_startup_bind_targets(&options, &config, false, false);

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9420", "[::]:9420"]);
}

#[test]
fn startup_bind_targets_force_loopback_for_local_only_mode() {
    let mut config = default_config();
    config.daemon.listen_address = "all".to_owned();
    config.network.access_mode = NetworkAccessMode::LocalOnly;
    let options = DaemonRunOptions::default();

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["127.0.0.1:9420", "[::1]:9420"]
    );
}

#[test]
fn startup_bind_targets_expand_lan_modes_to_all_interfaces() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanTrusted;
    let options = DaemonRunOptions::default();

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["0.0.0.0:9420", "[::]:9420"]
    );
}

#[test]
fn startup_bind_targets_keep_lan_trusted_without_control_key() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanTrusted;
    let options = DaemonRunOptions::default();

    let (targets, fell_back) = effective_startup_bind_targets(
        &options,
        &config,
        false,
        config.network.unauthenticated_remote_access_allowed(),
    );

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9420", "[::]:9420"]);
}

#[test]
fn startup_bind_targets_fall_back_for_lan_protected_without_control_key() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanProtected;
    let options = DaemonRunOptions::default();

    let (targets, fell_back) = effective_startup_bind_targets(
        &options,
        &config,
        false,
        config.network.unauthenticated_remote_access_allowed(),
    );

    assert!(fell_back);
    assert_eq!(targets, vec!["127.0.0.1:9420", "[::1]:9420"]);
}

// ── Launch Port Override ────────────────────────────────────────────────────

const PORT_OVERRIDE: u16 = 9555;

fn port_override() -> DaemonRunOptions {
    DaemonRunOptions {
        port: Some(PORT_OVERRIDE),
        ..DaemonRunOptions::default()
    }
}

#[test]
fn port_override_keeps_the_default_config_on_loopback() {
    let config = default_config();
    let options = port_override();

    assert_eq!(
        effective_bind_targets(&options, &config),
        vec!["127.0.0.1:9555", "[::1]:9555"]
    );
    let (targets, fell_back) = effective_startup_bind_targets(&options, &config, false, false);
    assert!(!fell_back);
    assert_eq!(targets, vec!["127.0.0.1:9555", "[::1]:9555"]);
}

#[test]
fn port_override_lets_lan_trusted_mode_open_every_interface() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanTrusted;
    let options = port_override();

    let (targets, fell_back) = effective_startup_bind_targets(
        &options,
        &config,
        false,
        config.network.unauthenticated_remote_access_allowed(),
    );

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9555", "[::]:9555"]);
}

#[test]
fn port_override_lets_lan_protected_mode_open_every_interface_with_control_key() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanProtected;
    let options = port_override();

    let (targets, fell_back) = effective_startup_bind_targets(
        &options,
        &config,
        true,
        config.network.unauthenticated_remote_access_allowed(),
    );

    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9555", "[::]:9555"]);
}

#[test]
fn port_override_is_not_an_explicit_bind_so_config_lan_falls_back_without_key() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::LanProtected;
    let options = port_override();

    let (targets, fell_back) = effective_startup_bind_targets(
        &options,
        &config,
        false,
        config.network.unauthenticated_remote_access_allowed(),
    );

    // An explicit bind would keep the network targets and abort at the
    // auth check; a config-chosen bind degrades to loopback instead.
    assert!(fell_back);
    assert_eq!(targets, vec!["127.0.0.1:9555", "[::1]:9555"]);
}

#[test]
fn port_override_keeps_loopback_beside_a_specific_configured_interface() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::Custom;
    config.daemon.listen_address = "192.168.1.42".to_owned();

    assert_eq!(
        effective_bind_targets(&port_override(), &config),
        vec!["192.168.1.42:9555", "127.0.0.1:9555", "[::1]:9555"]
    );
    assert_eq!(
        effective_bind_targets(&DaemonRunOptions::default(), &config),
        vec!["192.168.1.42:9420"],
        "a launch without --port keeps binding exactly the configured interface"
    );
}

#[test]
fn port_override_adds_only_the_loopback_family_a_wildcard_misses() {
    let mut config = default_config();
    config.network.access_mode = NetworkAccessMode::Custom;
    config.daemon.listen_address = "::".to_owned();

    assert_eq!(
        effective_bind_targets(&port_override(), &config),
        vec!["[::]:9555", "127.0.0.1:9555"]
    );
}

#[test]
fn port_override_moves_the_port_of_explicit_listen_flags() {
    let config = default_config();

    let listen = DaemonRunOptions {
        listen_address: Some("192.168.1.42".to_owned()),
        ..port_override()
    };
    assert_eq!(
        effective_bind_targets(&listen, &config),
        vec!["192.168.1.42:9555"]
    );

    let listen_all = DaemonRunOptions {
        listen_all: true,
        ..port_override()
    };
    assert_eq!(
        effective_bind_targets(&listen_all, &config),
        vec!["0.0.0.0:9555", "[::]:9555"]
    );
}

#[test]
fn explicit_bind_wins_over_port_override_in_both_directions() {
    let mut lan = default_config();
    lan.network.access_mode = NetworkAccessMode::LanTrusted;
    let loopback_bind = DaemonRunOptions {
        bind: Some("127.0.0.1:9601".to_owned()),
        ..port_override()
    };
    assert_eq!(
        effective_bind_targets(&loopback_bind, &lan),
        vec!["127.0.0.1:9601", "[::1]:9601"]
    );

    let local_only = default_config();
    let network_bind = DaemonRunOptions {
        bind: Some("0.0.0.0:9601".to_owned()),
        ..port_override()
    };
    let (targets, fell_back) =
        effective_startup_bind_targets(&network_bind, &local_only, false, false);
    assert!(!fell_back);
    assert_eq!(targets, vec!["0.0.0.0:9601", "[::]:9601"]);
}

#[tokio::test]
async fn api_listener_drop_releases_bound_port() {
    let first = bind_api_listener(
        "127.0.0.1:0"
            .parse()
            .expect("ephemeral loopback address should parse"),
    )
    .expect("first listener should bind");
    let bound = first.local_addr().expect("listener address should resolve");

    bind_api_listener(bound).expect_err("port should reject a second live listener");

    drop(first);
    let reopened = bind_api_listener(bound).expect("port should reopen after listener drop");
    drop(reopened);
}

#[tokio::test]
async fn api_shutdown_timeout_forces_stuck_connections_to_close() {
    let listener = bind_api_listener(
        "127.0.0.1:0"
            .parse()
            .expect("ephemeral loopback address should parse"),
    )
    .expect("listener should bind");
    let addr = listener
        .local_addr()
        .expect("listener address should resolve");
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let entered = Arc::new(tokio::sync::Notify::new());
    let router = Router::new()
        .route("/stuck", get(stuck_handler))
        .with_state(StuckHandlerState {
            entered: Arc::clone(&entered),
        });

    let server = tokio::spawn(serve_api_listeners_with_shutdown_timeout(
        vec![listener],
        router,
        shutdown_rx,
        Duration::from_millis(25),
    ));
    let client = tokio::spawn(async move {
        let _ = reqwest::get(format!("http://{addr}/stuck")).await;
    });

    // Upper bound only — notified() returns the moment the handler is
    // entered. Generous because connection setup + dispatch can exceed a
    // second when the host is saturated (e.g. parallel workspace builds
    // during `just verify`).
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .expect("stuck request should enter handler");
    shutdown_tx
        .send(true)
        .expect("shutdown signal should send to server");

    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .expect("server should stop before test timeout")
        .expect("server task should join")
        .expect("server shutdown should succeed");

    client.abort();
}

#[tokio::test]
async fn api_connections_flush_back_to_back_writes_without_waiting_for_an_ack() {
    // With Nagle's algorithm on, a second small write waits until the peer
    // acknowledges the first, and a peer with nothing to send holds that
    // acknowledgement for its delayed-ACK timer (40 ms on Linux, longer on
    // macOS and Windows). Every exchange below would then take at least that
    // long; with Nagle off it is a loopback round trip.
    let listener = bind_api_listener(
        "127.0.0.1:0"
            .parse()
            .expect("ephemeral loopback address should parse"),
    )
    .expect("listener should bind");
    let addr = listener
        .local_addr()
        .expect("listener address should resolve");
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let router = Router::new().route("/burst", get(burst_ws_handler));
    let server = tokio::spawn(serve_api_listeners_with_shutdown_timeout(
        vec![listener],
        router,
        shutdown_rx,
        Duration::from_secs(1),
    ));

    let mut stream = raw_ws_connect(addr, "/burst").await;
    let mut exchanges = Vec::new();
    for _ in 0..15 {
        let started = std::time::Instant::now();
        raw_ws_send_text(&mut stream, "go").await;
        assert_eq!(raw_ws_recv_text(&mut stream).await, "first");
        assert_eq!(raw_ws_recv_text(&mut stream).await, "second");
        exchanges.push(started.elapsed());
    }
    exchanges.sort_unstable();
    // The median tolerates a few exchanges stretched by a loaded host, while
    // a Nagle stall lengthens every exchange past the threshold.
    let median = exchanges[exchanges.len() / 2];
    assert!(
        median < Duration::from_millis(20),
        "back-to-back writes stalled on the peer's delayed ACK: median {median:?}, all {exchanges:?}"
    );

    drop(stream);
    shutdown_tx
        .send(true)
        .expect("shutdown signal should send to server");
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server should stop before test timeout")
        .expect("server task should join")
        .expect("server shutdown should succeed");
}

// ── DaemonState Initialization ──────────────────────────────────────────────

#[tokio::test]
async fn an_isolated_daemon_is_not_named_after_the_machine_it_runs_on() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let daemon = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("daemon state should initialize");

    assert_eq!(daemon.server_identity.instance_name, "hypercolor");
}

#[tokio::test]
async fn app_state_projection_preserves_composed_authority_identity() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut daemon = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("daemon state should initialize");
    daemon.start().await.expect("daemon state should start");
    let app = AppState::from_daemon_state(&daemon);

    // Publication can replace a snapshot between reads. Compare the
    // generation channel that stays with the graph for its lifetime.
    let daemon_graph = daemon.input_manager().input_graph_handle();
    let app_graph = app.input_manager().input_graph_handle();
    assert!(
        daemon_graph
            .subscribe_generation()
            .same_channel(&app_graph.subscribe_generation())
    );
    assert!(Arc::ptr_eq(daemon.driver_host(), app.driver_host()));
    assert!(Arc::ptr_eq(daemon.driver_registry(), app.driver_registry()));
    assert!(Arc::ptr_eq(daemon.library_store(), app.library_store()));
    drop(app);
    daemon.shutdown().await.expect("daemon state should stop");
}

#[tokio::test]
async fn startup_migrates_registered_builtin_ports_across_every_durable_store() {
    let guard = TestDataDirGuard::new();
    let seeded = seed_effect_identity_stores(&guard, "breathing").await;
    let mut config = default_config();
    config.effect_engine.extra_effect_dirs = vec![seeded.effect_root.clone()];
    let temp = temp_config_file();

    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("daemon should migrate the registered builtin port");
    let canonical_id = registry_effect_id(&state, "breathing").await;

    assert_ne!(canonical_id, seeded.legacy_id);
    assert_effect_identity_everywhere(&state, &guard, &seeded, canonical_id).await;
}

#[cfg(not(feature = "servo"))]
#[tokio::test]
async fn startup_rejects_screen_cast_port_migration_without_servo() {
    let guard = TestDataDirGuard::new();
    let seeded = seed_effect_identity_stores(&guard, "screen_cast").await;
    let mut config = default_config();
    config.effect_engine.extra_effect_dirs = vec![seeded.effect_root.clone()];
    let temp = temp_config_file();

    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("daemon should skip an unavailable HTML screen cast port");
    let native_id = registry_effect_id(&state, "screen_cast").await;
    let effect_path = seeded.effect_root.join("screen_cast.html");

    assert_ne!(native_id, seeded.legacy_id);
    assert!(state.effect_registry.read().await.iter().all(|(_, entry)| {
        !matches!(
                    &entry.metadata.source,
                    EffectSource::Html { path } if path == &effect_path
        )
    }));
    assert_effect_identity_everywhere(&state, &guard, &seeded, seeded.legacy_id).await;
}

#[tokio::test]
async fn daemon_state_initializes_with_default_config() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    );
    assert!(state.is_ok(), "initialization should succeed with defaults");
}

#[tokio::test]
async fn daemon_state_start_and_shutdown() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    // Start all subsystems.
    state.start().await.expect("start should succeed");

    // Verify the render loop is running.
    {
        let loop_guard = state.render_loop.read().await;
        assert!(
            loop_guard.is_running(),
            "render loop should be running after start"
        );
    }

    // Shutdown should complete cleanly.
    state.shutdown().await.expect("shutdown should succeed");

    // Verify the render loop is stopped.
    {
        let loop_guard = state.render_loop.read().await;
        assert!(
            !loop_guard.is_running(),
            "render loop should be stopped after shutdown"
        );
    }
}

#[tokio::test]
async fn daemon_shutdown_disconnects_renderable_devices() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let device_id = DeviceId::new();
    let disconnects = Arc::new(AtomicUsize::new(0));
    let info = shutdown_cleanup_device_info(device_id);

    {
        let mut manager = state.backend_manager.lock().await;
        manager.register_backend(Arc::new(ShutdownCleanupBackend::new(
            device_id,
            Arc::clone(&disconnects),
        )));
    }

    let _ = state.device_registry.add(info.clone()).await;
    let layout_device_id = {
        let mut lifecycle = state.lifecycle_manager.lock().await;
        let _actions = lifecycle.on_discovered(device_id, &info, None);
        lifecycle
            .layout_device_id_for(device_id)
            .expect("layout id should exist")
            .to_owned()
    };

    state
        .backend_manager
        .lock()
        .await
        .connect_device("cleanup", device_id, &layout_device_id)
        .await
        .expect("device should connect for shutdown cleanup");

    {
        let mut lifecycle = state.lifecycle_manager.lock().await;
        lifecycle
            .on_connected(device_id)
            .expect("connect transition should succeed");
    }
    let _ = state
        .device_registry
        .set_state(&device_id, hypercolor_types::device::DeviceState::Connected)
        .await;

    state.shutdown().await.expect("shutdown should succeed");

    assert_eq!(disconnects.load(Ordering::Relaxed), 1);
    assert_eq!(state.backend_manager.lock().await.mapped_device_count(), 0);
}

#[tokio::test]
async fn daemon_state_device_registry_starts_empty() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    assert!(
        state.device_registry.is_empty().await,
        "device registry should start empty"
    );
}

#[tokio::test]
async fn daemon_state_default_scene_starts_with_default_zone() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert!(
        scenes.active_scene_id().is_some_and(SceneId::is_default),
        "default scene should be active initially"
    );
    let zones = scenes.resolved_zones();
    assert_eq!(zones.len(), 1, "default scene should start with a zone");
    assert_eq!(zones[0].name, "Main");
    assert_eq!(zones[0].role, ZoneRole::Primary);
}

#[tokio::test]
async fn daemon_state_scene_manager_starts_with_default_scene() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(
        scenes.scene_count(),
        1,
        "scene manager should synthesize the default scene"
    );
    assert_eq!(
        scenes.active_scene_id(),
        Some(&hypercolor_types::scene::SceneId::DEFAULT)
    );
}

#[tokio::test]
async fn named_scenes_persist_across_restart() {
    let guard = TestDataDirGuard::new();
    let named_scene = hypercolor_core::scene::make_scene("Movie Night");
    let named_scene_id = named_scene.id;
    write_scene_store(&guard.scenes_path(), [named_scene]);

    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(scenes.scene_count(), 2);
    assert_eq!(scenes.active_scene_id(), Some(&SceneId::DEFAULT));
    assert_eq!(
        scenes.get(&named_scene_id).map(|scene| scene.name.as_str()),
        Some("Movie Night")
    );
}

#[tokio::test]
async fn daemon_state_config_accessor_returns_loaded_config() {
    let guard = TestDataDirGuard::new();
    let mut config = default_config();
    config.daemon.target_fps = 45;
    let temp = temp_config_file();
    // The manager is built over the same config the daemon boots with;
    // the file only has to agree with it for the accessor to be honest.
    std::fs::write(
        temp.path(),
        "schema_version = 5\n[daemon]\ntarget_fps = 45\n",
    )
    .expect("failed to write config");
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let snapshot = state.config();
    assert_eq!(snapshot.daemon.target_fps, 45);
}

// ── Signal Handler ──────────────────────────────────────────────────────────

#[tokio::test]
async fn signal_handler_channel_starts_false() {
    let rx = install_signal_handlers(ParentLifetime::Kernel);
    assert!(!*rx.borrow(), "shutdown signal should start as false");
}

/// The platform waiter flips shutdown once the claimed parent exits. The
/// claim must equal the live parent, so the test names its own parent and
/// hands in a waiter that returns immediately, standing in for the kqueue
/// watch firing.
#[cfg(unix)]
#[tokio::test]
async fn parent_death_watch_flips_shutdown_when_the_waiter_returns() {
    let parent = std::os::unix::process::parent_id();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel();
    let mut rx = install_signal_handlers_with_parent_claim(
        Some(parent),
        ParentLifetime::Watch(Box::new(move |pid| {
            let _ = seen_tx.send(pid);
        })),
    );

    tokio::time::timeout(std::time::Duration::from_secs(5), rx.changed())
        .await
        .expect("parent-death watch should flip shutdown")
        .expect("watch sender should stay alive");
    assert!(*rx.borrow());
    assert_eq!(seen_rx.recv().expect("waiter ran"), parent);
}

/// The supervising app waits for the daemon to exit, so the daemon's runtime
/// must shut down while the app is still alive and the waiter still blocked.
#[cfg(unix)]
#[test]
fn runtime_shuts_down_while_the_parent_is_still_alive() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should build");
    let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
    let (parent_exits_tx, parent_exits_rx) = std::sync::mpsc::channel::<()>();
    let shutdown_rx = runtime.block_on(async move {
        install_signal_handlers_with_parent_claim(
            Some(std::os::unix::process::parent_id()),
            ParentLifetime::Watch(Box::new(move |_pid| {
                let _ = waiting_tx.send(());
                let _ = parent_exits_rx.recv();
            })),
        )
    });
    waiting_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the waiter should start");

    let (dropped_tx, dropped_rx) = std::sync::mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(runtime);
        let _ = dropped_tx.send(());
    });
    let dropped = dropped_rx.recv_timeout(std::time::Duration::from_secs(5));
    drop(parent_exits_tx);
    dropper.join().expect("runtime drop should not panic");

    dropped.expect("the runtime should not wait for the parent to exit");
    drop(shutdown_rx);
}

/// A claim that does not match the live parent disarms the watch, so the
/// waiter never runs and shutdown never flips on its own.
#[cfg(unix)]
#[tokio::test]
async fn mismatched_parent_claim_disarms_the_watch() {
    let (seen_tx, seen_rx) = std::sync::mpsc::channel();
    let rx = install_signal_handlers_with_parent_claim(
        Some(1),
        ParentLifetime::Watch(Box::new(move |pid| {
            let _ = seen_tx.send(pid);
        })),
    );

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!*rx.borrow());
    assert!(seen_rx.try_recv().is_err());
}

// ── Shutdown Sequence ───────────────────────────────────────────────────────

#[tokio::test]
async fn shutdown_is_idempotent() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    state.start().await.expect("start should succeed");

    // Shutdown twice — second call should not panic or error.
    state
        .shutdown()
        .await
        .expect("first shutdown should succeed");
    state
        .shutdown()
        .await
        .expect("second shutdown should succeed");
}

#[tokio::test]
async fn a_stale_runtime_snapshot_never_blocks_startup() {
    let guard = TestDataDirGuard::new();
    // A snapshot written before `driver_runtime_cache` was retired. The
    // snapshot denies unknown fields, so this one no longer parses; the
    // daemon must log it and start fresh rather than refuse to boot.
    std::fs::create_dir_all(
        guard
            .runtime_state_path()
            .parent()
            .expect("runtime state path has a parent"),
    )
    .expect("data directory should be created");
    std::fs::write(
        guard.runtime_state_path(),
        serde_json::json!({
            "active_scene_id": null,
            "default_scene_zones": [],
            "active_layout_id": "layout_gone",
            "global_brightness": 0.25,
            "manual_paused": true,
            "driver_runtime_cache": {},
        })
        .to_string(),
    )
    .expect("stale snapshot should be written");

    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("a stale snapshot must not block initialization");

    state
        .start()
        .await
        .expect("a stale snapshot must not block startup");

    // Nothing from the unreadable snapshot was restored.
    assert!((state.output_power.global_brightness() - 1.0).abs() < f32::EPSILON);

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn initialize_refuses_a_session_from_a_newer_release_without_overwriting_it() {
    let guard = TestDataDirGuard::new();
    std::fs::create_dir_all(
        guard
            .runtime_state_path()
            .parent()
            .expect("runtime state path has a parent"),
    )
    .expect("state directory should be created");
    let newer = serde_json::json!({
        "schema_version": 3,
        "written_by_a_newer_release": true,
    })
    .to_string();
    std::fs::write(guard.runtime_state_path(), &newer).expect("newer session should be written");
    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();

    let Err(error) = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    ) else {
        panic!("a daemon that would save over a newer session must not start");
    };

    let message = format!("{error:#}");
    assert!(
        message.contains("failed to load the runtime session"),
        "the startup error identifies the session: {message}"
    );
    assert!(message.contains("schema 3"), "{message}");
    assert!(message.contains("newer Hypercolor"), "{message}");
    assert_eq!(
        std::fs::read_to_string(guard.runtime_state_path())
            .expect("newer session should remain readable"),
        newer,
        "startup must leave the newer release's session for that release"
    );
}

#[tokio::test]
async fn a_session_with_a_malformed_schema_version_never_blocks_startup() {
    let guard = TestDataDirGuard::new();
    std::fs::create_dir_all(
        guard
            .runtime_state_path()
            .parent()
            .expect("runtime state path has a parent"),
    )
    .expect("state directory should be created");
    // A version that is not a count is damage, like any unreadable field:
    // the daemon logs it and starts fresh.
    std::fs::write(
        guard.runtime_state_path(),
        serde_json::json!({
            "schema_version": "two",
            "active_scene_id": null,
            "default_scene_zones": [],
            "manual_paused": true,
        })
        .to_string(),
    )
    .expect("damaged session should be written");
    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();

    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("a damaged session must not block initialization");
    state
        .start()
        .await
        .expect("a damaged session must not block startup");

    assert!(
        !state.output_power.snapshot().manually_paused(),
        "nothing from the damaged session was restored"
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn daemon_start_restores_persisted_active_layout_from_disk() {
    let guard = TestDataDirGuard::new();
    let mut layouts = std::collections::HashMap::new();
    let restored_layout = SpatialLayout {
        id: "layout_restored".into(),
        name: "Restored Layout".into(),
        description: Some("Persisted layout".into()),
        canvas_width: 640,
        canvas_height: 360,
        zones: vec![],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    layouts.insert(restored_layout.id.clone(), restored_layout.clone());
    write_layout_store_fixture(&guard.layouts_path(), &layouts);
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            default_scene_zones: Vec::new(),
            active_layout_id: Some(restored_layout.id.clone()),
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: None,
        },
    );

    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    assert_eq!(state.runtime_state_path, guard.runtime_state_path());

    state.start().await.expect("start should succeed");

    let active_layout = {
        let spatial = state.spatial_engine.snapshot();
        spatial.layout().as_ref().clone()
    };
    assert_eq!(active_layout.id, restored_layout.id);
    assert_eq!(active_layout.name, restored_layout.name);

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn daemon_start_discards_legacy_runtime_brightness_and_restores_pause() {
    let guard = TestDataDirGuard::new();
    let runtime_path = guard.runtime_state_path();
    std::fs::create_dir_all(
        runtime_path
            .parent()
            .expect("runtime state path should have a parent"),
    )
    .expect("runtime state directory should build");
    std::fs::write(
        &runtime_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "active_scene_id": SceneId::DEFAULT.to_string(),
            "default_scene_zones": [],
            "active_layout_id": null,
            "global_brightness": 0.42,
            "manual_paused": true,
        }))
        .expect("legacy runtime snapshot should serialize"),
    )
    .expect("legacy runtime snapshot should write");

    let mut config = default_config();
    config.daemon.start_scene = "default".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    state.start().await.expect("start should succeed");

    assert!(state.output_power.snapshot().manually_paused());
    assert_eq!(state.output_power.global_brightness(), 1.0);
    let rewritten: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&runtime_path).expect("rewritten runtime snapshot should read"),
    )
    .expect("rewritten runtime snapshot should parse");
    assert!(rewritten.get("global_brightness").is_none());
    assert_eq!(
        state.render_loop.read().await.state(),
        RenderLoopState::Paused
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn daemon_initialize_inserts_missing_default_layout_into_store() {
    let guard = TestDataDirGuard::new();
    let mut layouts = std::collections::HashMap::new();
    let custom_layout = SpatialLayout {
        id: "layout_custom".into(),
        name: "Custom Layout".into(),
        description: Some("Persisted custom layout".into()),
        canvas_width: 640,
        canvas_height: 360,
        zones: vec![],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    layouts.insert(custom_layout.id.clone(), custom_layout);
    write_layout_store_fixture(&guard.layouts_path(), &layouts);

    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let persisted = layout_store::load(&guard.layouts_path()).expect("layout store should load");
    assert!(persisted.contains_key("default"));
    assert!(persisted.contains_key("layout_custom"));
    let default_layout = state
        .domains
        .layout
        .resolve("default")
        .await
        .expect("default layout should be present in memory");
    assert_eq!(default_layout.name, "Default Layout");
    assert_eq!(default_layout.canvas_width, config.daemon.canvas_width);
    assert_eq!(default_layout.canvas_height, config.daemon.canvas_height);
}

#[tokio::test]
async fn runtime_state_and_driver_inventory_persist_independently() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    assert_eq!(state.runtime_state_path, guard.runtime_state_path());
    state.start().await.expect("start should succeed");

    let metadata = {
        let registry = state.effect_registry.read().await;
        let (_, entry) = registry
            .iter()
            .find(|(_, entry)| matches!(entry.metadata.source, EffectSource::Native { .. }))
            .expect("expected at least one native effect in registry");
        entry.metadata.clone()
    };
    let preset_id = hypercolor_types::library::PresetId::new();

    {
        let layout = {
            let spatial = state.spatial_engine.snapshot();
            spatial.layout().as_ref().clone()
        };
        let api_state = AppState::from_daemon_state(&state);
        let mut mutation = api_state.scene_manager.begin_mutation().await;
        mutation
            .upsert_primary_zone(
                &metadata,
                std::collections::HashMap::new(),
                Some(preset_id),
                layout,
                hypercolor_types::event::ChangeTrigger::System,
                None,
            )
            .expect("native effect should activate");
        hypercolor_daemon::domain::scene::commit_scene(&api_state.domains.scene, mutation)
            .await
            .expect("native effect should commit");
    }

    let mut wled_metadata = std::collections::HashMap::new();
    wled_metadata.insert("ip".to_owned(), "10.0.0.42".to_owned());
    state
        .device_registry
        .add_with_fingerprint_and_metadata(
            DeviceInfo {
                id: DeviceId::new(),
                name: "Desk Strip".to_owned(),
                vendor: "WLED".to_owned(),
                family: DeviceFamily::new_static("wled", "WLED"),
                model: None,
                connection_type: ConnectionType::Network,
                origin: DeviceOrigin::native("wled", "wled", ConnectionType::Network),
                segments: vec![SegmentInfo {
                    name: "Main".to_owned(),
                    led_count: 30,
                    topology: DeviceTopologyHint::Strip,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                }],
                firmware_version: Some("0.15.3".to_owned()),
                capabilities: DeviceCapabilities::default(),
            },
            DeviceFingerprint::from_persisted("net:aa:bb:cc:dd:ee:ff".to_owned()),
            wled_metadata,
        )
        .await;

    state.shutdown().await.expect("shutdown should succeed");

    let snapshot = runtime_state::load(&state.runtime_state_path)
        .expect("runtime state should load")
        .expect("runtime state snapshot should exist");
    assert_eq!(snapshot.active_scene_id(), Some(SceneId::DEFAULT));
    assert_eq!(snapshot.default_looks.len(), 1);
    assert!(matches!(
        snapshot
            .default_looks
            .values()
            .flat_map(|look| &look.layers)
            .next()
            .map(|layer| &layer.source),
        Some(LayerSource::Effect {
            effect_id,
            preset_id: Some(candidate),
            ..
        }) if *effect_id == metadata.id && *candidate == preset_id
    ));
    let wled_cache = state.driver_host().driver_inventory().driver_cache("wled");
    let probe_ips: Vec<std::net::IpAddr> = serde_json::from_value(wled_cache["probe_ips"].clone())
        .expect("probe IP inventory should deserialize");
    assert_eq!(
        probe_ips,
        vec!["10.0.0.42".parse::<std::net::IpAddr>().expect("valid IP"),]
    );
}

/// A control patch answers with its runtime-session write still in flight,
/// and shutdown must not exit before the patched state is on disk. Both
/// shutdown's own whole-session save and its `flush_all` stand behind the
/// stalled write here; what a flush waits for is pinned on its own in
/// `runtime_session_write_behind_tests` and the persistence crate.
#[cfg(feature = "persistence-test-hooks")]
#[tokio::test]
async fn shutdown_leaves_the_patched_state_on_disk_with_a_write_in_flight() {
    use hypercolor_daemon::domain::MutationContext;
    use hypercolor_daemon::domain::scene_tree::{PatchLayerControls, patch_layer_controls};
    use hypercolor_daemon::persistence::AtomicFileWriter;
    use hypercolor_types::control::ControlValue;

    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    state.start().await.expect("start should succeed");

    let metadata = {
        let registry = state.effect_registry.read().await;
        registry
            .iter()
            .find(|(_, entry)| entry.metadata.source.source_stem() == Some("rainbow"))
            .map(|(_, entry)| entry.metadata.clone())
            .expect("registry should contain rainbow")
    };
    let api_state = AppState::from_daemon_state(&state);
    let layout = state.spatial_engine.snapshot().layout().as_ref().clone();
    let mut mutation = api_state.scene_manager.begin_mutation().await;
    let zone = mutation
        .upsert_primary_zone(
            &metadata,
            HashMap::new(),
            None,
            layout,
            hypercolor_types::event::ChangeTrigger::System,
            None,
        )
        .expect("rainbow should activate");
    hypercolor_daemon::domain::scene::commit_scene(&api_state.domains.scene, mutation)
        .await
        .expect("rainbow should commit");
    let layer_id = zone.layers[0].id;

    // Stall the disk, then patch: the patch answers with its write in flight.
    let runtime = AtomicFileWriter::new(&guard.runtime_state_path()).expect("runtime writer");
    let hold = runtime.hold_writes();
    patch_layer_controls(
        &api_state.domains.scene_tree,
        PatchLayerControls {
            zone_id: zone.id,
            layer_id,
            values: HashMap::from([("speed".to_owned(), ControlValue::Float(42.0))]),
            clear_bindings: Vec::new(),
            fence: None,
        },
        MutationContext::mcp(),
    )
    .await
    .expect("the patch commits while the disk is stalled");
    assert!(
        hold.wait_for_held(1, Duration::from_secs(5)),
        "a runtime-session write is in flight"
    );

    // Shutdown waits behind the stalled disk like any writer would, so let
    // the disk go once shutdown is underway.
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        hold.release();
    });
    state.shutdown().await.expect("shutdown should succeed");
    release.join().expect("release thread");

    let snapshot = runtime_state::load(&guard.runtime_state_path())
        .expect("runtime state should load")
        .expect("runtime state should exist");
    let speed = snapshot
        .default_looks
        .values()
        .flat_map(|look| &look.layers)
        .find(|layer| layer.id == layer_id)
        .and_then(|layer| match &layer.source {
            LayerSource::Effect { controls, .. } => controls.get("speed").cloned(),
            _ => None,
        });
    assert_eq!(
        speed,
        Some(ControlValue::Float(42.0)),
        "the patched control is on disk when shutdown returns"
    );
}

/// A screen placed only in a scene's primary zone is not in the layout the
/// daemon starts on, so the startup realign takes its output away, before
/// any device has been discovered. The face waits, and is stored for the
/// screen as soon as its device is known.
#[tokio::test]
async fn daemon_start_keeps_a_face_whose_screen_the_startup_layout_does_not_hold() {
    Box::pin(waiting_face_is_stored_once_its_device_is_known(None)).await;
}

/// A stop gesture that lands before discovery clears lighting. The waiting
/// face is not lighting, whichever spelling of the clear arrives.
#[tokio::test]
async fn daemon_start_keeps_a_waiting_face_through_a_zone_clear() {
    Box::pin(waiting_face_is_stored_once_its_device_is_known(Some(
        ClearBeforeDiscovery::Zone,
    )))
    .await;
}

#[tokio::test]
async fn daemon_start_keeps_a_waiting_face_through_a_scene_clear() {
    Box::pin(waiting_face_is_stored_once_its_device_is_known(Some(
        ClearBeforeDiscovery::Scene,
    )))
    .await;
}

#[derive(Clone, Copy)]
enum ClearBeforeDiscovery {
    Zone,
    Scene,
}

async fn waiting_face_is_stored_once_its_device_is_known(clear: Option<ClearBeforeDiscovery>) {
    use hypercolor_types::layer::{LayerScope, SceneLayer, SceneLayerId};
    use tower::ServiceExt;

    let guard = TestDataDirGuard::new();
    let device_id = hypercolor_types::device::DeviceId::new();
    let mut info = hypercolor_types::device::DeviceInfo {
        id: device_id,
        name: "Pump LCD".to_owned(),
        vendor: "test".to_owned(),
        family: hypercolor_types::device::DeviceFamily::new_static("test", "Test"),
        model: None,
        connection_type: hypercolor_types::device::ConnectionType::Usb,
        origin: hypercolor_types::device::DeviceOrigin::native(
            "test",
            "usb",
            hypercolor_types::device::ConnectionType::Usb,
        ),
        segments: vec![hypercolor_types::device::SegmentInfo {
            name: "Display".to_owned(),
            led_count: 0,
            topology: hypercolor_types::device::DeviceTopologyHint::Display {
                width: 480,
                height: 480,
                circular: true,
                format: hypercolor_types::device::DisplayFrameFormat::Jpeg,
            },
            color_format: hypercolor_types::device::DeviceColorFormat::Rgb,
            layout_hint: None,
        }],
        firmware_version: None,
        capabilities: hypercolor_types::device::DeviceCapabilities::default(),
    };
    info.sync_display_capabilities();
    // The layout device id the daemon will know this device by.
    let layout_device_id = {
        let registry = hypercolor_core::device::DeviceRegistry::new();
        let _ = registry.add(info.clone()).await;
        let fingerprint = registry.fingerprint_for_id(&device_id).await;
        hypercolor_core::device::DeviceLifecycleManager::canonical_layout_device_id(
            &info,
            fingerprint.as_ref(),
        )
    };

    let mut face = SceneLayer::from_effect(
        SceneLayerId::new(),
        hypercolor_types::effect::EffectId::new(uuid::Uuid::now_v7()),
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
        None,
    );
    face.scope = Some(LayerScope {
        outputs: vec!["pump-lcd".to_owned()],
    });
    let face_id = face.id;
    let mut primary = hypercolor_core::scene::default_primary_zone(SpatialLayout {
        id: "scene-local".to_owned(),
        name: "Scene Local".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![hypercolor_types::spatial::Output {
            id: "pump-lcd".to_owned(),
            name: "Pump LCD".to_owned(),
            device_id: layout_device_id,
            zone_name: Some(hypercolor_core::spatial::DISPLAY_ZONE_NAME.to_owned()),
            position: hypercolor_types::spatial::NormalizedPosition::new(0.5, 0.5),
            size: hypercolor_types::spatial::NormalizedPosition::new(0.2, 0.2),
            rotation: 0.0,
            scale: 1.0,
            display_order: 0,
            orientation: None,
            topology: hypercolor_types::spatial::LedTopology::Point,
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
    });
    primary.layers.push(face);
    let mut named_scene = hypercolor_core::scene::make_scene("Focus");
    named_scene.zones.push(primary);
    let named_scene_id = named_scene.id;
    write_scene_store(&guard.scenes_path(), [named_scene]);
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(named_scene_id.to_string()),
            default_scene_zones: Vec::new(),
            active_layout_id: None,
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: None,
        },
    );
    // The start that upgrades the files keeps every output that was lit. The
    // layout has its way with the zone on the ones after it.
    guard.upgrade_rig();

    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    state.start().await.expect("start should succeed");

    {
        let scenes = state.scene_manager.snapshot().await;
        assert_eq!(scenes.active_scene_id(), Some(&named_scene_id));
        let primary = scenes
            .active_scene()
            .and_then(hypercolor_types::scene::Scene::primary_zone)
            .expect("primary zone");
        assert!(
            primary
                .layout
                .zones
                .iter()
                .all(|output| output.id != "pump-lcd"),
            "the startup realign took the layout, which does not hold the screen"
        );
    }

    let api_state = Arc::new(AppState::from_daemon_state(&state));
    if let Some(clear) = clear {
        let primary_id = state
            .scene_manager
            .snapshot()
            .await
            .active_scene()
            .and_then(hypercolor_types::scene::Scene::primary_zone)
            .map(|zone| zone.id)
            .expect("primary zone");
        let body = match clear {
            ClearBeforeDiscovery::Zone => serde_json::json!({ "zone": primary_id }),
            ClearBeforeDiscovery::Scene => serde_json::json!({}),
        };
        let response = hypercolor_daemon::api::build_router(Arc::clone(&api_state), None)
            .oneshot(
                axum::http::Request::builder()
                    .method(axum::http::Method::POST)
                    .uri("/api/v1/scene/clear")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(body.to_string()))
                    .expect("request should build"),
            )
            .await
            .expect("the clear should answer");
        assert!(
            response.status().is_success(),
            "the clear answered {}",
            response.status()
        );
    }

    // Discovery finds the display.
    let _ = state.device_registry.add(info).await;
    api_state.domains.display.sync_connected_surfaces().await;

    let scenes = state.scene_manager.snapshot().await;
    let scene = scenes.active_scene().expect("active scene");
    let stored = scene
        .display_zone_for(device_id)
        .expect("the face is stored for its screen once the device is known");
    assert_eq!(stored.layers.len(), 1);
    assert_eq!(stored.layers[0].id, face_id);
    assert!(
        scene
            .primary_zone()
            .expect("primary zone")
            .layers
            .iter()
            .all(|layer| layer.scope.is_none()),
        "no layer scoped to the screen is left waiting in the zone"
    );
    assert!(
        scenes.resolved_zones().iter().any(|zone| zone
            .display_target
            .as_ref()
            .is_some_and(|target| target.device_id == device_id)),
        "and it reaches the render list"
    );
    drop(scenes);
    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn daemon_start_restores_named_active_scene_and_default_zones() {
    let guard = TestDataDirGuard::new();
    let named_scene = hypercolor_core::scene::make_scene("Focus");
    let named_scene_id = named_scene.id;
    write_scene_store(&guard.scenes_path(), [named_scene]);

    let default_zone = Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: "Saved Default Zone".to_owned(),
        description: None,
        layers: Vec::new(),
        layout: SpatialLayout {
            id: "default_saved".to_owned(),
            name: "Saved Default Layout".to_owned(),
            description: None,
            canvas_width: 320,
            canvas_height: 200,
            zones: Vec::new(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        },
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Primary,
        controls_version: 0,
        layers_version: 0,
    };
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(named_scene_id.to_string()),
            default_scene_zones: vec![default_zone.clone()],
            active_layout_id: None,
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: None,
        },
    );

    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    state.start().await.expect("start should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(scenes.active_scene_id(), Some(&named_scene_id));
    let default_scene = scenes
        .get(&SceneId::DEFAULT)
        .expect("default scene should exist");
    let [zone] = default_scene.zones.as_slice() else {
        panic!("the saved zone and no other: {:?}", default_scene.zones);
    };
    assert_eq!(
        zone.layout.id, "default",
        "a rig's only zone has the active layout"
    );
    assert_eq!(
        *zone,
        Zone {
            layout: zone.layout.clone(),
            ..default_zone
        }
    );
    drop(scenes);

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn outputs_only_a_locked_scene_held_stay_lit_after_the_upgrade() {
    // The layout takes the outputs while the daemon starts, after the files
    // were read. A crash before it did leaves that to the next start.
    for crashed_starts in 0..2 {
        Box::pin(assert_locked_scene_keeps_its_outputs(crashed_starts)).await;
    }
}

async fn assert_locked_scene_keeps_its_outputs(crashed_starts: usize) {
    let guard = TestDataDirGuard::new();
    let captured = SpatialLayout {
        id: "default".into(),
        name: "Captured desk".into(),
        description: Some("Saved geometry before the catalog changed".into()),
        canvas_width: 640,
        canvas_height: 480,
        zones: vec![test_zone("saved-strip", &DeviceId::new().to_string())],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let mut scene = hypercolor_core::scene::make_scene("Captured lighting");
    scene.mutation_mode = hypercolor_types::scene::SceneMutationMode::Snapshot;
    scene.layout_id = Some(LayoutId::new("default").expect("layout identity"));
    scene.zones = vec![hypercolor_core::scene::default_primary_zone(
        captured.clone(),
    )];
    let scene_id = scene.id;
    write_scene_store(&guard.scenes_path(), [scene]);
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(scene_id.to_string()),
            active_layout_id: Some("default".into()),
            ..runtime_state::ZonedSession::default()
        },
    );
    let mut config = default_config();
    config.daemon.canvas_width = 832;
    config.daemon.canvas_height = 468;
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    let temp = temp_config_file();
    for _ in 0..crashed_starts {
        drop(
            DaemonState::initialize(
                boot_config(&config),
                config_manager_for(&config, temp.path()),
                guard.host(),
            )
            .expect("initialize a daemon that never starts"),
        );
    }
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialize snapshot setup");
    state.start().await.expect("start snapshot setup");
    runtime_state::load(&guard.runtime_state_path())
        .expect("the old session was replaced once it was used")
        .expect("a session");
    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(scenes.active_scene_id(), Some(&scene_id));
    let zone = scenes
        .get(&scene_id)
        .and_then(hypercolor_types::scene::Scene::primary_zone)
        .cloned()
        .expect("saved primary zone");
    let render_layout = state.spatial_engine.snapshot().layout();
    state.shutdown().await.expect("shutdown snapshot setup");
    assert_eq!(
        (render_layout.canvas_width, render_layout.canvas_height),
        (832, 468)
    );
    assert_eq!(
        zone.layout.name, render_layout.name,
        "the rig's only zone follows the active layout, under a locked scene too"
    );
    assert_eq!(
        zone.layout.zones, captured.zones,
        "which has taken the outputs the scene was lighting"
    );
    assert_eq!(render_layout.zones.len(), captured.zones.len());
}

/// v0.10.0 kept the devices a user took out of a zone under the scene and the
/// zone, and looked them up by the active scene's primary zone.
#[tokio::test]
async fn a_device_taken_out_of_a_zone_stays_out_of_the_zone_that_takes_its_place() {
    let guard = TestDataDirGuard::new();
    let (strip, lamp) = ("usb:strip", "usb:lamp");
    let layout = |outputs| SpatialLayout {
        zones: outputs,
        ..empty_layout()
    };
    let emptied = hypercolor_core::scene::default_primary_zone(layout(Vec::new()));
    let mut scene = hypercolor_core::scene::make_scene("Fuller");
    scene.zones = vec![hypercolor_core::scene::default_primary_zone(layout(vec![
        test_zone("strip", strip),
    ]))];
    let (emptied_id, kept_id) = (emptied.id, scene.zones[0].id);
    let exclusions = guard.data_dir.join("layout-auto-exclusions.json");
    write_scene_store(&guard.scenes_path(), [scene]);
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            default_scene_zones: vec![emptied],
            ..runtime_state::ZonedSession::default()
        },
    );
    std::fs::write(
        &exclusions,
        serde_json::json!([{
            "scope": "zone",
            "scene_id": SceneId::DEFAULT,
            "zone_id": emptied_id,
            "excluded_device_ids": [strip, lamp],
        }])
        .to_string(),
    )
    .expect("exclusions should write");

    let config = default_config();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(
        scenes
            .zone_records()
            .iter()
            .map(|zone| zone.id)
            .collect::<Vec<_>>(),
        [kept_id]
    );
    drop(scenes);
    let key = hypercolor_daemon::layout_auto_exclusions::LayoutAutoExclusionKey::zone;
    assert_eq!(
        hypercolor_daemon::layout_auto_exclusions::load(&exclusions).expect("exclusions load"),
        HashMap::from([(key(kept_id), HashSet::from([lamp.to_owned()]))]),
        "the strip is in the zone, so it was let back in"
    );
}

#[tokio::test]
async fn daemon_start_activates_configured_scene_name_without_runtime_snapshot() {
    let guard = TestDataDirGuard::new();
    let selected_layout = SpatialLayout {
        id: "startup_evening".into(),
        name: "Startup Evening".into(),
        description: None,
        canvas_width: 512,
        canvas_height: 256,
        zones: Vec::new(),
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    write_layout_store_fixture(
        &guard.layouts_path(),
        &std::collections::HashMap::from([(selected_layout.id.clone(), selected_layout.clone())]),
    );
    let mut named_scene = hypercolor_core::scene::make_scene("Evening");
    let named_scene_id = named_scene.id;
    named_scene.layout_id = Some(LayoutId::new(&selected_layout.id).expect("valid layout id"));
    named_scene.activation_brightness = Some(0.35);
    write_scene_store(&guard.scenes_path(), [named_scene]);

    let mut config = default_config();
    config.daemon.start_scene = "evening".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    assert!(!guard.runtime_state_path().exists());
    state.start().await.expect("start should succeed");

    assert_eq!(
        state.scene_manager.snapshot().await.active_scene_id(),
        Some(&named_scene_id)
    );
    assert!((state.output_power.global_brightness() - 0.35).abs() < f32::EPSILON);
    assert_eq!(
        state.spatial_engine.snapshot().layout().id,
        selected_layout.id
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn starting_on_a_scene_for_one_zone_leaves_the_rig_settings_alone() {
    let guard = TestDataDirGuard::new();
    let layout = |id: &str, outputs: Vec<Output>| SpatialLayout {
        id: id.into(),
        name: id.into(),
        description: None,
        canvas_width: 512,
        canvas_height: 256,
        zones: outputs,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let evening_layout = layout("startup_evening", Vec::new());
    write_layout_store_fixture(
        &guard.layouts_path(),
        &std::collections::HashMap::from([(evening_layout.id.clone(), evening_layout.clone())]),
    );
    let strip = |id| vec![test_zone(id, &DeviceId::new().to_string())];
    let desk = hypercolor_core::scene::default_primary_zone(layout("desk", strip("desk-strip")));
    let mut theater =
        hypercolor_core::scene::default_primary_zone(layout("theater", strip("couch-strip")));
    theater.name = "Theater".to_owned();
    theater.role = hypercolor_types::scene::ZoneRole::Custom;
    let theater_id = theater.id;
    let mut studio = hypercolor_core::scene::make_scene("Studio");
    studio.zones = vec![desk, theater.clone()];
    let mut evening = hypercolor_core::scene::make_scene("Evening");
    evening.zones = vec![theater];
    evening.layout_id = Some(LayoutId::new(&evening_layout.id).expect("valid layout id"));
    evening.activation_brightness = Some(0.35);
    let evening_id = evening.id;
    write_scene_store(&guard.scenes_path(), [studio, evening]);

    let mut config = default_config();
    config.daemon.start_scene = "evening".into();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    let brightness = state.output_power.global_brightness();
    state.start().await.expect("start should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(scenes.active_scene_id(), Some(&evening_id));
    assert_eq!(scenes.zone_owner(theater_id), Some(evening_id));
    assert_eq!(scenes.zone_records().len(), 2);
    assert!((state.output_power.global_brightness() - brightness).abs() < f32::EPSILON);
    assert_ne!(
        state.spatial_engine.snapshot().layout().id,
        evening_layout.id
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn daemon_start_activates_configured_scene_id() {
    let guard = TestDataDirGuard::new();
    let named_scene = hypercolor_core::scene::make_scene("Focus");
    let named_scene_id = named_scene.id;
    write_scene_store(&guard.scenes_path(), [named_scene]);

    let mut config = default_config();
    config.daemon.start_scene = named_scene_id.to_string();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    state.start().await.expect("start should succeed");

    assert_eq!(
        state.scene_manager.snapshot().await.active_scene_id(),
        Some(&named_scene_id)
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn default_scene_contents_restore_on_restart() {
    let guard = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    let state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    let effect_id = {
        let registry = state.effect_registry.read().await;
        registry
            .iter()
            .find_map(|(_, entry)| {
                (entry.metadata.source.source_stem() == Some("breathing"))
                    .then_some(entry.metadata.id)
            })
            .expect("breathing effect should be registered")
    };
    let zone_id = ZoneId::new();
    let controls = std::collections::HashMap::from([(
        "speed".to_owned(),
        hypercolor_types::control::ControlValue::Float(4.5),
    )]);
    let mut default_settings = runtime_state::RuntimeDefaultSceneSettings::from(
        state
            .scene_manager
            .snapshot()
            .await
            .get(&SceneId::DEFAULT)
            .expect("synthesized default scene"),
    );
    default_settings.description = Some("My saved default lighting".to_owned());
    default_settings
        .metadata
        .insert("room".to_owned(), "Studio".to_owned());

    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            default_scene_zones: vec![Zone {
                audio: hypercolor_types::scene::ZoneAudio::Rig,
                id: zone_id,
                name: "Saved Default Zone".to_owned(),
                description: Some("Restored from runtime snapshot".to_owned()),
                layers: vec![SceneLayer::from_effect(
                    SceneLayerId::new(),
                    effect_id,
                    controls,
                    std::collections::HashMap::new(),
                    None,
                )],
                layout: SpatialLayout {
                    id: "default_saved".to_owned(),
                    name: "Saved Default Layout".to_owned(),
                    description: None,
                    canvas_width: 320,
                    canvas_height: 200,
                    zones: Vec::new(),
                    default_sampling_mode: SamplingMode::Bilinear,
                    default_edge_behavior: EdgeBehavior::Clamp,
                    version: 1,
                },
                brightness: 0.75,
                enabled: true,
                color: None,
                display_target: None,
                role: ZoneRole::Primary,
                controls_version: 0,
                layers_version: 0,
            }],
            active_layout_id: None,
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: Some(default_settings),
        },
    );

    drop(state);
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    state.start().await.expect("start should succeed");

    let scenes = state.scene_manager.snapshot().await;
    assert_eq!(scenes.active_scene_id(), Some(&SceneId::DEFAULT));
    let default_scene = scenes
        .get(&SceneId::DEFAULT)
        .expect("default scene should exist");
    assert_eq!(default_scene.zones.len(), 1);
    assert_eq!(
        default_scene.description.as_deref(),
        Some("My saved default lighting")
    );
    assert_eq!(
        default_scene.metadata.get("room").map(String::as_str),
        Some("Studio")
    );
    assert_eq!(default_scene.zones[0].name, "Saved Default Zone");
    assert!(matches!(
        default_scene.zones[0]
            .layers
            .first()
            .map(|layer| &layer.source),
        Some(LayerSource::Effect {
            effect_id: candidate,
            controls,
            ..
        }) if *candidate == effect_id
            && controls.get("speed")
                == Some(&hypercolor_types::control::ControlValue::Float(4.5))
    ));
    assert_eq!(default_scene.zones[0].brightness, 0.75);
    drop(scenes);

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn named_startup_preserves_inactive_default_scene_across_restart() {
    use hypercolor_daemon::domain::portable_setup::{PortableSetupService, SetupIdentity};
    use hypercolor_types::portable_setup::SetupBindings;

    let data = TestDataDirGuard::new();
    let named = hypercolor_core::scene::make_scene("Studio");
    let selected = named.id;
    write_scene_store(&data.scenes_path(), [named]);
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = selected.to_string();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    let temp = temp_config_file();
    let manager = config_manager_for(&config, temp.path());
    let mut first =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), data.host())
            .expect("first initialization");
    let mut saved = first
        .scene_manager
        .snapshot()
        .await
        .get(&SceneId::DEFAULT)
        .expect("default scene")
        .clone();
    saved.description = Some("Saved inactive lighting".into());
    saved.metadata.insert("room".into(), "Studio".into());
    saved.zones[0].brightness = 0.37;
    let effect_id = first
        .effect_registry
        .read()
        .await
        .iter()
        .find_map(|(_, entry)| {
            (entry.metadata.source.source_stem() == Some("breathing")).then_some(entry.metadata.id)
        })
        .expect("breathing effect");
    saved.zones[0].layers = vec![SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        std::collections::HashMap::from([(
            "speed".into(),
            hypercolor_types::control::ControlValue::Float(4.5),
        )]),
        std::collections::HashMap::new(),
        None,
    )];
    let saved_zone = saved.zones[0].id;
    runtime_state::save(
        &data.runtime_state_path(),
        &runtime_state::RuntimeSessionSnapshot {
            default_looks: [(saved_zone, saved.zones[0].look())].into(),
            default_scene_settings: Some((&saved).into()),
            ..runtime_state::RuntimeSessionSnapshot::default()
        },
    )
    .expect("saved default content");
    first.start().await.expect("first startup");
    let service =
        PortableSetupService::new(Arc::new(AppState::from_daemon_state(&first))).expect("service");
    let identity = SetupIdentity {
        setup_id: uuid::Uuid::now_v7(),
        name: "Named startup".into(),
    };
    let before = service
        .export(identity.clone(), &SetupBindings::default())
        .await
        .expect("first projection");
    let active = first
        .scene_manager
        .snapshot()
        .await
        .active_scene_id()
        .copied();
    first.shutdown().await.expect("first shutdown");
    drop(service);
    drop(first);

    assert_eq!(
        active,
        Some(selected),
        "configured selection overrides last selection"
    );
    let default = before
        .manifest
        .scenes
        .get(&SceneId::DEFAULT.0)
        .expect("portable default");
    assert_eq!(default.zones[0].id, saved_zone);
    assert_eq!(default.zones[0].brightness, 0.37);
    assert_eq!(default.zones[0].layers, saved.zones[0].layers);
    assert_eq!(default.description, saved.description);
    assert_eq!(default.metadata, saved.metadata);

    let mut restarted = DaemonState::initialize(boot_config(&manager.get()), manager, data.host())
        .expect("restart initialization");
    restarted.start().await.expect("restart");
    let service = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&restarted)))
        .expect("restarted service");
    let after = service
        .export(identity, &SetupBindings::default())
        .await
        .expect("restarted projection");
    restarted.shutdown().await.expect("final shutdown");
    assert_eq!(after.manifest, before.manifest);
    assert_eq!(after.revision, before.revision);
}

#[tokio::test]
async fn devices_still_being_found_do_not_stop_startup() {
    use hypercolor_daemon::domain::portable_setup::{
        PortableSetupService, RestoreMode, RestoreOptions, SetupIdentity,
    };

    let data = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    // Restoring replaces the config file, and Windows refuses that while the
    // fixture still holds it open.
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let mut first =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), data.host())
            .expect("first initialization");
    first.start().await.expect("first startup");
    let service =
        PortableSetupService::new(Arc::new(AppState::from_daemon_state(&first))).expect("service");
    let identity = SetupIdentity {
        setup_id: uuid::Uuid::now_v7(),
        name: "Studio".into(),
    };
    let bindings = service
        .assign_bindings(identity.setup_id, None)
        .await
        .expect("associations");
    let saved = service
        .export(identity, &bindings)
        .await
        .expect("saved lighting");
    service
        .restore(
            &saved.manifest,
            &bindings,
            RestoreOptions {
                operation_id: uuid::Uuid::now_v7(),
                expected_revision: saved.revision,
                mode: RestoreMode::Merge,
                apply_selection: true,
            },
        )
        .await
        .expect("accepted lighting");
    drop(service);
    first.shutdown().await.expect("first shutdown");
    drop(first);

    let mut restarted = DaemonState::initialize(boot_config(&manager.get()), manager, data.host())
        .expect("restart initialization");
    // A driver's scan is under way while startup associates saved lighting
    // with the devices it knows.
    restarted
        .discovery_in_progress
        .store(true, std::sync::atomic::Ordering::Release);
    restarted
        .start()
        .await
        .expect("startup carries on while devices are still being found");
    restarted
        .discovery_in_progress
        .store(false, std::sync::atomic::Ordering::Release);
    restarted.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn fresh_portable_setup_is_identical_after_graceful_restart() {
    use hypercolor_daemon::domain::portable_setup::{PortableSetupService, SetupIdentity};
    use hypercolor_types::portable_setup::SetupBindings;

    let data_guard = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    let temp = temp_config_file();
    let manager = config_manager_for(&config, temp.path());
    let identity = SetupIdentity {
        setup_id: uuid::Uuid::now_v7(),
        name: "Fresh setup".into(),
    };
    let mut first = DaemonState::initialize(
        boot_config(&config),
        Arc::clone(&manager),
        data_guard.host(),
    )
    .expect("first initialization");
    first.start().await.expect("first startup");
    let service = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&first)))
        .expect("first service");
    let before = service
        .export(identity.clone(), &SetupBindings::default())
        .await
        .expect("fresh projection");
    first.shutdown().await.expect("graceful shutdown");
    drop(service);
    drop(first);
    let mut restarted =
        DaemonState::initialize(boot_config(&manager.get()), manager, data_guard.host())
            .expect("restart initialization");
    restarted.start().await.expect("restart");
    let service = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&restarted)))
        .expect("restarted service");
    let after = service
        .export(identity, &SetupBindings::default())
        .await
        .expect("restarted projection");
    assert_eq!(after.manifest, before.manifest);
    assert_eq!(after.revision, before.revision);
    restarted.shutdown().await.expect("final shutdown");
}

#[tokio::test]
async fn a_session_with_no_active_scene_starts_on_the_default_scene() {
    let guard = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    let temp = temp_config_file();
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: None,
            output_stopped: true,
            ..runtime_state::ZonedSession::default()
        },
    );
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialize isolated runtime");
    state.start().await.expect("start isolated runtime");
    assert_eq!(
        state.scene_manager.snapshot().await.active_scene_id(),
        Some(&SceneId::DEFAULT)
    );
    assert_eq!(
        state.output_power.snapshot().output_override,
        hypercolor_daemon::output_power::OutputOverride::Stopped
    );
    state.shutdown().await.expect("shutdown isolated runtime");
    assert_eq!(
        runtime_state::load(&guard.runtime_state_path())
            .expect("saved runtime")
            .expect("runtime exists")
            .active_scene_id(),
        Some(SceneId::DEFAULT)
    );
}

#[cfg(feature = "persistence-test-hooks")]
// Unwinding an assertion must not strand the detached restore worker in a
// permanently failing write while Tokio waits for its blocking tasks to exit.
struct InjectedStartupCommitFailure(hypercolor_daemon::persistence::AtomicFileWriter);

#[cfg(feature = "persistence-test-hooks")]
impl Drop for InjectedStartupCommitFailure {
    fn drop(&mut self) {
        self.0.set_injected_commit_failures(0);
    }
}

#[cfg(feature = "persistence-test-hooks")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_startup_recovers_interrupted_setup_without_private_extensions() {
    use uuid::Uuid;
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_max_level(tracing::Level::DEBUG)
        .try_init();
    use hypercolor_daemon::domain::portable_setup::{
        PortableSetupService, RestoreMode, RestoreOptions, SetupIdentity,
    };
    use hypercolor_types::portable_setup::SetupBindings;

    let guard = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    config.effect_engine.watch_effects = false;
    // Atomic replacement on Windows requires the fixture handle to be closed.
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let mut daemon =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), guard.host())
            .expect("initial daemon");
    daemon.start().await.expect("initial start");
    let service = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&daemon)))
        .expect("public setup service");
    let identity = SetupIdentity {
        setup_id: Uuid::now_v7(),
        name: "Recovered lighting".into(),
    };
    let before = service
        .export(identity.clone(), &SetupBindings::default())
        .await
        .expect("initial setup");
    let mut desired = before.manifest;
    desired.output.canvas_width = 800;
    desired.output.canvas_height = 600;
    desired
        .scenes
        .get_mut(&Uuid::nil())
        .expect("default scene")
        .description = Some("Recovered before startup authoring".into());
    // Only named scenes reach scenes.json, so the failure needs changed bytes there.
    let mut named_scene = desired
        .scenes
        .get(&Uuid::nil())
        .expect("default scene")
        .clone();
    named_scene.name = "Recovered named scene".into();
    named_scene.kind = hypercolor_types::scene::SceneKind::Named;
    desired.scenes.insert(Uuid::now_v7(), named_scene);
    let operation_id = Uuid::now_v7();
    let writer = hypercolor_daemon::persistence::AtomicFileWriter::new(&guard.scenes_path())
        .expect("scene writer");
    let failure_cleanup = InjectedStartupCommitFailure(writer.clone());
    writer.set_injected_commit_failures(usize::MAX);
    let restore_service = service.clone();
    let incoming = desired.clone();
    let caller = tokio::spawn(async move {
        restore_service
            .restore(
                &incoming,
                &SetupBindings::default(),
                RestoreOptions {
                    operation_id,
                    expected_revision: before.revision,
                    mode: RestoreMode::Merge,
                    apply_selection: true,
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while writer.pending_failure().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("restore reaches injected durability failure");
    caller.abort();
    assert!(
        caller
            .await
            .expect_err("caller cancellation")
            .is_cancelled()
    );
    tokio::time::timeout(Duration::from_secs(12), daemon.shutdown())
        .await
        .expect("public shutdown releases pending guards")
        .expect("shutdown preserves pending intent");
    drop(failure_cleanup);
    writer
        .flush(Duration::from_secs(3))
        .expect("retained write converges");
    drop(service);
    drop(daemon);
    let mut restarted = DaemonState::initialize(
        boot_config(&manager.get()),
        Arc::clone(&manager),
        guard.host(),
    )
    .expect("restart initialization");
    use futures_util::FutureExt as _;
    let recovery = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(Duration::from_secs(10), restarted.start())
            .await
            .expect("public start completes recovery")
            .expect("public recovery succeeds");
        let restored = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&restarted)))
            .expect("restarted service");
        assert_eq!(
            restored
                .last_restore_receipt(identity.setup_id)
                .await
                .expect("receipt")
                .expect("committed receipt")
                .operation_id,
            operation_id
        );
        assert_eq!(
            restored
                .export(identity, &SetupBindings::default())
                .await
                .expect("coherent public export")
                .manifest,
            desired
        );
    })
    .catch_unwind()
    .await;
    // Recovery owns a detached worker. Close its writers before propagating
    // any assertion panic, including the unchanged startup deadline.
    let shutdown = restarted.shutdown().await;
    if let Err(panic) = recovery {
        if let Err(error) = &shutdown {
            eprintln!("shutdown after recovery assertion failed: {error:#}");
        }
        std::panic::resume_unwind(panic);
    }
    shutdown.expect("normal shutdown after recovery");
}

#[tokio::test]
async fn paused_startup_seeds_and_reasserts_late_connected_device_output() {
    let guard = TestDataDirGuard::new();
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            manual_paused: true,
            ..runtime_state::ZonedSession::default()
        },
    );

    let mut config = default_config();
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");
    state.start().await.expect("start should succeed");

    let device_id = DeviceId::new();
    let layout_device_id = device_id.to_string();
    let writes = Arc::new(AtomicUsize::new(0));
    let write_notify = Arc::new(tokio::sync::Notify::new());
    state
        .device_registry
        .add(DeviceInfo {
            id: device_id,
            name: "Late Paused Strip".to_owned(),
            vendor: "TestVendor".to_owned(),
            family: DeviceFamily::new_static("static-hold-test", "Static Hold Test"),
            model: None,
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native(
                "static-hold-test",
                "static-hold-test",
                ConnectionType::Usb,
            ),
            segments: vec![SegmentInfo {
                name: "Main".to_owned(),
                led_count: 30,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            }],
            firmware_version: None,
            capabilities: DeviceCapabilities {
                led_count: 30,
                supports_direct: true,
                max_fps: 60,
                ..DeviceCapabilities::default()
            },
        })
        .await;
    assert!(
        state
            .device_registry
            .set_state(&device_id, hypercolor_types::device::DeviceState::Connected,)
            .await,
        "late device should enter connected state"
    );
    let api_state = Arc::new(AppState::from_daemon_state(&state));
    let response = hypercolor_daemon::api::layouts::preview_layout(
        State(api_state),
        hypercolor_daemon::api::extract::ApiJson(SpatialLayout {
            id: "late-paused-layout".to_owned(),
            name: "Late Paused Layout".to_owned(),
            description: None,
            canvas_width: 32,
            canvas_height: 18,
            zones: vec![test_zone("late-paused-zone", &layout_device_id)],
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }),
    )
    .await;
    assert_eq!(response.status(), http::StatusCode::OK);
    {
        let mut manager = state.backend_manager.lock().await;
        manager.register_backend(Arc::new(StaticHoldRecordingBackend {
            writes: Arc::clone(&writes),
            write_notify: Arc::clone(&write_notify),
        }));
        manager
            .connect_device("static-hold-test", device_id, &layout_device_id)
            .await
            .expect("late device should connect while output is paused");
    }

    state.event_bus.publish(HypercolorEvent::DeviceConnected {
        device_id: device_id.to_string(),
        name: "Late Paused Strip".to_owned(),
        origin: DeviceOrigin::native("static-hold-test", "static-hold-test", ConnectionType::Usb),
        led_count: 30,
        zones: Vec::new(),
    });

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let notified = write_notify.notified();
            if writes.load(Ordering::Acquire) >= 2 {
                break;
            }
            notified.await;
        }
    })
    .await
    .expect("late-connected device should receive black and a repeated hold");
    let scene_canvas = state.event_bus.scene_canvas_receiver();
    let scene_canvas = scene_canvas.borrow();
    assert!(scene_canvas.width > 0);
    assert!(
        scene_canvas
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| { pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0 && pixel[3] == 255 })
    );

    state.shutdown().await.expect("shutdown should succeed");
}

#[tokio::test]
async fn event_bus_receives_startup_event() {
    let guard = TestDataDirGuard::new();
    let config = default_config();
    let temp = temp_config_file();
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    // Subscribe before starting so we catch the DaemonStarted event.
    let mut rx = state.event_bus.subscribe_all();

    state.start().await.expect("start should succeed");

    // Runtime restoration may publish scene events first; keep receiving until
    // the startup marker arrives.
    let event = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = rx.recv().await.expect("should receive startup event");
            if matches!(
                event.event,
                hypercolor_types::event::HypercolorEvent::DaemonStarted { .. }
            ) {
                break event;
            }
        }
    })
    .await
    .expect("timed out waiting for DaemonStarted event");
    assert!(
        matches!(
            event.event,
            hypercolor_types::event::HypercolorEvent::DaemonStarted { .. }
        ),
        "first event should be DaemonStarted"
    );
    state.shutdown().await.expect("shutdown should succeed");
}

#[test]
fn collect_unmapped_prefixed_layout_targets_returns_only_missing_matching_prefixes() {
    let layout = SpatialLayout {
        id: "layout_test".to_owned(),
        name: "Test".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![
            test_zone("zone_usb", "usb:laptop"),
            test_zone("zone_alpha_mapped", "driver-alpha:desk"),
            test_zone("zone_alpha_missing", "driver-alpha:wall"),
            test_zone("zone_alpha_missing_dup", "driver-alpha:wall"),
            test_zone("zone_beta", "driver-beta:bridge"),
        ],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let routing = BackendRoutingDebugSnapshot {
        backend_ids: vec!["usb".to_owned(), "driver-alpha".to_owned()],
        mapping_count: 2,
        queue_count: 2,
        mappings: vec![
            LayoutRoutingDebugEntry {
                layout_device_id: "usb:laptop".to_owned(),
                backend_id: "usb".to_owned(),
                device_id: "device_usb".to_owned(),
                backend_registered: true,
                queue_active: true,
            },
            LayoutRoutingDebugEntry {
                layout_device_id: "driver-alpha:desk".to_owned(),
                backend_id: "driver-alpha".to_owned(),
                device_id: "device_alpha".to_owned(),
                backend_registered: true,
                queue_active: true,
            },
        ],
        orphaned_queues: Vec::<OrphanedQueueDebugEntry>::new(),
    };

    let unmapped = collect_unmapped_prefixed_layout_targets(&layout, &routing, "driver-alpha:");
    assert_eq!(unmapped, vec!["driver-alpha:wall".to_owned()]);
}

#[test]
fn collect_unmapped_driver_layout_targets_groups_missing_registered_driver_prefixes() {
    let layout = SpatialLayout {
        id: "layout_test".to_owned(),
        name: "Test".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![
            test_zone("zone_usb", "usb:laptop"),
            test_zone("zone_alpha_mapped", "driver-alpha:desk"),
            test_zone("zone_alpha_missing", "driver-alpha:wall"),
            test_zone("zone_alpha_missing_dup", "driver-alpha:wall"),
            test_zone("zone_beta_missing", "driver-beta:bridge"),
            test_zone("zone_gamma_ignored", "driver-gamma:panels"),
        ],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let routing = BackendRoutingDebugSnapshot {
        backend_ids: vec!["usb".to_owned(), "driver-alpha".to_owned()],
        mapping_count: 2,
        queue_count: 2,
        mappings: vec![
            LayoutRoutingDebugEntry {
                layout_device_id: "usb:laptop".to_owned(),
                backend_id: "usb".to_owned(),
                device_id: "device_usb".to_owned(),
                backend_registered: true,
                queue_active: true,
            },
            LayoutRoutingDebugEntry {
                layout_device_id: "driver-alpha:desk".to_owned(),
                backend_id: "driver-alpha".to_owned(),
                device_id: "device_alpha".to_owned(),
                backend_registered: true,
                queue_active: true,
            },
        ],
        orphaned_queues: Vec::<OrphanedQueueDebugEntry>::new(),
    };
    let driver_ids = vec!["driver-alpha".to_owned(), "driver-beta".to_owned()];

    let unmapped = collect_unmapped_driver_layout_targets(&layout, &routing, &driver_ids);

    assert_eq!(unmapped.len(), 2);
    assert_eq!(
        unmapped["driver-alpha"],
        vec!["driver-alpha:wall".to_owned()]
    );
    assert_eq!(
        unmapped["driver-beta"],
        vec!["driver-beta:bridge".to_owned()]
    );
}

#[test]
fn collect_unmapped_prefixed_layout_targets_ignores_unmatched_prefixes() {
    let layout = SpatialLayout {
        id: "layout_test".to_owned(),
        name: "Test".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![
            test_zone("zone_usb", "usb:laptop"),
            test_zone("zone_beta", "driver-beta:bridge"),
        ],

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let routing = BackendRoutingDebugSnapshot {
        backend_ids: vec!["usb".to_owned()],
        mapping_count: 1,
        queue_count: 1,
        mappings: vec![LayoutRoutingDebugEntry {
            layout_device_id: "usb:laptop".to_owned(),
            backend_id: "usb".to_owned(),
            device_id: "device_usb".to_owned(),
            backend_registered: true,
            queue_active: true,
        }],
        orphaned_queues: Vec::<OrphanedQueueDebugEntry>::new(),
    };

    let unmapped = collect_unmapped_prefixed_layout_targets(&layout, &routing, "driver-alpha:");
    assert!(unmapped.is_empty());
}

fn test_zone(id: &str, device_id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: device_id.to_owned(),
        zone_name: None,
        position: NormalizedPosition { x: 0.5, y: 0.5 },
        size: NormalizedPosition { x: 0.25, y: 0.1 },
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Strip {
            count: 30,
            direction: StripDirection::LeftToRight,
        },
        led_positions: Vec::new(),
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        display_order: 0,
        attachment: None,
        brightness: None,
        led_mapping: None,
    }
}

#[tokio::test]
async fn effect_error_fallback_worker_clears_active_zones_when_configured() {
    let guard = TestDataDirGuard::new();
    let mut config = default_config();
    config.effect_engine.effect_error_fallback = EffectErrorFallbackPolicy::ClearZones;
    let temp = temp_config_file();
    std::fs::write(
        temp.path(),
        toml::to_string(&config).expect("serialize test config"),
    )
    .expect("write test config");
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("daemon state should initialize");
    state.start().await.expect("start should succeed");

    let metadata = {
        let registry = state.effect_registry.read().await;
        let (_, entry) = registry
            .iter()
            .find(|(_, entry)| matches!(entry.metadata.source, EffectSource::Native { .. }))
            .expect("expected at least one native effect in registry");
        entry.metadata.clone()
    };

    let zone_id = {
        let layout = {
            let spatial = state.spatial_engine.snapshot();
            spatial.layout().as_ref().clone()
        };
        let api_state = AppState::from_daemon_state(&state);
        let mut mutation = api_state.scene_manager.begin_mutation().await;
        let zone_id = mutation
            .upsert_primary_zone(
                &metadata,
                std::collections::HashMap::new(),
                None,
                layout,
                hypercolor_types::event::ChangeTrigger::System,
                None,
            )
            .expect("native effect should activate")
            .id;
        hypercolor_daemon::domain::scene::commit_scene(&api_state.domains.scene, mutation)
            .await
            .expect("native effect should commit");
        zone_id
    };

    let mut rx = state.event_bus.subscribe_all();
    state.event_bus.publish(HypercolorEvent::EffectError {
        effect_id: metadata.id.to_string(),
        error: "render exploded".to_owned(),
        fallback: None,
    });

    let mut saw_stopped = false;
    let mut saw_fallback_event = false;
    let mut saw_zone_update = false;
    let expected_effect_id = metadata.id.to_string();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !(saw_stopped && saw_fallback_event && saw_zone_update) {
            let event = rx.recv().await.expect("effect-error fallback event");
            match event.event {
                HypercolorEvent::EffectStopped { effect, reason, .. }
                    if effect.id == expected_effect_id && reason == EffectStopReason::Error =>
                {
                    saw_stopped = true;
                }
                HypercolorEvent::EffectError {
                    effect_id,
                    fallback,
                    ..
                } if effect_id == expected_effect_id
                    && fallback.as_deref() == Some("clear_zones") =>
                {
                    saw_fallback_event = true;
                }
                HypercolorEvent::ZoneChanged {
                    zone_id: changed, ..
                } if changed == zone_id => {
                    saw_zone_update = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("effect-error fallback worker should react");

    let cleared_effect = {
        let scene_manager = state.scene_manager.snapshot().await;
        scene_manager
            .active_scene()
            .and_then(|scene| scene.zones.iter().find(|zone| zone.id == zone_id))
            .and_then(|zone| zone.effect_ids().next())
    };
    assert_eq!(cleared_effect, None);

    let response = get_status(State(Arc::new(AppState::from_daemon_state(&state)))).await;
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("status body should read");
    let json: Value = serde_json::from_slice(&body).expect("status should serialize");
    assert_eq!(json["data"]["effect_health"]["errors_total"], 1);
    assert_eq!(json["data"]["effect_health"]["fallbacks_applied_total"], 1);

    state.shutdown().await.expect("shutdown should succeed");
}

#[test]
fn browser_e2e_config_disables_every_compiled_driver() {
    let fixture: HypercolorConfig =
        toml::from_str(include_str!("../../../e2e/harness/browser-config.toml"))
            .expect("fixture config should deserialize");
    for id in default_config().drivers.keys() {
        assert!(
            fixture
                .drivers
                .get(id)
                .is_some_and(|driver| !driver.enabled),
            "browser fixture must explicitly disable compiled driver {id}"
        );
    }
}

#[tokio::test]
async fn unavailable_offline_default_face_survives_real_restart() {
    use hypercolor_daemon::domain::portable_setup::{PortableSetupService, SetupIdentity};
    use hypercolor_types::portable_setup::SetupBindings;

    let data_guard = TestDataDirGuard::new();
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    // Atomic replacement on Windows requires the fixture handle to be closed.
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let identity = SetupIdentity {
        setup_id: uuid::Uuid::now_v7(),
        name: "Fresh setup".into(),
    };
    let mut first = DaemonState::initialize(
        boot_config(&config),
        Arc::clone(&manager),
        data_guard.host(),
    )
    .expect("first initialization");
    use futures_util::FutureExt as _;
    let restored = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            first.start().await.expect("first startup");
            let service = PortableSetupService::new(Arc::new(AppState::from_daemon_state(&first)))
                .expect("first service");
            let before = service
                .export(identity.clone(), &SetupBindings::default())
                .await
                .expect("fresh projection");
            let target = uuid::Uuid::now_v7();
            let mut desired = before.manifest;
            desired.devices.insert(
                target,
                hypercolor_types::portable_setup::PortableDevice {
                    name: "Unplugged panel".into(),
                    portable_key: None,
                    driver_id: "test".into(),
                    vendor_id: None,
                    product_id: None,
                    model: None,
                    led_count: 0,
                    binding_hint: None,
                },
            );
            desired.display_faces.insert(
                target,
                hypercolor_types::portable_setup::PortableDisplayFace {
                    effect_id: hypercolor_types::effect::EffectId::new(uuid::Uuid::now_v7()),
                    controls: std::collections::HashMap::new(),
                    blend_mode: hypercolor_types::layer::BlendMode::Alpha,
                    opacity: 0.65,
                },
            );
            let accepted = service
                .restore(
                    &desired,
                    &SetupBindings::default(),
                    hypercolor_daemon::domain::portable_setup::RestoreOptions {
                        operation_id: uuid::Uuid::now_v7(),
                        expected_revision: before.revision,
                        mode: hypercolor_daemon::domain::portable_setup::RestoreMode::Merge,
                        apply_selection: true,
                    },
                )
                .await
                .expect("offline resource restore");
            assert_eq!(accepted.unresolved_bindings, vec![target]);
            let exported = service
                .export(identity.clone(), &SetupBindings::default())
                .await
                .expect("immediate export");
            assert_eq!(exported.manifest, desired);
            (accepted, desired)
        })
        .await
        .expect("offline restore and export complete")
    })
    .catch_unwind()
    .await;
    let shutdown = first.shutdown().await;
    let (accepted, desired) = match restored {
        Ok(restored) => restored,
        Err(panic) => {
            if let Err(error) = &shutdown {
                eprintln!("shutdown after offline restore assertion failed: {error:#}");
            }
            std::panic::resume_unwind(panic);
        }
    };
    shutdown.expect("graceful shutdown");
    drop(first);
    let mut restarted =
        DaemonState::initialize(boot_config(&manager.get()), manager, data_guard.host())
            .expect("restart initialization");
    let recovered = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            restarted.start().await.expect("restart");
            let service =
                PortableSetupService::new(Arc::new(AppState::from_daemon_state(&restarted)))
                    .expect("restarted service");
            let after = service
                .export(identity, &SetupBindings::default())
                .await
                .expect("restarted projection");
            assert_eq!(after.manifest, desired);
            assert_eq!(after.revision, accepted.applied.revision);
        })
        .await
        .expect("offline restart and export complete");
    })
    .catch_unwind()
    .await;
    let shutdown = restarted.shutdown().await;
    if let Err(panic) = recovered {
        if let Err(error) = &shutdown {
            eprintln!("shutdown after offline restart assertion failed: {error:#}");
        }
        std::panic::resume_unwind(panic);
    }
    shutdown.expect("final shutdown");
}

// ── What a restart restores into the active layout ───────────────────────

/// A daemon that restores its last session and reaches nothing.
fn last_session_config() -> HypercolorConfig {
    let mut config = default_config();
    for driver in config.drivers.values_mut() {
        driver.enabled = false;
    }
    config.daemon.start_scene = "last".into();
    config.discovery.background_enabled = false;
    config.discovery.mdns_enabled = false;
    config.effect_engine.watch_effects = false;
    config.audio.enabled = false;
    config.capture.enabled = false;
    config.input.enabled = false;
    config
}

/// One request against a running daemon's API, fenced when a revision is
/// given. Answers the status and the response's `data`.
async fn api_call(
    app: &Router,
    method: &str,
    uri: &str,
    revision: Option<u64>,
    body: Option<Value>,
) -> (http::StatusCode, Value) {
    use tower::ServiceExt;

    let mut request = http::Request::builder().method(method).uri(uri);
    if let Some(revision) = revision {
        request = request.header(http::header::IF_MATCH, format!("\"{revision}\""));
    }
    let request = match body {
        Some(body) => request
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string())),
        None => request.body(axum::body::Body::empty()),
    }
    .expect("request should build");
    let response = tokio::time::timeout(Duration::from_secs(10), app.clone().oneshot(request))
        .await
        .expect("the daemon should answer")
        .expect("request should run");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body should read");
    let value: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("response body should be JSON")
    };
    assert!(
        status.is_success(),
        "{method} {uri} answered {status}: {value}"
    );
    (status, value["data"].clone())
}

/// The live scene's id, revision, and primary zone.
async fn live_primary(app: &Router) -> (Value, u64, Value) {
    let (_, document) = api_call(app, "GET", "/api/v1/scene", None, None).await;
    let primary = document["zones"]
        .as_array()
        .expect("zones")
        .iter()
        .find(|zone| zone["role"] == "primary")
        .cloned()
        .expect("the live scene has a primary zone");
    (
        document["id"].clone(),
        document["revision"].as_u64().expect("revision"),
        primary,
    )
}

/// A simulated display whose screen the live primary zone places, the way
/// Studio's "+" places it.
struct PlacedPanel {
    device: String,
    layout_device: String,
    output: String,
}

async fn place_simulated_panel(state: &AppState, app: &Router) -> PlacedPanel {
    let (_, created) = api_call(
        app,
        "POST",
        "/api/v1/simulators/displays",
        None,
        Some(serde_json::json!({
            "name": "Panel", "width": 480, "height": 480, "circular": true, "enabled": true
        })),
    )
    .await;
    let device_id = created["id"].as_str().expect("simulator id").to_owned();
    // What the daemon does when a display connects.
    state.domains.display.sync_connected_surfaces().await;
    let layout_device_id = state
        .scene_manager
        .snapshot()
        .await
        .screen_surfaces()
        .iter()
        .find(|(_, surface)| surface.device_id.to_string() == device_id)
        .map(|(layout_id, _)| layout_id.clone())
        .expect("a created display is a known screen");
    let (scene_id, revision, primary) = live_primary(app).await;
    let (_, receipt) = api_call(
        app,
        "POST",
        "/api/v1/scene/members/edit",
        Some(revision),
        Some(serde_json::json!({
            "scene_id": scene_id,
            "assignment": {
                "zone_id": primary["id"],
                "device_id": layout_device_id,
                "segments": ["Display"],
            },
        })),
    )
    .await;
    let output_id = receipt["changes"][0]["after"]["output"]["id"]
        .as_str()
        .expect("the screen was placed")
        .to_owned();
    PlacedPanel {
        device: device_id,
        layout_device: layout_device_id,
        output: output_id,
    }
}

/// Create a named scene with one zone of lights and switch to it.
async fn activate_named_scene(app: &Router) -> String {
    let (_, created) = api_call(
        app,
        "POST",
        "/api/v1/scenes",
        None,
        Some(serde_json::json!({ "name": "Gaming" })),
    )
    .await;
    let scene_id = created["id"].as_str().expect("scene id").to_owned();
    api_call(
        app,
        "POST",
        &format!("/api/v1/scenes/{scene_id}/activate"),
        None,
        Some(serde_json::json!({})),
    )
    .await;
    scene_id
}

/// Every place a restart could bring `panel`'s box back from.
async fn assert_panel_is_gone_everywhere(
    state: &DaemonState,
    guard: &TestDataDirGuard,
    panel: &PlacedPanel,
    scene_id: &str,
    when: &str,
) {
    let scenes = state.scene_manager.snapshot().await;
    let active = scenes.active_scene().expect("a scene is active");
    assert_eq!(
        active.id.to_string(),
        scene_id,
        "the last session is restored"
    );
    let holds_panel = |outputs: &[Output]| {
        outputs
            .iter()
            .any(|output| output.device_id == panel.layout_device)
    };
    assert!(
        !holds_panel(&active.primary_zone().expect("primary zone").layout.zones),
        "{when}, the live scene's zone does not hold the box"
    );
    assert!(
        !holds_panel(&state.spatial_engine.snapshot().layout().zones),
        "{when}, the active layout does not hold the box"
    );
    for (id, stored) in layout_store::load(&guard.layouts_path()).expect("layout store loads") {
        assert!(
            !holds_panel(&stored.zones),
            "{when}, stored layout {id} does not hold the box"
        );
    }
}

/// The Default scene's zone is persisted with the session whichever scene
/// is active, and it is realigned only when it is activated. While a named
/// scene is active it is a stale copy, and nothing it still holds may be
/// read as an output the layout should have.
#[tokio::test]
async fn a_screen_taken_out_under_a_named_scene_stays_out_across_a_restart() {
    let guard = TestDataDirGuard::new();
    let config = last_session_config();
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let mut first =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), guard.host())
            .expect("first initialization");
    first.start().await.expect("first startup");
    let app_state = Arc::new(AppState::from_daemon_state(&first));
    let app = hypercolor_daemon::api::build_router(Arc::clone(&app_state), None);
    let panel = place_simulated_panel(&app_state, &app).await;
    let scene_id = activate_named_scene(&app).await;
    let (_, revision, primary) = live_primary(&app).await;
    assert!(
        primary["members"]
            .as_array()
            .expect("members")
            .iter()
            .any(|member| member["id"] == panel.output.as_str()),
        "the named scene follows the layout the screen was placed in"
    );

    api_call(
        &app,
        "DELETE",
        &format!(
            "/api/v1/scene/zones/{}/members/{}",
            primary["id"].as_str().expect("zone id"),
            panel.output
        ),
        Some(revision),
        None,
    )
    .await;
    assert_panel_is_gone_everywhere(&first, &guard, &panel, &scene_id, "before the restart").await;

    drop(app);
    drop(app_state);
    first.shutdown().await.expect("graceful shutdown");
    drop(first);
    let mut restarted = DaemonState::initialize(boot_config(&manager.get()), manager, guard.host())
        .expect("restart initialization");
    restarted.start().await.expect("restart");

    assert_panel_is_gone_everywhere(&restarted, &guard, &panel, &scene_id, "after the restart")
        .await;
    restarted.shutdown().await.expect("final shutdown");
}

#[tokio::test]
async fn a_display_deleted_under_a_named_scene_stays_deleted_across_a_restart() {
    let guard = TestDataDirGuard::new();
    let config = last_session_config();
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let mut first =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), guard.host())
            .expect("first initialization");
    first.start().await.expect("first startup");
    let app_state = Arc::new(AppState::from_daemon_state(&first));
    let app = hypercolor_daemon::api::build_router(Arc::clone(&app_state), None);
    let panel = place_simulated_panel(&app_state, &app).await;
    let scene_id = activate_named_scene(&app).await;

    api_call(
        &app,
        "DELETE",
        &format!("/api/v1/simulators/displays/{}", panel.device),
        None,
        None,
    )
    .await;
    assert_panel_is_gone_everywhere(&first, &guard, &panel, &scene_id, "before the restart").await;

    drop(app);
    drop(app_state);
    first.shutdown().await.expect("graceful shutdown");
    drop(first);
    let mut restarted = DaemonState::initialize(boot_config(&manager.get()), manager, guard.host())
        .expect("restart initialization");
    restarted.start().await.expect("restart");

    assert_panel_is_gone_everywhere(&restarted, &guard, &panel, &scene_id, "after the restart")
        .await;
    restarted.shutdown().await.expect("final shutdown");
}

/// A scene that is in front in one zone and behind in another comes back that
/// way.
#[tokio::test]
async fn a_restart_puts_a_scene_back_in_its_place_in_every_zone() {
    let guard = TestDataDirGuard::new();
    let config = last_session_config();
    let temp = temp_config_file().into_temp_path();
    let manager = config_manager_for(&config, &temp);
    let mut first =
        DaemonState::initialize(boot_config(&config), Arc::clone(&manager), guard.host())
            .expect("first initialization");
    first.start().await.expect("first startup");
    let app_state = Arc::new(AppState::from_daemon_state(&first));
    let app = hypercolor_daemon::api::build_router(Arc::clone(&app_state), None);
    for (uri, body) in [
        (
            "/api/v1/scene/zones",
            serde_json::json!({ "name": "Theater" }),
        ),
        ("/api/v1/scenes", serde_json::json!({ "name": "Studio" })),
        (
            "/api/v1/scenes",
            serde_json::json!({ "name": "Movie", "zones": ["Theater"] }),
        ),
        ("/api/v1/scenes/Studio/activate", serde_json::json!({})),
        ("/api/v1/scenes/Movie/activate", serde_json::json!({})),
        (
            "/api/v1/scenes/Studio/activate",
            serde_json::json!({ "zones": ["Theater"] }),
        ),
    ] {
        api_call(&app, "POST", uri, None, Some(body)).await;
    }
    let stack = async |state: &DaemonState| {
        let scenes = state.scene_manager.snapshot().await;
        scenes.priority_stack().entries().to_vec()
    };
    let before = stack(&first).await;
    assert_eq!(before.len(), 4, "Studio, Movie, Studio, Default");
    assert_eq!(before[0].scene_id, before[2].scene_id);

    drop(app);
    drop(app_state);
    first.shutdown().await.expect("graceful shutdown");
    drop(first);
    let mut restarted = DaemonState::initialize(boot_config(&manager.get()), manager, guard.host())
        .expect("restart initialization");
    restarted.start().await.expect("restart");
    assert_eq!(stack(&restarted).await, before);
    restarted.shutdown().await.expect("final shutdown");
}

/// Releases through 0.9.0 wrote a member assigned in Studio to the scene's
/// zone alone, and counted on the next start to carry it into the layout.
/// A session they saved with the Default scene active still gets that.
#[tokio::test]
async fn startup_adopts_members_the_default_scene_held_while_it_was_active() {
    let guard = TestDataDirGuard::new();
    let config = last_session_config();
    let temp = temp_config_file();
    let mut zone = hypercolor_core::scene::default_primary_zone(empty_layout());
    zone.layout.zones.push(test_zone("fan-ring", "usb:radio"));
    write_old_session(
        &guard.runtime_state_path(),
        &runtime_state::ZonedSession {
            active_scene_id: Some(SceneId::DEFAULT.to_string()),
            default_scene_zones: vec![zone],
            active_layout_id: None,
            manual_paused: false,
            output_stopped: false,
            default_scene_settings: None,
        },
    );
    let mut state = DaemonState::initialize(
        boot_config(&config),
        config_manager_for(&config, temp.path()),
        guard.host(),
    )
    .expect("initialization should succeed");

    state.start().await.expect("start should succeed");

    let holds_ring = |outputs: &[Output]| outputs.iter().any(|output| output.id == "fan-ring");
    let layout = state.spatial_engine.snapshot().layout();
    assert!(
        holds_ring(&layout.zones),
        "the active layout adopts the member the zone held"
    );
    let stored = layout_store::load(&guard.layouts_path()).expect("layout store loads");
    assert!(
        holds_ring(&stored.get(&layout.id).expect("the layout is stored").zones),
        "and stores it, so the next start needs no adoption"
    );
    let scenes = state.scene_manager.snapshot().await;
    assert!(holds_ring(
        &scenes
            .active_scene()
            .and_then(|scene| scene.primary_zone())
            .expect("the default scene's primary zone")
            .layout
            .zones
    ));
    drop(scenes);
    state.shutdown().await.expect("shutdown should succeed");
}
