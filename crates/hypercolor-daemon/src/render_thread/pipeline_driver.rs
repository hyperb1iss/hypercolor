use std::time::Instant;

use tokio::sync::watch;
use tracing::{debug, info};

use crate::deadline::{FrameDeadline, wait_until_deadline};
use crate::output_power::OutputPowerState;
use hypercolor_core::engine::RenderLoopState;

use super::frame_executor::{
    execute_frame, hold_screens_off_while_paused, retire_screens_after_unseen_pause,
    service_scene_transactions,
};
use super::frame_policy::{NextWake, SkipDecision};
use super::output_gate::{RenderWakeReason, wait_for_output_demand};
use super::pipeline_runtime::PipelineRuntime;
use super::scene_snapshot::{RenderLoopSnapshot, retain_paused_zones};
use super::supervision::RenderSupervision;
use super::{RenderThreadState, u64_to_u32};

pub(crate) async fn run_pipeline(
    state: RenderThreadState,
    mut runtime: PipelineRuntime,
    supervision: RenderSupervision,
) {
    info!(
        mode = ?state.render_acceleration_mode,
        "render pipeline started"
    );
    clear_stale_park(&state).await;
    let mut skip_decision = SkipDecision::None;
    let mut deadline = FrameDeadline::new(Instant::now());
    let mut rebase_clock_on_resume = false;
    let mut observed_pause_generation = 0;
    let mut power = state.power_state.clone();
    let mut delayed = false;

    loop {
        if wait_for_scene_control(&state, &runtime, &supervision).await {
            deadline = FrameDeadline::new(Instant::now());
            runtime.frame_loop.clock.rebase(deadline.at);
            skip_decision = SkipDecision::None;
        }
        if delayed {
            deadline = wait_for_power_or_deadline(&mut power, deadline).await;
        } else {
            wait_until_deadline(deadline.at).await;
        }
        // A resume during this tick must interrupt any delay it schedules.
        power.mark_unchanged();
        #[cfg(feature = "persistence-test-hooks")]
        raise_injected_fault(&supervision, &mut runtime);

        let mut resumed = false;
        let (tick, timing) = {
            let mut render_loop = state.render_loop.write().await;
            let tick = RenderTickSnapshot {
                should_render: render_loop.tick(),
                state: render_loop.state(),
                pause_generation: render_loop.pause_generation(),
            };
            if observe_render_tick(
                &mut rebase_clock_on_resume,
                &mut observed_pause_generation,
                tick,
            ) {
                // A pause can begin and end between two ticks. An old deadline
                // would charge the completed pause against the previous run.
                deadline = FrameDeadline::new(Instant::now());
                runtime.frame_loop.clock.rebase(deadline.at);
                runtime.frame_loop.publication_cadence.resume_previews();
                resumed = true;
            }
            (
                tick,
                RenderLoopSnapshot::capture(&render_loop, deadline, Instant::now()),
            )
        };
        if resumed {
            // Reusing the last canvas would show the one from before the pause.
            skip_decision = SkipDecision::None;
            retire_screens_after_unseen_pause(&state, &runtime.frame_loop, &mut runtime.render);
        }

        if !tick.should_render {
            if let Some(execution) =
                handle_inactive_render_loop(&state, &mut runtime, tick.state).await
            {
                let now = Instant::now();
                supervision.heartbeat(now);
                delayed = true;
                deadline = execution.resolve_deadline(deadline, now);
                continue;
            }

            debug!("render loop not running, exiting pipeline");
            break;
        }

        let frame = execute_frame(&state, &mut runtime, timing, skip_decision).await;
        delayed = matches!(frame.next_wake, NextWake::Delay(_));
        if frame.parks() {
            let reason =
                wait_for_output_demand(&state, &mut runtime.frame_loop, &supervision).await;
            resume_from_park(&state, &mut runtime, reason).await;
            skip_decision = SkipDecision::None;
            deadline = FrameDeadline::new(Instant::now());
            continue;
        }
        let now = Instant::now();
        supervision.frame_completed(now);
        skip_decision = frame.next_skip_decision;
        deadline = frame.resolve_deadline(deadline, now);
    }

    info!("render pipeline exited");
}

/// Keep the idle and sleep checks, but let a power change wake them early.
/// Only regular frames need a precision timer.
async fn wait_for_power_or_deadline(
    power: &mut watch::Receiver<OutputPowerState>,
    deadline: FrameDeadline,
) -> FrameDeadline {
    // Layout transactions request an immediate tick. A timer would round
    // that up to the next scheduler tick.
    if deadline.at <= Instant::now() {
        return deadline;
    }
    tokio::select! {
        Ok(()) = power.changed() => FrameDeadline::new(Instant::now()),
        () = tokio::time::sleep_until(deadline.at.into()) => deadline,
    }
}

/// Retained transactions cannot draw until their owner publishes a decision.
/// Sleep on that decision instead of spinning on zero-duration frame ticks.
pub(super) async fn wait_for_scene_control(
    state: &RenderThreadState,
    runtime: &PipelineRuntime,
    supervision: &RenderSupervision,
) -> bool {
    let mut waited = false;
    loop {
        let changed = state.scene_transactions.queued();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if state.scene_transactions.has_pending() {
            return waited;
        }
        let pending = runtime.render.pending_layout_activation.as_ref();
        if pending.is_some_and(|prepared| {
            prepared.activation.decision()
                != crate::scene_transactions::LayoutActivationDecision::Pending
        }) || (pending.is_none() && !state.scene_transactions.portable_restore_held())
        {
            return waited;
        }
        supervision.heartbeat(Instant::now());
        tokio::select! {
            () = &mut changed => {},
            // Preserve the existing parked-loop watchdog heartbeat without
            // counting control-plane waits as rendered frames.
            () = tokio::time::sleep(super::output_gate::PARKED_SAFETY_TICK) => {},
        }
        waited = true;
    }
}

/// Leave a park that a previous pipeline entered and never left.
///
/// The park flag and its hold live on the shared render loop, but the
/// output gate that would end them belongs to the pipeline. A pipeline that
/// replaces one that failed while parked starts with a fresh gate, so it
/// would otherwise render with effect time still held.
async fn clear_stale_park(state: &RenderThreadState) {
    state.render_loop.write().await.unpark();
    // The telemetry can outlive the loop's flag: a pipeline that failed
    // between unparking and its next recorded frame leaves it set.
    state.performance.write().await.note_output_unparked();
}

/// Pick the loop back up after a park without a jump in effect time.
///
/// Effects advance by the frame clock's delta, so the clock restarts one
/// target interval back: the first frame after the wake steps effect time
/// forward by exactly one frame instead of by the whole parked span, and no
/// catch-up frames follow. Capture freshness skips the wake frame itself,
/// whose asynchronous producers still show output requested before the
/// park.
async fn resume_from_park(
    state: &RenderThreadState,
    runtime: &mut PipelineRuntime,
    reason: RenderWakeReason,
) {
    let now = Instant::now();
    let (interval, resume_frame) = {
        let mut render_loop = state.render_loop.write().await;
        render_loop.unpark();
        (render_loop.target_interval(), render_loop.frame_number())
    };
    if reason == RenderWakeReason::RenderLoopState {
        // A paused or stopped loop is idle for its own reason, not for
        // lack of consumers; the gate parks it again if it resumes with
        // nothing to render for.
        runtime.frame_loop.output_gate.leave_park();
        state.performance.write().await.note_output_unparked();
    }
    runtime
        .frame_loop
        .clock
        .rebase(now.checked_sub(interval).unwrap_or(now));
    state
        .preview_runtime
        .note_render_resume(u64_to_u32(resume_frame));
    state
        .performance
        .write()
        .await
        .note_output_woken(reason.as_str());
    debug!(reason = reason.as_str(), "Render loop woke from a park");
}

/// Raise a fault a test queued, on the render thread, exactly where a real
/// one would surface: between frames, with the pipeline's state live.
#[cfg(feature = "persistence-test-hooks")]
fn raise_injected_fault(supervision: &RenderSupervision, runtime: &mut PipelineRuntime) {
    use super::supervision::InjectedRenderFault;

    match supervision.take_injected_fault() {
        None => {}
        Some(InjectedRenderFault::Panic(message)) => panic!("{message}"),
        Some(InjectedRenderFault::Stall(duration)) => std::thread::sleep(duration),
        Some(InjectedRenderFault::GpuValidationError) => {
            let raised = runtime
                .render
                .sparkleflinger
                .raise_uncaptured_validation_error();
            if !raised {
                tracing::warn!(
                    "injected GPU validation error skipped: the compositor runs on the CPU"
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderTickSnapshot {
    should_render: bool,
    state: RenderLoopState,
    pause_generation: u64,
}

fn observe_render_tick(
    pending_rebase: &mut bool,
    observed_pause_generation: &mut u64,
    tick: RenderTickSnapshot,
) -> bool {
    let pause_generation_changed = tick.pause_generation != *observed_pause_generation;
    *observed_pause_generation = tick.pause_generation;
    *pending_rebase |= pause_generation_changed;

    if !tick.should_render {
        *pending_rebase |= tick.state == RenderLoopState::Paused;
        return false;
    }

    std::mem::take(pending_rebase)
}

async fn handle_inactive_render_loop(
    state: &RenderThreadState,
    runtime: &mut PipelineRuntime,
    loop_state: RenderLoopState,
) -> Option<super::frame_policy::FrameExecution> {
    // A paused loop still accepts layout edits, and whoever submitted one is
    // blocked on it holding the layout update lock. Skipping the queue here
    // wedges that caller, and then every path that reconciles connectivity
    // behind the same lock. Idle ticks stay untouched when nothing is queued.
    if state.scene_transactions.has_pending() || runtime.render.pending_layout_activation.is_some()
    {
        service_scene_transactions(
            state,
            &mut runtime.scene,
            &mut runtime.frame_loop,
            &mut runtime.render,
        )
        .await;
        runtime.render.sparkleflinger.end_gpu_frame();
    }

    if state.scene_transactions.portable_restore_held() {
        return runtime.frame_policy.inactive_loop_execution(loop_state);
    }
    runtime.frame_loop.clear_input_demands();
    clear_inactive_render_zones(state, runtime);
    hold_screens_off_while_paused(state, &mut runtime.frame_loop, &mut runtime.render);
    runtime.frame_policy.inactive_loop_execution(loop_state)
}

fn clear_inactive_render_zones(state: &RenderThreadState, runtime: &mut PipelineRuntime) {
    // Prepared zone resources remain tied to the live effect-pool generation
    // until activation commits or aborts on a later tick.
    if runtime.render.pending_layout_activation.is_some() {
        return;
    }

    runtime.render.render_zone_runtime.release_live_streams();
    if !retain_paused_zones(*state.power_state.borrow(), &state.scene_plan.load().zones) {
        runtime.render.clear_inactive_zones();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use hypercolor_core::engine::RenderLoopState;

    use super::{
        FrameDeadline, OutputPowerState, RenderTickSnapshot, observe_render_tick,
        wait_for_power_or_deadline,
    };
    use crate::output_power::OutputOverride;

    #[tokio::test]
    async fn resume_during_or_before_a_sleep_wait_interrupts_the_delay() {
        let paused = OutputPowerState {
            output_override: OutputOverride::Paused,
            ..OutputPowerState::default()
        };
        let (sender, mut power) = tokio::sync::watch::channel(paused);
        let deadline = FrameDeadline::new(Instant::now() + Duration::from_secs(60));
        sender.send_replace(OutputPowerState::default());
        let early = wait_for_power_or_deadline(&mut power, deadline);
        assert!(futures_util::poll!(std::pin::pin!(early)).is_ready());

        sender.send_replace(paused);
        power.mark_unchanged();
        let mut waiting = std::pin::pin!(wait_for_power_or_deadline(&mut power, deadline));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        sender.send_replace(OutputPowerState::default());
        let std::task::Poll::Ready(woke) = futures_util::poll!(&mut waiting) else {
            panic!("resume should wake the waiting pipeline");
        };
        assert!(woke.at < deadline.at);
    }

    #[tokio::test]
    async fn a_due_layout_tick_never_waits_on_the_timer() {
        let (_sender, mut power) = tokio::sync::watch::channel(OutputPowerState::default());
        let deadline = FrameDeadline::new(Instant::now());
        let due = wait_for_power_or_deadline(&mut power, deadline);
        assert!(futures_util::poll!(std::pin::pin!(due)).is_ready());
    }

    #[tokio::test(start_paused = true)]
    async fn closing_power_updates_preserves_the_scheduled_check() {
        let (_, mut power) = tokio::sync::watch::channel(OutputPowerState::default());
        let deadline = FrameDeadline::new(Instant::now() + Duration::from_secs(60));
        let mut waiting = std::pin::pin!(wait_for_power_or_deadline(&mut power, deadline));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        assert_eq!(waiting.await.at, deadline.at);
    }

    #[test]
    fn paused_tick_keeps_rebase_pending_when_resume_follows_snapshot() {
        let mut pending_rebase = false;
        let mut observed_pause_generation = 0;

        assert!(!observe_render_tick(
            &mut pending_rebase,
            &mut observed_pause_generation,
            RenderTickSnapshot {
                should_render: false,
                state: RenderLoopState::Paused,
                pause_generation: 1,
            },
        ));
        assert!(pending_rebase);
        assert!(observe_render_tick(
            &mut pending_rebase,
            &mut observed_pause_generation,
            RenderTickSnapshot {
                should_render: true,
                state: RenderLoopState::Running,
                pause_generation: 1,
            },
        ));
        assert!(!pending_rebase);
    }

    #[test]
    fn pause_and_resume_between_ticks_still_rebases_clock() {
        let mut pending_rebase = false;
        let mut observed_pause_generation = 0;

        assert!(observe_render_tick(
            &mut pending_rebase,
            &mut observed_pause_generation,
            RenderTickSnapshot {
                should_render: true,
                state: RenderLoopState::Running,
                pause_generation: 1,
            },
        ));
        assert!(!pending_rebase);
    }
}
