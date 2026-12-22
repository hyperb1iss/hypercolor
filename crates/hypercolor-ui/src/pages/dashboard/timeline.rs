//! Dashboard time-based panels — frame history, timing, latest frame, and
//! the notice that this window falls behind.

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::components::perf_charts::{PhaseFrame, PhaseWaterfall, Sparkline};
use crate::icons::*;
use crate::ws::{BackpressureNotice, PerformanceMetrics};

use super::panel_card::PanelCard;

// ── Frame timeline (rolling phase waterfall) ────────────────────────

#[component]
pub(super) fn FrameTimelinePanel(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
    #[prop(into)] phase_history: Signal<Vec<PhaseFrame>>,
) -> impl IntoView {
    let budget = Memo::new(move |_| {
        metrics.with(|m| m.as_ref().map_or(33.33, |m| m.timeline.budget_ms.max(0.1)))
    });
    view! {
        <PanelCard title="Frame history" note=Signal::derive(|| "Last 30 seconds".to_owned())>
            <PhaseWaterfall frames=phase_history budget_ms=budget />
        </PanelCard>
    }
}

// ── Pacing panel (sparklines) ────────────────────────────────────────

#[component]
pub(super) fn PacingPanel(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
    #[prop(into)] jitter_series: Signal<Vec<f64>>,
    #[prop(into)] wake_series: Signal<Vec<f64>>,
    #[prop(into)] frame_age_series: Signal<Vec<f64>>,
    #[prop(into)] frame_p95_series: Signal<Vec<f64>>,
) -> impl IntoView {
    let reading = move |read: fn(&PerformanceMetrics) -> f64| {
        Signal::derive(move || {
            metrics.with(|m| {
                m.as_ref()
                    .map_or_else(|| "\u{2013}".to_owned(), |m| format!("{:.1} ms", read(m)))
            })
        })
    };

    view! {
        <PanelCard title="Timing">
            <div class="space-y-1.5">
                <PacingRow
                    label="Uneven spacing"
                    detail=reading(|m| m.pacing.jitter_p95_ms)
                    values=jitter_series
                />
                <PacingRow
                    label="Late starts"
                    detail=reading(|m| m.pacing.wake_delay_p95_ms)
                    values=wake_series
                />
                <PacingRow
                    label="Age when sent"
                    detail=reading(|m| m.pacing.frame_age_ms)
                    values=frame_age_series
                />
                <PacingRow
                    label="Slowest 5%"
                    detail=reading(|m| m.frame_time.p95_ms)
                    values=frame_p95_series
                />
            </div>
        </PanelCard>
    }
}

/// One timing in the columns the frame times panel uses, so the two line up
/// side by side.
#[component]
fn PacingRow(
    label: &'static str,
    #[prop(into)] detail: Signal<String>,
    #[prop(into)] values: Signal<Vec<f64>>,
) -> impl IntoView {
    view! {
        <div class="grid grid-cols-[8.5rem_1fr_4rem] items-center gap-3 text-caption">
            <span class="truncate text-fg-secondary">{label}</span>
            <div class="h-6 min-w-0">
                <Sparkline values=values stroke="var(--color-accent)" />
            </div>
            <span class="text-right tabular-nums text-fg-primary">{move || detail.get()}</span>
        </div>
    }
}

// ── Latest frame detail ──────────────────────────────────────────────

#[component]
pub(super) fn LatestFramePanel(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
) -> impl IntoView {
    let line = Memo::new(move |_| {
        metrics.with(|m| {
            m.as_ref()
            .and_then(|m| {
                if m.timeline.frame_token == 0 {
                    return None;
                }
                Some(format!(
                    "#{} · {} · wake {:.2} · snap {:.2} · input {:.2} · prod {:.2} · comp {:.2} · samp {:.2} · out {:.2} · pub {:.2} · frame {:.2}",
                    m.timeline.frame_token,
                    m.timeline.compositor_backend.replace('_', " "),
                    m.timeline.wake_late_ms,
                    m.timeline.scene_snapshot_done_ms,
                    m.timeline.input_done_ms,
                    m.timeline.producer_done_ms,
                    m.timeline.composition_done_ms,
                    m.timeline.sampling_done_ms,
                    m.timeline.output_done_ms,
                    m.timeline.publish_done_ms,
                    m.timeline.frame_done_ms,
                ))
            })
            .unwrap_or_else(|| "Waiting for the first frame".into())
        })
    });

    view! {
        <PanelCard title="Latest frame">
            <p class="break-all font-mono text-caption text-fg-secondary">{move || line.get()}</p>
        </PanelCard>
    }
}

/// The daemon had to skip updates to this window because it could not take
/// them in time. The lights are not affected, and the banner says so.
#[component]
pub(super) fn BackpressureBanner(notice: BackpressureNotice) -> impl IntoView {
    let detail = format!(
        "{} updates skipped on {}. Suggested: {}{}",
        notice.dropped_frames,
        notice.topic,
        notice.recommendation.replace('_', " "),
        notice
            .suggested_fps
            .map(|fps| format!(", {fps} fps"))
            .unwrap_or_default(),
    );

    view! {
        <div
            class="flex items-center gap-3 rounded-xl border border-edge-subtle bg-surface-overlay/40 px-4 py-3 text-xs text-fg-secondary"
            title=detail
        >
            <span class="flex shrink-0 text-status-warning">
                <Icon icon=LuTriangleAlert width="16px" height="16px" />
            </span>
            "This window is not keeping up, so its preview skips frames. Your lights are not affected."
        </div>
    }
}
