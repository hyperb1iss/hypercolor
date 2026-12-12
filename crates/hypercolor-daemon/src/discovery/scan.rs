use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hypercolor_core::device::{
    DiscoveryMiss, DiscoveryOrchestrator, DiscoveryProgress, LifecycleAction,
};
use hypercolor_driver_api::{
    DiscoveryBatch, DiscoveryObservation, DiscoveryRequest, DriverConfigView, DriverError,
};
use hypercolor_network::DriverModuleRegistry;
use hypercolor_types::config::HypercolorConfig;
use hypercolor_types::device::{DeviceId, DeviceInfo, DriverTransportKind};
use hypercolor_types::event::{DeviceRef, DisconnectReason, HypercolorEvent};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use super::device_helpers::{
    apply_persisted_device_settings, desired_connect_behavior, device_log_label,
    device_ref_for_tracked, lifecycle_policy_for_device_info, refresh_connected_device_info,
    sync_logical_mappings_for_device, sync_registry_state,
};
use super::lanes::ConnectFence;
use super::lifecycle::{execute_fenced_lifecycle_actions, execute_lifecycle_actions};
use super::{DiscoveryRuntime, DiscoveryScanResult, DiscoveryScannerResult, DiscoveryTarget};
use crate::network::{self, DaemonDriverHost};

use hypercolor_core::device::ScannerScanReport;

/// Execute a discovery scan only when no other scan currently owns the
/// shared in-progress slot.
///
/// Returns `None` when another caller is already scanning.
pub async fn execute_discovery_scan_if_idle(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
) -> Option<DiscoveryScanResult> {
    if runtime
        .in_progress
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return None;
    }

    Some(
        execute_discovery_scan(
            runtime,
            driver_registry,
            driver_host,
            config,
            targets,
            timeout,
        )
        .await,
    )
}

/// Execute a scan now when idle, or merge it into the next background scan.
pub async fn execute_discovery_scan_or_enqueue(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
) -> Option<DiscoveryScanResult> {
    enqueue_pending_scan(&runtime, targets, timeout, config);
    if runtime
        .in_progress
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return None;
    }

    let pending = take_pending_scan(&runtime, &driver_host)
        .expect("discovery owner should find the request it just enqueued");
    Some(
        execute_discovery_scan(
            runtime,
            driver_registry,
            driver_host,
            pending.config,
            pending.targets,
            pending.timeout,
        )
        .await,
    )
}

/// Merge a background discovery request and ensure a worker owns it.
pub fn schedule_discovery_scan(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
) {
    if targets.is_empty() {
        return;
    }
    enqueue_pending_scan(&runtime, targets, timeout, config);
    spawn_pending_scan_if_idle(runtime, driver_registry, driver_host);
}

fn enqueue_pending_scan(
    runtime: &DiscoveryRuntime,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
    config: Arc<HypercolorConfig>,
) {
    let mut pending = runtime
        .pending_scans
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    pending.merge(targets, timeout, config);
}

fn take_pending_scan(
    runtime: &DiscoveryRuntime,
    driver_host: &DaemonDriverHost,
) -> Option<super::PendingDiscoveryScan> {
    let mut pending = runtime
        .pending_scans
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut scan = pending.take()?;
    if let Some(config) = driver_host.current_config_snapshot() {
        scan.config = config;
    }
    Some(scan)
}

fn has_pending_scan(runtime: &DiscoveryRuntime) -> bool {
    !runtime
        .pending_scans
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_empty()
}

fn spawn_pending_scan_if_idle(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
) {
    if runtime
        .in_progress
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return;
    }

    let Some(pending) = take_pending_scan(&runtime, &driver_host) else {
        runtime
            .in_progress
            .store(false, std::sync::atomic::Ordering::Release);
        if has_pending_scan(&runtime) {
            spawn_pending_scan_if_idle(runtime, driver_registry, driver_host);
        }
        return;
    };

    let task_spawner = runtime.task_spawner.clone();
    task_spawner.spawn(async move {
        let result = execute_discovery_scan(
            runtime,
            driver_registry,
            driver_host,
            pending.config,
            pending.targets,
            pending.timeout,
        )
        .await;
        debug!(
            found = result.new_devices.len() + result.reappeared_devices.len(),
            vanished = result.vanished_devices.len(),
            duration_ms = result.duration_ms,
            "Queued discovery scan finished"
        );
    });
}

struct DiscoveryFlagGuard {
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
}

impl Drop for DiscoveryFlagGuard {
    fn drop(&mut self) {
        self.runtime
            .in_progress
            .store(false, std::sync::atomic::Ordering::Release);
        if has_pending_scan(&self.runtime) {
            spawn_pending_scan_if_idle(
                self.runtime.clone(),
                Arc::clone(&self.driver_registry),
                Arc::clone(&self.driver_host),
            );
        }
    }
}

/// Execute one full discovery scan and publish discovery events.
///
/// This function assumes the caller already set `in_progress=true`. It always
/// resets that flag on exit.
pub async fn execute_discovery_scan(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
) -> DiscoveryScanResult {
    let _flag_guard = DiscoveryFlagGuard {
        runtime: runtime.clone(),
        driver_registry: Arc::clone(&driver_registry),
        driver_host: Arc::clone(&driver_host),
    };
    run_discovery_scan(
        runtime,
        driver_registry,
        driver_host,
        config,
        targets,
        timeout,
    )
    .await
}

/// Scan one target in its own lane, beside whatever scan holds the shared
/// in-progress slot.
///
/// The scan waits only for an earlier scan of the same target, never for
/// other drivers. A request for a target whose lane scan has not started
/// yet merges into it. Returns `false` once discovery has shut down.
pub fn schedule_target_scan(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    target: DiscoveryTarget,
    timeout: Duration,
) -> bool {
    let lanes = Arc::clone(&runtime.target_lanes);
    if lanes.is_shut_down() {
        return false;
    }
    if !lanes.queue(&target) {
        debug!(
            target = target.as_str(),
            "merged discovery request into a queued lane scan"
        );
        return true;
    }
    let handle = runtime.task_spawner.clone();
    lanes.spawn_worker(&handle, async move {
        let config = driver_host.current_config_snapshot().unwrap_or(config);
        let result = run_discovery_scan(
            runtime,
            driver_registry,
            driver_host,
            config,
            vec![target],
            timeout,
        )
        .await;
        debug!(
            targets = ?result.targets,
            found = result.new_devices.len() + result.reappeared_devices.len(),
            vanished = result.vanished_devices.len(),
            duration_ms = result.duration_ms,
            "Lane discovery scan finished"
        );
    })
}

/// Everything one target's scan needs, shared by every target of a scan.
#[derive(Clone)]
struct TargetScanContext {
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    timeout: Duration,
    enabled_driver_ids: Arc<BTreeSet<String>>,
    registered_driver_ids: Arc<HashSet<String>>,
}

/// What one target's scan observed and applied.
struct TargetScanOutcome {
    target: DiscoveryTarget,
    /// The target's observation epoch this scan left behind, or `None` when
    /// its scanner failed and nothing was observed.
    observation: Option<u64>,
    /// Whether every gap names its device, so absence means something for
    /// the rest of the target.
    covered: bool,
    found: Vec<DeviceRef>,
    new_devices: Vec<DeviceRef>,
    reappeared_devices: Vec<DeviceRef>,
    seen_ids: HashSet<DeviceId>,
    vanished_devices: Vec<String>,
    scanner_reports: Vec<ScannerScanReport>,
}

/// Scan `targets` and apply the results without touching the shared
/// in-progress slot.
///
/// Targets scan concurrently, each in its own lane, and each retires its
/// own departures from its own scanner's coverage, so one driver falling
/// short never keeps another driver's vanished devices connected.
#[allow(clippy::too_many_lines)]
async fn run_discovery_scan(
    runtime: DiscoveryRuntime,
    driver_registry: Arc<DriverModuleRegistry>,
    driver_host: Arc<DaemonDriverHost>,
    config: Arc<HypercolorConfig>,
    targets: Vec<DiscoveryTarget>,
    timeout: Duration,
) -> DiscoveryScanResult {
    let target_names = super::target_names(&targets);
    let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);

    runtime
        .event_bus
        .publish(HypercolorEvent::DeviceDiscoveryStarted {
            targets: target_names.clone(),
        });
    info!(
        targets = ?target_names,
        timeout_ms,
        "starting discovery scan"
    );

    if targets.is_empty() {
        runtime
            .event_bus
            .publish(HypercolorEvent::DeviceDiscoveryCompleted {
                found: Vec::new(),
                duration_ms: 0,
            });
        return DiscoveryScanResult {
            targets: target_names,
            timeout_ms,
            new_devices: Vec::new(),
            reappeared_devices: Vec::new(),
            vanished_devices: Vec::new(),
            total_known: known_devices_before_shutdown(&runtime).await,
            duration_ms: 0,
            scanners: Vec::new(),
        };
    }

    let scan_started = Instant::now();
    let enabled_driver_ids = Arc::new(network::enabled_driver_module_ids(
        &driver_registry,
        &config,
    ));
    // The unclaimed inventory decides "claimable by a disabled driver" from
    // the same enabled set this pass filters with.
    runtime
        .unclaimed_devices
        .set_enabled_driver_ids(Some((*enabled_driver_ids).clone()));
    let context = TargetScanContext {
        runtime: runtime.clone(),
        driver_registry: Arc::clone(&driver_registry),
        driver_host: Arc::clone(&driver_host),
        config: Arc::clone(&config),
        timeout,
        enabled_driver_ids,
        registered_driver_ids: Arc::new(driver_registry.ids().into_iter().collect()),
    };

    let mut target_scans = JoinSet::new();
    for (index, target) in targets.iter().cloned().enumerate() {
        let context = context.clone();
        target_scans.spawn(async move { (index, scan_target(&context, &target).await) });
    }
    let mut outcomes = Vec::with_capacity(targets.len());
    while let Some(joined) = target_scans.join_next().await {
        match joined {
            Ok((index, Some(outcome))) => outcomes.push((index, outcome)),
            Ok((_, None)) => {}
            Err(error) => warn!(%error, "discovery target scan task failed"),
        }
    }
    outcomes.sort_by_key(|(index, _)| *index);

    let shutdown = runtime.target_lanes.shutdown_signal();
    let stopped = DiscoveryScanResult {
        targets: target_names.clone(),
        timeout_ms,
        new_devices: Vec::new(),
        reappeared_devices: Vec::new(),
        vanished_devices: Vec::new(),
        total_known: 0,
        duration_ms: 0,
        scanners: Vec::new(),
    };
    let finish = async {
        // Each target scan stops on its own at shutdown; nothing here may act
        // on what they left behind once the daemon is clearing devices.
        if runtime.target_lanes.is_shut_down() {
            debug!(targets = ?target_names, "discovery scan stopped by shutdown");
            return stopped.clone();
        }

        if outcomes.is_empty() {
            warn!("Discovery scan requested with zero active sources");
            runtime
                .event_bus
                .publish(HypercolorEvent::DeviceDiscoveryCompleted {
                    found: Vec::new(),
                    duration_ms: 0,
                });
            return DiscoveryScanResult {
                targets: target_names,
                timeout_ms,
                new_devices: Vec::new(),
                reappeared_devices: Vec::new(),
                vanished_devices: Vec::new(),
                total_known: runtime.device_registry.len().await,
                duration_ms: 0,
                scanners: Vec::new(),
            };
        }

        let every_target_covered = outcomes.iter().all(|(_, outcome)| outcome.covered);
        let mut found = Vec::new();
        let mut new_devices = Vec::new();
        let mut reappeared_devices = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut vanished_devices = Vec::new();
        let mut scanner_reports = Vec::new();
        let mut observed_by = HashMap::new();
        for (_, outcome) in outcomes {
            if let Some(observation) = outcome.observation {
                for id in &outcome.seen_ids {
                    observed_by
                        .entry(*id)
                        .or_insert_with(|| (outcome.target.clone(), observation));
                }
            }
            found.extend(outcome.found);
            new_devices.extend(outcome.new_devices);
            reappeared_devices.extend(outcome.reappeared_devices);
            seen_ids.extend(outcome.seen_ids);
            vanished_devices.extend(outcome.vanished_devices);
            scanner_reports.extend(outcome.scanner_reports);
        }
        let total_known = runtime.device_registry.len().await;
        let scan_duration = scan_started.elapsed();

        driver_host
            .driver_inventory()
            .refresh(driver_registry.as_ref(), driver_host.as_ref())
            .await;

        let duration_ms = u64::try_from(scan_duration.as_millis()).unwrap_or(u64::MAX);
        runtime
            .event_bus
            .publish(HypercolorEvent::DeviceDiscoveryCompleted {
                found: found.clone(),
                duration_ms,
            });

        debug!(
            new_devices = found.len(),
            total_known = total_known,
            duration_ms,
            "Discovery scan completed"
        );
        info!(
            targets = ?target_names,
            found = found.len(),
            vanished = vanished_devices.len(),
            total_known = total_known,
            duration_ms,
            "Discovery sweep finished"
        );

        let complete_sweep = super::resolve_targets(None, &config, &driver_registry)
            .is_ok_and(|expected| complete_target_set(&targets, &expected));
        // Another target can keep this sweep running long after it observed a
        // target, so a newer lane scan may have seen that target since. Only
        // devices whose observation is still the newest take part.
        let current_ids = still_current_observations(&runtime, &observed_by, &seen_ids);
        let bindings_migrated = if complete_sweep && every_target_covered {
            match Box::pin(runtime.binding_migration.reconcile_complete_sweep(
                &runtime.device_registry,
                &runtime.lifecycle_manager,
                &current_ids,
            ))
            .await
            {
                Ok(report) if report.mappings > 0 => {
                    info!(
                        mappings = report.mappings,
                        references = report.references,
                        "Reconciled persisted cross-host device bindings"
                    );
                    true
                }
                Ok(_) => false,
                Err(error) => {
                    warn!(
                        %error,
                        "Failed to reconcile persisted cross-host device bindings"
                    );
                    false
                }
            }
        } else {
            false
        };
        if bindings_migrated {
            reconcile_migrated_device_connections(&runtime, &current_ids, &observed_by).await;
        }

        runtime
            .layout
            .sync_active_layout_for_renderable_devices(runtime.clone(), None)
            .await;
        {
            let mut manager = runtime.backend_manager.lock().await;
            manager.enable_unmapped_layout_warnings();
        }

        let guard = super::conflict_guard::enforce_native_ownership(&runtime).await;
        if !guard.locked.is_empty() || !guard.unlocked.is_empty() {
            info!(
                locked = guard.locked.len(),
                unlocked = guard.unlocked.len(),
                "conflict guard reconciled bridge routes after discovery"
            );
        }

        if let Err(error) = crate::device_aliases::sync_from_registry(
            &runtime.device_aliases_path,
            &runtime.device_registry,
        )
        .await
        {
            warn!(
                path = %runtime.device_aliases_path.display(),
                %error,
                "Failed to persist the device alias overlay after discovery"
            );
        }

        DiscoveryScanResult {
            targets: target_names,
            timeout_ms,
            new_devices,
            reappeared_devices,
            vanished_devices,
            total_known,
            duration_ms,
            scanners: map_scanner_reports(&scanner_reports),
        }
    };
    tokio::select! {
        biased;
        () = shutdown.cancelled() => stopped.clone(),
        result = finish => result,
    }
}

async fn known_devices_before_shutdown(runtime: &DiscoveryRuntime) -> usize {
    let shutdown = runtime.target_lanes.shutdown_signal();
    tokio::select! {
        biased;
        () = shutdown.cancelled() => 0,
        count = runtime.device_registry.len() => count,
    }
}

/// Scan one target while holding its lane: discover, apply what it found,
/// then, unless a gap covers the whole target, retire the target's devices it
/// no longer reports.
///
/// Returns `None` for a target with no discovery driver behind it.
#[allow(clippy::too_many_lines)]
async fn scan_target(
    context: &TargetScanContext,
    target: &DiscoveryTarget,
) -> Option<TargetScanOutcome> {
    let runtime = &context.runtime;
    let driver_id = target.as_str().to_owned();
    let Some(driver) = context.driver_registry.get(&driver_id) else {
        warn!(driver_id, "skipping unknown discovery driver");
        return None;
    };
    if driver.discovery().is_none() {
        warn!(driver_id, "skipping driver without discovery capability");
        return None;
    }
    let display_name = driver.descriptor().display_name.to_owned();
    let serialize_probe = probes_shared_buses(&driver_id, &driver.descriptor().transport);
    let probe_serializer = Arc::clone(&runtime.probe_serializer);
    let driver_config = network::driver_config_entry(&context.config, &driver_id);
    let host = Arc::clone(&context.driver_host);
    let request = DiscoveryRequest {
        timeout: context.timeout,
        mdns_enabled: context.config.discovery.mdns_enabled,
    };
    let enabled_driver_ids = Arc::clone(&context.enabled_driver_ids);
    let registered_driver_ids = Arc::clone(&context.registered_driver_ids);

    // Held until this target's departures are retired, so a newer scan of
    // the same target cannot interleave with this one.
    let shutdown = runtime.target_lanes.shutdown_signal();
    let mut lane = tokio::select! {
        biased;
        () = shutdown.cancelled() => return None,
        lane = runtime.target_lanes.hold(target) => lane,
    };
    let mut orchestrator = DiscoveryOrchestrator::new(runtime.device_registry.clone());
    orchestrator.add_source(display_name, async move {
        let Some(capability) = driver.discovery() else {
            return Ok::<_, DriverError>(DiscoveryBatch::complete([]));
        };
        // Native SMBus probing and bridge discovery both open the same
        // I2C adapters; letting them overlap corrupted DRAM LED counts.
        let probe_guard = if serialize_probe {
            Some(probe_serializer.lock().await)
        } else {
            None
        };
        let mut batch = capability
            .discover(
                host.as_ref(),
                &request,
                DriverConfigView {
                    driver_id: &driver_id,
                    entry: &driver_config,
                },
            )
            .await?;
        drop(probe_guard);
        batch.observations.retain(|observation| {
            let DiscoveryObservation::Device(device) = observation else {
                return true;
            };
            let device_driver_id = device.info.driver_id();
            !registered_driver_ids.contains(device_driver_id)
                || enabled_driver_ids.contains(device_driver_id)
        });
        Ok(batch)
    });

    // The orchestrator hydrates registry metadata before reporting progress.
    let tracked_before_scan = tokio::select! {
        biased;
        () = shutdown.cancelled() => return None,
        tracked = runtime.device_registry.list() => tracked,
    };
    let info_before_scan: HashMap<DeviceId, DeviceInfo> = tracked_before_scan
        .into_iter()
        .filter(|tracked| target.matches_device(&tracked.info))
        .map(|tracked| (tracked.info.id, tracked.info))
        .collect();
    let incremental = Arc::new(Mutex::new(IncrementalDiscoveryState::default()));
    let incremental_for_progress = Arc::clone(&incremental);
    let runtime_for_progress = runtime.clone();
    let report = orchestrator
        .full_scan_with_progress_until(shutdown.cancelled(), |progress: DiscoveryProgress| {
            let runtime = runtime_for_progress.clone();
            let incremental = Arc::clone(&incremental_for_progress);
            let target = target.clone();
            let info_before_scan = &info_before_scan;
            async move {
                process_discovery_progress(
                    &runtime,
                    &target,
                    progress,
                    &incremental,
                    info_before_scan,
                )
                .await;
            }
        })
        .await?;
    if shutdown.is_cancelled() {
        return None;
    }

    let finish = async {
        let IncrementalDiscoveryState {
            found,
            new_devices,
            reappeared_devices,
        } = incremental.lock().await.clone();
        // A device a gap holds counts as seen, so one unverified device costs
        // nothing beyond its own retirement.
        let seen_ids: HashSet<DeviceId> = report
            .new_devices
            .iter()
            .chain(report.reappeared_devices.iter())
            .chain(report.held_devices.iter())
            .copied()
            .collect();
        let failed = report
            .scanner_reports
            .iter()
            .any(|scanner| scanner.error.is_some());
        let covered = report
            .scanner_reports
            .iter()
            .all(ScannerScanReport::covers_target);
        let incomplete = report
            .scanner_reports
            .iter()
            .filter(|scanner| !scanner.is_complete());
        for scanner in incomplete {
            warn!(
                target = target.as_str(),
                scanner = %scanner.scanner,
                gaps = scanner.gaps.len(),
                first_gap = scanner.gaps.first().map(tracing::field::display),
                error = scanner.error.as_deref(),
                retiring = covered,
                "discovery of this target was incomplete; preserving what it could not verify"
            );
        }
        let vanished_devices = if covered {
            retire_target_departures(runtime, target, &report.vanished_devices, &seen_ids).await
        } else {
            Vec::new()
        };
        let observation = (!failed).then(|| {
            *lane = lane.wrapping_add(1);
            *lane
        });
        drop(lane);

        Some(TargetScanOutcome {
            target: target.clone(),
            observation,
            covered,
            found,
            new_devices,
            reappeared_devices,
            seen_ids,
            vanished_devices,
            scanner_reports: report.scanner_reports,
        })
    };
    tokio::select! {
        biased;
        () = shutdown.cancelled() => None,
        result = finish => result,
    }
}

/// Retire the devices `target` owns that its scan did not report.
async fn retire_target_departures(
    runtime: &DiscoveryRuntime,
    target: &DiscoveryTarget,
    missing_since_snapshot: &[DeviceId],
    seen_ids: &HashSet<DeviceId>,
) -> Vec<String> {
    let mut scoped_registry_ids = HashSet::new();
    for tracked in runtime.device_registry.list().await {
        if target.matches_device(&tracked.info) {
            scoped_registry_ids.insert(tracked.info.id);
        }
    }

    let mut vanished_ids: HashSet<DeviceId> = missing_since_snapshot
        .iter()
        .copied()
        .filter(|id| scoped_registry_ids.contains(id))
        .collect();
    let lifecycle_tracked_ids = {
        let lifecycle = runtime.lifecycle_manager.lock().await;
        lifecycle.tracked_device_ids()
    };
    for id in lifecycle_tracked_ids {
        if scoped_registry_ids.contains(&id) && !seen_ids.contains(&id) {
            vanished_ids.insert(id);
        }
    }
    let mut missed_ids: Vec<DeviceId> = vanished_ids.into_iter().collect();
    missed_ids.sort_by_key(DeviceId::as_uuid);

    let mut vanished_devices = Vec::new();
    for id in missed_ids {
        let device_label = device_log_label(&runtime, id).await;
        let info = runtime
            .device_registry
            .get(&id)
            .await
            .map(|tracked| tracked.info);
        let tolerated = misses_tolerated(target, info.as_ref());
        let miss = {
            let mut lifecycle = runtime.lifecycle_manager.lock().await;
            lifecycle.on_discovery_miss(id, tolerated)
        };
        let actions = match miss {
            DiscoveryMiss::Tolerated => {
                debug!(
                    device = %device_label,
                    device_id = %id,
                    target = target.as_str(),
                    "keeping a live device through a scan that missed it"
                );
                continue;
            }
            DiscoveryMiss::Retired(actions) => actions,
        };
        execute_lifecycle_actions(runtime.clone(), actions).await;
        sync_registry_state(&runtime, id).await;

        runtime
            .event_bus
            .publish(HypercolorEvent::DeviceDisconnected {
                device_id: id.to_string(),
                reason: DisconnectReason::Timeout,
                will_retry: true,
            });
        info!(
            device = %device_label,
            device_id = %id,
            reason = ?DisconnectReason::Timeout,
            will_retry = true,
            "device disconnected"
        );
        vanished_devices.push(id.to_string());
    }

    vanished_devices
}

/// Whether a discovery driver touches host buses another driver also probes.
///
/// Native SMBus scanning and out-of-process bridges (OpenRGB) both open the
/// I2C adapters directly, so their discovery runs take turns.
fn probes_shared_buses(driver_id: &str, transport: &DriverTransportKind) -> bool {
    matches!(transport, DriverTransportKind::Smbus) || driver_id == super::OPENRGB_DRIVER_ID
}

fn complete_target_set(requested: &[DiscoveryTarget], expected: &[DiscoveryTarget]) -> bool {
    requested.len() == expected.len() && requested.iter().all(|target| expected.contains(target))
}

/// Misses in a row a live network device rides out; the next one retires it.
const NETWORK_MISSES_TOLERATED: u32 = 1;

/// Complete scans in a row a live device may miss before a scan retires it.
///
/// A network device is probed over a lossy link, and Wi-Fi loses a probe now
/// and then while the stream itself is fine. Retiring on that one miss leaves
/// the device dark until a later scan finds it again, so it takes a second
/// miss in a row. A target that preserves live devices on a miss (SMBus)
/// never retires one by scan.
fn misses_tolerated(target: &DiscoveryTarget, info: Option<&DeviceInfo>) -> u32 {
    if target.preserves_renderable_on_discovery_miss() {
        u32::MAX
    } else if info.is_some_and(|info| info.origin.transport == DriverTransportKind::Network) {
        NETWORK_MISSES_TOLERATED
    } else {
        0
    }
}

#[derive(Debug, Clone, Default)]
struct IncrementalDiscoveryState {
    found: Vec<DeviceRef>,
    new_devices: Vec<DeviceRef>,
    reappeared_devices: Vec<DeviceRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoverySeenKind {
    New,
    Reappeared,
}

async fn process_discovery_progress(
    runtime: &DiscoveryRuntime,
    target: &DiscoveryTarget,
    progress: DiscoveryProgress,
    incremental: &Arc<Mutex<IncrementalDiscoveryState>>,
    info_before_scan: &HashMap<DeviceId, DeviceInfo>,
) {
    for id in progress.new_devices {
        if let Some((device_ref, _)) =
            process_discovered_device(runtime, target, id, DiscoverySeenKind::New).await
        {
            let mut state = incremental.lock().await;
            state.found.push(device_ref.clone());
            state.new_devices.push(device_ref);
        }
    }

    for id in progress.reappeared_devices {
        let Some((device_ref, should_record)) =
            process_discovered_device(runtime, target, id, DiscoverySeenKind::Reappeared).await
        else {
            continue;
        };

        if let Some(before) = info_before_scan.get(&id)
            && let Some(after) = runtime.device_registry.get(&id).await
            && *before != after.info
        {
            runtime
                .event_bus
                .publish(HypercolorEvent::DeviceStateChanged {
                    device_id: id.to_string(),
                    changes: HashMap::from([("info".to_owned(), serde_json::json!(after.info))]),
                });
        }

        let mut state = incremental.lock().await;
        state.found.push(device_ref.clone());
        if should_record {
            state.reappeared_devices.push(device_ref);
        }
    }
}

async fn process_discovered_device(
    runtime: &DiscoveryRuntime,
    target: &DiscoveryTarget,
    device_id: DeviceId,
    kind: DiscoverySeenKind,
) -> Option<(DeviceRef, bool)> {
    let persisted_settings = apply_persisted_device_settings(runtime, device_id).await;
    let tracked_before = runtime.device_registry.get(&device_id).await?;
    let was_renderable = tracked_before.state.is_renderable();

    let fingerprint = runtime.device_registry.fingerprint_for_id(&device_id).await;
    let connect_behavior = desired_connect_behavior(
        runtime,
        device_id,
        &tracked_before.info,
        fingerprint.as_ref(),
        tracked_before.connect_behavior,
        persisted_settings.enabled,
    )
    .await;
    if !connect_behavior.should_auto_connect() {
        debug!(
            device = %tracked_before.info.name,
            device_id = %device_id,
            "deferring auto-connect until discovery/layout state enables the device"
        );
    }
    let mut actions = {
        let mut lifecycle = runtime.lifecycle_manager.lock().await;
        let actions = lifecycle.on_discovered_with_behavior(
            device_id,
            &tracked_before.info,
            fingerprint.as_ref(),
            connect_behavior,
        );
        lifecycle.on_discovery_seen(device_id);
        actions
    };
    if !persisted_settings.enabled {
        let mut lifecycle = runtime.lifecycle_manager.lock().await;
        match lifecycle.on_user_disable(device_id) {
            Ok(disable_actions) => actions = disable_actions,
            Err(error) => {
                warn!(
                    device = %tracked_before.info.name,
                    device_id = %device_id,
                    error = %error,
                    kind = ?kind,
                    "failed to reapply persisted disabled state during discovery"
                );
            }
        }
    }
    if actions.is_empty()
        && matches!(kind, DiscoverySeenKind::Reappeared)
        && !was_renderable
        && connect_behavior.should_auto_connect()
    {
        let action = {
            let mut lifecycle = runtime.lifecycle_manager.lock().await;
            lifecycle.retry_stale_known_connect(device_id)
        };
        if let Some(action) = action {
            debug!(
                device = %tracked_before.info.name,
                device_id = %device_id,
                "retrying rediscovered device after stale connect guard"
            );
            actions.push(action);
        }
    }
    let had_actions = !actions.is_empty();
    if was_renderable && !had_actions {
        let backend_id = tracked_before.info.output_backend_id();
        match refresh_connected_device_info(runtime, backend_id, device_id).await {
            Ok(()) => {
                let layout_id =
                    hypercolor_core::device::DeviceLifecycleManager::canonical_layout_device_id(
                        &tracked_before.info,
                        fingerprint.as_ref(),
                    );
                sync_logical_mappings_for_device(runtime, device_id, backend_id, &layout_id).await;
            }
            Err(error) => {
                warn!(%device_id, %error, "failed to refresh rediscovered device topology");
            }
        }
    }
    if should_run_lifecycle_actions_in_background(runtime, &tracked_before.info, &actions).await {
        debug!(
            device = %tracked_before.info.name,
            device_id = %device_id,
            "running discovery connect actions in background"
        );
        spawn_lifecycle_actions_in_background(runtime, target, device_id, actions).await;
    } else {
        execute_lifecycle_actions(runtime.clone(), actions).await;
        sync_registry_state(runtime, device_id).await;
    }

    let tracked_after = runtime.device_registry.get(&device_id).await?;
    let device_ref = device_ref_for_tracked(&tracked_after.info);

    let should_publish_reappeared =
        had_actions || (!was_renderable && connect_behavior.should_auto_connect());
    let should_publish = match kind {
        DiscoverySeenKind::New => true,
        DiscoverySeenKind::Reappeared => should_publish_reappeared,
    };

    if should_publish {
        runtime
            .event_bus
            .publish(HypercolorEvent::DeviceDiscovered {
                device_id: device_ref.id.clone(),
                name: device_ref.name.clone(),
                origin: device_ref.origin.clone(),
                led_count: device_ref.led_count,
                address: None,
            });

        let message = match kind {
            DiscoverySeenKind::New => "discovered new device",
            DiscoverySeenKind::Reappeared => "device reappeared",
        };
        info!(
            device = %device_ref.name,
            device_id = %device_ref.id,
            backend_id = %device_ref.origin.backend_id,
            led_count = device_ref.led_count,
            "{message}"
        );
    }

    Some((
        device_ref,
        matches!(kind, DiscoverySeenKind::Reappeared) && should_publish_reappeared,
    ))
}

async fn should_run_lifecycle_actions_in_background(
    runtime: &DiscoveryRuntime,
    device_info: &DeviceInfo,
    actions: &[LifecycleAction],
) -> bool {
    for action in actions {
        let LifecycleAction::Connect { backend_id, .. } = action else {
            continue;
        };

        let policy = lifecycle_policy_for_device_info(runtime, backend_id, device_info).await;
        if policy.connect_execution().is_background() {
            return true;
        }
    }

    false
}

/// The devices in `seen_ids` whose target no scan has observed since this
/// sweep did.
fn still_current_observations(
    runtime: &DiscoveryRuntime,
    observed_by: &HashMap<DeviceId, (DiscoveryTarget, u64)>,
    seen_ids: &HashSet<DeviceId>,
) -> HashSet<DeviceId> {
    let mut current_targets = HashMap::new();
    seen_ids
        .iter()
        .copied()
        .filter(|id| {
            let Some((target, epoch)) = observed_by.get(id) else {
                return false;
            };
            *current_targets.entry(target.clone()).or_insert_with(|| {
                let current = runtime
                    .target_lanes
                    .hold_if_current(target, *epoch)
                    .is_some();
                if !current {
                    debug!(
                        target = target.as_str(),
                        "a newer scan superseded this sweep's view of the target"
                    );
                }
                current
            })
        })
        .collect()
}

async fn reconcile_migrated_device_connections(
    runtime: &DiscoveryRuntime,
    current_ids: &HashSet<DeviceId>,
    observed_by: &HashMap<DeviceId, (DiscoveryTarget, u64)>,
) {
    let mut device_ids = current_ids.iter().copied().collect::<Vec<_>>();
    device_ids.sort_by_key(DeviceId::as_uuid);

    for device_id in device_ids {
        let Some((target, epoch)) = observed_by.get(&device_id) else {
            continue;
        };
        // Reconnect only while the sweep's observation is still the newest,
        // and hold the lane so no newer scan can retire the device meanwhile.
        let Some(_lane) = runtime.target_lanes.hold_if_current(target, *epoch) else {
            debug!(
                device_id = %device_id,
                target = target.as_str(),
                "skipping post-migration reconnect; a newer scan owns the device"
            );
            continue;
        };
        let Some(tracked) = runtime.device_registry.get(&device_id).await else {
            continue;
        };
        let fingerprint = runtime.device_registry.fingerprint_for_id(&device_id).await;
        let connect_behavior = desired_connect_behavior(
            runtime,
            device_id,
            &tracked.info,
            fingerprint.as_ref(),
            tracked.connect_behavior,
            tracked.user_settings.enabled,
        )
        .await;
        let actions = {
            let mut lifecycle = runtime.lifecycle_manager.lock().await;
            lifecycle.on_discovered_with_behavior(
                device_id,
                &tracked.info,
                fingerprint.as_ref(),
                connect_behavior,
            )
        };
        if actions.is_empty() {
            continue;
        }

        debug!(
            device = %tracked.info.name,
            device_id = %device_id,
            "reconciling device connectivity after binding migration"
        );
        if should_run_lifecycle_actions_in_background(runtime, &tracked.info, &actions).await {
            spawn_lifecycle_actions_in_background(runtime, target, device_id, actions).await;
        } else {
            execute_lifecycle_actions(runtime.clone(), actions).await;
            sync_registry_state(runtime, device_id).await;
        }
    }
}

/// Run a scan's connect actions for `device_id` in the background.
///
/// The connect outlives the scan's hold on `target`'s lane, so it is fenced
/// to the lifecycle intent that issued it: a newer scan that retires the
/// device before the connect lands always wins.
async fn spawn_lifecycle_actions_in_background(
    runtime: &DiscoveryRuntime,
    target: &DiscoveryTarget,
    device_id: DeviceId,
    actions: Vec<LifecycleAction>,
) {
    let fence = ConnectFence::for_connect(runtime, target, device_id).await;
    let runtime_for_task = runtime.clone();
    let accepted = runtime
        .target_lanes
        .spawn_background(&runtime.task_spawner, async move {
            execute_fenced_lifecycle_actions(runtime_for_task.clone(), actions, fence).await;
            sync_registry_state(&runtime_for_task, device_id).await;
        });
    if !accepted {
        debug!(%device_id, "dropping background connect; discovery has shut down");
    }
}

fn map_scanner_reports(reports: &[ScannerScanReport]) -> Vec<DiscoveryScannerResult> {
    reports
        .iter()
        .map(|report| DiscoveryScannerResult {
            scanner: report.scanner.clone(),
            duration_ms: u64::try_from(report.duration.as_millis()).unwrap_or(u64::MAX),
            discovered: report.discovered,
            status: if report.error.is_some() {
                "error".to_owned()
            } else if report.gaps.is_empty() {
                "ok".to_owned()
            } else {
                "partial".to_owned()
            },
            gaps: report.gaps.iter().map(ToString::to_string).collect(),
            error: report.error.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{DiscoveryTarget, complete_target_set};

    #[test]
    fn only_native_smbus_and_openrgb_probes_share_the_bus_gate() {
        use hypercolor_types::device::DriverTransportKind;
        assert!(super::probes_shared_buses(
            "smbus",
            &DriverTransportKind::Smbus
        ));
        assert!(super::probes_shared_buses(
            "openrgb",
            &DriverTransportKind::Bridge
        ));
        assert!(!super::probes_shared_buses(
            "blocks",
            &DriverTransportKind::Bridge
        ));
        assert!(!super::probes_shared_buses(
            "usb",
            &DriverTransportKind::Usb
        ));
    }

    #[test]
    fn binding_migration_refuses_partial_discovery_target_sets() {
        let expected = vec![DiscoveryTarget::usb(), DiscoveryTarget::smbus()];

        assert!(!complete_target_set(&[DiscoveryTarget::usb()], &expected));
        assert!(complete_target_set(
            &[DiscoveryTarget::smbus(), DiscoveryTarget::usb()],
            &expected
        ));
    }
}
