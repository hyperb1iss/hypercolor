//! Shared debounced control-patch session.
//!
//! Every live control surface (effect controls, display face controls,
//! Studio layer controls) follows the same shape: an input edit ticks an
//! optimistic local `ControlValue` map immediately, the admitted value is
//! queued into a pending batch keyed by control id (last write per key
//! wins, so a slider drag sends only its final position), and a debounced
//! flush PATCHes the coalesced batch to the daemon. Versioned routes echo
//! an `If-Match` token and rebase on a `412 Stale` reply.
//!
//! [`use_control_patch_session`] owns those mechanics once — debounce,
//! pending-batch coalescing, optimistic application, and version
//! reconciliation — while each surface supplies its patch request,
//! authoritative recovery, error toast, and (optionally) a flush guard.
//! Cadences are product contracts: do not slow them down for convenience.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use hypercolor_types::effect::ControlDefinition;
use leptos::prelude::*;
use leptos_use_fn_debounce_throttle::use_debounce_fn;

use crate::api::{ApiError, ApiResult, MutationOutcome};
use crate::async_helpers::spawn_mutation;
use crate::optimistic_controls::{ControlMutationBatch, ControlValueMap, OptimisticControlSession};
use crate::zones::shown::EditTerms;

/// Future returned by a surface's patch function. Not `Send` — it runs on
/// the single-threaded WASM executor via `spawn_local`.
pub type ControlPatchFuture =
    Pin<Box<dyn Future<Output = ApiResult<MutationOutcome<Option<u64>>>>>>;

/// One targeted control-surface PATCH. A versioned route returns
/// `Applied(Some(new_version))` so the session can chain the next
/// `If-Match` without a refetch; an unversioned route returns
/// `Applied(None)`. `Stale { current }` triggers one rebase-and-retry.
pub type ControlPatchFn =
    Arc<dyn Fn(String, ControlValueMap, Option<u64>) -> ControlPatchFuture + Send + Sync>;

/// Configuration for [`use_control_patch_session`].
pub struct ControlPatchConfig {
    /// Immutable authority key attached to every admitted batch. A target
    /// change invalidates older queued work before it can reach `patch`.
    pub target: Signal<Option<String>>,
    /// Control schema used to normalize raw JSON edits into typed
    /// [`ControlValue`](hypercolor_types::control::ControlValue)s for the
    /// optimistic local map.
    pub defs: Signal<Vec<ControlDefinition>>,
    /// Optimistic local control values; ticked synchronously on every
    /// edit so the UI never waits on the PATCH round-trip.
    pub set_values: WriteSignal<ControlValueMap>,
    /// Version token to echo as `If-Match`, when the route is versioned.
    pub initial_version: Option<u64>,
    /// Flush debounce in milliseconds. Per-surface cadences are product
    /// contracts (120 ms layer controls, 75 ms face controls).
    pub debounce_ms: f64,
    /// The surface's PATCH request. Site-specific success side effects
    /// (adopting a response payload, bumping refresh ticks) belong inside
    /// this closure.
    pub patch: ControlPatchFn,
    /// Error arm for a failed flush — typically a prefixed toast.
    pub on_error: Callback<String>,
    /// Restore authoritative values after any terminal patch failure.
    /// Every queued optimistic batch is cleared before this callback runs.
    pub recover: Callback<()>,
    /// Runs after the complete ordered queue commits for one target.
    pub on_committed: Option<Callback<String>>,
    /// Optional pre-flush gate. Returning `false` cancels the flush and
    /// drops the pending batch; the guard performs its own user feedback
    /// (toast, value revert) before returning.
    pub flush_guard: Option<Callback<(), bool>>,
    /// The scene these edits go to, and whether it takes them. While it does
    /// not, the session takes none. When the scene locks, or another takes
    /// its place, everything not yet confirmed is let go and the daemon's
    /// values come back, and a write already out that is refused for a lock
    /// says nothing: the controls say why by then.
    pub terms: Signal<EditTerms>,
}

/// Handle returned by [`use_control_patch_session`].
#[derive(Clone, Copy)]
pub struct ControlPatchSession {
    /// Wire to the control panel's change callback: applies the edit
    /// optimistically, queues it, and schedules a debounced flush.
    pub on_change: Callback<(String, serde_json::Value)>,
    /// Admit a compound edit atomically under the same target identity.
    pub on_changes: Callback<Vec<(String, serde_json::Value)>>,
    /// Flush the pending batch immediately, bypassing the debounce.
    pub flush_now: Callback<()>,
    /// Drop any queued-but-unsent edits.
    pub clear_pending: Callback<()>,
    /// Adopt server values while preserving this target's unconfirmed edits.
    pub reconcile_values: Callback<ControlValueMap>,
    /// Live version token echoed as `If-Match`; `None` for unversioned
    /// surfaces. Adopted from `Applied`/`Stale` outcomes automatically.
    pub version: RwSignal<Option<u64>>,
}

/// What the session does after a patch attempt resolves. Pure decision
/// logic, split out from the signal wiring so it is directly testable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileAction {
    /// The patch applied; adopt the returned version when one came back.
    Adopt { new_version: Option<u64> },
    /// The precondition failed; adopt `current` and retry the batch once.
    RetryOnce { current: u64 },
    /// The precondition failed again after the single retry; adopt
    /// `current` and recover so two racing writers cannot ping-pong forever.
    GiveUp { current: u64 },
}

/// Decide how to reconcile one patch outcome. A `Stale` reply earns
/// exactly one rebase-and-retry; a second `Stale` (a genuine concurrent
/// writer) adopts the fresh token and recovers from authoritative state.
#[must_use]
pub fn reconcile_outcome(
    outcome: &MutationOutcome<Option<u64>>,
    already_retried: bool,
) -> ReconcileAction {
    match *outcome {
        MutationOutcome::Applied(new_version) => ReconcileAction::Adopt { new_version },
        MutationOutcome::Stale { current } if !already_retried => {
            ReconcileAction::RetryOnce { current }
        }
        MutationOutcome::Stale { current } => ReconcileAction::GiveUp { current },
    }
}

/// Merge a failed flush batch with edits queued while it was in flight.
/// Newer edits win per key, so a retry never resurrects a value the user
/// has already moved past.
#[must_use]
pub fn merge_retry_batch(failed: ControlValueMap, newer: ControlValueMap) -> ControlValueMap {
    let mut merged = failed;
    merged.extend(newer);
    merged
}

/// Create a debounced, optimistic control-patch session.
///
/// Each edit handed to `on_change` is applied to the local value map
/// immediately, queued into the pending batch, and flushed after
/// `debounce_ms` of quiet. A flush takes the whole batch, sends it through
/// `patch` with the current version token, and reconciles the outcome:
/// `Applied` adopts the returned version, `Stale` rebases onto the
/// daemon's token and retries the batch once (merged under any newer
/// pending edits). Exactly one request is in flight per session; edits queued
/// during a request drain in the next ordered batch, so responses cannot
/// overtake one another or discard distinct-key updates.
///
/// Closing the surface does not take an edit back: whatever still waits for
/// the debounce goes out as the session is disposed, behind any request
/// already in flight.
pub fn use_control_patch_session(config: ControlPatchConfig) -> ControlPatchSession {
    let ControlPatchConfig {
        target,
        defs,
        set_values,
        initial_version,
        debounce_ms,
        patch,
        on_error,
        recover,
        on_committed,
        flush_guard,
        terms,
    } = config;

    let optimistic = OptimisticControlSession::new();
    let version = RwSignal::new(initial_version);
    // An in-flight PATCH can resolve after its control panel owner is gone.
    // Fence every post-await signal access so disposal is a clean cancel.
    let active = Arc::new(AtomicBool::new(true));
    // Edits left when the surface closed behind a request still in flight.
    let parting = Arc::new(Mutex::new(None::<ControlMutationBatch>));

    let refuses = move || {
        terms
            .try_with_untracked(|terms| terms.refusal.is_some())
            .unwrap_or(false)
    };
    // The terms the waiting edits were made under.
    let made_under = StoredValue::new(terms.get_untracked());
    on_cleanup({
        let active = Arc::clone(&active);
        let parting = Arc::clone(&parting);
        let patch = Arc::clone(&patch);
        move || {
            active.store(false, Ordering::Release);
            let stands = terms.try_get_untracked().is_some_and(|now| {
                now.refusal.is_none()
                    && made_under
                        .try_with_value(|made| made.scene.is_none() || made.stand(&now))
                        .unwrap_or(false)
            });
            let Some(active_target) = target.try_get_untracked().flatten().filter(|_| stands)
            else {
                return;
            };
            let Some((batch, behind_another)) = optimistic.part(&active_target) else {
                return;
            };
            if flush_guard.is_some_and(|guard| guard.try_run(()) != Some(true)) {
                return;
            }
            if behind_another {
                if let Ok(mut parting) = parting.lock() {
                    *parting = Some(batch);
                }
            } else {
                leptos::task::spawn_local(send_parting(patch, batch));
            }
        }
    });
    Effect::new(move |before: Option<EditTerms>| {
        let now = terms.get();
        made_under.set_value(now.clone());
        // Until a scene was read there was nothing to edit.
        if before.is_some_and(|before| before.scene.is_some() && !before.stand(&now)) {
            optimistic.let_go();
            recover.run(());
        }
        now
    });

    let flush_core = move || {
        if !active.load(Ordering::Acquire) || refuses() {
            optimistic.clear_pending();
            return;
        }
        if let Some(guard) = flush_guard
            && !guard.run(())
        {
            optimistic.clear_pending();
            return;
        }
        let Some(active_target) = target.get_untracked() else {
            optimistic.clear_pending();
            recover.run(());
            return;
        };
        let mut batch = match optimistic.start_flush_for(&active_target) {
            Ok(Some(batch)) => batch,
            Ok(None) => return,
            Err(()) => {
                recover.run(());
                return;
            }
        };
        let patch = Arc::clone(&patch);
        let mutation_active = Arc::clone(&active);
        let parting = Arc::clone(&parting);
        let error_active = Arc::clone(&active);
        spawn_mutation(
            async move {
                'batches: loop {
                    if !mutation_active.load(Ordering::Acquire) {
                        optimistic.fail_flush();
                        return Ok(());
                    }
                    if target.get_untracked().as_deref() != Some(batch.target.as_str()) {
                        let Some(next) = next_batch_after_target_change(
                            optimistic,
                            target.get_untracked(),
                            recover,
                        ) else {
                            return Ok(());
                        };
                        batch = next;
                        continue 'batches;
                    }
                    let mut retried = false;
                    loop {
                        optimistic.track_in_flight(&batch);
                        let outcome = patch(
                            batch.target.clone(),
                            batch.values.clone(),
                            version.get_untracked(),
                        )
                        .await;
                        if !mutation_active.load(Ordering::Acquire) {
                            optimistic.fail_flush();
                            let last = parting.lock().ok().and_then(|mut last| last.take());
                            if let Some(last) = last {
                                send_parting(patch, last).await;
                            }
                            return Ok(());
                        }
                        // A write let go of has no say in what comes after
                        // it, however it came out. What waited for it to
                        // settle goes next.
                        if optimistic.is_let_go()
                            || target.get_untracked().as_deref() != Some(batch.target.as_str())
                        {
                            let Some(next) = next_batch_after_target_change(
                                optimistic,
                                target.get_untracked(),
                                recover,
                            ) else {
                                return Ok(());
                            };
                            batch = next;
                            continue 'batches;
                        }
                        let outcome = outcome?;
                        match reconcile_outcome(&outcome, retried) {
                            ReconcileAction::Adopt { new_version } => {
                                if let Some(next) = new_version {
                                    version.set(Some(next));
                                }
                                break;
                            }
                            ReconcileAction::RetryOnce { current } => {
                                version.set(Some(current));
                                batch.values = merge_retry_batch(
                                    batch.values,
                                    optimistic.take_pending_for_retry(&batch.target),
                                );
                                retried = true;
                            }
                            ReconcileAction::GiveUp { current } => {
                                version.set(Some(current));
                                return Err(ApiError::precondition_failed(format!(
                                    "control state changed again at version {current}"
                                )));
                            }
                        }
                    }

                    if let Some(guard) = flush_guard
                        && !guard.run(())
                    {
                        optimistic.fail_flush();
                        return Ok(());
                    }
                    let Some(next) = optimistic.complete_flush() else {
                        if let Some(on_committed) = on_committed {
                            on_committed.run(batch.target);
                        }
                        return Ok(());
                    };
                    batch = next;
                }
            },
            |()| {},
            move |error| {
                optimistic.fail_flush();
                if !error_active.load(Ordering::Acquire) {
                    return;
                }
                recover.run(());
                if !refuses() {
                    on_error.run(error.to_string());
                }
            },
        );
    };

    let debounced_flush = use_debounce_fn(flush_core.clone(), debounce_ms);
    let debounced_single_flush = debounced_flush.clone();
    let on_change = Callback::new(move |(name, raw): (String, serde_json::Value)| {
        let Some(target) = target.get_untracked().filter(|_| !refuses()) else {
            return;
        };
        optimistic.admit_raw_update_to(target, set_values, &defs.get_untracked(), &name, &raw);
        debounced_single_flush();
    });
    let on_changes = Callback::new(move |updates: Vec<(String, serde_json::Value)>| {
        let Some(target) = target.get_untracked().filter(|_| !refuses()) else {
            return;
        };
        optimistic.admit_raw_updates_to(target, set_values, &defs.get_untracked(), &updates);
        debounced_flush();
    });
    let flush_now = Callback::new(move |()| flush_core());
    let clear_pending = Callback::new(move |()| optimistic.clear_pending());

    let reconcile_values = Callback::new(move |values| {
        if let Some(target) = target.get_untracked() {
            set_values.set(optimistic.reconcile_values(&target, values));
        }
    });

    ControlPatchSession {
        on_change,
        on_changes,
        flush_now,
        clear_pending,
        reconcile_values,
        version,
    }
}

/// Send the edits a closed surface left. Nobody is there to retry them or
/// to put a value back, and the layer they are for may be gone, so a failure
/// is only logged.
async fn send_parting(patch: ControlPatchFn, batch: ControlMutationBatch) {
    match patch(batch.target, batch.values, None).await {
        Ok(MutationOutcome::Applied(_)) => {}
        Ok(MutationOutcome::Stale { current }) => {
            leptos::logging::warn!("The last control edit lost to version {current}");
        }
        Err(error) => leptos::logging::warn!("The last control edit was not saved: {error}"),
    }
}

fn next_batch_after_target_change(
    optimistic: OptimisticControlSession,
    active_target: Option<String>,
    recover: Callback<()>,
) -> Option<crate::optimistic_controls::ControlMutationBatch> {
    let Some(active_target) = active_target else {
        optimistic.fail_flush();
        recover.run(());
        return None;
    };
    match optimistic.retire_flush_for(&active_target) {
        Ok(next) => next,
        Err(()) => {
            optimistic.fail_flush();
            recover.run(());
            None
        }
    }
}
