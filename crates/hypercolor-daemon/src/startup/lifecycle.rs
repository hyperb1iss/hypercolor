//! Daemon lifecycle: start, shutdown, runtime session persistence, and background workers.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tracing::{debug, info, warn};

use hypercolor_core::device::{UsbHotplugEvent, UsbHotplugMonitor};
use hypercolor_core::effect::{EffectWatchEvent, EffectWatcher};
use hypercolor_types::api::system::DaemonStartupPhase;
use hypercolor_types::config::{EffectErrorFallbackPolicy, HypercolorConfig};
use hypercolor_types::event::{HypercolorEvent, SceneChangeReason};
use hypercolor_types::scene::{Scene, SceneId, Zone};

use crate::device_metrics::spawn_device_metrics_collector;
use crate::discovery::{self, DiscoveryTarget};
use crate::display_output::{
    DEFAULT_STATIC_HOLD_REFRESH_INTERVAL, DisplayOutputState, DisplayOutputThread,
};
use crate::interactive_preview::{
    InteractivePreviewAcceleration, InteractivePreviewContext, InteractivePreviewExecutor,
};
use crate::persistence::{self, AtomicWriteOutcome};
use crate::render_thread::{CanvasDims, RenderThread, RenderThreadState};
use crate::runtime_state::{self, RuntimeSessionSnapshot};
use crate::session::SessionController;
use crate::simulators::activate_simulated_displays;

use super::discovery_worker::DiscoveryWorkerContext;
use super::input_status_events::InputStatusEventPublisher;
use super::{DaemonState, persist_scene_store_snapshot};

const USB_HOTPLUG_REMOVAL_RECOVERY_SCAN_DELAY: Duration = Duration::from_secs(2);
const SHUTDOWN_PERSISTENCE_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

impl DaemonState {
    /// Start all subsystems — render loop, render thread, backend discovery.
    ///
    /// After this call the daemon is fully operational and processing frames.
    ///
    /// # Errors
    ///
    /// Returns an error if any subsystem fails to start.
    pub async fn start(&mut self) -> Result<()> {
        if let Err(start_error) = Box::pin(self.start_inner()).await {
            if let Err(rollback_error) = self.shutdown().await {
                return Err(start_error.context(format!(
                    "daemon startup rollback also failed: {rollback_error:#}"
                )));
            }
            return Err(start_error);
        }
        Ok(())
    }

    async fn start_inner(&mut self) -> Result<()> {
        let restoring_setup = crate::domain::portable_setup::pending_restore_exists(
            &hypercolor_core::config::ConfigManager::state_dir(),
        )?;
        let config = self.config();
        self.startup_progress
            .enter(DaemonStartupPhase::StartingInputs);
        info!(
            listen = %config.daemon.listen_address,
            port = config.daemon.port,
            target_fps = config.daemon.target_fps,
            "Starting daemon subsystems"
        );

        // Start configured input sources.
        if !restoring_setup {
            self.input_manager
                .start_all()
                .context("failed to start input sources")?;
        }
        if self.input_status_event_publisher.is_none() {
            self.input_status_event_publisher = Some(InputStatusEventPublisher::start(
                self.input_status.clone(),
                Arc::clone(&self.event_bus),
            ));
        }

        // Seed portable identity pins before the first scan, so a claimed
        // device's first attach of the session resolves to the identity
        // its layouts reference.
        if let Some(aliases) = self.startup_device_aliases.take() {
            crate::device_aliases::seed_registry_document(
                &self.device_aliases_path,
                aliases,
                &self.device_registry,
            )
            .await;
        } else {
            crate::device_aliases::seed_registry(&self.device_aliases_path, &self.device_registry)
                .await;
        }

        // Restore persisted scene state before the render loop begins producing frames.
        // The effect registry finished scanning during initialization, and
        // no client reaches the scene or the library until the API is served,
        // so first-run seeds land here without racing anything.
        let fresh_install = std::mem::take(&mut self.fresh_install);
        if !restoring_setup {
            self.restore_runtime_session(&config, fresh_install).await;
        }
        if fresh_install && !restoring_setup {
            crate::first_run::seed_favorites(
                &self.domains.effects,
                self.library_store.as_ref(),
                &self.event_bus,
            )
            .await;
        }

        // Start the render loop.
        {
            let mut loop_guard = self.render_loop.write().await;
            loop_guard.start();
            if self.output_power.snapshot().manually_paused() {
                loop_guard.pause();
            }
        }

        // Spawn the render thread.
        self.startup_progress
            .enter(DaemonStartupPhase::StartingRenderThread);
        let initial_canvas_dims = {
            let spatial = self.spatial_engine.snapshot();
            let layout = spatial.layout();
            CanvasDims::new(layout.canvas_width, layout.canvas_height)
        };
        let rt_state = RenderThreadState {
            effect_registry: Arc::clone(&self.effect_registry),
            asset_library: Arc::clone(&self.asset_library),
            spatial_engine: self.spatial_engine.clone(),
            backend_manager: Arc::clone(&self.backend_manager),
            device_registry: self.device_registry.clone(),
            performance: Arc::clone(&self.performance),
            discovery_runtime: Some(self.discovery_runtime()),
            event_bus: Arc::clone(&self.event_bus),
            preview_runtime: Arc::clone(&self.preview_runtime),
            zone_layout_previews: Arc::clone(&self.zone_layout_previews),
            render_loop: Arc::clone(&self.render_loop),
            scene_manager: self.scene_manager.clone(),
            scene_plan: self.scene_manager.plan_reader(),
            input_manager: self.input_manager.clone(),
            interaction_routing: self.interaction_routing.clone(),
            power_state: self.output_power.subscribe(),
            scene_transactions: self.scene_transactions.clone(),
            screen_capture_configured: config.capture.enabled,
            canvas_dims: initial_canvas_dims,
            render_acceleration_mode: self.render_acceleration.effective_mode,
            #[cfg(feature = "wgpu")]
            render_gpu_device: self.render_acceleration.gpu_render_device.clone(),
            configured_max_fps_tier: self.configured_max_fps_tier.clone(),
            face_fps_cap: config.display.effective_face_fps_cap(),
        };
        self.render_thread = Some(
            RenderThread::try_spawn_reporting(
                rt_state,
                self.startup_progress.clone(),
                self.domains.output.render_supervision().clone(),
            )
            .context("failed to spawn render thread with resolved compositor mode")?,
        );
        let portable_setup = crate::domain::portable_setup::PortableSetupService::new(Arc::new(
            crate::app_state::AppState::from_daemon_state(self),
        ))?;
        self.portable_setup = Some(portable_setup.clone());
        portable_setup
            .recover()
            .await
            .context("failed to recover portable lighting setup")?;
        if restoring_setup {
            // The restore wrote the session it left the rig in. When it had
            // only its last step to finish, the file may still be the one an
            // older release wrote, and the session adopted from it stands.
            if !matches!(
                runtime_state::load(&self.runtime_state_path),
                Err(runtime_state::RuntimeSessionError::NotAdopted { .. })
            ) {
                self.startup_runtime_snapshot = None;
            }
            self.input_manager
                .start_all()
                .context("failed to start restored input sources")?;
        }
        let config = self.config();
        activate_simulated_displays(&self.discovery_runtime(), &self.simulated_displays)
            .await
            .context("failed to activate virtual display simulators")?;
        // The worker listens before the first pass, so a scan that ends while
        // that pass runs is still followed by one that sees its devices.
        self.spawn_portable_binding_worker(portable_setup.clone());
        match portable_setup.reconcile_active_bindings().await {
            Ok(()) => {}
            // Drivers can already be finding devices. Lights that turn up now
            // get their saved settings from the worker, and are no reason to
            // refuse to start.
            Err(error @ crate::domain::DomainError::Conflict { .. }) => {
                warn!(%error, "Saved lighting is waiting for device association reconciliation");
            }
            Err(error) => return Err(error.into()),
        }
        let session_config = config.session.clone();
        let monitors = self
            .session_monitors
            .take()
            .unwrap_or_else(|| crate::session::platform_session_monitors(&session_config));
        self.session_controller = Some(SessionController::start(
            Arc::clone(&self.config_manager),
            Arc::clone(&self.event_bus),
            self.output_power.clone(),
            self.discovery_runtime(),
            Arc::clone(&self.driver_host),
            Arc::clone(&self.driver_registry),
            monitors,
        ));
        self.startup_progress
            .enter(DaemonStartupPhase::StartingServices);
        #[cfg(all(target_os = "macos", feature = "wgpu", feature = "screen-capture"))]
        self.domains.diagnostics.install_macos_screen_parity(
            self.render_thread
                .as_ref()
                .map(RenderThread::screen_parity_diagnostics),
        );
        let input_graph = self.input_manager.input_graph_handle();
        let input_demands = self
            .render_thread
            .as_ref()
            .expect("render thread was installed after successful spawn")
            .input_publication_demands();
        let interactive_preview = InteractivePreviewExecutor::start(InteractivePreviewContext {
            scene_manager: self.scene_manager.clone(),
            effect_registry: Arc::clone(&self.effect_registry),
            asset_library: Some(Arc::clone(&self.asset_library)),
            event_bus: Arc::clone(&self.event_bus),
            input_graph,
            interaction_routing: self.interaction_routing.clone(),
            input_demands,
            screen_publications: self.input_manager.screen_publication_hub(),
            canvas_width: config.daemon.canvas_width,
            canvas_height: config.daemon.canvas_height,
            acceleration: InteractivePreviewAcceleration::from_authoritative(
                self.render_acceleration.effective_mode,
                #[cfg(feature = "wgpu")]
                self.render_acceleration.gpu_render_device.clone(),
            ),
            resource_capacity_bytes: config.web.interactive_preview_resource_bytes,
        })
        .await
        .context("failed to start interactive preview executor")?;
        self.preview_runtime
            .install_interactive_executor(Arc::new(interactive_preview));
        self.display_output_thread = Some(DisplayOutputThread::spawn(DisplayOutputState {
            backend_manager: Arc::clone(&self.backend_manager),
            device_registry: self.device_registry.clone(),
            logical_devices: Arc::clone(&self.logical_devices),
            event_bus: Arc::clone(&self.event_bus),
            power_state: self.output_power.subscribe(),
            static_hold_refresh_interval: DEFAULT_STATIC_HOLD_REFRESH_INTERVAL,
            display_frames: Arc::clone(&self.display_frames),
            face_fps_cap: config.display.effective_face_fps_cap(),
        }));
        self.domains.output.reconcile_static_hold().await;
        self.device_metrics_collector_task = Some(spawn_device_metrics_collector(
            Arc::clone(&self.device_metrics),
            Arc::clone(&self.backend_manager),
        ));
        self.software_conflict_task = Some(crate::software_conflicts::spawn_watch(
            self.discovery_runtime().software_conflicts,
            &self.event_bus,
        ));

        // Publish a startup event so subscribers know the daemon is alive.
        let device_count = self.device_registry.len().await;
        let effect_count = {
            let reg = self.effect_registry.read().await;
            reg.len()
        };
        self.event_bus
            .publish(hypercolor_types::event::HypercolorEvent::DaemonStarted {
                version: env!("CARGO_PKG_VERSION").to_string(),
                pid: std::process::id(),
                device_count: u32::try_from(device_count).unwrap_or(u32::MAX),
                effect_count: u32::try_from(effect_count).unwrap_or(u32::MAX),
            });

        // Spawn effect file watcher for hot-reload.
        if config.effect_engine.watch_effects {
            self.spawn_effect_watcher().await;
        }

        self.spawn_effect_error_fallback_worker();
        self.spawn_effect_cover_keeper();
        self.spawn_output_static_hold_worker();
        self.spawn_key_surface_worker();
        self.spawn_display_preference_sync_worker();
        self.spawn_driver_registration_reconciler();
        if config.discovery.background_enabled {
            self.spawn_discovery_worker(Arc::clone(&config));
        }

        for extension in self.lifecycle_extensions.clone() {
            info!(extension = extension.name(), "Starting daemon extension");
            self.startup_progress
                .step_async(
                    &format!("daemon extension {}", extension.name()),
                    extension.start(self),
                )
                .await
                .with_context(|| {
                    format!("failed to start daemon extension {}", extension.name())
                })?;
        }

        info!("Daemon is running");
        Ok(())
    }

    /// Graceful shutdown — stops all subsystems in reverse-dependency order.
    ///
    /// Sequence:
    /// 1. Close API admission and stop ordinary background writers.
    /// 2. Release pending restore workers while retaining their durable intent.
    /// 3. Stop and join render and display output threads.
    /// 4. Disconnect devices and persist the completed runtime state.
    /// 5. Clean up scenes and publish shutdown.
    ///
    /// # Errors
    ///
    /// Returns an error if any shutdown step fails critically. Non-critical
    /// failures are logged as warnings and do not prevent the rest of the
    /// sequence from completing.
    pub async fn shutdown(&mut self) -> Result<()> {
        info!("Beginning graceful shutdown");
        self.domains.requests.close_and_wait().await;

        if let Some(controller) = self.session_controller.take() {
            controller.shutdown().await;
        }

        for extension in self.lifecycle_extensions.clone().iter().rev() {
            info!(
                extension = extension.name(),
                "Shutting down daemon extension"
            );
            if let Err(error) = extension.shutdown(self).await {
                warn!(
                    extension = extension.name(),
                    %error,
                    "daemon extension shutdown error"
                );
            }
        }

        self.preview_runtime.clear_interactive_executor();

        if let Some(handle) = self.effect_watcher_task.take() {
            handle.abort();
            if let Err(error) = handle.await
                && !error.is_cancelled()
            {
                warn!(%error, "Effect watcher did not stop cleanly");
            }
        }
        if let Some(handle) = self.display_preference_sync_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.portable_binding_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.output_static_hold_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.key_surface_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.effect_error_fallback_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.effect_cover_keeper_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.discovery_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        // Driver-requested scans run in their own lanes; stop them before
        // device cleanup so none can activate a device after it.
        self.discovery_runtime().target_lanes.shut_down().await;
        if let Some(handle) = self.driver_reconcile_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.device_metrics_collector_task.take() {
            handle.abort();
            let _ = handle.await;
        }
        if let Some(handle) = self.software_conflict_task.take() {
            handle.abort();
            let _ = handle.await;
        }

        let reconnect_tasks = {
            let mut reconnect_tasks = self
                .reconnect_tasks
                .lock()
                .expect("reconnect task map lock poisoned");
            reconnect_tasks
                .drain()
                .map(|(_, handle)| handle)
                .collect::<Vec<_>>()
        };
        for handle in reconnect_tasks {
            handle.abort();
            let _ = handle.await;
        }

        let mut preserve_pending_transaction =
            crate::domain::portable_setup::pending_restore_exists(
                &hypercolor_core::config::ConfigManager::state_dir(),
            )
            .unwrap_or_else(|error| {
                warn!(%error, "Could not verify setup recovery authority during shutdown");
                true
            });
        if let Some(service) = self.portable_setup.take() {
            match service.shutdown_when_writers_closed().await {
                Ok(crate::extensions::ShutdownPersistenceDisposition::SaveCurrentState) => {}
                Ok(
                    crate::extensions::ShutdownPersistenceDisposition::PreservePendingTransaction,
                ) => preserve_pending_transaction = true,
                Err(error) => {
                    preserve_pending_transaction = true;
                    warn!(%error, "Portable restore shutdown boundary failed; preserving durable state");
                }
            }
        }
        for extension in self.lifecycle_extensions.clone().iter().rev() {
            match extension.writers_stopped(self).await {
                Ok(crate::extensions::ShutdownPersistenceDisposition::SaveCurrentState) => {}
                Ok(
                    crate::extensions::ShutdownPersistenceDisposition::PreservePendingTransaction,
                ) => {
                    preserve_pending_transaction = true;
                }
                Err(error) => {
                    preserve_pending_transaction = true;
                    warn!(extension = extension.name(), %error, "Shutdown transaction boundary failed; preserving durable state");
                }
            }
        }

        // Restore workers retain registry and scene writers until the late
        // shutdown boundary. Keep the renderer available for their final
        // acknowledgement, then join readers after those guards are released.
        // 1. Stop render loop — next tick() will return false.
        {
            let mut loop_guard = self.render_loop.write().await;
            loop_guard.stop();
        }
        info!("Render loop stopped");

        // 2. Wait for render thread to exit.
        #[cfg(all(target_os = "macos", feature = "wgpu", feature = "screen-capture"))]
        self.domains.diagnostics.install_macos_screen_parity(None);
        if let Some(mut rt) = self.render_thread.take()
            && let Err(e) = rt.shutdown().await
        {
            warn!(error = %e, "render thread shutdown error");
        }
        if let Some(mut output) = self.display_output_thread.take()
            && let Err(e) = output.shutdown().await
        {
            warn!(error = %e, "display output shutdown error");
        }

        #[cfg(feature = "servo")]
        match hypercolor_core::effect::shutdown_servo_runtime() {
            Ok(()) => info!("Servo runtime shutdown complete"),
            Err(e) => warn!(error = %e, "Servo runtime shutdown error"),
        }

        let disconnected_devices =
            discovery::shutdown_renderable_devices(&self.discovery_runtime()).await;
        info!(
            disconnected_devices,
            "Render devices cleared and disconnected"
        );

        // 4. Stop input sources.
        self.input_manager.detach_all_sources().retire();
        info!("Input sources stopped");
        drop(self.input_status_event_publisher.take());

        // 5. Persist the current runtime session before scene cleanup. The
        // content these saves replace is kept in state history however
        // recently it was written, so a session's last state always survives.
        persistence::capture_next_writes();
        let runtime_snapshot = if preserve_pending_transaction {
            Ok(None)
        } else {
            self.persist_runtime_session_snapshot().await.map(Some)
        };
        let scene_snapshot = if preserve_pending_transaction {
            Ok(None)
        } else {
            persist_scene_store_snapshot(&self.scene_manager).await
        };
        let flush_report = persistence::flush_all(SHUTDOWN_PERSISTENCE_FLUSH_TIMEOUT);
        for error in flush_report.errors() {
            warn!(%error, "Persistence retry did not converge during shutdown");
        }
        let persistence_complete = !preserve_pending_transaction
            && runtime_snapshot.is_ok()
            && scene_snapshot.is_ok()
            && flush_report.is_complete();
        if preserve_pending_transaction {
            warn!("Preserving unfinished setup transaction for startup recovery");
        } else if let (Ok(runtime), Ok(scenes)) = (&runtime_snapshot, &scene_snapshot)
            && flush_report.is_complete()
        {
            info!(
                ?runtime,
                ?scenes,
                clean = flush_report.clean(),
                committed = flush_report.written(),
                superseded = flush_report.superseded(),
                "Shutdown persistence complete"
            );
        } else {
            if let Err(error) = &runtime_snapshot {
                warn!(
                    path = %self.runtime_state_path.display(),
                    %error,
                    "Runtime session snapshot failed during shutdown"
                );
            }
            if let Err(error) = &scene_snapshot {
                warn!(%error, "Scene store snapshot failed during shutdown");
            }
            warn!(
                clean = flush_report.clean(),
                committed = flush_report.written(),
                superseded = flush_report.superseded(),
                failed = flush_report.errors().len(),
                "Shutdown completed with persistence failures"
            );
        }

        // 6. Scene manager — deactivate current scene.
        //
        // POST-TEARDOWN WRITER (Spec 76 §2.3), and the only one of this
        // file's five that is not pre-init. Step 2 above already
        // awaited the render thread's exit, so by here the one thread
        // that reads scene state on a cadence is gone and every durable
        // store has flushed — there is nothing left to race and nothing
        // left to observe the result, which is dropped with the manager
        // a few lines later.
        if !preserve_pending_transaction {
            let mut mutation = self.scene_manager.begin_mutation().await;
            mutation.deactivate_current(SceneChangeReason::UserDeactivate);
            self.scene_manager
                .commit_mutation(mutation)
                .await
                .context("failed to deactivate scene during shutdown")?;
            info!("Scene manager cleaned up");
        }

        // 7. Log final device count.
        let device_count = self.device_registry.len().await;
        info!(devices = device_count, "Device registry final state");

        // 8. Publish shutdown event.
        self.event_bus
            .publish(hypercolor_types::event::HypercolorEvent::DaemonShutdown {
                reason: "signal".to_string(),
            });

        if persistence_complete {
            info!("Graceful shutdown complete");
        } else {
            warn!("Graceful shutdown completed with persistence failures");
        }
        Ok(())
    }

    async fn persist_runtime_session_snapshot(&self) -> Result<AtomicWriteOutcome> {
        self.domains
            .runtime_session
            .persist_snapshot()
            .await
            .map_err(Into::into)
    }

    async fn restore_runtime_session(&mut self, config: &HypercolorConfig, seed_scene: bool) {
        let scene_mode = config.daemon.start_scene.trim();
        let mut snapshot_unreadable = false;
        let snapshot = self.startup_runtime_snapshot.take().or_else(|| {
            match runtime_state::load(&self.runtime_state_path) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    warn!(
                        path = %self.runtime_state_path.display(),
                        %error,
                        "Failed to load runtime session snapshot"
                    );
                    snapshot_unreadable = true;
                    None
                }
            }
        });

        if let Some(snapshot) = snapshot.as_ref()
            && snapshot.output_stopped
        {
            self.output_power.restore_output_stopped().await;
        } else if let Some(snapshot) = snapshot.as_ref()
            && snapshot.manual_paused
        {
            self.output_power.restore_manual_pause([0, 0, 0]).await;
        }

        let restore_last_selection = scene_mode.eq_ignore_ascii_case("last");
        let shown_zone = self.startup_shown_zone.take();
        if let Some(snapshot) = snapshot {
            let layout_id = snapshot.active_layout_id.clone();
            // The looks go in over the zones they were saved with, before the
            // layout can change those, so a layer scoped to an output follows
            // it. A configured startup scene changes selection, not the
            // authored Default scene stored with the runtime session.
            if let Err(error) = self
                .apply_runtime_session_snapshot(snapshot, restore_last_selection)
                .await
            {
                self.startup_replaces_old_session = false;
                warn!(%error, "Failed to restore runtime session snapshot");
            }
            if restore_last_selection
                && let Err(error) = self
                    .restore_session_layout(layout_id.as_deref(), shown_zone)
                    .await
            {
                warn!(%error, "Failed to restore the session's layout");
            }
        } else if restore_last_selection {
            debug!(
                path = %self.runtime_state_path.display(),
                "No runtime session snapshot found to restore"
            );
            // A fresh install's last session is the curated default. A
            // session file written since initialization still belongs to
            // someone, even when it fails to parse, so it is never replaced.
            if seed_scene && !snapshot_unreadable {
                crate::first_run::seed_scene(&self.domains.effects).await;
            }
        }

        if !restore_last_selection {
            self.activate_configured_start_scene(scene_mode).await;
        }
        // Last, so that a crash anywhere above leaves the next start the same
        // session to do it all from.
        if std::mem::take(&mut self.startup_replaces_old_session)
            && let Err(error) = self.persist_runtime_session_snapshot().await
        {
            warn!(%error, "Failed to replace the session from before the rig's zones");
        }
    }

    async fn activate_configured_start_scene(&self, selector: &str) {
        if selector.is_empty() {
            return;
        }

        let target = {
            let scenes = self.scene_manager.snapshot().await;
            let scene_id = if selector.eq_ignore_ascii_case("default") {
                Some(SceneId::DEFAULT)
            } else if let Ok(uuid) = selector.parse::<uuid::Uuid>() {
                Some(SceneId(uuid))
            } else {
                let matches = scenes
                    .list()
                    .into_iter()
                    .filter(|scene| scene.name.eq_ignore_ascii_case(selector))
                    .map(|scene| scene.id)
                    .collect::<Vec<_>>();
                match matches.as_slice() {
                    [scene_id] => Some(*scene_id),
                    [] => None,
                    _ => {
                        warn!(selector, candidates = ?matches, "Configured startup scene is ambiguous");
                        return;
                    }
                }
            };
            let Some(scene_id) = scene_id else {
                warn!(selector, "Configured startup scene was not found");
                return;
            };
            let Some(scene) = scenes.get(&scene_id) else {
                warn!(selector, scene_id = %scene_id, "Configured startup scene was not found");
                return;
            };
            (
                scene.id,
                scene.name.clone(),
                scene.layout_id.clone(),
                scene.activation_brightness,
                scenes.active_scene_id().copied(),
            )
        };

        let (scene_id, scene_name, mut layout_id, mut activation_brightness, previous_scene_id) =
            target;
        if previous_scene_id == Some(scene_id) {
            return;
        }

        {
            let mut mutation = self.scene_manager.begin_mutation().await;
            if let Err(error) = mutation.activate(scene_id, None, SceneChangeReason::DaemonStart) {
                warn!(selector, scene_id = %scene_id, %error, "Failed to activate configured startup scene");
                return;
            }
            // Both are about the whole rig, as in any other activation.
            if !mutation.speaks_for_the_rig(scene_id) {
                layout_id = None;
                activation_brightness = None;
            }
            mutation.realign_primary_layout(self.spatial_engine.snapshot().layout().as_ref());
            if let Err(error) = self.scene_manager.commit_mutation(mutation).await {
                warn!(selector, scene_id = %scene_id, %error, "Failed to commit configured startup scene");
                return;
            }
        }

        if let Some(layout_id) = layout_id {
            match self
                .domains
                .layout
                .restore_startup_layout(layout_id.as_str())
                .await
            {
                Ok(Some(_)) => {}
                Ok(None) => {
                    warn!(%layout_id, "Configured startup scene layout was not found");
                }
                Err(error) => {
                    warn!(%layout_id, %error, "Rejected configured startup scene layout");
                }
            }
        }

        if let Some(brightness) = activation_brightness
            && let Err(error) = self
                .output_power
                .set_global_brightness(&self.event_bus, brightness)
                .await
        {
            warn!(%error, "Failed to persist configured startup scene brightness");
        }

        info!(scene_id = %scene_id, scene_name, "Activated configured startup scene");
    }

    async fn apply_runtime_session_snapshot(
        &self,
        snapshot: RuntimeSessionSnapshot,
        restore_last_selection: bool,
    ) -> anyhow::Result<()> {
        let mut mutation = self.scene_manager.begin_mutation().await;
        let Some(mut default_scene) = mutation.scenes().get(&SceneId::DEFAULT).cloned() else {
            anyhow::bail!("default scene is missing during runtime restore");
        };
        let (zones, gone) = snapshot.default_zones(mutation.scenes().zone_records());
        for zone_id in gone {
            warn!(
                %zone_id,
                "The session has a Default scene look for a zone the rig no longer has"
            );
        }
        default_scene.zones = zones;
        if let Some(settings) = &snapshot.default_scene_settings {
            settings.apply(&mut default_scene);
        }
        mutation.restore_scene(default_scene)?;
        if restore_last_selection {
            let saved = snapshot.stack.iter().map(|entry| entry.scene_id);
            let saved = saved.collect::<HashSet<_>>();
            for scene_id in saved
                .iter()
                .filter(|id| mutation.scenes().get(id).is_none())
            {
                warn!(
                    %scene_id,
                    "A persisted active scene was not found in the scene store"
                );
            }
            mutation.restore_stack(snapshot.stack, SceneChangeReason::DaemonStart);
        }
        let scenes = mutation.scenes();
        let is_active = |scene: &&Scene| scenes.priority_stack().contains(&scene.id);
        info!(
            active_scene_id = ?scenes.active_scene_id(),
            active_scenes = scenes.list().into_iter().filter(is_active).count(),
            "Restored runtime scene snapshot"
        );
        self.scene_manager.commit_mutation(mutation).await?;
        Ok(())
    }

    /// Put back the layout the session had, and align the rig's zones with
    /// it.
    ///
    /// `shown_zone` is the zone an old scene had on screen. A locked scene
    /// kept the outputs it was saved with, and releases through 0.9.0 put a
    /// member assigned in Studio into the zone and not into the layout. The
    /// layout takes the outputs it lacks, or aligning the zone with it would
    /// turn them off.
    async fn restore_session_layout(
        &self,
        layout_id: Option<&str>,
        shown_zone: Option<Zone>,
    ) -> anyhow::Result<()> {
        let mut restored = false;
        if let Some(layout_id) = layout_id {
            match self.domains.layout.restore_startup_layout(layout_id).await {
                Ok(Some(layout)) => {
                    restored = true;
                    info!(layout_id, layout_name = %layout.name, "Restored active layout");
                }
                Ok(None) => {
                    debug!(
                        layout_id,
                        "Persisted active layout not found in store; using default"
                    );
                }
                Err(error) => {
                    warn!(layout_id, %error, "Rejected persisted active layout");
                }
            }
        }
        let mut active_layout = self.spatial_engine.snapshot().layout().as_ref().clone();
        let adopted = self
            .domains
            .layout
            .adopt_primary_zone_outputs(&mut active_layout, shown_zone.as_slice());
        if adopted > 0 {
            info!(
                adopted,
                layout_id = %active_layout.id,
                "Adopted outputs the persisted scene held into the active layout"
            );
            self.domains
                .layout
                .adopt_startup_layout(active_layout)
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        } else if !restored {
            let mut mutation = self.scene_manager.begin_mutation().await;
            mutation.realign_primary_layout(&active_layout);
            self.scene_manager.commit_mutation(mutation).await?;
        }
        Ok(())
    }

    fn spawn_portable_binding_worker(
        &mut self,
        service: crate::domain::portable_setup::PortableSetupService,
    ) {
        let mut events = self.event_bus.subscribe_all();
        self.portable_binding_task = Some(tokio::spawn(async move {
            loop {
                let reconcile = match events.recv().await {
                    Ok(event) => matches!(
                        event.event,
                        HypercolorEvent::DeviceDiscoveryCompleted { .. }
                    ),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if reconcile && let Err(error) = service.reconcile_active_bindings().await {
                    warn!(%error, "Saved lighting is waiting for device association reconciliation");
                }
            }
        }));
    }

    async fn spawn_effect_watcher(&mut self) {
        let effects = self.domains.effects.clone();
        let search_paths = effects.search_paths().await;

        let (watcher, mut rx) = match EffectWatcher::start(&search_paths) {
            Ok(pair) => pair,
            Err(error) => {
                warn!(%error, "Failed to start effect file watcher; hot-reload disabled");
                return;
            }
        };

        // Keep the watcher alive by moving it into the task.
        self.effect_watcher_task = Some(tokio::spawn(async move {
            let _watcher = watcher; // prevent drop until task ends

            info!("✨ Effect hot-reload watcher active");

            while let Some(event) = rx.recv().await {
                let (action, path) = match &event {
                    EffectWatchEvent::Created(p) => ("created", p.clone()),
                    EffectWatchEvent::Modified(p) => ("modified", p.clone()),
                    EffectWatchEvent::Removed(p) => ("removed", p.clone()),
                };
                info!(path = %path.display(), action, "Effect file change detected");

                if let Err(error) = effects.reload_registry_file(&path).await {
                    warn!(path = %path.display(), %error, "Effect hot reload rejected");
                }
            }

            debug!("Effect watcher channel closed; task exiting");
        }));
    }

    /// Reconcile the table of known screens and the default-face overlays
    /// whenever a display connects, and the table again when one leaves, so
    /// an empty screen that went away stops being listed.
    fn spawn_display_preference_sync_worker(&mut self) {
        let display = self.domains.display.clone();
        let mut event_rx = self.event_bus.subscribe_all();

        self.display_preference_sync_task = Some(tokio::spawn(async move {
            loop {
                let event = match event_rx.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Display reconciliation worker lagged");
                        display.sync_connected_surfaces().await;
                        display.sync_preference_overlays().await;
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                match event.event {
                    HypercolorEvent::DeviceConnected { .. } => {
                        display.sync_connected_surfaces().await;
                        display.sync_preference_overlays().await;
                    }
                    HypercolorEvent::DeviceDisconnected { .. } => {
                        display.sync_connected_surfaces().await;
                    }
                    _ => {}
                }
            }
        }));
    }

    /// Register or unregister driver output backends when `drivers.*`
    /// config changes, so enabling a driver gives output without a restart.
    ///
    /// A newly registered provider also gets a discovery scan scheduled so
    /// its devices show up now rather than on the next periodic sweep.
    fn spawn_driver_registration_reconciler(&mut self) {
        let runtime = self.discovery_runtime();
        let driver_registry = Arc::clone(&self.driver_registry);
        let driver_host = Arc::clone(&self.driver_host);
        let config_manager = Arc::clone(&self.config_manager);
        let mut event_rx = self.event_bus.subscribe_all();

        let mut applied_config = Arc::clone(&config_manager.get());
        self.driver_reconcile_task = Some(tokio::spawn(async move {
            loop {
                let key = match event_rx.recv().await {
                    Ok(event) => match event.event {
                        HypercolorEvent::ConfigChanged { key, .. } => key,
                        _ => continue,
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Driver registration reconciler lagged");
                        String::new()
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if !crate::network::config_key_touches_drivers(&key) {
                    continue;
                }

                let config = Arc::clone(&config_manager.get());
                let report = match crate::network::reconcile_driver_output_backends(
                    &runtime,
                    driver_registry.as_ref(),
                    driver_host.as_ref(),
                    &config,
                    Some(&applied_config),
                )
                .await
                {
                    Ok(report) => report,
                    Err(error) => {
                        warn!(%error, key, "Driver output backend reconciliation failed");
                        continue;
                    }
                };
                applied_config = Arc::clone(&config);
                if report.is_empty() {
                    continue;
                }
                info!(
                    registered = ?report.registered,
                    unregistered = ?report.unregistered,
                    disconnected = report.disconnected_devices.len(),
                    key,
                    "Reconciled driver output backends after config change"
                );

                let mut targets = Vec::new();
                for driver_id in &report.registered_driver_ids {
                    match discovery::rescan_targets_for_driver(
                        driver_id,
                        &config,
                        driver_registry.as_ref(),
                    ) {
                        Ok(resolved) => targets.extend(resolved),
                        Err(error) => debug!(
                            driver_id,
                            error, "no discovery target for a newly registered output backend"
                        ),
                    }
                }
                if !targets.is_empty() {
                    discovery::schedule_discovery_scan(
                        runtime.clone(),
                        Arc::clone(&driver_registry),
                        Arc::clone(&driver_host),
                        config,
                        targets,
                        discovery::default_timeout(),
                    );
                }
            }
        }));
    }

    fn spawn_output_static_hold_worker(&mut self) {
        let output = self.domains.output.clone();
        let mut event_rx = self.event_bus.subscribe_all();

        self.output_static_hold_task = Some(tokio::spawn(async move {
            loop {
                match event_rx.recv().await {
                    Ok(event) if matches!(event.event, HypercolorEvent::DeviceConnected { .. }) => {
                        output.reconcile_static_hold().await;
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Static output hold worker lagged");
                        output.reconcile_static_hold().await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn spawn_key_surface_worker(&mut self) {
        self.key_surface_task = Some(tokio::spawn(crate::key_surfaces::run(
            self.device_registry.clone(),
            self.interaction_routing.key_contacts().clone(),
        )));
    }

    fn spawn_effect_cover_keeper(&mut self) {
        self.effect_cover_keeper_task = Some(tokio::spawn(crate::effect_cover_keeper::run(
            self.domains.effects.clone(),
            self.scene_manager.clone(),
            Arc::clone(&self.preview_runtime),
            self.event_bus.subscribe_all(),
        )));
    }

    fn spawn_effect_error_fallback_worker(&mut self) {
        let effects = self.domains.effects.clone();
        let config_manager = Arc::clone(&self.config_manager);
        let event_bus = Arc::clone(&self.event_bus);
        let performance = Arc::clone(&self.performance);
        let mut event_rx = self.event_bus.subscribe_all();

        self.effect_error_fallback_task = Some(tokio::spawn(async move {
            info!("Effect-error fallback worker active");

            loop {
                let event = match event_rx.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Effect-error fallback worker lagged");
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        debug!("Effect-error fallback worker channel closed; task exiting");
                        break;
                    }
                };

                let HypercolorEvent::EffectError {
                    effect_id,
                    error,
                    fallback,
                } = event.event
                else {
                    continue;
                };
                if fallback.is_some() {
                    continue;
                }

                {
                    let mut tracker = performance.write().await;
                    tracker.record_effect_error();
                }

                let policy = config_manager.get().effect_engine.effect_error_fallback;
                if matches!(policy, EffectErrorFallbackPolicy::None) {
                    continue;
                }

                match crate::domain::effect::apply_error_fallback(&effects, &effect_id, policy)
                    .await
                {
                    Ok(Some(applied)) => {
                        {
                            let mut tracker = performance.write().await;
                            tracker.record_effect_fallback_applied();
                        }
                        if let Some(fallback_label) = policy.event_label() {
                            event_bus.publish(HypercolorEvent::EffectError {
                                effect_id: effect_id.clone(),
                                error: error.clone(),
                                fallback: Some(fallback_label.to_owned()),
                            });
                        }
                        info!(
                            effect_id,
                            effect = %applied.effect.name,
                            cleared_zones = applied.cleared_zone_count,
                            fallback_policy = ?policy,
                            "Applied effect-error fallback"
                        );
                    }
                    Ok(None) => {
                        debug!(
                            effect_id,
                            fallback_policy = ?policy,
                            "Effect-error fallback found no active assignments to clear"
                        );
                    }
                    Err(fallback_error) => {
                        warn!(
                            effect_id,
                            fallback_policy = ?policy,
                            reason = %fallback_error,
                            "Failed to apply effect-error fallback"
                        );
                    }
                }
            }
        }));
    }

    #[allow(
        clippy::too_many_lines,
        reason = "startup wires the full discovery worker context in one place for readability"
    )]
    fn spawn_discovery_worker(&mut self, config: Arc<HypercolorConfig>) {
        let worker = DiscoveryWorkerContext {
            discovery: self.driver_host.discovery_runtime(),
            config_manager: Arc::clone(&self.config_manager),
            driver_host: Arc::clone(&self.driver_host),
            driver_registry: Arc::clone(&self.driver_registry),
        };

        let initial_targets =
            match discovery::resolve_targets(None, &config, self.driver_registry.as_ref()) {
                Ok(targets) => targets,
                Err(error) => {
                    warn!(error = %error, "Initial discovery target resolution failed");
                    Vec::<DiscoveryTarget>::new()
                }
            };
        let scan_interval =
            std::time::Duration::from_secs(config.discovery.scan_interval_secs.max(1));
        let driver_registry = Arc::clone(&self.driver_registry);
        let start_usb_hotplug = self.capabilities.usb_hotplug;

        self.discovery_task = Some(tokio::spawn(async move {
            let hotplug_monitor = UsbHotplugMonitor::new(256)
                .with_unclaimed_store(worker.discovery.unclaimed_devices.clone());
            let mut hotplug_rx = hotplug_monitor.subscribe();
            let mut hotplug_task = match start_usb_hotplug(&hotplug_monitor) {
                Ok(task) => {
                    if task.is_some() {
                        info!("USB hotplug watcher started");
                    }
                    task
                }
                Err(error) => {
                    warn!(
                        error = %error,
                        "USB hotplug watcher failed to start; falling back to periodic scans"
                    );
                    None
                }
            };

            worker
                .run_scan_if_idle(
                    Arc::clone(&config),
                    initial_targets,
                    "Skipping initial discovery scan; scan already in progress",
                )
                .await;
            worker.run_startup_driver_recovery_scans().await;

            let mut ticker = tokio::time::interval(scan_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await; // consume immediate tick

            loop {
                let run_periodic_scan = if hotplug_task.is_some() {
                    tokio::select! {
                        _ = ticker.tick() => true,
                        event = hotplug_rx.recv() => {
                            let run_usb_scan = match event {
                                Ok(UsbHotplugEvent::Arrived { vendor_id, product_id, descriptor }) => {
                                    let driver_id = descriptor.driver_id();
                                    if crate::network::module_enabled_by_id(
                                        driver_registry.as_ref(),
                                        &worker.config_manager.get(),
                                        driver_id.as_ref(),
                                    ) {
                                        info!(
                                            vendor_id,
                                            product_id,
                                            device = descriptor.name,
                                            "USB hotplug arrival detected"
                                        );
                                        true
                                    } else {
                                        debug!(
                                            vendor_id,
                                            product_id,
                                            driver_id = %driver_id,
                                            device = descriptor.name,
                                            "Ignoring USB hotplug arrival for disabled HAL driver"
                                        );
                                        false
                                    }
                                }
                                Ok(UsbHotplugEvent::Removed { vendor_id, product_id }) => {
                                    info!(vendor_id, product_id, "USB hotplug removal detected");
                                    spawn_delayed_usb_hotplug_scan(worker.clone());
                                    true
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                    warn!(skipped, "USB hotplug receiver lagged");
                                    false
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                    warn!("USB hotplug event channel closed; disabling hotplug-triggered scans");
                                    if let Some(task) = hotplug_task.take() {
                                        task.abort();
                                    }
                                    false
                                }
                            };

                            if run_usb_scan {
                                worker.run_usb_hotplug_scan().await;
                            }
                            false
                        }
                    }
                } else {
                    ticker.tick().await;
                    true
                };

                if !run_periodic_scan {
                    continue;
                }

                worker.run_periodic_scan().await;
            }
        }));
    }
}

fn spawn_delayed_usb_hotplug_scan(worker: DiscoveryWorkerContext) {
    std::mem::drop(tokio::spawn(async move {
        tokio::time::sleep(USB_HOTPLUG_REMOVAL_RECOVERY_SCAN_DELAY).await;
        debug!(
            delay_ms = USB_HOTPLUG_REMOVAL_RECOVERY_SCAN_DELAY.as_millis(),
            "running delayed USB hotplug recovery scan"
        );
        worker.run_usb_hotplug_scan().await;
    }));
}
