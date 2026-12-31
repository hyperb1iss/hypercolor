//! The one output service — power and brightness (Spec 78 §4).
//!
//! Global output has exactly two knobs and this module owns both. Power
//! is a latch over the session's output override plus the render loop;
//! brightness is a persisted device setting mirrored into live power
//! state. Every surface that used to carry its own copy (`/output/power`,
//! `/settings/brightness`, effect pause/resume, the MCP brightness and
//! power tools) reaches the same two functions here.
//!
//! Range validation lives in this service rather than in the type layer:
//! `OutputPatchRequest.brightness` is an `f32` on the wire, and a
//! `0.0..=1.0` bound is a domain rule that renders as a validation
//! error, not a parse failure.

use std::sync::Arc;
use std::time::Instant;

use hypercolor_core::bus::{CanvasFrame, HypercolorBus};
use hypercolor_core::device::BackendManager;
use hypercolor_core::engine::{RenderLoop, RenderLoopState};
use hypercolor_types::api::output::{OutputPatchRequest, OutputPowerMode, OutputResource};
use hypercolor_types::canvas::{Canvas, Rgba};
use hypercolor_types::event::{FrameData, ZoneColors};
use hypercolor_types::session::OffOutputBehavior;
use tokio::sync::{Mutex, RwLock};

use crate::domain::DomainError;
use crate::domain::context::{DeviceContext, RuntimeSessionService};
use crate::domain::scene::ScenePlanReader;
use crate::domain::spatial::SpatialService;
pub(crate) use crate::output_power::brightness_percent;
use crate::output_power::{OutputOverride, OutputPower, OutputPowerState};
use crate::performance::PerformanceTracker;
use crate::preview_runtime::PreviewRuntime;

/// Render loop liveness and pacing tier, read under one guard.
#[derive(Debug, Clone, Copy)]
pub struct RenderLoopStatus {
    /// Whether the loop is ticking.
    pub running: bool,
    /// Pacing state and tier at the moment of the read.
    pub stats: hypercolor_core::engine::RenderLoopStats,
    /// Render time at the moment of the read: the clock frame timestamps
    /// use, which stops while the loop is paused or parked.
    pub elapsed: std::time::Duration,
}

/// Owning authority for global output power, brightness, and quiescence.
#[derive(Clone)]
pub struct OutputContext {
    output_power: OutputPower,
    event_bus: Arc<HypercolorBus>,
    runtime_session: RuntimeSessionService,
    performance: Arc<RwLock<PerformanceTracker>>,
    render_loop: Arc<RwLock<RenderLoop>>,
    spatial: SpatialService,
    scene_plan: ScenePlanReader,
    backend_manager: Arc<Mutex<BackendManager>>,
    preview_runtime: Arc<PreviewRuntime>,
    devices: DeviceContext,
    start_time: Instant,
    render_supervision: crate::render_thread::RenderSupervision,
}

impl OutputContext {
    pub(super) fn resolved_zones(&self) -> Arc<[hypercolor_types::scene::Zone]> {
        Arc::clone(&self.scene_plan.load().zones)
    }

    /// Drop the manager lock before waiting for any device frames.
    pub(crate) async fn subscribe_led_output(
        &self,
        device: &hypercolor_types::device::DeviceInfo,
    ) -> Result<hypercolor_core::device::manager::LedOutputReader, DomainError> {
        self.backend_manager
            .lock()
            .await
            .subscribe_led_output(device.output_backend_id(), device.id)
            .ok_or_else(|| DomainError::service_unavailable("No LED output queue for this device"))
    }

    pub(crate) async fn set_selected_brightness(
        &self,
        scenes: &super::scene::SceneService,
        expected: &super::scene_activation::ObservedScene,
        brightness: f32,
    ) -> Result<super::scene_activation::SelectedBrightnessOutcome, DomainError> {
        use super::scene_activation::{BrightnessDurability, SelectedBrightnessOutcome};
        if !(0.0..=1.0).contains(&brightness) {
            return Err(DomainError::validation_field(
                "brightness",
                "brightness must be between 0.0 and 1.0",
            ));
        }
        let transition = self.output_power.transition().await;
        let _definition = scenes.guard_definition(expected).await?;
        let (previous, persistence) = transition
            .set_brightness_observed(&self.event_bus, brightness, || {})
            .await
            .map_err(DomainError::Internal)?;
        let durability = match persistence {
            crate::device_settings::BrightnessPersistence::Durable => BrightnessDurability::Written,
            crate::device_settings::BrightnessPersistence::Retrying(error) => {
                BrightnessDurability::Retrying(error.to_string())
            }
        };
        Ok(SelectedBrightnessOutcome {
            value: brightness,
            previous,
            durability,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the composition root supplies the complete output ownership boundary"
    )]
    pub(crate) fn new(
        output_power: OutputPower,
        event_bus: Arc<HypercolorBus>,
        runtime_session: RuntimeSessionService,
        performance: Arc<RwLock<PerformanceTracker>>,
        render_loop: Arc<RwLock<RenderLoop>>,
        spatial: SpatialService,
        scene_plan: ScenePlanReader,
        backend_manager: Arc<Mutex<BackendManager>>,
        preview_runtime: Arc<PreviewRuntime>,
        devices: DeviceContext,
        start_time: Instant,
        render_supervision: crate::render_thread::RenderSupervision,
    ) -> Self {
        Self {
            output_power,
            event_bus,
            runtime_session,
            performance,
            render_loop,
            spatial,
            scene_plan,
            backend_manager,
            preview_runtime,
            devices,
            start_time,
            render_supervision,
        }
    }

    /// Health and recovery state of the supervised render thread.
    #[must_use]
    pub const fn render_supervision(&self) -> &crate::render_thread::RenderSupervision {
        &self.render_supervision
    }

    /// The current output power state.
    #[must_use]
    pub(crate) fn output_power_snapshot(&self) -> crate::output_power::OutputPowerState {
        self.output_power.snapshot()
    }

    /// How long the daemon's subsystems have been up.
    #[must_use]
    pub fn uptime(&self) -> std::time::Duration {
        self.start_time.elapsed()
    }

    /// Capture the rolling render-performance window.
    pub(crate) async fn performance_snapshot(&self) -> crate::performance::PerformanceSnapshot {
        self.performance.read().await.snapshot()
    }

    /// Read render loop liveness and pacing under one guard.
    pub async fn render_loop_status(&self) -> RenderLoopStatus {
        let guard = self.render_loop.read().await;
        RenderLoopStatus {
            running: guard.is_running(),
            stats: guard.stats(),
            elapsed: guard.elapsed(),
        }
    }

    /// Whether output is awake and the render loop is running.
    pub async fn is_running(&self) -> bool {
        !self.output_power.snapshot().sleeping()
            && self.render_loop.read().await.state() != RenderLoopState::Paused
    }

    /// Bring output back to running before a freshly applied effect starts.
    pub async fn wake_for_effect_start(&self) -> bool {
        if self.is_running().await {
            return true;
        }
        set_power(self, OutputPowerMode::Running).await;
        self.is_running().await
    }

    /// Quiesce render and network output after the final effect stops.
    pub async fn quiesce_after_effect_stop(&self) -> usize {
        let output_power = self.output_power.transition().await;
        self.render_loop.write().await.pause();
        output_power.set_output_stopped(&self.event_bus);
        let released = self.devices.release_renderable_network_devices().await;
        self.publish_static_snapshot([0, 0, 0]).await;
        self.performance.write().await.clear_frame_timings();
        released
    }

    /// Re-publish a held static frame after output topology changes.
    pub async fn reconcile_static_hold(&self) -> bool {
        let output_power_guard = self.output_power.transition().await;
        let output_power = output_power_guard.snapshot();
        if !output_power.sleeping()
            || output_power.effective_off_output_behavior() != OffOutputBehavior::Static
        {
            return false;
        }

        self.publish_static_snapshot(output_power.effective_off_output_color())
            .await;
        true
    }

    pub async fn publish_static_snapshot(&self, color: [u8; 3]) {
        let (layout, canvas, mut zones) = {
            let spatial = self.spatial.snapshot();
            let layout = spatial.layout();
            let Ok(mut canvas) = Canvas::try_new(layout.canvas_width, layout.canvas_height)
                .inspect_err(|error| {
                    tracing::warn!(%error, "Static output canvas allocation failed; preserving the last published output");
                })
            else {
                return;
            };
            canvas.fill(Rgba::new(color[0], color[1], color[2], 255));
            let Ok(zones) = spatial.try_sample(&canvas).inspect_err(|error| {
                tracing::warn!(%error, "Static output sampling failed; preserving the last published output");
            }) else {
                return;
            };
            (layout, canvas, zones)
        };
        let frame_number = self
            .event_bus
            .frame_lane()
            .borrow()
            .frame_number
            .saturating_add(1);
        let elapsed_ms = u32::try_from(self.start_time.elapsed().as_millis()).unwrap_or(u32::MAX);

        let write_stats = {
            let mut backend_manager = self.backend_manager.lock().await;
            let unassigned_outputs = backend_manager.unassigned_output_zones(layout.as_ref());
            if unassigned_outputs.is_empty() {
                backend_manager.write_frame(&zones, layout.as_ref())
            } else {
                zones.extend(unassigned_outputs.iter().map(|output| ZoneColors {
                    zone_id: output.id.clone(),
                    colors: vec![
                        color;
                        usize::try_from(output.topology.led_count()).unwrap_or_default()
                    ],
                }));
                let mut static_layout = layout.as_ref().clone();
                static_layout.zones.extend(unassigned_outputs);
                backend_manager.write_frame(&zones, &static_layout)
            }
        };
        if !write_stats.errors.is_empty() {
            tracing::warn!(
                error_count = write_stats.errors.len(),
                "One-shot static frame encountered output errors while quiescing effect output"
            );
        }

        let canvas_frame = CanvasFrame::from_canvas(&canvas, frame_number, elapsed_ms);
        let zone_frame = hypercolor_core::bus::DisplayZoneFrame::while_output_is_off(
            canvas_frame.clone(),
            color,
        );
        let (_, display_zone_targets) = self.event_bus.display_zone_targets_snapshot();
        for zone_id in display_zone_targets.keys().copied() {
            self.event_bus
                .zone_canvas_sender(zone_id)
                .send_replace(zone_frame.clone());
        }
        self.event_bus
            .frame_lane()
            .send_replace(FrameData::new(zones, frame_number, elapsed_ms));
        self.event_bus
            .scene_canvas_lane()
            .send_replace(canvas_frame.clone());
        // The render loop pauses behind this frame, so zone previews take
        // it here or they hold their last live frames.
        let plan = self.scene_plan.load();
        self.preview_runtime.publish_static_zone_previews(
            plan.active_scene_id,
            &plan.zones,
            &canvas_frame,
        );
        self.event_bus.canvas_lane().send_replace(canvas_frame);
        self.preview_runtime
            .note_canvas_frame(frame_number, elapsed_ms);
    }
}

/// Which outputs a released pause has to reconnect on resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputReconnectScope {
    All,
    Network,
}

pub struct OutputPatchOutcome {
    pub output: OutputResource,
    pub previous_brightness: Option<f32>,
}

/// Read the live output resource.
pub fn get_output(ctx: &OutputContext) -> OutputResource {
    let power = ctx.output_power.snapshot();
    OutputResource {
        power: observed_power(power),
        brightness: power.global_brightness,
    }
}

/// Apply a partial output patch and return the resulting resource.
///
/// A patch naming neither field is rejected: `PATCH /output` with an
/// empty document is far more likely to be a client that dropped its
/// payload than a caller asking for a deliberate no-op, and a silent
/// 200 there is the same defect class as a silently discarded query
/// filter. Callers wanting a read use `GET /output`.
pub async fn patch_output(
    ctx: &OutputContext,
    request: OutputPatchRequest,
) -> Result<OutputPatchOutcome, DomainError> {
    let OutputPatchRequest { power, brightness } = request;
    if power.is_none() && brightness.is_none() {
        return Err(DomainError::validation(
            "output patch must set power, brightness, or both",
        ));
    }

    let previous_brightness = if let Some(brightness) = brightness {
        Some(set_brightness(ctx, brightness).await?)
    } else {
        None
    };
    if let Some(power) = power {
        set_power(ctx, power).await;
    }

    Ok(OutputPatchOutcome {
        output: get_output(ctx),
        previous_brightness,
    })
}

/// Set global brightness, persisting it and mirroring it into live
/// power state.
pub async fn set_brightness(ctx: &OutputContext, brightness: f32) -> Result<f32, DomainError> {
    if !(0.0..=1.0).contains(&brightness) {
        return Err(DomainError::validation_field(
            "brightness",
            "brightness must be between 0.0 and 1.0",
        ));
    }

    ctx.output_power
        .set_global_brightness(&ctx.event_bus, brightness)
        .await
        .map_err(|error| {
            DomainError::Internal(anyhow::anyhow!(
                "Failed to persist global brightness: {error}"
            ))
        })
}

/// Drive global output power to the requested mode.
pub async fn set_power(ctx: &OutputContext, requested: OutputPowerMode) {
    let output_power = ctx.output_power.transition().await;
    let previous = output_power.snapshot();
    match requested {
        OutputPowerMode::Paused => {
            let static_color = [0, 0, 0];
            output_power.set_manual_pause(&ctx.event_bus, true, static_color);
            schedule_released_output_reconnect(ctx, previous);
            ctx.publish_static_snapshot(static_color).await;
            ctx.performance.write().await.clear_frame_timings();
            ctx.render_loop.write().await.pause();
        }
        OutputPowerMode::Running => {
            // A power subscriber can wake the render thread immediately.
            // It must see the resumed loop before it admits the next tick.
            let mut render_loop = ctx.render_loop.write().await;
            output_power.clear_output_override(&ctx.event_bus);
            render_loop.resume();
            drop(render_loop);
            schedule_released_output_reconnect(ctx, previous);
        }
    }

    ctx.runtime_session.save().await;
}

/// Project internal power state onto the two observable modes.
///
/// A destructive stop and a session sleep both leave outputs dark, so
/// both read as `paused` — the resource reports whether output is
/// running, and the stop's extra consequences (released ownership,
/// cleared effect state) are observable on the effect surface. The read
/// has to round-trip: a caller that reads `running` and then patches
/// `running` must not be silently clearing a stop.
///
/// [`OutputPowerState::reported_paused`] is the same projection used by
/// the WS hello and MCP status surfaces. A stop publishes no `Paused`
/// event, so clients reconcile the power snapshot after an
/// `EffectStopped` lifecycle event.
///
/// [`OutputPowerState::reported_paused`]: crate::output_power::OutputPowerState::reported_paused
fn observed_power(power: OutputPowerState) -> OutputPowerMode {
    if power.sleeping() {
        OutputPowerMode::Paused
    } else {
        OutputPowerMode::Running
    }
}

fn schedule_released_output_reconnect(ctx: &OutputContext, previous: OutputPowerState) {
    match released_output_reconnect_scope(previous) {
        Some(OutputReconnectScope::All) => {
            ctx.devices.schedule_output_reconnect(false);
        }
        Some(OutputReconnectScope::Network) => {
            ctx.devices.schedule_output_reconnect(true);
        }
        None => {}
    }
}

fn released_output_reconnect_scope(previous: OutputPowerState) -> Option<OutputReconnectScope> {
    if previous.session_release_active() {
        Some(OutputReconnectScope::All)
    } else if previous.output_override == OutputOverride::Stopped {
        Some(OutputReconnectScope::Network)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use hypercolor_types::session::OffOutputBehavior;

    use super::{
        OutputReconnectScope, brightness_percent, observed_power, released_output_reconnect_scope,
    };
    use crate::output_power::{OutputOverride, OutputPowerState};
    use hypercolor_types::api::output::OutputPowerMode;

    #[test]
    fn reconnect_scope_tracks_the_outputs_each_release_path_owns() {
        let session_release = OutputPowerState {
            session_sleeping: true,
            off_output_behavior: OffOutputBehavior::Release,
            ..OutputPowerState::default()
        };
        assert_eq!(
            released_output_reconnect_scope(session_release),
            Some(OutputReconnectScope::All)
        );

        let stopped = OutputPowerState {
            output_override: OutputOverride::Stopped,
            ..OutputPowerState::default()
        };
        assert_eq!(
            released_output_reconnect_scope(stopped),
            Some(OutputReconnectScope::Network)
        );

        let paused = OutputPowerState {
            output_override: OutputOverride::Paused,
            ..session_release
        };
        assert_eq!(released_output_reconnect_scope(paused), None);
    }

    #[test]
    fn every_dark_state_observes_as_paused() {
        assert_eq!(
            observed_power(OutputPowerState::default()),
            OutputPowerMode::Running
        );
        for dark in [
            OutputPowerState {
                output_override: OutputOverride::Paused,
                ..OutputPowerState::default()
            },
            OutputPowerState {
                output_override: OutputOverride::Stopped,
                ..OutputPowerState::default()
            },
            OutputPowerState {
                session_sleeping: true,
                ..OutputPowerState::default()
            },
        ] {
            assert_eq!(observed_power(dark), OutputPowerMode::Paused);
        }
    }

    #[test]
    fn brightness_percent_saturates_at_both_ends() {
        assert_eq!(brightness_percent(-1.0), 0);
        assert_eq!(brightness_percent(0.0), 0);
        assert_eq!(brightness_percent(0.375), 38);
        assert_eq!(brightness_percent(1.0), 100);
        assert_eq!(brightness_percent(2.0), 100);
    }
}
