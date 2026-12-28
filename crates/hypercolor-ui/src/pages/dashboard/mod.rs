//! Dashboard page — what is on, a way to change it, and whether the rig is
//! okay.
//!
//! Layout: a hero row at the top (the live preview with Favorites beside it
//! at the same height, or below it in a narrow page; see [`hero`]) followed
//! by a grid of panels the user arranges ([`layout`]). A fresh dashboard
//! shows one of them, zones and devices; the performance panels are opt-in.
//! Their charts are pure inline SVG driven by reactive Leptos signals fed
//! from the WebSocket metrics stream.

use std::collections::VecDeque;

use hypercolor_leptos_ext::events::{
    EventHandle, document as browser_document, document_event_target, on, target_closest,
};
use hypercolor_leptos_ext::prelude::{
    device_pixel_ratio, viewport_height as browser_viewport_height,
    viewport_width as browser_viewport_width,
};
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_use_event_listener::{UseEventListenerOptions, use_event_listener_with_options};

use crate::app::WsContext;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::perf_charts::PhaseFrame;
use crate::components::preview_box::{
    CabinetChrome, contained_width, hug_cabinet, preview_source_size,
};
use crate::components::preview_cabinet::PreviewCabinet;
use crate::components::resize_handle::ResizeHandle;
use crate::components::scene_picker::ScenePicker;
use crate::icons::*;
use crate::preview_telemetry::PreviewTelemetryContext;
use crate::ws::PerformanceMetrics;

mod charts;
pub mod fps_display;
mod gauges;
pub mod header;
pub mod hero;
pub mod layout;
mod panel_card;
mod panel_frame;
pub mod phase_timeline;
mod renderer;
pub mod rig;
mod timeline;

use charts::{DistributionPanel, FavoritesPanel, PipelinePanel, ThroughputPanel};
use fps_display::{stabilize_fps_for_display, stabilize_fps_for_display_f32};
use gauges::{HeroGauges, MemoryAndDevicesPanel, ReuseRatesPanel};
use header::StatusLine;
use layout::{DashboardLayout, PanelId};
use panel_frame::PanelFrame;
use phase_timeline::phase_frame_from_timeline;
use renderer::RendererHardwarePanel;
use rig::RigPanel;
use timeline::{BackpressureBanner, FrameTimelinePanel, LatestFramePanel, PacingPanel};

// ── Layout tunables ──────────────────────────────────────────────────

const HISTORY_SIZE: usize = 60;
// The cabinet's left and right borders, and its top accent border plus
// bottom border; the preset strip's measured height adds to the latter.
const CABINET_BORDER_X_PX: f64 = 2.0;
const CABINET_BORDER_Y_PX: f64 = 3.0;
// Preset strip height until the cabinet measures it.
const PRESET_STRIP_ESTIMATE_PX: f64 = 46.0;
const PREVIEW_WIDTH_STORAGE_KEY: &str = "hc-dashboard-preview-width-v2";
const DASHBOARD_PREVIEW_FPS_CAP: u32 = 60;

/// Reads the viewport's CSS-pixel width, used when fullscreen takes over
/// and the cabinet spans the entire window.
fn viewport_width_px() -> f64 {
    browser_viewport_width(1920.0)
}

// ── Rolling metrics history ──────────────────────────────────────────

/// Compact snapshot of the telemetry values we want to graph over time.
/// Captured every metrics tick and stashed in a bounded ring buffer so the
/// sparklines always have recent history to draw.
#[derive(Clone, Copy, Default)]
struct MetricsSample {
    engine_fps: f64,
    frame_time_avg: f64,
    frame_time_p95: f64,
    jitter_p95: f64,
    wake_p95: f64,
    frame_age: f64,
    preview_fps: f32,
    ws_bytes_per_sec: f64,
    phase: PhaseFrame,
}

impl MetricsSample {
    fn from_metrics(m: &PerformanceMetrics, preview_fps: f32, preview_target_fps: u32) -> Self {
        let phase = phase_frame_from_timeline(&m.timeline);

        Self {
            engine_fps: stabilize_fps_for_display(m.fps.delivered, m.fps.target),
            frame_time_avg: m.frame_time.avg_ms,
            frame_time_p95: m.frame_time.p95_ms,
            jitter_p95: m.pacing.jitter_p95_ms,
            wake_p95: m.pacing.wake_delay_p95_ms,
            frame_age: m.pacing.frame_age_ms,
            preview_fps: stabilize_fps_for_display_f32(preview_fps, preview_target_fps),
            ws_bytes_per_sec: m.websocket.bytes_sent_per_sec,
            phase,
        }
    }
}

// ── Dashboard root ───────────────────────────────────────────────────

/// Dashboard landing page.
#[component]
pub fn DashboardPage() -> impl IntoView {
    crate::ws::telemetry::use_telemetry(crate::ws::telemetry::TelemetryTopic::Metrics);
    crate::ws::telemetry::use_telemetry(crate::ws::telemetry::TelemetryTopic::Sensors);
    let ws = expect_context::<WsContext>();
    let preview_telemetry = expect_context::<PreviewTelemetryContext>();
    let fullscreenchange_listener: StoredValue<Option<EventHandle>, LocalStorage> =
        StoredValue::new_local(None);

    // The row is measured itself, so a sidebar resize cannot squeeze
    // Favorites out of view, and the page area bounds its height.
    let page = NodeRef::<html::Div>::new();
    let page_height = leptos_use_element_size::use_element_size(page).height;
    let row = NodeRef::<html::Div>::new();
    let available = leptos_use_element_size::use_element_size(row).width;
    let stacked = Memo::new(move |_| hero::stacked(available.get()));
    // The width someone chose with the splitter, kept while the panes stack.
    let chosen_width = RwSignal::new(read_stored_width());
    let drag_start_width = StoredValue::new(0.0_f64);

    // The picture's shape: the frame's, or the render canvas's before the
    // first frame (and under a bridge, where frames arrive as video).
    let render_canvas = crate::render_canvas::use_render_canvas_size();
    let preview_source = Memo::new(move |_| {
        let decoded = ws
            .canvas_frame
            .with(|frame| frame.as_ref().map(|frame| (frame.width, frame.height)));
        preview_source_size(decoded, render_canvas.get())
    });
    let strip_height = RwSignal::new(PRESET_STRIP_ESTIMATE_PX);
    let cabinet_chrome = Memo::new(move |_| CabinetChrome {
        width: CABINET_BORDER_X_PX,
        height: strip_height.get() + CABINET_BORDER_Y_PX,
    });
    let cabinet = Memo::new(move |_| {
        hug_cabinet(
            preview_source.get(),
            if stacked.get() {
                available.get().max(1.0)
            } else {
                hero::preview_width(chosen_width.get(), available.get())
            },
            if stacked.get() {
                f64::INFINITY
            } else {
                hero::max_height(page_height.get())
            },
            cabinet_chrome.get(),
            hero::MIN_PREVIEW_WIDTH,
        )
    });

    // Fullscreen preview — takes over the whole viewport with a true
    // browser-level Fullscreen API request when available so browser
    // chrome gets out of the way. State drives both CSS (overlay class
    // on the wrapper) and icon/tooltip state on the cabinet button.
    let fullscreen = RwSignal::new(false);
    let preview_wrapper_ref = NodeRef::<html::Div>::new();

    let on_drag_start = Callback::new(move |()| {
        drag_start_width.set_value(cabinet.get_untracked().0);
        set_resizing_body(true);
    });
    let on_drag = Callback::new(move |delta_x: f64| {
        let dragged = drag_start_width.get_value() + delta_x;
        chosen_width.set(Some(hero::preview_width(
            Some(dragged),
            available.get_untracked(),
        )));
    });
    let on_drag_end = Callback::new(move |()| {
        set_resizing_body(false);
        if let Some(width) = chosen_width.get_untracked() {
            crate::storage::set(PREVIEW_WIDTH_STORAGE_KEY, &width.to_string());
        }
    });

    // Match the effects page cadence, but only request enough preview
    // pixels to fill the picture on the current display: the hugged
    // cabinet's picture inline, the picture contained in the viewport in
    // fullscreen, so the upscaled frame stays sharp on wide monitors.
    Effect::new(move |_| {
        ws.set_preview_cap.set(DASHBOARD_PREVIEW_FPS_CAP);
        let effective_width = if fullscreen.get() {
            contained_width(
                preview_source.get(),
                viewport_width_px(),
                browser_viewport_height(1080.0),
            )
        } else {
            cabinet.get().0 - CABINET_BORDER_X_PX
        };
        ws.set_preview_width_cap
            .set(crate::components::preview_box::preview_request_width(
                effective_width,
                device_pixel_ratio(1.0),
                fullscreen.get(),
            ));
    });
    on_cleanup(move || {
        ws.set_preview_cap.set(crate::ws::DEFAULT_PREVIEW_FPS_CAP);
        ws.set_preview_width_cap.set(0);
    });

    // Fullscreen toggle — drives local state and attempts to enter/exit
    // the browser-level Fullscreen API. A user agent without the API
    // (or one that refuses the request) still gets the CSS overlay
    // via the `fullscreen-preview` class below, so the feature degrades
    // gracefully rather than falling back to the inline-sized cabinet.
    let on_toggle_fullscreen = Callback::new(move |()| {
        let will_be_fullscreen = !fullscreen.get_untracked();
        fullscreen.set(will_be_fullscreen);
        if will_be_fullscreen {
            if let Some(element) = preview_wrapper_ref.get_untracked() {
                let _ = element.request_fullscreen();
            }
        } else if let Some(document) = browser_document()
            && document.fullscreen_element().is_some()
        {
            document.exit_fullscreen();
        }
    });

    // Escape exits fullscreen even when the browser Fullscreen API isn't
    // in play (the API handles its own Escape). Listening on window is
    // fine — keydown bubbles to window regardless of focus target. The
    // handle is removed on cleanup; Leptos 0.8 never removes it otherwise.
    let fullscreen_escape = window_event_listener(ev::keydown, move |event: ev::KeyboardEvent| {
        if event.key() == "Escape" && fullscreen.get_untracked() {
            fullscreen.set(false);
            if let Some(document) = browser_document()
                && document.fullscreen_element().is_some()
            {
                document.exit_fullscreen();
            }
        }
    });
    on_cleanup(move || fullscreen_escape.remove());

    // Sync our signal when the user exits fullscreen through the browser
    // (native Esc, address bar click, etc.). `fullscreenchange` fires on
    // document, which doesn't bubble to window, so we attach directly.
    if let Some(document) = browser_document() {
        let document_for_callback = document.clone();
        let fullscreen_signal = fullscreen;
        let listener = on(
            document_event_target(&document),
            "fullscreenchange",
            move |_| {
                let browser_is_fullscreen = document_for_callback.fullscreen_element().is_some();
                if !browser_is_fullscreen && fullscreen_signal.get_untracked() {
                    fullscreen_signal.set(false);
                }
            },
        );
        fullscreenchange_listener.set_value(Some(listener));
    }

    // Rolling history — one signal driven by the metrics stream.
    let history = RwSignal::new(VecDeque::<MetricsSample>::with_capacity(HISTORY_SIZE));
    let metrics_signal = ws.metrics;
    let preview_fps_signal = ws.preview_fps;
    let preview_target_fps_signal = ws.preview_target_fps;
    Effect::new(move |_| {
        if let Some(m) = metrics_signal.get() {
            let sample = MetricsSample::from_metrics(
                &m,
                preview_fps_signal.get_untracked(),
                preview_target_fps_signal.get_untracked(),
            );
            history.update(|h| {
                if h.len() >= HISTORY_SIZE {
                    h.pop_front();
                }
                h.push_back(sample);
            });
        }
    });

    // Series extractors — each chart subscribes to only the field it needs.
    let series_engine_fps = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.engine_fps)
            .collect::<Vec<_>>()
    });
    let series_frame_avg = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.frame_time_avg)
            .collect::<Vec<_>>()
    });
    let series_frame_p95 = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.frame_time_p95)
            .collect::<Vec<_>>()
    });
    let series_jitter = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.jitter_p95)
            .collect::<Vec<_>>()
    });
    let series_wake = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.wake_p95)
            .collect::<Vec<_>>()
    });
    let series_frame_age = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.frame_age)
            .collect::<Vec<_>>()
    });
    let series_preview_fps = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| f64::from(s.preview_fps))
            .collect::<Vec<_>>()
    });
    let series_ws_bytes = Memo::new(move |_| {
        history
            .read()
            .iter()
            .map(|s| s.ws_bytes_per_sec)
            .collect::<Vec<_>>()
    });
    let series_phase =
        Memo::new(move |_| history.read().iter().map(|s| s.phase).collect::<Vec<_>>());

    // ── Layout state: panel order, widths, visibility ───────────────
    //
    // Loaded from localStorage on mount, written back on every
    // mutation. The drag_source signal is shared by every panel frame
    // so dragstart on one frame flows through to every frame's drop
    // target highlighting.
    let dash_layout = RwSignal::new(DashboardLayout::load());
    let drag_source: RwSignal<Option<usize>> = RwSignal::new(None);
    let (layout_menu_open, set_layout_menu_open) = signal(false);

    let on_panel_drop = Callback::new(move |(from, to): (usize, usize)| {
        dash_layout.update(|l| {
            l.move_panel(from, to);
            l.save();
        });
        drag_source.set(None);
    });
    let on_panel_cycle_width = Callback::new(move |id: PanelId| {
        dash_layout.update(|l| {
            l.cycle_width(id);
            l.save();
        });
    });
    let on_panel_hide = Callback::new(move |id: PanelId| {
        dash_layout.update(|l| {
            l.set_visible(id, false);
            l.save();
        });
    });
    let on_panel_show = Callback::new(move |id: PanelId| {
        dash_layout.update(|l| {
            l.set_visible(id, true);
            l.save();
        });
    });
    let on_layout_reset = Callback::new(move |()| {
        dash_layout.set(DashboardLayout::default_layout());
        dash_layout.with_untracked(|l| l.save());
        chosen_width.set(None);
        crate::storage::remove(PREVIEW_WIDTH_STORAGE_KEY);
        set_layout_menu_open.set(false);
    });

    view! {
        <div class="flex h-full min-h-0 flex-col overflow-hidden">
            <Show when=move || layout_menu_open.get()>
                <LayoutMenuDismissHandler set_open=set_layout_menu_open />
            </Show>
            <PageHeader
                icon=LuActivity
                title="Dashboard"
                accent=PageAccent::Spectrum
            >
                <HeaderTrailing slot>
                    <ScenePicker />
                    // Opens the panel visibility and reset menu.
                    <div
                        class="layout-menu-anchor relative shrink-0"
                        on:keydown=move |ev: ev::KeyboardEvent| {
                            if ev.key() == "Escape" && layout_menu_open.get_untracked() {
                                ev.stop_propagation();
                                set_layout_menu_open.set(false);
                            }
                        }
                    >
                        <button
                            type="button"
                            class="flex h-8 w-8 items-center justify-center rounded-lg transition-colors \
                                   hover:bg-surface-hover/40 hover:text-fg-primary \
                                   max-md:h-[44px] max-md:w-[44px]"
                            class=("text-accent", move || layout_menu_open.get())
                            class=("text-fg-tertiary", move || !layout_menu_open.get())
                            title="Dashboard layout"
                            aria-label="Dashboard layout"
                            aria-expanded=move || layout_menu_open.get().to_string()
                            on:click=move |_| set_layout_menu_open.update(|v| *v = !*v)
                        >
                            <Icon icon=LuLayoutDashboard width="16px" height="16px" />
                        </button>
                        <Show when=move || layout_menu_open.get()>
                            <LayoutMenu
                                layout=dash_layout
                                on_show=on_panel_show
                                on_hide=on_panel_hide
                                on_reset=on_layout_reset
                            />
                        </Show>
                    </div>
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <StatusLine />
                </HeaderToolbar>
            </PageHeader>

            <div
                node_ref=page
                class="ambient-scroll page-scroll flex-1 min-h-0 overflow-y-auto"
                style:--ambient-hue=crate::ambient::hue_style()
            >
                <div class="p-4 pt-3 md:p-6 md:pt-4 flex flex-col gap-4 min-h-full">
                    <div
                        node_ref=row
                        class="flex items-stretch shrink-0"
                        class:flex-col=stacked
                        class:gap-3=stacked
                    >
                        <div
                            node_ref=preview_wrapper_ref
                            class="dashboard-hero-preview shrink-0"
                            class:fullscreen-preview=move || fullscreen.get()
                            style=move || {
                                let (width, height) = cabinet.get();
                                format!("width: {width}px; height: {height}px")
                            }
                        >
                            <PreviewCabinet
                                report_telemetry=true
                                fill_height=true
                                on_toggle_fullscreen=on_toggle_fullscreen
                                is_fullscreen=Signal::derive(move || fullscreen.get())
                                strip_height=strip_height
                            />
                        </div>

                        <div class="flex items-stretch" class:hidden=stacked>
                            <ResizeHandle
                                on_drag_start=on_drag_start
                                on_drag=on_drag
                                on_drag_end=on_drag_end
                            />
                        </div>

                        // Beside the preview, Favorites takes the preview's
                        // height and scrolls inside, so the row ends level.
                        // Below it, the list is as tall as its tiles, up to
                        // a cap that keeps the panels under it in reach.
                        <div class="relative min-w-0" class:flex-1=move || !stacked.get()>
                            <div
                                class="flex flex-col"
                                class=("absolute", move || !stacked.get())
                                class=("inset-0", move || !stacked.get())
                                class=("max-h-[26rem]", move || stacked.get())
                            >
                                <FavoritesPanel fill=Signal::derive(move || !stacked.get()) />
                            </div>
                        </div>
                    </div>

                    // ── Panel grid: layout-driven, drag-to-reorder, per-panel
                    // width and visibility. In a narrow grid every panel is
                    // full width; a wider one honors each `PanelWidth`. ──
                    <section class="@container min-w-0">
                        <div class="grid grid-cols-6 gap-4 min-w-0">
                            {move || {
                                let panels: Vec<_> = dash_layout
                                    .read()
                                    .panels
                                    .iter()
                                    .cloned()
                                    .enumerate()
                                    .filter(|(_, p)| p.visible)
                                    .collect();
                                panels
                                    .into_iter()
                                    .map(|(idx, config)| {
                                        let panel_view = match config.id {
                                            PanelId::Rig => view! { <RigPanel /> }.into_any(),
                                            PanelId::HeroGauges => view! {
                                                <HeroGauges
                                                    metrics=ws.metrics
                                                    metrics_tick=ws.metrics_tick
                                                    preview_fps=ws.preview_fps
                                                    preview_target_fps=ws.preview_target_fps
                                                    preview_present=preview_telemetry.presenter
                                                    engine_fps_series=Signal::derive(move || series_engine_fps.get())
                                                    frame_time_series=Signal::derive(move || series_frame_avg.get())
                                                    preview_fps_series=Signal::derive(move || series_preview_fps.get())
                                                />
                                            }.into_any(),
                                            PanelId::Pipeline => view! {
                                                <PipelinePanel metrics=ws.metrics />
                                            }.into_any(),
                                            PanelId::RendererHardware => view! {
                                                <RendererHardwarePanel
                                                    metrics=ws.metrics
                                                    sensors=ws.sensors
                                                />
                                            }.into_any(),
                                            PanelId::FrameTimeline => view! {
                                                <FrameTimelinePanel
                                                    metrics=ws.metrics
                                                    phase_history=Signal::derive(move || series_phase.get())
                                                />
                                            }.into_any(),
                                            PanelId::Distribution => view! {
                                                <DistributionPanel metrics=ws.metrics />
                                            }.into_any(),
                                            PanelId::Pacing => view! {
                                                <PacingPanel
                                                    metrics=ws.metrics
                                                    jitter_series=Signal::derive(move || series_jitter.get())
                                                    wake_series=Signal::derive(move || series_wake.get())
                                                    frame_age_series=Signal::derive(move || series_frame_age.get())
                                                    frame_p95_series=Signal::derive(move || series_frame_p95.get())
                                                />
                                            }.into_any(),
                                            PanelId::ReuseRates => view! {
                                                <ReuseRatesPanel metrics=ws.metrics />
                                            }.into_any(),
                                            PanelId::MemoryAndDevices => view! {
                                                <MemoryAndDevicesPanel metrics=ws.metrics />
                                            }.into_any(),
                                            PanelId::Throughput => view! {
                                                <ThroughputPanel
                                                    metrics=ws.metrics
                                                    ws_bytes_series=Signal::derive(move || series_ws_bytes.get())
                                                />
                                            }.into_any(),
                                            PanelId::LatestFrame => view! {
                                                <LatestFramePanel metrics=ws.metrics />
                                            }.into_any(),
                                        };
                                        view! {
                                            <PanelFrame
                                                panel_id=config.id
                                                width=config.width
                                                index=idx
                                                drag_source=drag_source
                                                on_drop=on_panel_drop
                                                on_cycle_width=on_panel_cycle_width
                                                on_hide=on_panel_hide
                                            >
                                                {panel_view}
                                            </PanelFrame>
                                        }
                                    })
                                    .collect_view()
                            }}
                        </div>

                        {move || ws.backpressure_notice.get().map(|notice| view! {
                            <div class="mt-4">
                                <BackpressureBanner notice=notice />
                            </div>
                        })}
                    </section>
                </div>
            </div>
        </div>
    }
}

fn read_stored_width() -> Option<f64> {
    crate::storage::get_parsed(PREVIEW_WIDTH_STORAGE_KEY)
}

fn set_resizing_body(active: bool) {
    let Some(body) = browser_document().and_then(|d| d.body()) else {
        return;
    };
    if active {
        let _ = body.class_list().add_1("resizing");
    } else {
        let _ = body.class_list().remove_1("resizing");
    }
}

// ── Layout menu ──────────────────────────────────────────────────────

/// Dashboard header popover — list of every panel with visibility
/// toggles, plus a reset-to-default button. The only way to un-hide a
/// panel once it's been dismissed from the floating control bar.
#[component]
fn LayoutMenu(
    layout: RwSignal<DashboardLayout>,
    on_show: Callback<PanelId>,
    on_hide: Callback<PanelId>,
    on_reset: Callback<()>,
) -> impl IntoView {
    view! {
        <div
            // As tall as the page under the header leaves it, which on a phone
            // ends at the player strip and the tab bar. The list scrolls, so
            // Reset stays in reach.
            class="absolute right-0 top-full z-50 mt-2 flex max-h-[calc(100dvh-5rem)] w-72 flex-col \
                   overflow-hidden rounded-xl border border-edge-default bg-surface-raised \
                   dropdown-glow animate-enter-down \
                   max-md:max-h-[calc(100dvh-13rem-env(safe-area-inset-bottom))]"
            role="group"
            aria-label="Dashboard panels"
            on:pointerdown=|ev: ev::PointerEvent| ev.stop_propagation()
        >
            <p class="shrink-0 px-4 pb-1.5 pt-3 text-xs font-medium text-fg-primary">"Panels on the dashboard"</p>

            <div class="flex min-h-0 flex-col gap-0.5 overflow-y-auto px-2 pb-2">
                {move || {
                    layout
                        .read()
                        .panels
                        .iter()
                        .map(|config| {
                            let id = config.id;
                            let visible = config.visible;
                            view! {
                                <button
                                    type="button"
                                    aria-pressed=visible.to_string()
                                    class="flex min-h-8 shrink-0 items-center gap-2.5 rounded-md px-2 text-left text-xs \
                                           transition-colors hover:bg-surface-hover/40 pointer-coarse:min-h-[44px]"
                                    on:click=move |_| {
                                        if visible {
                                            on_hide.run(id);
                                        } else {
                                            on_show.run(id);
                                        }
                                    }
                                >
                                    <span
                                        class="flex w-4 shrink-0 justify-center"
                                        class=("text-accent", visible)
                                        class=("text-fg-tertiary", !visible)
                                    >
                                        <Icon
                                            icon=if visible { LuEye } else { LuEyeOff }
                                            width="14px"
                                            height="14px"
                                        />
                                    </span>
                                    <span
                                        class="min-w-0 flex-1 truncate"
                                        class=("text-fg-primary", visible)
                                        class=("text-fg-secondary", !visible)
                                    >
                                        {id.label()}
                                    </span>
                                    <span class="shrink-0 text-caption text-fg-tertiary">
                                        {visible.then(|| config.width.label())}
                                    </span>
                                </button>
                            }
                        })
                        .collect_view()
                }}
            </div>

            <button
                type="button"
                class="flex w-full shrink-0 items-center gap-2.5 border-t border-edge-subtle px-4 py-2.5 text-xs \
                       text-fg-secondary transition-colors hover:bg-surface-hover/40 hover:text-fg-primary"
                on:click=move |_| on_reset.run(())
            >
                <Icon icon=LuRotateCcw width="14px" height="14px" />
                "Reset to default layout"
            </button>
        </div>
    }
}

/// One-time document-level pointerdown listener that closes the dashboard
/// layout menu when a press lands outside its anchor. Mirrors the pattern
/// used in `preset_panel::install_dropdown_outside_handler`.
fn install_layout_menu_outside_handler(set_open: WriteSignal<bool>) {
    let Some(doc) = browser_document() else {
        return;
    };

    let _ = use_event_listener_with_options(
        doc,
        ev::pointerdown,
        move |ev: leptos::ev::PointerEvent| {
            let inside = ev
                .target()
                .is_some_and(|target| target_closest(Some(target), ".layout-menu-anchor"));
            if !inside {
                set_open.set(false);
            }
        },
        UseEventListenerOptions::default().capture(true),
    );
}

#[component]
fn LayoutMenuDismissHandler(set_open: WriteSignal<bool>) -> impl IntoView {
    install_layout_menu_outside_handler(set_open);
}
