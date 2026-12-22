//! Dashboard number panels — performance, memory and output, reused work.

use leptos::prelude::*;

use crate::components::perf_charts::{HitRateBar, Sparkline};
use crate::preview_telemetry::PreviewPresenterTelemetry;
use crate::ws::PerformanceMetrics;

use super::fps_display::{ema_step, frame_share_ms, performance_note, stabilize_fps_for_display};
use super::panel_card::PanelCard;

const EMA_ALPHA: f64 = 0.3;

/// Smooths `source` with an exponential moving average that steps once per
/// metrics message.
///
/// The step follows `metrics_tick`, not changes in `source`. A source that
/// settles on a constant, such as an fps locked to its target, never
/// notifies again, so an average stepped on change would stall short of it.
fn use_sampled_ema(
    metrics_tick: Signal<u64>,
    source: impl Fn() -> Option<f64> + Copy + Send + Sync + 'static,
    alpha: f64,
) -> Signal<f64> {
    let state = RwSignal::new(None::<f64>);
    Effect::new(move |_| {
        metrics_tick.track();
        if let Some(sample) = untrack(source) {
            state.set(Some(ema_step(state.get_untracked(), sample, alpha)));
        }
    });
    Signal::derive(move || state.get().unwrap_or(0.0))
}

// ── Performance: frame rate, time per frame, this preview, apps ──────

#[component]
pub(super) fn HeroGauges(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
    #[prop(into)] metrics_tick: Signal<u64>,
    #[prop(into)] preview_fps: Signal<f32>,
    #[prop(into)] preview_target_fps: Signal<u32>,
    #[prop(into)] preview_present: Signal<PreviewPresenterTelemetry>,
    #[prop(into)] engine_fps_series: Signal<Vec<f64>>,
    #[prop(into)] frame_time_series: Signal<Vec<f64>>,
    #[prop(into)] preview_fps_series: Signal<Vec<f64>>,
) -> impl IntoView {
    const WAITING: &str = "\u{2013}";
    let measured = move || metrics.with(Option::is_some);
    let target = Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.fps.target)));

    let engine_raw = Memo::new(move |_| {
        metrics.with(|m| {
            m.as_ref()
                .map(|m| stabilize_fps_for_display(m.fps.delivered, m.fps.target))
        })
    });
    let engine_value = use_sampled_ema(metrics_tick, move || engine_raw.get(), EMA_ALPHA);

    let frame_raw = Memo::new(move |_| metrics.with(|m| m.as_ref().map(|m| m.frame_time.avg_ms)));
    let frame_value = use_sampled_ema(metrics_tick, move || frame_raw.get(), EMA_ALPHA);
    let frame_share = Memo::new(move |_| frame_share_ms(target.get()));

    let preview_raw = Memo::new(move |_| {
        let stream_fps = f64::from(preview_fps.get());
        let present_fps = f64::from(preview_present.get().present_fps);
        let fps = if stream_fps > 0.0 {
            stream_fps
        } else {
            present_fps
        };
        let fps = stabilize_fps_for_display(fps, preview_target_fps.get());
        if fps > 0.0 { Some(fps) } else { None }
    });
    let preview_value = use_sampled_ema(metrics_tick, move || preview_raw.get(), EMA_ALPHA);
    let clients =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.websocket.client_count)));

    // Behind means 10% under the target rate, or a frame that takes longer
    // than its share. The preview and the app count have no target to miss.
    let engine_healthy =
        Memo::new(move |_| engine_value.get() >= f64::from(target.get().max(1)) * 0.9);
    let frame_healthy = Memo::new(move |_| frame_value.get() <= frame_share.get());
    let note = Memo::new(move |_| {
        performance_note(measured().then(|| engine_healthy.get() && frame_healthy.get()))
    });
    let reading = move |text: String| {
        if measured() { text } else { WAITING.to_owned() }
    };
    let engine_status = Signal::derive(move || measured().then(|| engine_healthy.get()));
    let frame_status = Signal::derive(move || measured().then(|| frame_healthy.get()));

    view! {
        <PanelCard title="Performance" note=Signal::derive(move || note.get().to_owned())>
            <div class="grid grid-cols-2 gap-x-6 gap-y-5 @2xl:grid-cols-4">
                <StatTile
                    label="Frame rate"
                    value=Signal::derive(move || reading(format!("{:.0} fps", engine_value.get())))
                    detail=Signal::derive(move || format!("Target {} fps", target.get()))
                    series=engine_fps_series
                    on_target=engine_status
                />
                <StatTile
                    label="Time per frame"
                    value=Signal::derive(move || reading(format!("{:.1} ms", frame_value.get())))
                    detail=Signal::derive(move || format!("Up to {:.1} ms on target", frame_share.get()))
                    series=frame_time_series
                    on_target=frame_status
                />
                <StatTile
                    label="This preview"
                    value=Signal::derive(move || format!("{:.0} fps", preview_value.get()))
                    detail=Signal::derive(move || format!("Up to {} fps", preview_target_fps.get()))
                    series=preview_fps_series
                />
                <StatTile
                    label="Connected apps"
                    value=Signal::derive(move || reading(clients.get().to_string()))
                    detail=Signal::derive(|| "Windows and other clients".to_owned())
                />
            </div>
        </PanelCard>
    }
}

/// One number of the performance panel with its context line and a thin
/// sparkline. A tile with a target shows a status dot, success while it is
/// met and warning while it is not, and says which in the dot's label. Until
/// there is a reading the dot is gray and claims neither.
#[component]
fn StatTile(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] detail: Signal<String>,
    #[prop(optional, into)] series: Option<Signal<Vec<f64>>>,
    #[prop(optional, into)] on_target: Option<Signal<Option<bool>>>,
) -> impl IntoView {
    view! {
        <div class="flex min-w-0 flex-col gap-1.5">
            <div class="flex items-center gap-2 text-caption text-fg-secondary">
                {on_target.map(|on_target| {
                    let words = move || match on_target.get() {
                        Some(true) => "On target",
                        Some(false) => "Behind target",
                        None => "No reading yet",
                    };
                    view! {
                        <span
                            class="h-1.5 w-1.5 shrink-0 rounded-full"
                            class=("bg-status-success", move || on_target.get() == Some(true))
                            class=("bg-status-warning", move || on_target.get() == Some(false))
                            class=("bg-fg-tertiary", move || on_target.get().is_none())
                            role="img"
                            aria-label=words
                            title=words
                        />
                    }
                })}
                {label}
            </div>
            <div class="truncate text-xl font-semibold leading-none tabular-nums text-fg-primary">
                {move || value.get()}
            </div>
            <div class="truncate text-caption text-fg-tertiary">{move || detail.get()}</div>
            {series.map(|series| view! {
                <div class="h-7">
                    <Sparkline values=series stroke="var(--color-accent)" />
                </div>
            })}
        </div>
    }
}

// ── Reuse rates ──────────────────────────────────────────────────────

#[component]
pub(super) fn ReuseRatesPanel(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
) -> impl IntoView {
    // Max reuse count over a 120-frame window is 120.
    let window = Signal::derive(|| 120_u32);

    let reused_inputs =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.pacing.reused_inputs)));
    let reused_canvas =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.pacing.reused_canvas)));
    let retained_effect =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.pacing.retained_effect)));
    let retained_screen =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.pacing.retained_screen)));
    let composition_bypassed = Memo::new(move |_| {
        metrics.with(|m| m.as_ref().map_or(0, |m| m.pacing.composition_bypassed))
    });

    view! {
        <PanelCard title="Reused work" note=Signal::derive(|| "Last 120 frames".to_owned())>
            <div class="space-y-3">
                <HitRateBar label="Input" value=reused_inputs total=window />
                <HitRateBar label="Finished picture" value=reused_canvas total=window />
                <HitRateBar label="Effect" value=retained_effect total=window />
                <HitRateBar label="Screen capture" value=retained_screen total=window />
                <HitRateBar label="Skipped blending" value=composition_bypassed total=window />
            </div>
        </PanelCard>
    }
}

// ── Memory and output ────────────────────────────────────────────────

#[component]
pub(super) fn MemoryAndDevicesPanel(
    #[prop(into)] metrics: Signal<Option<PerformanceMetrics>>,
) -> impl IntoView {
    let reading = move |read: fn(&PerformanceMetrics) -> String| {
        Signal::derive(move || {
            metrics.with(|m| m.as_ref().map_or_else(|| "\u{2013}".to_owned(), read))
        })
    };
    let errors =
        Memo::new(move |_| metrics.with(|m| m.as_ref().map_or(0, |m| m.devices.output_errors)));

    view! {
        <PanelCard title="Memory and output">
            <dl class="grid grid-cols-2 gap-x-6 gap-y-4">
                <Reading
                    label="Memory in use"
                    value=reading(|m| {
                        if m.memory.daemon_rss_mb >= 1024.0 {
                            format!("{:.1} GB", m.memory.daemon_rss_mb / 1024.0)
                        } else {
                            format!("{:.0} MB", m.memory.daemon_rss_mb)
                        }
                    })
                />
                <Reading
                    label="Picture buffers"
                    value=reading(|m| format!("{} KB", m.memory.canvas_buffer_kb))
                />
                <Reading label="LEDs driven" value=reading(|m| m.devices.total_leds.to_string()) />
                <Reading
                    label="Failed sends, last frame"
                    value=reading(|m| m.devices.output_errors.to_string())
                    warn=Signal::derive(move || errors.get() > 0)
                />
            </dl>
        </PanelCard>
    }
}

#[component]
fn Reading(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(optional, into)] warn: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class="flex min-w-0 flex-col gap-1">
            <dt class="truncate text-caption text-fg-secondary">{label}</dt>
            <dd
                class="text-base font-semibold leading-tight tabular-nums"
                class=("text-fg-primary", move || !warn.get())
                class=("text-status-warning", move || warn.get())
            >
                {move || value.get()}
            </dd>
        </div>
    }
}
