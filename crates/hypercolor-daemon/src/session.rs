//! Daemon-side session power orchestration.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::config::ConfigManager;
use hypercolor_core::session::{SessionMonitor, SessionWatcher, SleepPolicy};
use hypercolor_network::DriverModuleRegistry;
use hypercolor_types::event::HypercolorEvent;
use hypercolor_types::host_software::{HardwareBrokerReport, HostInventory};
use hypercolor_types::session::{OffOutputBehavior, SessionEvent, SleepAction, WakeAction};

use crate::discovery::{self, DiscoveryRuntime, DiscoveryTarget};
use crate::network::DaemonDriverHost;
use crate::output_power::OutputPower;

/// Owns the core session watcher and the daemon-side power policy task.
pub struct SessionController {
    watcher: SessionWatcher,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct SessionRuntime {
    config_manager: Arc<ConfigManager>,
    event_bus: Arc<HypercolorBus>,
    output_power: OutputPower,
    discovery_runtime: DiscoveryRuntime,
    driver_host: Arc<DaemonDriverHost>,
    driver_registry: Arc<DriverModuleRegistry>,
    /// Whether session sleep has devices released. Releasing them and bringing
    /// them back both hold this, so neither undoes half of the other.
    devices_released: Arc<Mutex<bool>>,
}

impl SessionController {
    /// Start watching session events and applying power policy.
    pub fn start(
        config_manager: Arc<ConfigManager>,
        event_bus: Arc<HypercolorBus>,
        output_power: OutputPower,
        discovery_runtime: DiscoveryRuntime,
        driver_host: Arc<DaemonDriverHost>,
        driver_registry: Arc<DriverModuleRegistry>,
        monitors: Vec<Box<dyn SessionMonitor>>,
    ) -> Self {
        let session_config = config_manager.get().session.clone();
        let watcher = SessionWatcher::start(&session_config, monitors);
        let event_rx = watcher.subscribe();
        let runtime = SessionRuntime {
            config_manager,
            event_bus,
            output_power,
            discovery_runtime,
            driver_host,
            driver_registry,
            devices_released: Arc::default(),
        };
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run_session_loop(event_rx, runtime, cancel.clone()));

        Self {
            watcher,
            cancel,
            task,
        }
    }

    /// Stop the policy loop and shut down the underlying watcher.
    pub async fn shutdown(self) {
        self.cancel.cancel();
        let _ = self.task.await;
        self.watcher.shutdown().await;
    }
}

pub(crate) fn platform_session_monitors(
    config: &hypercolor_types::session::SessionConfig,
) -> Vec<Box<dyn SessionMonitor>> {
    #[cfg(target_os = "linux")]
    {
        hypercolor_linux_session::monitors(config)
    }

    #[cfg(target_os = "windows")]
    {
        let _ = config;
        hypercolor_windows_session::standalone_monitors()
    }

    #[cfg(target_os = "macos")]
    {
        let _ = config;
        hypercolor_macos_session::monitors()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = config;
        Vec::new()
    }
}

/// Resident set size of the daemon process in mebibytes, measured by this
/// host's platform session crate.
pub(crate) fn process_resident_memory_mb() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        hypercolor_linux_session::process_resident_memory_mb()
    }

    #[cfg(target_os = "windows")]
    {
        hypercolor_windows_session::process_resident_memory_mb()
    }

    #[cfg(target_os = "macos")]
    {
        hypercolor_macos_session::process_resident_memory_mb()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// What this host is running, for the conflicting-software check.
/// Platforms without an inventory yet (macOS today) report
/// [`HostInventory::Unsupported`]; a supported platform whose query
/// fails reports [`HostInventory::Failed`], never an empty list.
pub(crate) fn host_inventory() -> HostInventory {
    #[cfg(target_os = "linux")]
    {
        hypercolor_linux_session::running_processes().map_or(HostInventory::Failed, |processes| {
            HostInventory::Listed(hypercolor_types::host_software::HostSoftwareSnapshot {
                processes,
                services: Vec::new(),
            })
        })
    }

    #[cfg(target_os = "windows")]
    {
        hypercolor_windows_telemetry::running_software()
            .map_or(HostInventory::Failed, HostInventory::Listed)
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        HostInventory::Unsupported
    }
}

/// The privileged broker this host reaches hardware buses through, for the
/// diagnostics check. Platforms where the daemon opens its buses directly
/// have none. Blocks on the service manager and the broker's channel.
pub(crate) fn hardware_broker_report() -> Option<HardwareBrokerReport> {
    #[cfg(target_os = "windows")]
    {
        hypercolor_windows_telemetry::hardware_broker_report()
    }

    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

async fn run_session_loop(
    mut rx: tokio::sync::broadcast::Receiver<SessionEvent>,
    runtime: SessionRuntime,
    cancel: CancellationToken,
) {
    let mut transition_task: Option<JoinHandle<()>> = None;

    loop {
        let Some(event) = receive_session_event(&mut rx, &cancel).await else {
            break;
        };
        match event {
            Ok(event) => {
                runtime
                    .event_bus
                    .publish(HypercolorEvent::SessionChanged(event.clone()));

                let config = runtime.config_manager.get().session.clone();
                if !config.enabled {
                    continue;
                }

                cancel_transition_task(&mut transition_task).await;

                let policy = SleepPolicy::new(config);
                if let Some(action) = policy.sleep_action(&event) {
                    transition_task = spawn_sleep_transition(runtime.clone(), action);
                } else if let Some(action) = policy.wake_action(&event) {
                    transition_task = spawn_wake_transition(runtime.clone(), action, event);
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                warn!(skipped, "Session controller lagged behind session events");
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }

    cancel_transition_task(&mut transition_task).await;
}

async fn receive_session_event(
    rx: &mut tokio::sync::broadcast::Receiver<SessionEvent>,
    cancel: &CancellationToken,
) -> Option<Result<SessionEvent, tokio::sync::broadcast::error::RecvError>> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        event = rx.recv() => Some(event),
    }
}

async fn cancel_transition_task(transition_task: &mut Option<JoinHandle<()>>) {
    if let Some(handle) = transition_task.take() {
        handle.abort();
        let _ = handle.await;
    }
}

fn spawn_sleep_transition(runtime: SessionRuntime, action: SleepAction) -> Option<JoinHandle<()>> {
    match action {
        SleepAction::Ignore => None,
        SleepAction::Dim {
            brightness,
            fade_ms,
        } => {
            let generation = begin_session_transition(&runtime);
            Some(tokio::spawn(async move {
                if ensure_awake(&runtime, generation).await {
                    runtime
                        .output_power
                        .fade_session_to(brightness, fade_ms, generation)
                        .await;
                }
            }))
        }
        SleepAction::Off {
            fade_ms,
            output_behavior,
            static_color,
        } => {
            let generation = begin_session_transition(&runtime);
            Some(tokio::spawn(async move {
                if ensure_awake(&runtime, generation).await
                    && runtime
                        .output_power
                        .fade_session_to(0.0, fade_ms, generation)
                        .await
                {
                    pause_output(&runtime, output_behavior, static_color, generation).await;
                }
            }))
        }
        SleepAction::Scene {
            scene_name,
            fade_ms,
        } => {
            warn!(
                scene = %scene_name,
                fade_ms,
                "Session scene actions are not implemented yet; ignoring"
            );
            None
        }
    }
}

fn spawn_wake_transition(
    runtime: SessionRuntime,
    action: WakeAction,
    event: SessionEvent,
) -> Option<JoinHandle<()>> {
    match action {
        WakeAction::Restore { fade_ms } => {
            let generation = begin_session_transition(&runtime);
            let host_woke = matches!(event, SessionEvent::Resumed);
            let released = runtime.output_power.snapshot().session_release_active();
            let recovery =
                (host_woke || released).then(|| spawn_device_recovery(&runtime, host_woke));
            Some(tokio::spawn(async move {
                // Lights that kept working come back without waiting. Released
                // ones have nothing to show until they reconnect.
                if released && let Some(recovery) = recovery {
                    let _ = recovery.await;
                }

                if clear_session_sleep(&runtime, generation).await {
                    runtime
                        .output_power
                        .fade_session_to(1.0, fade_ms, generation)
                        .await;
                }
            }))
        }
        WakeAction::Scene {
            scene_name,
            fade_ms,
        } => {
            warn!(
                scene = %scene_name,
                fade_ms,
                "Session wake scene actions are not implemented yet; ignoring"
            );
            None
        }
    }
}

fn begin_session_transition(runtime: &SessionRuntime) -> u64 {
    runtime.output_power.begin_session_transition()
}

async fn ensure_awake(runtime: &SessionRuntime, generation: u64) -> bool {
    let current = runtime.output_power.snapshot();
    if !current.session_sleeping {
        return current.transition_generation == generation;
    }

    if current.session_release_active() {
        let _ = spawn_device_recovery(runtime, false).await;
    }
    clear_session_sleep(runtime, generation).await
}

async fn clear_session_sleep(runtime: &SessionRuntime, generation: u64) -> bool {
    runtime
        .output_power
        .clear_session_sleep(&runtime.event_bus, generation)
        .await
}

/// Bring devices back after a sleep, as work the next session event cannot
/// abort. An unlock right behind a wake aborts the transition that asked for
/// this, and a scan stopped halfway abandons the connects it started while
/// lifecycle keeps waiting on them.
///
/// Recoveries take turns, and one that finds nothing left to do ends at once.
/// The receiver resolves when this one ends.
fn spawn_device_recovery(runtime: &SessionRuntime, host_woke: bool) -> oneshot::Receiver<()> {
    let (done, finished) = oneshot::channel();
    let discovery = &runtime.discovery_runtime;
    let runtime = runtime.clone();
    let accepted = discovery
        .target_lanes
        .spawn_background(&discovery.task_spawner, async move {
            let mut released = runtime.devices_released.lock().await;
            if host_woke || *released {
                recover_devices(&runtime, host_woke, &mut released).await;
            }
            drop(released);
            let _ = done.send(());
        });
    if !accepted {
        debug!("Skipping device recovery; discovery has shut down");
    }
    finished
}

/// Set up USB and SMBus devices again when the host woke, then look for
/// devices that came or went. The scan covers every driver when sleep had
/// devices `released`, and the host's own buses otherwise.
///
/// Sleep can cut power to a controller that never leaves the bus. It wakes in
/// its firmware default mode and ignores frames until its setup commands run
/// again. A release that sleep cut short leaves such devices connected too.
async fn recover_devices(runtime: &SessionRuntime, host_woke: bool, released: &mut bool) {
    let config_guard = runtime.config_manager.get();
    let config = Arc::clone(&*config_guard);
    drop(config_guard);

    let host_targets = match DiscoveryTarget::session_resume_targets(
        config.as_ref(),
        runtime.driver_registry.as_ref(),
    ) {
        Ok(targets) => targets,
        Err(error) => {
            warn!(%error, "Failed to resolve host bus targets for device recovery");
            Vec::new()
        }
    };
    if host_woke {
        let reconnecting =
            discovery::reconnect_renderable_devices(&runtime.discovery_runtime, &host_targets)
                .await;
        debug!(reconnecting, "Reconnecting devices after host resume");
    }

    let scan_targets = if *released {
        match discovery::resolve_targets(None, &config, &runtime.driver_registry) {
            Ok(targets) => targets,
            Err(error) => {
                warn!(%error, "Failed to resolve discovery targets for device recovery");
                return;
            }
        }
    } else {
        host_targets
    };
    *released = false;
    if scan_targets.is_empty() {
        return;
    }
    let Some(result) = discovery::execute_discovery_scan_or_enqueue(
        runtime.discovery_runtime.clone(),
        Arc::clone(&runtime.driver_registry),
        Arc::clone(&runtime.driver_host),
        config,
        scan_targets,
        discovery::default_timeout(),
    )
    .await
    else {
        debug!(
            in_progress = runtime
                .discovery_runtime
                .in_progress
                .load(Ordering::Acquire),
            "Queued device recovery scan behind active discovery"
        );
        return;
    };

    debug!(
        found = result.new_devices.len() + result.reappeared_devices.len(),
        vanished = result.vanished_devices.len(),
        duration_ms = result.duration_ms,
        "Device recovery scan finished"
    );
}

async fn pause_output(
    runtime: &SessionRuntime,
    output_behavior: OffOutputBehavior,
    static_color: [u8; 3],
    generation: u64,
) -> bool {
    let applied = runtime
        .output_power
        .pause_for_session(
            &runtime.event_bus,
            generation,
            output_behavior,
            static_color,
        )
        .await;

    if applied && runtime.output_power.snapshot().session_release_active() {
        let mut devices_released = runtime.devices_released.lock().await;
        *devices_released = true;
        let released = discovery::release_renderable_devices(&runtime.discovery_runtime).await;
        debug!(
            released,
            "Temporarily released renderable devices for session sleep"
        );
    }
    applied
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use tokio::sync::{broadcast, oneshot};
    use tokio_util::sync::CancellationToken;

    use super::{cancel_transition_task, receive_session_event};
    use hypercolor_types::session::SessionEvent;

    struct DropProbe(Option<oneshot::Sender<()>>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            if let Some(dropped) = self.0.take() {
                let _ = dropped.send(());
            }
        }
    }

    #[tokio::test]
    async fn cancellation_ends_event_wait_while_sender_remains_live() {
        let (_event_tx, mut event_rx) = broadcast::channel::<SessionEvent>(1);
        let cancel = CancellationToken::new();
        cancel.cancel();

        assert!(
            receive_session_event(&mut event_rx, &cancel)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn transition_cleanup_aborts_and_joins_child_task() {
        let (started_tx, started_rx) = oneshot::channel();
        let (dropped_tx, dropped_rx) = oneshot::channel();
        let mut transition_task = Some(tokio::spawn(async move {
            let _probe = DropProbe(Some(dropped_tx));
            let _ = started_tx.send(());
            pending::<()>().await;
        }));
        started_rx.await.expect("child task should start");

        cancel_transition_task(&mut transition_task).await;

        assert!(transition_task.is_none());
        dropped_rx.await.expect("child task should be dropped");
    }
}
