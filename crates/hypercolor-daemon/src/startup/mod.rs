//! Daemon startup orchestration, state management, and graceful shutdown.
//!
//! [`DaemonState`] is the top-level container for all subsystems. It wires
//! together configuration, the device registry, effect registry, spatial engine,
//! backend manager, scene manager, event bus, and render loop — then exposes
//! [`start`](DaemonState::start) and [`shutdown`](DaemonState::shutdown) for
//! lifecycle management.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;

use hypercolor_core::asset::AssetLibrary;
use hypercolor_core::attachment::ComponentRegistry;
use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::config::ConfigManager;
use hypercolor_core::device::{
    BackendManager, DeviceLifecycleManager, DeviceRegistry, UsbProtocolConfigStore,
};
use hypercolor_core::effect::EffectRegistry;
use hypercolor_core::engine::RenderLoop;
use hypercolor_core::input::screen::ScreenCapacityStatusHandle;
use hypercolor_core::input::{InputManager, SourceStatusRegistry};
use hypercolor_core::session::SessionMonitor;
use hypercolor_driver_support::CredentialStore;
use hypercolor_network::DriverModuleRegistry;
use hypercolor_types::config::HypercolorConfig;
use hypercolor_types::device::DeviceId;
use hypercolor_types::server::ServerIdentity;

use crate::attachment_profiles::ComponentProfileStore;
use crate::device_metrics::DeviceMetricsSnapshotStore;
use crate::device_settings::DeviceSettingsAccess;
use crate::discovery;
use crate::display_output::DisplayOutputThread;
use crate::display_preferences::DisplayPreferencesStore;
use crate::domain::context::DomainContexts;
use crate::domain::scene::SceneService;
use crate::domain::spatial::SpatialService;
use crate::extensions::{ApiExtension, DaemonLifecycleExtension, ExtensionRegistry};
use crate::interaction_routing::InteractionRoutingControl;
use crate::logical_devices::LogicalDevice;
use crate::network::DaemonDriverHost;
use crate::output_power::OutputPower;
use crate::performance::PerformanceTracker;
use crate::persistence::AtomicWriteOutcome;
use crate::playlist_runtime::PlaylistRuntimeState;
use crate::preview_runtime::PreviewRuntime;
use crate::render_thread::{ConfiguredFpsTier, InputPublicationDemandHandle, RenderThread};
use crate::scene_transactions::SceneTransactionQueue;
use crate::session::SessionController;
use crate::simulators::{SimulatedDisplayRuntime, SimulatedDisplayStore};
use crate::zone_layout_preview::ZoneLayoutPreviewStore;

mod acceleration;
pub mod banner;
mod config;
pub(crate) mod cpu_scheduling;
mod discovery_worker;
mod host;
pub(crate) mod input_status_events;
mod lifecycle;
pub mod logging;
mod macos_owner_watch;
mod progress;
pub(crate) mod services;
mod signals;

pub(crate) use acceleration::{
    CompositorAccelerationResolution, cpu_compositor_acceleration_resolution,
    resolve_compositor_acceleration_mode,
};
pub(crate) use config::normalize_daemon_driver_configs;
pub(crate) use config::system_host_names;
pub use config::{config_sources, default_config, parse_config_toml};
pub use discovery_worker::{
    collect_unmapped_driver_layout_targets, collect_unmapped_prefixed_layout_targets,
};
pub use host::HostPorts;
pub(crate) use host::{AudioInputSpec, HostCapabilities};
pub use progress::StartupProgress;
pub(crate) use progress::startup_step;
pub use signals::{
    ParentLifetime, SUPERVISED_PARENT_PID_ENV, install_signal_handlers,
    install_signal_handlers_with_parent_claim,
};

pub(crate) async fn persist_scene_store_snapshot(
    scene_manager: &crate::domain::scene::SceneService,
) -> anyhow::Result<Option<AtomicWriteOutcome>> {
    scene_manager.persist_snapshot().await
}

/// The top-level daemon state, holding all subsystems.
///
/// Each subsystem is wrapped in `Arc<Mutex<_>>` or `Arc<RwLock<_>>` so they
/// can be shared across the API server, render loop, MCP server, and event
/// handlers without contention.
///
/// The domain graph is the primary transport-facing surface. Raw authorities
/// stay private when their pointer identity must remain fixed after assembly.
pub struct DaemonState {
    /// Resolved directory served by the local UI router, when present.
    /// Extensions may inspect the same path before their install/start hooks.
    pub(crate) ui_dir: Option<PathBuf>,

    /// Addresses the API listeners bound, set before extension installers
    /// run. Empty for a daemon state that serves no listeners.
    pub(crate) api_listen_addresses: Vec<std::net::SocketAddr>,

    /// Whether a launch flag chose those addresses instead of config.
    pub(crate) api_bind_overridden_at_launch: bool,

    /// Complete domain service graph shared by every transport.
    pub domains: DomainContexts,

    /// Live configuration manager (lock-free reads via `arc_swap`).
    pub config_manager: Arc<ConfigManager>,

    /// Typed state owned by downstream daemon extensions.
    pub extensions: ExtensionRegistry,

    /// API route mounters owned by downstream daemon extensions.
    pub api_extensions: Vec<Arc<dyn ApiExtension>>,

    /// Startup and shutdown hooks owned by downstream daemon extensions.
    pub lifecycle_extensions: Vec<Arc<dyn DaemonLifecycleExtension>>,

    /// Device registry — tracks all known and connected devices.
    pub device_registry: DeviceRegistry,

    /// Effect catalog — metadata, search, categories for all known effects.
    pub effect_registry: Arc<RwLock<EffectRegistry>>,

    /// Scene manager — scene lifecycle, priority stack, transitions.
    pub scene_manager: SceneService,

    /// Event bus — broadcast events, frame data, spectrum data.
    pub event_bus: Arc<HypercolorBus>,

    /// Latest durable macOS daemon ownership state.
    pub macos_daemon_ownership:
        Arc<arc_swap::ArcSwapOption<crate::macos_owner::MacosOwnerSnapshot>>,

    /// Latest corroborated launcher identity the daemon reports.
    pub service_status: Arc<arc_swap::ArcSwapOption<hypercolor_types::service::ServiceStatus>>,

    /// Durable owner-store watch that republishes launcher identity. Only
    /// ever populated when a platform owner snapshot exists; stays `None`
    /// elsewhere.
    _macos_owner_watch: Option<macos_owner_watch::MacosOwnerWatch>,

    /// Daemon-managed user media asset library.
    pub asset_library: Arc<RwLock<AssetLibrary>>,

    /// Saved effect library storage (favorites, presets, playlists).
    /// One instance for the whole process: every `AppState` built from
    /// this daemon shares it, so a write through any surface is visible
    /// to all of them and none can clobber another's in-memory copy.
    library_store: Arc<dyn crate::library::LibraryStore>,

    /// Active playlist worker shared by API and filesystem watcher state.
    pub playlist_runtime: Arc<Mutex<PlaylistRuntimeState>>,

    /// Dedicated preview fanout for browser-facing canvas consumers.
    pub preview_runtime: Arc<PreviewRuntime>,

    /// Transient per-zone layout overrides driven by Studio drag previews.
    pub zone_layout_previews: Arc<ZoneLayoutPreviewStore>,

    /// Render loop — frame timing and FPS tier management.
    pub render_loop: Arc<RwLock<RenderLoop>>,

    /// Configured render FPS ceiling shared with the render thread.
    pub configured_max_fps_tier: ConfiguredFpsTier,

    /// Spatial sampling engine — maps canvas pixels to LED positions.
    pub spatial_engine: SpatialService,

    /// Device backend router — pushes colors to hardware.
    pub backend_manager: Arc<Mutex<BackendManager>>,

    /// Shared per-device USB protocol configuration for dynamic topologies.
    pub usb_protocol_configs: UsbProtocolConfigStore,

    /// Shared credential store for driver-authenticated device backends.
    pub credential_store: Arc<CredentialStore>,

    /// Narrow host adapter shared with built-in driver modules.
    driver_host: Arc<DaemonDriverHost>,

    /// Registry of compiled-in driver modules and capabilities.
    driver_registry: Arc<DriverModuleRegistry>,

    /// Rolling render-performance snapshot shared with the API.
    pub performance: Arc<RwLock<PerformanceTracker>>,

    /// Resolved compositor acceleration path used by the render thread.
    pub(crate) render_acceleration: CompositorAccelerationResolution,

    /// Rolling per-device metrics snapshot shared with the API.
    pub device_metrics: DeviceMetricsSnapshotStore,

    /// Device lifecycle state/action orchestration.
    pub lifecycle_manager: Arc<Mutex<DeviceLifecycleManager>>,

    /// Active reconnect tasks keyed by device ID.
    pub reconnect_tasks: Arc<StdMutex<HashMap<DeviceId, JoinHandle<()>>>>,

    /// Input orchestrator — audio and screen capture sampling sources.
    input_manager: InputManager,

    /// Exact lock-free screen capacity policy and physical usage.
    pub screen_capacity_status: ScreenCapacityStatusHandle,

    /// Lock-free latest-value health for the live input graph.
    pub input_status: SourceStatusRegistry,

    /// Push handle for browser-preview input injection over WebSocket.
    pub browser_input: hypercolor_core::input::BrowserInputHandle,

    /// Coherent interaction policies and authoritative browser ownership.
    pub interaction_routing: InteractionRoutingControl,

    /// Logical device segmentation store.
    pub logical_devices: Arc<RwLock<HashMap<String, LogicalDevice>>>,

    /// Persistent JSON file for user-defined logical segment devices.
    pub logical_devices_path: PathBuf,

    /// Attachment template registry (built-in plus user-defined).
    pub attachment_registry: Arc<RwLock<ComponentRegistry>>,

    /// Persistent per-device attachment profiles.
    pub attachment_profiles: Arc<RwLock<ComponentProfileStore>>,

    /// Per-display default face preferences (spec 69 §3.6).
    pub display_preferences: Arc<RwLock<DisplayPreferencesStore>>,

    /// Persisted global and per-device output settings.
    pub device_settings: DeviceSettingsAccess,

    /// Persisted virtual display simulator definitions.
    pub simulated_displays: Arc<RwLock<SimulatedDisplayStore>>,

    /// Latest captured simulator frames for inspection surfaces.
    pub simulated_display_runtime: Arc<RwLock<SimulatedDisplayRuntime>>,

    /// Latest composited display frames captured per device for preview surfaces.
    pub display_frames: Arc<RwLock<crate::display_frames::DisplayFrameRuntime>>,

    /// Persistent JSON file for startup runtime session state.
    pub runtime_state_path: PathBuf,

    /// Persistent portable identity overlay in the machine-local state tier.
    pub device_aliases_path: PathBuf,

    pub(super) startup_device_aliases: Option<crate::device_aliases::DeviceAliasFile>,
    pub(super) startup_runtime_snapshot: Option<crate::runtime_state::RuntimeSessionSnapshot>,
    /// See [`crate::stored_rig::OpenRig::shown_zone`].
    pub(super) startup_shown_zone: Option<hypercolor_types::scene::Zone>,
    /// See [`crate::stored_rig::OpenRig::replaces_old_session`].
    pub(super) startup_replaces_old_session: bool,
    pub(super) portable_setup: Option<crate::domain::portable_setup::PortableSetupService>,
    pub(super) portable_binding_task: Option<JoinHandle<()>>,

    /// Whether initialization found no runtime session, named-scene store,
    /// or library store, so the first start applies the first-run defaults.
    pub(super) fresh_install: bool,

    /// Global discovery scan lock shared across startup and API-triggered scans.
    pub discovery_in_progress: Arc<AtomicBool>,

    /// Canonical global output power and brightness authority.
    pub output_power: OutputPower,

    /// Frame-boundary scene changes mirrored into the render thread.
    pub scene_transactions: SceneTransactionQueue,

    /// Handle to the running render thread (if started).
    pub(super) render_thread: Option<RenderThread>,

    /// Handle to the automatic display output task (if started).
    pub(super) display_output_thread: Option<DisplayOutputThread>,

    /// Effect file watcher for hot-reload.
    pub(super) effect_watcher_task: Option<tokio::task::JoinHandle<()>>,

    /// Effect-error fallback worker driven by the event bus.
    pub(super) effect_error_fallback_task: Option<tokio::task::JoinHandle<()>>,

    /// Captures covers for effects that ship none, driven by the event bus.
    pub(super) effect_cover_keeper_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) display_preference_sync_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) output_static_hold_task: Option<tokio::task::JoinHandle<()>>,

    /// Keeps host key touches pointed at the connected keyboards.
    pub(super) key_surface_task: Option<tokio::task::JoinHandle<()>>,

    /// Periodic discovery worker task.
    pub(super) discovery_task: Option<tokio::task::JoinHandle<()>>,

    /// Registers and unregisters driver output backends as `drivers.*`
    /// config flips, driven by `ConfigChanged` on the event bus.
    pub(super) driver_reconcile_task: Option<tokio::task::JoinHandle<()>>,

    /// Periodic per-device metrics collector task.
    pub(super) device_metrics_collector_task: Option<tokio::task::JoinHandle<()>>,

    /// Scans for competing RGB software and keeps its record current.
    pub(super) software_conflict_task: Option<tokio::task::JoinHandle<()>>,

    /// Single daemon-owned source-status to event-bus publisher.
    pub(super) input_status_event_publisher: Option<input_status_events::InputStatusEventPublisher>,

    /// Session/power-awareness watcher and policy controller.
    pub(super) session_controller: Option<SessionController>,

    /// Explicit platform monitors supplied by the process host.
    pub(super) session_monitors: Option<Vec<Box<dyn SessionMonitor>>>,
    pub(crate) capabilities: HostCapabilities,
    /// Keeps a fixture's user directories claimed for as long as this state.
    pub(crate) host_user_dirs: Option<Arc<hypercolor_core::config::paths::IsolatedUserDirs>>,

    /// Wall-clock reference for daemon uptime reporting.
    pub start_time: Instant,

    /// Startup progress reported by the API listener until the full router
    /// is served.
    pub(super) startup_progress: StartupProgress,

    /// Stable network identity exposed by discovery and API responses.
    pub server_identity: ServerIdentity,

    /// Persistent trail of state-changing requests, shared by every API
    /// projection so one file has one writer.
    pub audit_log: Option<Arc<crate::audit_log::AuditLog>>,
}

impl DaemonState {
    /// Resolved directory served by the local UI router.
    #[must_use]
    pub fn ui_dir(&self) -> Option<&std::path::Path> {
        self.ui_dir.as_deref()
    }

    /// Addresses the API listeners actually bound.
    ///
    /// A launcher's explicit bind overrides the configured network mode,
    /// so this, not the config, says whether the API is reachable from
    /// other hosts.
    #[must_use]
    pub fn api_listen_addresses(&self) -> &[std::net::SocketAddr] {
        &self.api_listen_addresses
    }

    /// Whether `--bind`, `--listen`, or `--listen-all` chose the API
    /// addresses instead of config, so a restart binds the same way
    /// whatever the network settings say. `--port` alone leaves this
    /// false: it moves the port, and the network settings still pick the
    /// interfaces.
    #[must_use]
    pub const fn api_bind_overridden_at_launch(&self) -> bool {
        self.api_bind_overridden_at_launch
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn input_manager(&self) -> &InputManager {
        &self.input_manager
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn driver_host(&self) -> &Arc<DaemonDriverHost> {
        &self.driver_host
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn driver_registry(&self) -> &Arc<DriverModuleRegistry> {
        &self.driver_registry
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn library_store(&self) -> &Arc<dyn crate::library::LibraryStore> {
        &self.library_store
    }

    /// Read a snapshot of the current configuration.
    ///
    /// Lock-free via `arc_swap` — cheap to call from any context.
    pub fn config(&self) -> Arc<HypercolorConfig> {
        Arc::clone(&self.config_manager.get())
    }

    /// Clone the live input-publication demand handle after subsystem startup.
    pub fn input_publication_demands(&self) -> Option<InputPublicationDemandHandle> {
        self.render_thread
            .as_ref()
            .map(RenderThread::input_publication_demands)
    }

    pub(super) fn discovery_runtime(&self) -> discovery::DiscoveryRuntime {
        self.driver_host.discovery_runtime()
    }

    pub fn register_extension_state<T>(
        &self,
        value: Arc<T>,
    ) -> std::result::Result<(), crate::extensions::ExtensionRegistryError>
    where
        T: Send + Sync + 'static,
    {
        self.extensions.insert(value)
    }

    pub fn register_api_extension(&mut self, extension: Arc<dyn ApiExtension>) {
        self.api_extensions.push(extension);
    }

    pub fn register_lifecycle_extension(&mut self, extension: Arc<dyn DaemonLifecycleExtension>) {
        self.lifecycle_extensions.push(extension);
    }
}
