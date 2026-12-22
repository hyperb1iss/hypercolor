//! Canvas preview presents authoritative daemon frames in the browser via WebGL.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_leptos_ext::prelude::now_ms;
use hypercolor_leptos_ext::raf::Scheduler;
use leptos::ev::Custom;
use leptos::html::Canvas;
use leptos::prelude::*;
use leptos::reactive::owner::LocalStorage;
use leptos_icons::Icon;
use leptos_use_document::use_document;
use leptos_use_event_listener::{
    UseEventListenerOptions, use_event_listener, use_event_listener_with_options,
};

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::icons::LuMousePointerClick;
use crate::pointer_gesture::{ButtonEdge, HeldButtons};
use crate::preview_telemetry::{PreviewPresenterTelemetry, PreviewTelemetryContext};
use crate::preview_zone::PreviewZoneContext;
use crate::ws::input::{
    InputEdgeButton, InputEdgeScrollPhase, InputEdgeScrollUnit, InputEdgeState, InputInjectEdge,
};
use crate::ws::interactive_preview::{InteractivePreviewShape, interactive_preview_request};
use crate::ws::{
    CanvasFrame, InteractivePreviewLifecycle, InteractivePreviewRequest, PreviewCounterHandle,
    PreviewTag,
};
use crate::zones::ZoneEffectState;
use hypercolor_leptos_ext::ws::PreviewFrameChannel;

use super::preview_box::{
    CONTAIN_HOST_CLASS, CONTAIN_HOST_STYLE, PreviewFit, preview_box_style, preview_source_label,
    preview_source_size,
};
use super::preview_runtime::{
    PresentedHook, PreviewRenderOutcome, PreviewRuntime, PreviewRuntimeInitError,
};
use super::remote_video_preview::RemoteVideoPreview;
use crate::remote_preview::RemotePreviewContext;

type PresentCallback = Rc<dyn Fn()>;
type PresentScheduler = Rc<RefCell<Option<PresentCallback>>>;
const PREVIEW_RUNTIME_RETRY_DELAY_FRAMES: u32 = 30;
const CANVAS2D_FALLBACK_THRESHOLD: u8 = 3;
const PREVIEW_TELEMETRY_INTERVAL_MS: f64 = 250.0;

fn quantize_present_fps(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

fn quantize_arrival_to_present_ms(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn should_publish_preview_telemetry(
    previous: &PreviewPresenterTelemetry,
    next: &PreviewPresenterTelemetry,
    last_published_at_ms: Option<f64>,
    now_ms: f64,
) -> bool {
    if previous.runtime_mode != next.runtime_mode || previous.skipped_frames != next.skipped_frames
    {
        return true;
    }

    if last_published_at_ms.is_none() {
        return true;
    }

    previous != next
        && now_ms - last_published_at_ms.unwrap_or_default() >= PREVIEW_TELEMETRY_INTERVAL_MS
}

fn has_preview_extent(frame: &CanvasFrame) -> bool {
    frame.width > 0 && frame.height > 0
}

/// The main canvas stream's display counters, as one preview surface sees them.
#[derive(Clone, Copy)]
struct CountedSurface {
    counters: PreviewCounterHandle,
    surface: u64,
}

impl CountedSurface {
    fn new(counters: PreviewCounterHandle) -> Self {
        Self {
            counters,
            surface: counters.register_surface(),
        }
    }

    /// Tag a frame as it arrives, while its origin is still known: only the
    /// authoritative main-stream frame counts, never an interactive one.
    fn tag(self, frame: &CanvasFrame, authoritative: Option<&CanvasFrame>) -> Option<PreviewTag> {
        let from_main_stream = frame.channel == PreviewFrameChannel::Canvas
            && authoritative
                .is_some_and(|current| js_sys::Object::is(current.pixels_js(), frame.pixels_js()));
        from_main_stream
            .then(|| self.counters.tag(frame.frame_number))
            .flatten()
    }

    fn presented_hook(self) -> PresentedHook {
        Rc::new(move |_: &CanvasFrame, tag: PreviewTag| {
            self.counters.record_displayed(self.surface, tag, now_ms());
        })
    }

    fn release(self) {
        self.counters.release_surface(self.surface);
    }
}

/// Whether the effect explicitly declares interactive input demand.
pub fn effect_wants_interaction(effect: &api::EffectSummary) -> bool {
    effect.input_reactive
}

/// The effect whose interactivity offers interactive input: the shown
/// zone's effect while the preview shows one zone, else the scene's
/// primary effect. A zone the scene state does not list yet offers none.
#[must_use]
pub fn interactive_effect_id(
    shown_zone: Option<&str>,
    zone_effects: &[ZoneEffectState],
    primary_effect_id: Option<&str>,
) -> Option<String> {
    match shown_zone {
        Some(zone_id) => zone_effects
            .iter()
            .find(|state| state.zone.id == zone_id)
            .and_then(|state| state.effect_id.clone()),
        None => primary_effect_id.map(ToOwned::to_owned),
    }
}

/// Map a `KeyboardEvent.code` to the daemon's canonical browser-style key
/// name (`canonical_evdev_key_name` in hypercolor-core): single lowercase
/// letters, bare digits, literal punctuation, and pass-through for the
/// named keys (`Space`, `ArrowLeft`, `ShiftLeft`, ...), which `event.code`
/// already spells identically.
pub fn canonical_injection_key(code: &str) -> Option<String> {
    if let Some(letter) = code.strip_prefix("Key")
        && letter.len() == 1
        && letter.bytes().all(|byte| byte.is_ascii_uppercase())
    {
        return Some(letter.to_ascii_lowercase());
    }
    if let Some(digit) = code.strip_prefix("Digit")
        && digit.len() == 1
        && digit.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(digit.to_owned());
    }
    let name = match code {
        "" => return None,
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Backquote" => "`",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        other => other,
    };
    Some(name.to_owned())
}

/// Convert a DOM wheel sample into exact two-axis scroll motion.
pub fn wheel_scroll_edge(delta_x: f64, delta_y: f64, delta_mode: u32) -> Option<InputInjectEdge> {
    if !delta_x.is_finite() || !delta_y.is_finite() || (delta_x == 0.0 && delta_y == 0.0) {
        return None;
    }

    const LINE120_PER_DOM_LINE: f64 = 48.0;
    const PAGE_HEIGHT_PX: f64 = 400.0;
    let (unit, scale) = match delta_mode {
        1 => (InputEdgeScrollUnit::Line120, LINE120_PER_DOM_LINE),
        2 => (InputEdgeScrollUnit::Pixels, PAGE_HEIGHT_PX),
        _ => (InputEdgeScrollUnit::Pixels, 1.0),
    };
    Some(InputInjectEdge::Scroll {
        delta_x_q16_16: f64_to_q16_16(-delta_x * scale),
        delta_y_q16_16: f64_to_q16_16(-delta_y * scale),
        unit,
        phase: InputEdgeScrollPhase::None,
        momentum_phase: InputEdgeScrollPhase::None,
    })
}

fn f64_to_q16_16(value: f64) -> i64 {
    let scaled = (value * 65_536.0).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "DOM wheel doubles must be bounded before fixed-point conversion"
    )]
    {
        scaled.clamp(i64::MIN as f64, i64::MAX as f64) as i64
    }
}

/// Normalize a client-space pointer position against the canvas content
/// rect, clamped to `[0, 1]`. Returns `None` for a degenerate rect (not
/// yet laid out).
pub fn normalized_canvas_position(
    client_x: f64,
    client_y: f64,
    rect_left: f64,
    rect_top: f64,
    rect_width: f64,
    rect_height: f64,
) -> Option<(f32, f32)> {
    if rect_width <= 0.0 || rect_height <= 0.0 {
        return None;
    }
    let nx = ((client_x - rect_left) / rect_width).clamp(0.0, 1.0);
    let ny = ((client_y - rect_top) / rect_height).clamp(0.0, 1.0);
    #[allow(clippy::cast_possible_truncation)]
    {
        Some((nx as f32, ny as f32))
    }
}

enum PresenterState {
    Uninitialized {
        webgl_unavailable_streak: u8,
    },
    Ready {
        runtime: PreviewRuntime,
        webgl_unavailable_streak: u8,
    },
    CoolingDown {
        retry_at_frame: u32,
        webgl_unavailable_streak: u8,
    },
}

impl PresenterState {
    fn schedule_retry(&mut self, frame_number: u32, webgl_unavailable_streak: u8) {
        *self = Self::CoolingDown {
            retry_at_frame: frame_number.saturating_add(PREVIEW_RUNTIME_RETRY_DELAY_FRAMES),
            webgl_unavailable_streak,
        };
    }

    fn retry_state(&self, frame_number: u32) -> Option<u8> {
        match self {
            Self::Uninitialized {
                webgl_unavailable_streak,
            } => Some(*webgl_unavailable_streak),
            Self::CoolingDown {
                retry_at_frame,
                webgl_unavailable_streak,
            } if frame_number >= *retry_at_frame => Some(*webgl_unavailable_streak),
            Self::CoolingDown { .. } | Self::Ready { .. } => None,
        }
    }

    fn ensure_runtime(
        &mut self,
        canvas: &web_sys::HtmlCanvasElement,
        frame: &CanvasFrame,
        smooth_scaling: bool,
        presented: Option<&PresentedHook>,
    ) -> bool {
        let Some(webgl_unavailable_streak) = self.retry_state(frame.frame_number) else {
            return matches!(self, Self::Ready { .. });
        };

        match PreviewRuntime::new(
            canvas,
            frame,
            webgl_unavailable_streak >= CANVAS2D_FALLBACK_THRESHOLD,
            smooth_scaling,
            presented.cloned(),
        ) {
            Ok(runtime) => {
                let ready_streak = if runtime.preserves_webgl_unavailable_streak() {
                    webgl_unavailable_streak
                } else {
                    0
                };
                *self = Self::Ready {
                    runtime,
                    webgl_unavailable_streak: ready_streak,
                };
                true
            }
            Err(PreviewRuntimeInitError::WebGlUnavailable) => {
                self.schedule_retry(
                    frame.frame_number,
                    webgl_unavailable_streak.saturating_add(1),
                );
                false
            }
            Err(PreviewRuntimeInitError::WebGlInitializationFailed) => {
                self.schedule_retry(frame.frame_number, 0);
                false
            }
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn retire_screen(&mut self, previous: u32, next: Option<u32>) -> bool {
        // A stopped capture sends one black frame numbered 0, or 1 after
        // frame 0. A failed presenter cannot wait for more frames to retry.
        let retry_clear = matches!(next, Some(0 | 1)) && matches!(self, Self::CoolingDown { .. });
        if next.is_some_and(|number| number >= previous) && !retry_clear {
            return false;
        }

        // Keep the working JPEG decoder when the browser already rejected the worker.
        if let Self::Ready { runtime, .. } = self
            && runtime.restart_main_thread_jpeg()
        {
            return true;
        }
        // Drop any outstanding worker and preserve the Canvas2D fallback.
        if let Self::Ready {
            webgl_unavailable_streak,
            ..
        }
        | Self::CoolingDown {
            webgl_unavailable_streak,
            ..
        } = self
        {
            *self = Self::Uninitialized {
                webgl_unavailable_streak: *webgl_unavailable_streak,
            };
        }
        true
    }

    fn mode_label(&self) -> Option<&'static str> {
        match self {
            Self::Ready { runtime, .. } => Some(runtime.mode_label()),
            Self::Uninitialized { .. } | Self::CoolingDown { .. } => None,
        }
    }
}

impl Default for PresenterState {
    fn default() -> Self {
        Self::Uninitialized {
            webgl_unavailable_streak: 0,
        }
    }
}

/// Live canvas preview that paints authoritative canvas pixels from WebSocket frames.
#[component]
pub fn CanvasPreview(
    #[prop(into)] frame: Signal<Option<CanvasFrame>>,
    #[prop(into)] fps: Signal<f32>,
    #[prop(default = false)] show_fps: bool,
    #[prop(default = "Preview".to_string())] fps_label: String,
    #[prop(into)] fps_target: Signal<u32>,
    #[prop(default = "100%".to_string())] max_width: String,
    #[prop(default = "pixelated".to_string())] image_rendering: String,
    /// CSS aspect (`"W / H"`) for a surface whose coordinate space is not
    /// the frame's own, such as the Studio stage or a display face. The main
    /// preview never sets it: its shape always comes from the source.
    #[prop(into, optional)]
    coordinate_aspect: MaybeProp<String>,
    /// How the box sits in its host; see [`PreviewFit`].
    #[prop(default = PreviewFit::FillWidth)]
    fit: PreviewFit,
    #[prop(default = "Live effect canvas preview".to_string())] aria_label: String,
    #[prop(default = true)] register_main_preview_consumer: bool,
    #[prop(default = false)] report_presenter_telemetry: bool,
    #[prop(optional)] consumer_count: Option<WriteSignal<u32>>,
    /// Opt-in host flag for the interactive-injection toggle (spec 71 W4).
    /// When `true` and the shown effect wants interaction, the preview
    /// offers a toggle that forwards pointer/keyboard/wheel input to the
    /// daemon as `input_inject` messages. On the main canvas the shown
    /// effect is the effect of the zone the preview shows, and the
    /// interactive lane renders that zone. Off for passive surfaces
    /// (sidebar mini-preview, pickers, layout ghosts).
    #[prop(default = false)]
    allow_interactive: bool,
    #[prop(default = "main".to_owned())] interactive_preview_id: String,
    /// This surface shows the main composed canvas. Under a Remote bridge it
    /// plays the bridge's video track, or shows a still, instead of `frame`,
    /// since no canvas frames stream over Remote. Other surfaces keep
    /// `frame`.
    #[prop(default = false)]
    main_canvas: bool,
) -> impl IntoView {
    if main_canvas && let Some(remote) = use_context::<RemotePreviewContext>() {
        return view! {
            <RemoteVideoPreview
                context=remote
                max_width=max_width
                coordinate_aspect=coordinate_aspect
                fit=fit
                aria_label=aria_label
                show_fps=show_fps
                fps_label=fps_label
                report_presenter_telemetry=report_presenter_telemetry
            />
        }
        .into_any();
    }
    let canvas_ref = NodeRef::<Canvas>::new();
    let mounted_canvas = Rc::new(RefCell::new(None::<web_sys::HtmlCanvasElement>));
    let latest_frame = Rc::new(RefCell::new(None::<CanvasFrame>));
    let latest_frame_received_at = Rc::new(RefCell::new(None::<f64>));
    let presenter = Rc::new(RefCell::new(PresenterState::default()));
    let presenter_scheduler = Rc::new(RefCell::new(None::<Scheduler>));
    let last_presented_frame = Rc::new(RefCell::new(None::<u32>));
    let last_presented_at = Rc::new(RefCell::new(None::<f64>));
    let skipped_frames = Rc::new(RefCell::new(0_u32));
    let schedule_present: PresentScheduler = Rc::new(RefCell::new(None));
    let presented_fps = RwSignal::new(0.0_f32);
    let runtime_mode = RwSignal::new(None::<&'static str>);
    let last_published_telemetry = Rc::new(RefCell::new(PreviewPresenterTelemetry::default()));
    let last_telemetry_published_at = Rc::new(RefCell::new(None::<f64>));
    let ws = use_context::<WsContext>();
    let effects_ctx = use_context::<EffectsContext>();
    let interactive_preview_id = StoredValue::new(interactive_preview_id);
    let interactive_on = RwSignal::new(false);
    let capture_focused = RwSignal::new(false);
    // The main canvas shows one zone of a multi-zone scene at a time, so
    // interactive mode follows that zone: its effect offers the toggle,
    // and its lane is what the interactive frames show.
    let preview_zone = main_canvas
        .then(use_context::<PreviewZoneContext>)
        .flatten();
    let shown_zone = Memo::new(move |_| preview_zone.and_then(|context| context.zone.get()));
    let interactive_effect_eligible = Memo::new(move |_| {
        allow_interactive
            && effects_ctx.is_some_and(|fx| {
                let effect_id = shown_zone.with(|zone| {
                    fx.zone_effects.with(|zone_effects| {
                        interactive_effect_id(
                            zone.as_deref(),
                            zone_effects,
                            fx.active_effect_id.get().as_deref(),
                        )
                    })
                });
                effect_id.is_some_and(|id| {
                    fx.effects_index.with(|effects| {
                        effects
                            .iter()
                            .find(|entry| entry.effect.id == id)
                            .is_some_and(|entry| effect_wants_interaction(&entry.effect))
                    })
                })
            })
    });
    let interactive_available = Memo::new(move |_| {
        interactive_effect_eligible.get()
            && ws.is_some_and(|ws| ws.interactive_preview_available.get())
    });
    let interactive_requested =
        Signal::derive(move || interactive_available.get() && interactive_on.get());
    let interactive_lifecycle = Memo::new(move |_| {
        ws.and_then(|ws| {
            ws.interactive_preview_lifecycles
                .with(|lifecycles| lifecycles.get(&interactive_preview_id.get_value()).copied())
        })
    });
    let interactive_active = Signal::derive(move || {
        interactive_requested.get()
            && matches!(
                interactive_lifecycle.get(),
                Some(InteractivePreviewLifecycle::Opened { .. })
            )
    });
    let authoritative_frame = frame;
    let frame = Signal::derive(move || {
        if interactive_active.get()
            && let Some(interactive) = ws.and_then(|ws| {
                ws.interactive_preview_frames
                    .with(|frames| frames.get(&interactive_preview_id.get_value()).cloned())
            })
        {
            return Some(interactive);
        }
        authoritative_frame.get()
    });
    let preview_telemetry = use_context::<PreviewTelemetryContext>()
        .filter(|_| report_presenter_telemetry)
        .map(|context| context.set_presenter);
    let smooth_scaling = image_rendering != "pixelated";
    let preview_registered = Arc::new(AtomicBool::new(false));
    let disposed = Arc::new(AtomicBool::new(false));
    // Surfaces showing the main canvas stream count toward its display
    // counters. Display surfaces opt out of the main stream, and screen,
    // web-viewport and interactive frames keep their own numbering.
    let counted_surface = ws
        .filter(|_| register_main_preview_consumer)
        .map(|ws| CountedSurface::new(ws.preview_counters));
    let presented_hook = counted_surface.map(CountedSurface::presented_hook);
    let latest_frame_tag = Rc::new(Cell::new(None::<PreviewTag>));
    let consumer_count = if register_main_preview_consumer {
        consumer_count.or_else(|| ws.map(|ws| ws.set_preview_consumers))
    } else {
        consumer_count
    };

    {
        let mounted_canvas = Rc::clone(&mounted_canvas);
        let latest_frame = Rc::clone(&latest_frame);
        let latest_frame_received_at = Rc::clone(&latest_frame_received_at);
        let presenter = Rc::clone(&presenter);
        let presenter_scheduler_handle = Rc::clone(&presenter_scheduler);
        let last_presented_frame = Rc::clone(&last_presented_frame);
        let last_presented_at = Rc::clone(&last_presented_at);
        let skipped_frames = Rc::clone(&skipped_frames);
        let last_published_telemetry = Rc::clone(&last_published_telemetry);
        let last_telemetry_published_at = Rc::clone(&last_telemetry_published_at);
        let scheduler_disposed = Arc::clone(&disposed);
        let presented_hook = presented_hook.clone();
        let latest_frame_tag = Rc::clone(&latest_frame_tag);

        let scheduler = Scheduler::new(move |frame_info| {
            if scheduler_disposed.load(Ordering::Relaxed) {
                return;
            }

            let raf_time_ms = frame_info.time_ms;

            let Some(canvas_handle) = mounted_canvas.borrow().as_ref().cloned() else {
                return;
            };

            if !canvas_handle.is_connected() {
                presenter.borrow_mut().reset();
                last_presented_frame.borrow_mut().take();
                last_presented_at.borrow_mut().take();
                *skipped_frames.borrow_mut() = 0;
                if show_fps {
                    presented_fps.set(0.0);
                }
                if runtime_mode.get_untracked().is_some() {
                    runtime_mode.set(None);
                }
                *last_telemetry_published_at.borrow_mut() = None;
                *last_published_telemetry.borrow_mut() = PreviewPresenterTelemetry::default();
                if let Some(telemetry) = preview_telemetry {
                    telemetry.set(PreviewPresenterTelemetry::default());
                }
                return;
            }

            let latest_frame_ref = latest_frame.borrow();
            if let Some(frame) = latest_frame_ref.as_ref()
                && Some(frame.frame_number) != *last_presented_frame.borrow()
            {
                let mut presenter_state = presenter.borrow_mut();
                if presenter_state.ensure_runtime(
                    &canvas_handle,
                    frame,
                    smooth_scaling,
                    presented_hook.as_ref(),
                ) {
                    let mode = presenter_state.mode_label();
                    if runtime_mode.get_untracked() != mode {
                        runtime_mode.set(mode);
                    }
                    if let PresenterState::Ready {
                        runtime: presenter,
                        webgl_unavailable_streak,
                    } = &mut *presenter_state
                    {
                        match presenter.render(&canvas_handle, frame, latest_frame_tag.get()) {
                            PreviewRenderOutcome::Presented => {
                                let skipped =
                                    last_presented_frame.borrow().map_or(0, |previous_frame| {
                                        frame
                                            .frame_number
                                            .saturating_sub(previous_frame.saturating_add(1))
                                    });
                                if skipped > 0 {
                                    let mut skipped_total = skipped_frames.borrow_mut();
                                    *skipped_total = skipped_total.saturating_add(skipped);
                                }

                                let next_present_fps = if let Some(previous_presented_at) =
                                    last_presented_at.borrow_mut().replace(raf_time_ms)
                                {
                                    let elapsed_ms = (raf_time_ms - previous_presented_at).max(0.0);
                                    if elapsed_ms > 0.0 {
                                        let max_present_fps = {
                                            let target = fps_target.get_untracked();
                                            if target > 0 { f64::from(target) } else { 120.0 }
                                        };
                                        let instant_fps =
                                            (1000.0 / elapsed_ms).clamp(0.0, max_present_fps);
                                        let previous_fps = f64::from(presented_fps.get_untracked());
                                        let next_fps = if previous_fps <= 0.0 {
                                            instant_fps
                                        } else {
                                            previous_fps * 0.82 + instant_fps * 0.18
                                        }
                                        .clamp(0.0, max_present_fps);
                                        #[allow(clippy::cast_possible_truncation)]
                                        {
                                            next_fps as f32
                                        }
                                    } else {
                                        presented_fps.get_untracked()
                                    }
                                } else {
                                    0.0
                                };
                                if show_fps {
                                    presented_fps.set(next_present_fps);
                                }

                                if let Some(telemetry) = preview_telemetry {
                                    let arrival_to_present_ms = latest_frame_received_at
                                        .borrow()
                                        .map_or(0.0, |received_at_ms| {
                                            (raf_time_ms - received_at_ms).max(0.0)
                                        });
                                    let next_telemetry = PreviewPresenterTelemetry {
                                        runtime_mode: mode,
                                        present_fps: quantize_present_fps(next_present_fps),
                                        arrival_to_present_ms: quantize_arrival_to_present_ms(
                                            arrival_to_present_ms,
                                        ),
                                        skipped_frames: *skipped_frames.borrow(),
                                        last_frame_number: Some(frame.frame_number),
                                    };
                                    let previous_telemetry =
                                        last_published_telemetry.borrow().clone();
                                    let last_published_at_ms =
                                        *last_telemetry_published_at.borrow();
                                    if should_publish_preview_telemetry(
                                        &previous_telemetry,
                                        &next_telemetry,
                                        last_published_at_ms,
                                        raf_time_ms,
                                    ) {
                                        telemetry.set(next_telemetry.clone());
                                        *last_published_telemetry.borrow_mut() = next_telemetry;
                                        *last_telemetry_published_at.borrow_mut() =
                                            Some(raf_time_ms);
                                    }
                                }
                                *last_presented_frame.borrow_mut() = Some(frame.frame_number);
                            }
                            PreviewRenderOutcome::Reinitialize => {
                                let retry_streak = *webgl_unavailable_streak;
                                presenter_state.schedule_retry(frame.frame_number, retry_streak);
                                last_presented_frame.borrow_mut().take();
                            }
                        }
                    }
                }
            }
        });

        let schedule = Rc::new({
            let scheduler = scheduler.clone();
            let disposed = Arc::clone(&disposed);
            move || {
                if !disposed.load(Ordering::Relaxed) {
                    scheduler.schedule();
                }
            }
        });

        presenter_scheduler_handle.borrow_mut().replace(scheduler);
        *schedule_present.borrow_mut() = Some(schedule);
    }

    // Stash the newest frame immediately and queue a single browser-timed present.
    Effect::new({
        let latest_frame = Rc::clone(&latest_frame);
        let latest_frame_received_at = Rc::clone(&latest_frame_received_at);
        let latest_frame_tag = Rc::clone(&latest_frame_tag);
        let schedule_present = Rc::clone(&schedule_present);
        let mounted_canvas = Rc::clone(&mounted_canvas);
        let presenter = Rc::clone(&presenter);
        let last_presented_frame = Rc::clone(&last_presented_frame);
        move |_| {
            let next_frame = frame.get().filter(has_preview_extent);
            let screen_number = |frame: &CanvasFrame| {
                (frame.channel == PreviewFrameChannel::ScreenCanvas).then_some(frame.frame_number)
            };
            let previous = latest_frame.borrow().as_ref().and_then(screen_number);
            let retire = previous.is_some_and(|previous| {
                presenter
                    .borrow_mut()
                    .retire_screen(previous, next_frame.as_ref().and_then(screen_number))
            });
            if retire {
                last_presented_frame.borrow_mut().take();
                // A hidden tab can unsubscribe without another animation
                // frame. Only look up a context after a presenter claimed it.
                if let Some(canvas) = mounted_canvas.borrow().as_ref() {
                    if runtime_mode.get_untracked().is_some()
                        && let Some(bitmap) =
                            hypercolor_leptos_ext::canvas::bitmap_renderer_context(canvas)
                    {
                        use wasm_bindgen::{JsCast, JsValue};
                        // Bitmap renderers retain pixels across resize. The browser
                        // accepts null to discard them, but web-sys types it as ImageBitmap.
                        bitmap.transfer_from_image_bitmap(JsValue::NULL.unchecked_ref());
                    } else {
                        canvas.set_width(0);
                    }
                }
                runtime_mode.set(presenter.borrow().mode_label());
            }
            let has_next_frame = next_frame.is_some();
            let received_at_ms = has_next_frame.then(now_ms);
            latest_frame_tag.set(counted_surface.zip(next_frame.as_ref()).and_then(
                |(surface, next)| {
                    authoritative_frame
                        .with_untracked(|current| surface.tag(next, current.as_ref()))
                },
            ));
            *latest_frame.borrow_mut() = next_frame;
            *latest_frame_received_at.borrow_mut() = received_at_ms;

            if has_next_frame && let Some(schedule) = schedule_present.borrow().as_ref() {
                schedule();
            }
        }
    });

    // If the canvas mounts after frames have already started arriving, present immediately.
    Effect::new({
        let latest_frame = Rc::clone(&latest_frame);
        let schedule_present = Rc::clone(&schedule_present);
        let mounted_canvas = Rc::clone(&mounted_canvas);

        move |_| {
            let Some(canvas_handle) = canvas_ref.get() else {
                mounted_canvas.borrow_mut().take();
                return;
            };
            mounted_canvas.borrow_mut().replace(canvas_handle);

            if latest_frame.borrow().is_some()
                && let Some(schedule) = schedule_present.borrow().as_ref()
            {
                schedule();
            }
        }
    });

    Effect::new({
        let preview_registered = Arc::clone(&preview_registered);
        move |_| {
            if canvas_ref.get().is_some()
                && let Some(counter) = consumer_count
                && !preview_registered.load(Ordering::Relaxed)
            {
                counter.update(|count| *count = count.saturating_add(1));
                preview_registered.store(true, Ordering::Relaxed);
            }
        }
    });

    on_cleanup({
        let preview_registered = Arc::clone(&preview_registered);
        let disposed = Arc::clone(&disposed);
        move || {
            disposed.store(true, Ordering::Relaxed);
            if let Some(counter) = consumer_count
                && preview_registered.load(Ordering::Relaxed)
            {
                counter.update(|count| *count = count.saturating_sub(1));
            }
            if let Some(telemetry) = preview_telemetry {
                telemetry.set(PreviewPresenterTelemetry::default());
            }
            if let Some(surface) = counted_surface {
                surface.release();
            }
        }
    });

    let _ = use_event_listener_with_options(
        canvas_ref,
        Custom::new("webglcontextlost"),
        {
            let presenter = Rc::clone(&presenter);
            let presenter_scheduler = Rc::clone(&presenter_scheduler);
            let last_presented_frame = Rc::clone(&last_presented_frame);
            let last_presented_at = Rc::clone(&last_presented_at);
            let skipped_frames = Rc::clone(&skipped_frames);
            let last_published_telemetry = Rc::clone(&last_published_telemetry);
            let last_telemetry_published_at = Rc::clone(&last_telemetry_published_at);

            move |event: web_sys::Event| {
                event.prevent_default();
                presenter.borrow_mut().reset();
                last_presented_frame.borrow_mut().take();
                last_presented_at.borrow_mut().take();
                *skipped_frames.borrow_mut() = 0;
                if show_fps {
                    presented_fps.set(0.0);
                }
                if runtime_mode.get_untracked().is_some() {
                    runtime_mode.set(None);
                }
                *last_telemetry_published_at.borrow_mut() = None;
                *last_published_telemetry.borrow_mut() = PreviewPresenterTelemetry::default();
                if let Some(telemetry) = preview_telemetry {
                    telemetry.set(PreviewPresenterTelemetry::default());
                }
                if let Some(scheduler) = presenter_scheduler.borrow().as_ref() {
                    scheduler.pause();
                }
            }
        },
        UseEventListenerOptions::default().passive(false),
    );

    let _ = use_event_listener_with_options(
        canvas_ref,
        Custom::new("webglcontextrestored"),
        {
            let presenter = Rc::clone(&presenter);
            let last_presented_frame = Rc::clone(&last_presented_frame);
            let last_presented_at = Rc::clone(&last_presented_at);
            let latest_frame = Rc::clone(&latest_frame);
            let schedule_present = Rc::clone(&schedule_present);
            let skipped_frames = Rc::clone(&skipped_frames);
            let last_published_telemetry = Rc::clone(&last_published_telemetry);
            let last_telemetry_published_at = Rc::clone(&last_telemetry_published_at);

            move |_: web_sys::Event| {
                presenter.borrow_mut().reset();
                last_presented_frame.borrow_mut().take();
                last_presented_at.borrow_mut().take();
                *skipped_frames.borrow_mut() = 0;
                if show_fps {
                    presented_fps.set(0.0);
                }
                if runtime_mode.get_untracked().is_some() {
                    runtime_mode.set(None);
                }
                *last_telemetry_published_at.borrow_mut() = None;
                *last_published_telemetry.borrow_mut() = PreviewPresenterTelemetry::default();
                if let Some(telemetry) = preview_telemetry {
                    telemetry.set(PreviewPresenterTelemetry::default());
                }

                if latest_frame.borrow().is_some()
                    && let Some(schedule) = schedule_present.borrow().as_ref()
                {
                    schedule();
                }
            }
        },
        UseEventListenerOptions::default(),
    );

    // ── Interactive input injection (spec 71 W4) ────────────────────────
    //
    // A control-authorized upstream `input_inject` message carries pointer
    // and keyboard edges; the daemon stamps a per-connection source id and
    // synthesizes releases on socket close. Local held state is released
    // explicitly on blur/visibility-loss/toggle-off/unmount because none
    // of those close the socket.
    let send_input_inject = ws.map(|ws| ws.send_input_inject);
    let open_interactive_preview = ws.map(|ws| ws.open_interactive_preview);
    let close_interactive_preview = ws.map(|ws| ws.close_interactive_preview);
    let requested_interactive_preview = StoredValue::new(None::<(u64, InteractivePreviewRequest)>);
    let held_interactive_shape = StoredValue::new(None::<InteractivePreviewShape>);

    Effect::new(move |_| {
        let requested = interactive_requested.get();
        let generation = ws.map_or(0, |ws| ws.connection_generation.get());
        let fps = fps_target.get().clamp(1, 60);
        let shape = authoritative_frame.with(|current| {
            current
                .as_ref()
                .filter(|frame| has_preview_extent(frame))
                .map(|frame| {
                    InteractivePreviewShape::new(frame.width, frame.height, frame.pixel_format())
                })
        });
        let held_shape = held_interactive_shape.get_value();
        if shape.is_some() {
            held_interactive_shape.set_value(shape);
        }
        let next = shown_zone
            .with(|zone| {
                interactive_preview_id.with_value(|preview_id| {
                    interactive_preview_request(
                        requested,
                        preview_id,
                        zone.as_deref(),
                        fps,
                        shape,
                        held_shape,
                    )
                })
            })
            .map(|request| (generation, request));
        if requested_interactive_preview.with_value(|current| *current == next) {
            return;
        }

        if let Some((_, request)) = next.as_ref()
            && let Some(open) = open_interactive_preview
        {
            open.run(request.clone());
        } else if requested_interactive_preview.with_value(Option::is_some)
            && let Some(close) = close_interactive_preview
        {
            close.run(interactive_preview_id.get_value());
        }
        requested_interactive_preview.set_value(next);
    });

    let pressed_keys = Rc::new(RefCell::new(HashSet::<String>::new()));
    // Held buttons with the pointers holding them. A button stays down in
    // the effect while any pointer holds it, and a pointer that is
    // cancelled or loses capture lets go of only its own buttons.
    let pressed_buttons = Rc::new(RefCell::new(HeldButtons::<InputEdgeButton>::new()));
    let pending_edges = Rc::new(RefCell::new(Vec::<InputInjectEdge>::new()));
    let pending_move = Rc::new(RefCell::new(None::<(f32, f32)>));

    // Coalesce to animation-frame cadence: discrete edges queue in order,
    // the newest move rides along at the end of each flush.
    let inject_scheduler = {
        let pending_edges = Rc::clone(&pending_edges);
        let pending_move = Rc::clone(&pending_move);
        let disposed = Arc::clone(&disposed);
        Scheduler::new(move |_| {
            if disposed.load(Ordering::Relaxed) {
                return;
            }
            let mut edges = pending_edges.borrow_mut().split_off(0);
            if let Some((nx, ny)) = pending_move.borrow_mut().take() {
                edges.push(InputInjectEdge::Move { nx, ny });
            }
            if !edges.is_empty()
                && let Some(send) = send_input_inject
            {
                send.run((interactive_preview_id.get_value(), edges));
            }
        })
    };
    let queue_edge = Rc::new({
        let pending_edges = Rc::clone(&pending_edges);
        let scheduler = inject_scheduler.clone();
        move |edge: InputInjectEdge| {
            pending_edges.borrow_mut().push(edge);
            scheduler.schedule();
        }
    });
    // Flush everything still pending plus a release edge for every held
    // key and button, bypassing the rAF scheduler — blur and visibility
    // loss can precede throttled frames.
    let release_all_inputs = Rc::new({
        let pressed_keys = Rc::clone(&pressed_keys);
        let pressed_buttons = Rc::clone(&pressed_buttons);
        let pending_edges = Rc::clone(&pending_edges);
        let pending_move = Rc::clone(&pending_move);
        move || {
            let mut edges = pending_edges.borrow_mut().split_off(0);
            if let Some((nx, ny)) = pending_move.borrow_mut().take() {
                edges.push(InputInjectEdge::Move { nx, ny });
            }
            for key in pressed_keys.borrow_mut().drain() {
                edges.push(InputInjectEdge::Key {
                    key,
                    state: InputEdgeState::Released,
                });
            }
            for button in pressed_buttons.borrow_mut().release_all() {
                edges.push(InputInjectEdge::Button {
                    button,
                    state: InputEdgeState::Released,
                });
            }
            if !edges.is_empty()
                && let Some(send) = send_input_inject
            {
                send.run((interactive_preview_id.get_value(), edges));
            }
        }
    });

    // Switching to a non-interactive effect (or losing the host gate)
    // resets the toggle so it never sticks on across effect swaps.
    Effect::new(move |_| {
        if !interactive_effect_eligible.get() && interactive_on.get_untracked() {
            interactive_on.set(false);
        }
    });
    Effect::new(move |_| {
        if matches!(
            interactive_lifecycle.get(),
            Some(InteractivePreviewLifecycle::Rejected)
        ) && interactive_on.get_untracked()
        {
            interactive_on.set(false);
        }
    });
    // Turning capture off — by toggle, effect swap, or gate loss —
    // releases held inputs and drops canvas focus.
    Effect::new({
        let release_all = Rc::clone(&release_all_inputs);
        move |_| {
            if !interactive_active.get() {
                release_all();
                capture_focused.set(false);
                if let Some(canvas) = canvas_ref.get_untracked() {
                    let _ = canvas.blur();
                }
            }
        }
    });

    let _ = use_event_listener(use_document(), Custom::new("visibilitychange"), {
        let release_all = Rc::clone(&release_all_inputs);
        move |_: web_sys::Event| {
            if browser_document().is_some_and(|doc| doc.hidden()) {
                release_all();
            }
        }
    });

    // `on_cleanup` demands `Send + Sync`; `StoredValue::new_local` keeps
    // the `Rc`-flavored release closure and scheduler reachable from it
    // (same pattern as the modal's focus restore).
    let interactive_release: StoredValue<Rc<dyn Fn()>, LocalStorage> =
        StoredValue::new_local(Rc::clone(&release_all_inputs) as Rc<dyn Fn()>);
    let interactive_scheduler = StoredValue::new_local(inject_scheduler.clone());
    on_cleanup(move || {
        interactive_release.with_value(|release| release());
        interactive_scheduler.with_value(Scheduler::pause);
        if requested_interactive_preview.with_value(Option::is_some)
            && let Some(close) = close_interactive_preview
        {
            close.run(interactive_preview_id.get_value());
        }
    });

    // Forward button edges to the effect in the order `HeldButtons` gives.
    let forward_button_edges = Rc::new({
        let queue_edge = Rc::clone(&queue_edge);
        move |edges: Vec<ButtonEdge<InputEdgeButton>>| {
            for edge in edges {
                let (button, state) = match edge {
                    ButtonEdge::Pressed(button) => (button, InputEdgeState::Pressed),
                    ButtonEdge::Released(button) => (button, InputEdgeState::Released),
                };
                queue_edge(InputInjectEdge::Button { button, state });
            }
        }
    });

    // Bring a pointer's held buttons in line with an event's `buttons`
    // mask. A mouse or pen that adds or drops a button while another stays
    // held reports it as a `pointermove`, so presses and moves reconcile
    // from the mask. Moves count only for a pointer whose press this canvas
    // accepted, so dragging in from outside, or a contact that began while
    // interactive input was off, presses nothing.
    let reconcile_buttons = Rc::new({
        let pressed_buttons = Rc::clone(&pressed_buttons);
        let forward = Rc::clone(&forward_button_edges);
        move |ev: &web_sys::PointerEvent, pressing: bool| {
            let pointer_id = ev.pointer_id();
            let held = InputEdgeButton::held_in(ev.buttons());
            let edges = if pressing {
                // The pressed button counts even where `buttons` lags.
                let pressed = InputEdgeButton::from_pointer_button(ev.button());
                pressed_buttons
                    .borrow_mut()
                    .press(pointer_id, held.chain(pressed))
            } else {
                pressed_buttons.borrow_mut().track(pointer_id, held)
            };
            forward(edges);
        }
    });

    // A press ends on release, or without one when the browser takes the
    // pointer or capture moves elsewhere. It must not leave a button held
    // in the effect. Only that pointer's buttons go; another pointer may
    // still be holding its own.
    let release_pressed_buttons = Rc::new({
        let pressed_buttons = Rc::clone(&pressed_buttons);
        let forward = Rc::clone(&forward_button_edges);
        move |pointer_id: i32| {
            if !interactive_active.get_untracked() {
                return;
            }
            let edges = pressed_buttons.borrow_mut().lift(pointer_id);
            forward(edges);
        }
    });

    let canvas_style = format!("image-rendering: {image_rendering}; object-fit: contain;");
    // Staged: the dimension memo tracks the (up to 60 Hz) frame stream but
    // dedupes to actual size changes, so the style memo below only
    // re-formats when the source is genuinely resized.
    let frame_dimensions = Memo::new(move |_| {
        frame.with(|frame| {
            frame
                .as_ref()
                .map(|frame| (frame.width.max(1), frame.height.max(1)))
        })
    });
    // Before the first frame the box takes the render canvas's shape, which
    // every LED zone shares, so the picture does not jump when it arrives.
    let expected_source = crate::render_canvas::use_render_canvas_size();
    let source_size =
        Memo::new(move |_| preview_source_size(frame_dimensions.get(), expected_source.get()));
    let box_style = Memo::new(move |_| {
        let aspect = coordinate_aspect
            .get()
            .unwrap_or_else(|| crate::render_canvas::aspect_ratio_css(source_size.get()));
        preview_box_style(fit, &aspect, &max_width)
    });
    let (host_class, host_style) = match fit {
        PreviewFit::Contain => (CONTAIN_HOST_CLASS, CONTAIN_HOST_STYLE),
        PreviewFit::FillWidth => ("contents", ""),
    };

    view! {
        <div class=host_class style=host_style>
        <div
            class="relative bg-black"
            style=move || box_style.get()
            data-preview-runtime=move || runtime_mode.get().unwrap_or("pending")
            data-preview-fit=fit.as_str()
            data-preview-source=move || preview_source_label(source_size.get())
        >
            <canvas
                node_ref=canvas_ref
                class="w-full h-full block bg-black"
                class:cursor-crosshair=move || interactive_active.get()
                // Interactive input owns the canvas: a touch drag steers the
                // effect instead of scrolling the page.
                class:touch-none=move || interactive_active.get()
                style=canvas_style
                role=move || if interactive_active.get() { "application" } else { "img" }
                aria-label={
                    let aria_label = aria_label.clone();
                    move || if interactive_active.get() {
                        format!(
                            "{aria_label} — interactive mode on: click to focus, \
                             then pointer, keyboard, and wheel input drives the effect"
                        )
                    } else {
                        aria_label.clone()
                    }
                }
                tabindex=move || interactive_active.get().then_some("0")
                on:pointermove={
                    let pending_move = Rc::clone(&pending_move);
                    let scheduler = inject_scheduler.clone();
                    let reconcile = Rc::clone(&reconcile_buttons);
                    move |ev| {
                        if !interactive_active.get_untracked() {
                            return;
                        }
                        reconcile(&ev, false);
                        let Some(canvas) = canvas_ref.get_untracked() else {
                            return;
                        };
                        let rect = canvas.get_bounding_client_rect();
                        let Some((nx, ny)) = normalized_canvas_position(
                            f64::from(ev.client_x()),
                            f64::from(ev.client_y()),
                            rect.left(),
                            rect.top(),
                            rect.width(),
                            rect.height(),
                        ) else {
                            return;
                        };
                        pending_move.borrow_mut().replace((nx, ny));
                        scheduler.schedule();
                    }
                }
                on:pointerdown={
                    let reconcile = Rc::clone(&reconcile_buttons);
                    move |ev| {
                        if !interactive_active.get_untracked() {
                            return;
                        }
                        ev.prevent_default();
                        if let Some(canvas) = canvas_ref.get_untracked() {
                            let _ = canvas.focus();
                            let _ = canvas.set_pointer_capture(ev.pointer_id());
                        }
                        reconcile(&ev, true);
                    }
                }
                on:pointerup={
                    let release_buttons = Rc::clone(&release_pressed_buttons);
                    move |ev: web_sys::PointerEvent| release_buttons(ev.pointer_id())
                }
                on:pointercancel={
                    let release_buttons = Rc::clone(&release_pressed_buttons);
                    move |ev: web_sys::PointerEvent| release_buttons(ev.pointer_id())
                }
                // Capture also ends after every pointerup; by then that
                // pointer's buttons are released and this finds nothing.
                on:lostpointercapture={
                    let release_buttons = Rc::clone(&release_pressed_buttons);
                    move |ev: web_sys::PointerEvent| release_buttons(ev.pointer_id())
                }
                on:contextmenu=move |ev| {
                    if interactive_active.get_untracked() {
                        ev.prevent_default();
                    }
                }
                on:keydown={
                    let pressed_keys = Rc::clone(&pressed_keys);
                    let queue_edge = Rc::clone(&queue_edge);
                    move |ev| {
                        if !interactive_active.get_untracked() {
                            return;
                        }
                        // Captured typing must never reach the shell's
                        // global shortcuts (Ctrl+K palette, `/` search,
                        // Ctrl+digit nav) — the shell listens on a
                        // wrapping div, so stopping propagation here is
                        // the whole coordination contract.
                        ev.stop_propagation();
                        if ev.key() == "Escape" {
                            ev.prevent_default();
                            if let Some(canvas) = canvas_ref.get_untracked() {
                                let _ = canvas.blur();
                            }
                            return;
                        }
                        let Some(key) = canonical_injection_key(&ev.code()) else {
                            return;
                        };
                        ev.prevent_default();
                        let state = if ev.repeat() {
                            InputEdgeState::Repeated
                        } else {
                            pressed_keys.borrow_mut().insert(key.clone());
                            InputEdgeState::Pressed
                        };
                        queue_edge(InputInjectEdge::Key { key, state });
                    }
                }
                on:keyup={
                    let pressed_keys = Rc::clone(&pressed_keys);
                    let queue_edge = Rc::clone(&queue_edge);
                    move |ev| {
                        if !interactive_active.get_untracked() {
                            return;
                        }
                        ev.stop_propagation();
                        let Some(key) = canonical_injection_key(&ev.code()) else {
                            return;
                        };
                        ev.prevent_default();
                        pressed_keys.borrow_mut().remove(&key);
                        queue_edge(InputInjectEdge::Key {
                            key,
                            state: InputEdgeState::Released,
                        });
                    }
                }
                on:wheel={
                    let queue_edge = Rc::clone(&queue_edge);
                    move |ev| {
                        if !interactive_active.get_untracked() {
                            return;
                        }
                        ev.prevent_default();
                        ev.stop_propagation();
                        if let Some(edge) =
                            wheel_scroll_edge(ev.delta_x(), ev.delta_y(), ev.delta_mode())
                        {
                            queue_edge(edge);
                        }
                    }
                }
                on:focus=move |_| {
                    if interactive_active.get_untracked() {
                        capture_focused.set(true);
                    }
                }
                on:blur={
                    let release_all = Rc::clone(&release_all_inputs);
                    move |_| {
                        capture_focused.set(false);
                        release_all();
                    }
                }
            />

            // Interactive-mode chrome: toggle button (top-left), focus glow
            // ring, and a capture-state hint chip. Rendered only while the
            // shown effect wants interaction, so passive effects keep a
            // clean frame.
            {move || interactive_available.get().then(|| view! {
                <button
                    type="button"
                    class=move || if interactive_active.get() {
                        "absolute top-2 left-2 z-20 p-1.5 rounded-lg backdrop-blur-sm border \
                         transition-colors duration-200 btn-press \
                         bg-accent/20 border-accent-muted text-accent"
                    } else {
                        "absolute top-2 left-2 z-20 p-1.5 rounded-lg backdrop-blur-sm border \
                         transition-colors duration-200 btn-press \
                         bg-black/45 border-edge-subtle/60 text-fg-secondary \
                         hover:text-fg-primary hover:bg-black/65 hover:border-edge-default"
                    }
                    title=move || if interactive_active.get() {
                        "Stop driving the effect from the preview"
                    } else {
                        "Drive the effect with preview clicks, keys, and wheel input"
                    }
                    aria-label=move || if interactive_active.get() {
                        "Disable interactive preview input"
                    } else {
                        "Enable interactive preview input"
                    }
                    aria-pressed=move || interactive_active.get().to_string()
                    on:click=move |ev| {
                        ev.stop_propagation();
                        interactive_on.update(|on| *on = !*on);
                    }
                >
                    <Icon icon=LuMousePointerClick width="13px" height="13px" />
                </button>

                {move || interactive_active.get().then(|| view! {
                    <div
                        class="absolute inset-0 pointer-events-none z-10"
                        style=move || capture_focused.get().then_some(
                            "box-shadow: inset 0 0 0 2px var(--glow-focus), \
                             inset 0 0 12px var(--glow-focus-soft)"
                        )
                    />
                    <div class="absolute top-2 left-1/2 -translate-x-1/2 z-20 pointer-events-none \
                                px-2 py-0.5 rounded-full bg-black/60 backdrop-blur-sm \
                                text-micro font-mono uppercase tracking-wider">
                        {move || if capture_focused.get() {
                            view! { <span class="text-accent">"Input live — Esc releases"</span> }
                                .into_any()
                        } else {
                            view! { <span class="text-fg-tertiary">"Click canvas to capture input"</span> }
                                .into_any()
                        }}
                    </div>
                })}
            })}
            {if show_fps {
                Some(view! {
                    <div class="absolute top-2 right-2 bg-black/70 backdrop-blur-sm px-2 py-0.5 rounded text-caption font-mono text-fg-tertiary
                                transition-opacity duration-300 animate-enter-fade">
                        {move || {
                            let target = fps_target.get();
                            let mode = runtime_mode.get().unwrap_or("pending");
                            let display_fps = {
                                let present = presented_fps.get();
                                if present > 0.0 { present } else { fps.get() }
                            };
                            if target > 0 {
                                format!("{fps_label} {:.0}/{target} fps [{mode}]", display_fps)
                            } else {
                                format!("{fps_label} {:.0} fps [{mode}]", display_fps)
                            }
                        }}
                    </div>
                })
            } else {
                None
            }}
        </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::{CANVAS2D_FALLBACK_THRESHOLD, PresenterState};

    #[test]
    fn a_screen_clear_bypasses_cooldown_and_preserves_the_fallback() {
        for (previous, clear) in [(123, 0), (0, 1)] {
            let mut presenter = PresenterState::default();
            presenter.schedule_retry(previous, CANVAS2D_FALLBACK_THRESHOLD);
            assert_eq!(presenter.retry_state(clear), None);
            assert!(presenter.retire_screen(previous, Some(clear)));
            assert_eq!(
                presenter.retry_state(clear),
                Some(CANVAS2D_FALLBACK_THRESHOLD)
            );
        }
    }

    #[test]
    fn screen_disappearance_and_rewind_retire_the_picture_but_normal_progress_does_not() {
        let mut presenter = PresenterState::default();
        assert!(!presenter.retire_screen(0, Some(1)));
        assert!(!presenter.retire_screen(123, Some(124)));
        assert!(presenter.retire_screen(123, Some(0)));
        presenter.schedule_retry(123, 1);
        assert!(!presenter.retire_screen(123, Some(124)));
        assert_eq!(presenter.retry_state(124), None);
        assert!(presenter.retire_screen(124, None));
        assert_eq!(presenter.retry_state(1), Some(1));
    }
}
