//! Auto-generated control panel: widgets from `ControlDefinition` metadata.
//!
//! Each control shows its live value, or the definition's default until
//! there is one. [`arrange`] decides order and grouping from the definitions
//! alone, and the groups flow into as many columns as the panel has room
//! for.

use leptos::ev;
use leptos::prelude::*;
use leptos_use_event_listener::{UseEventListenerOptions, use_event_listener_with_options};
use serde_json::json;
use std::collections::HashMap;

use hypercolor_leptos_ext::events::{document as browser_document, target_closest, window};
use hypercolor_leptos_ext::prelude::{
    viewport_height as browser_viewport_height, viewport_width as browser_viewport_width,
};
use hypercolor_types::canvas::{LinearRgba, Rgb, linear_to_srgb};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{ControlDefinition, ControlKind, ControlType, PreviewSource};
use hypercolor_types::viewport::ViewportRect;

use crate::app::WsContext;
use crate::components::color_wheel::color_wheel_drag_active;
use crate::components::locked_edits::while_mounted;
use crate::components::section_label::{LabelSize, LabelTone, label_class};

pub mod arrange;
mod boolean;
pub mod capture_group;
mod color;
mod enum_select;
mod number;
mod sensor;
mod text;
mod viewport_picker;

use arrange::{Group, Row, WideControl, arrange};
use viewport_picker::{UrlInputBinding, ViewportPicker};

// ── Palette / section colors ─────────────────────────────────────────

/// Quick-pick swatches for the color picker.
///
/// These must remain as literal hex strings because the active-swatch detection
/// compares against normalized hex from the live color signal (see `color.rs`).
/// Using CSS `var(...)` here would break equality and leave swatches un-highlighted.
/// The values intentionally mirror the SilkCircuit token palette:
///   `#6000fc` — deep purple (no token)
///   `#e135ff` — `var(--color-accent)`
///   `#ff6ac1` — `var(--color-coral)`
///   `#80ffea` — `var(--color-cyan)`
///   `#f1fa8c` — `var(--color-status-warning)`
///   `#50fa7b` — `var(--color-status-success)`
///   `#82aaff` — `var(--color-status-info)`
///   `#ffffff` — pure white
///   `#ff8c42` — warm orange (no token)
///   `#0a0910` — near-black surface (no token)
pub(super) const QUICK_COLOR_SWATCHES: [&str; 10] = [
    "#6000fc", "#e135ff", "#ff6ac1", "#80ffea", "#f1fa8c", "#50fa7b", "#82aaff", "#ffffff",
    "#ff8c42", "#0a0910",
];

/// How a panel's controls flow into columns as it gets wider.
pub(super) const COLUMNS: &str = "columns-1 gap-x-6 @min-[372px]:columns-2 @min-[700px]:columns-3";

/// The label of a control, wherever it sits.
pub(super) const LABEL: &str = "min-w-0 truncate text-xs text-fg-secondary";

/// A field inside a control: a text box or the closed part of a dropdown.
pub(super) const FIELD: &str =
    "border border-edge-subtle bg-surface-sunken px-2.5 py-1.5 text-xs text-fg-primary";

/// A label with a field beside it. In a column too narrow for both, the
/// field takes a line of its own. Rows of one column agree on where the
/// field starts.
pub(super) const FIELD_ROW: &str = "flex flex-wrap items-center gap-x-2 gap-y-1 py-1";
pub(super) const FIELD_ROW_LABEL: &str = "flex-[2_1_38%]";
pub(super) const FIELD_ROW_FIELD: &str = "min-w-0 flex-[3_1_124px]";

/// Shared by every widget of one panel.
#[derive(Clone, Copy)]
struct Panel {
    values: Signal<HashMap<String, ControlValue>>,
    on_change: Callback<(String, serde_json::Value)>,
    /// The color picker that is open, by control id.
    open_picker: RwSignal<Option<String>>,
}

impl Panel {
    /// A control's live value.
    fn value(self, control: &ControlDefinition) -> Signal<ControlValue> {
        let id = control.control_id().to_owned();
        let default = control.default_value.clone();
        Signal::derive(move || {
            self.values
                .with(|values| values.get(&id).cloned())
                .unwrap_or_else(|| default.clone())
        })
    }
}

/// Auto-generated control panel for the active effect.
#[component]
pub fn ControlPanel(
    #[prop(into)] controls: Signal<Vec<ControlDefinition>>,
    #[prop(into)] control_values: Signal<HashMap<String, ControlValue>>,
    #[prop(into)] accent_rgb: Signal<String>,
    #[prop(into)] on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let panel = Panel {
        values: control_values,
        on_change: while_mounted(on_change),
        open_picker: RwSignal::new(None),
    };

    // Built from the definitions only, NOT from `control_values`: a value
    // change must never tear the widgets down under the pointer editing
    // them. The accent changes only with the effect.
    let arranged = Memo::new(move |_| (arrange(controls.get()), accent_rgb.get()));

    view! {
        <div class="@container" data-control-panel="">
            <Show when=move || panel.open_picker.with(Option::is_some)>
                <ColorPickerDismissHandlers open_picker=panel.open_picker />
            </Show>
            {move || {
                let (arrangement, accent) = arranged.get();
                let named = arrangement.groups.len() > 1;
                if arrangement.groups.is_empty() && arrangement.wide.is_empty() {
                    return view! {
                        <p class="py-4 text-center text-xs text-fg-tertiary">
                            "Nothing to adjust on this one."
                        </p>
                    }
                        .into_any();
                }
                let wide = arrangement
                    .wide
                    .into_iter()
                    .map(|control| render_region(panel, control, accent.clone()))
                    .collect_view();
                let groups = arrangement
                    .groups
                    .into_iter()
                    .map(|group| render_section(panel, group, named, &accent))
                    .collect_view();
                view! {
                    {wide}
                    <div class=COLUMNS>{groups}</div>
                }
                    .into_any()
            }}
        </div>
    }
}

fn render_section(panel: Panel, group: Group, named: bool, accent: &str) -> impl IntoView {
    let whole = group.stays_whole();
    let heading = group.name.filter(|_| named);
    let label = heading.clone();
    let rows = group
        .rows
        .into_iter()
        .map(|row| {
            let row = match row {
                Row::Colors(colors) => render_colors(panel, colors).into_any(),
                Row::Control(control) => render_control(panel, &control, accent),
            };
            view! { <div class="break-inside-avoid">{row}</div> }
        })
        .collect_view();
    view! {
        <div
            class="pb-2"
            class=("break-inside-avoid", whole)
            role=label.is_some().then_some("group")
            aria-label=label
        >
            {heading.map(|heading| view! {
                <h4 class=format!(
                    "break-after-avoid pb-0.5 pt-1 {}",
                    label_class(LabelSize::Micro, LabelTone::Default),
                )>{heading}</h4>
            })}
            {rows}
        </div>
    }
}

fn render_colors(panel: Panel, colors: Vec<ControlDefinition>) -> impl IntoView {
    view! {
        <div class="flex flex-wrap gap-1.5 py-1.5">
            {colors
                .into_iter()
                .map(|control| {
                    let value = panel.value(&control);
                    color::render_color_picker(
                        control.name,
                        control.id,
                        control.tooltip,
                        value,
                        panel.on_change,
                        panel.open_picker,
                    )
                })
                .collect_view()}
        </div>
    }
}

#[component]
fn ColorPickerDismissHandlers(open_picker: RwSignal<Option<String>>) -> impl IntoView {
    install_click_outside_handler(open_picker);
    install_scroll_close_handler_for_picker(open_picker);
}

#[component]
pub fn ControlDropdownDismissHandlers(
    class_name: String,
    is_open: ReadSignal<bool>,
    set_open: WriteSignal<bool>,
) -> impl IntoView {
    install_control_dropdown_outside_handler(class_name.clone(), is_open, set_open);
    install_scroll_close_handler(class_name, is_open, set_open);
}

/// One control that takes a row, by its type.
fn render_control(panel: Panel, control: &ControlDefinition, accent: &str) -> AnyView {
    let name = control.name.clone();
    let id = control.control_id().to_owned();
    let tooltip = control.tooltip.clone();
    let value = panel.value(control);
    let on_change = panel.on_change;

    match control.control_type {
        ControlType::Slider => number::render_slider(
            control,
            name,
            id,
            tooltip,
            accent.to_owned(),
            value,
            on_change,
        )
        .into_any(),
        ControlType::Toggle => {
            boolean::render_toggle(name, id, tooltip, value, on_change).into_any()
        }
        ControlType::Dropdown => {
            enum_select::render_dropdown(control, name, id, tooltip, value, on_change).into_any()
        }
        ControlType::TextInput | ControlType::Asset => {
            if matches!(control.kind, ControlKind::Sensor) {
                sensor::render_sensor_dropdown(name, id, tooltip, value, on_change).into_any()
            } else {
                text::render_text_input(name, id, tooltip, value, on_change).into_any()
            }
        }
        // No effect declares one yet, and there is no editor for it.
        ControlType::GradientEditor => view! {
            <div class="flex items-center justify-between gap-2 py-1.5 text-xs text-fg-tertiary">
                <span class="truncate">{name}</span>
                <span class="shrink-0">"Set by the effect"</span>
            </div>
        }
        .into_any(),
        // `arrange` hands these to `render_colors` and `render_region`.
        ControlType::ColorPicker | ControlType::Rect => ().into_any(),
    }
}

/// A region picked on a live picture.
fn render_region(panel: Panel, control: WideControl, accent_rgb: String) -> impl IntoView {
    let WideControl { region, url } = control;
    let ws = use_context::<WsContext>();
    let value = panel.value(&region);
    let rect_value = Signal::derive(move || match value.get() {
        ControlValue::Rect(rect) => ViewportRect::new(rect.x, rect.y, rect.width, rect.height),
        _ => ViewportRect::full(),
    });
    let preview_source = region.preview_source;
    let preview_frame = Signal::derive(move || {
        ws.and_then(|ctx| match preview_source {
            Some(PreviewSource::ScreenCapture) => ctx.screen_canvas_frame.get(),
            Some(PreviewSource::WebViewport) => ctx.web_viewport_canvas_frame.get(),
            Some(PreviewSource::EffectCanvas) => ctx.canvas_frame.get(),
            None => None,
        })
    });
    let preview_consumer_count = ws.and_then(|ctx| match preview_source {
        Some(PreviewSource::ScreenCapture) => Some(ctx.set_screen_preview_consumers),
        Some(PreviewSource::WebViewport) => Some(ctx.set_web_viewport_preview_consumers),
        Some(PreviewSource::EffectCanvas) => Some(ctx.set_preview_consumers),
        None => None,
    });
    let url_input = url.map(|url| {
        let text = |value: &ControlValue| match value {
            ControlValue::Text(text) | ControlValue::Enum(text) => text.clone(),
            _ => String::new(),
        };
        let placeholder = text(&url.default_value);
        let value = panel.value(&url);
        let id = url.control_id().to_owned();
        UrlInputBinding {
            label: url.name,
            value: Signal::derive(move || value.with(text)),
            placeholder,
            on_commit: Callback::new(move |next: String| {
                panel.on_change.run((id.clone(), json!(next)));
            }),
        }
    });

    view! {
        <ViewportPicker
            control_id=region.id
            label=region.name
            value=rect_value
            on_change=panel.on_change
            preview_source=preview_frame
            preview_consumer_count=preview_consumer_count
            main_canvas=matches!(preview_source, Some(PreviewSource::EffectCanvas))
            accent_rgb=accent_rgb
            aspect_lock=region.aspect_lock
            url_input=url_input
        />
    }
}

/// Install a window-level pointerdown listener that closes the color picker
/// when a press lands outside its popover and the button that opened it, or
/// Escape is pressed.
///
/// Outside-press dismissal listens for `pointerdown`, never `mousedown`:
/// drag surfaces cancel `pointerdown`, which suppresses the compatibility
/// `mousedown`, and a touch only produces one after the finger lifts.
fn install_click_outside_handler(open_picker: RwSignal<Option<String>>) {
    let Some(win) = window() else {
        return;
    };

    let _ = use_event_listener_with_options(
        win.clone(),
        ev::pointerdown,
        move |ev: leptos::ev::PointerEvent| {
            // A second finger landing outside must not unmount the wheel
            // under a drag the first finger is still making.
            if color_wheel_drag_active() {
                return;
            }
            let inside = ev.target().is_some_and(|target| {
                target_closest(Some(target), ".color-picker-popover, [data-color-trigger]")
            });

            if !inside {
                open_picker.set(None);
            }
        },
        UseEventListenerOptions::default().capture(true),
    );
    let _ = use_event_listener_with_options(
        win,
        ev::keydown,
        move |ev: leptos::ev::KeyboardEvent| {
            if ev.key() == "Escape" {
                ev.prevent_default();
                ev.stop_propagation();
                open_picker.set(None);
            }
        },
        UseEventListenerOptions::default().capture(true),
    );
}

/// Install a one-time document-level pointerdown listener that closes a
/// specific control dropdown when a press lands outside its container. See
/// [`install_click_outside_handler`] for why this is not `mousedown`.
pub(super) fn install_control_dropdown_outside_handler(
    class_name: String,
    is_open: ReadSignal<bool>,
    set_open: WriteSignal<bool>,
) {
    let Some(doc) = browser_document() else {
        return;
    };
    let selector = format!(".{class_name}");
    let _ = use_event_listener_with_options(
        doc,
        ev::pointerdown,
        move |ev: leptos::ev::PointerEvent| {
            if !is_open.get_untracked() {
                return;
            }
            let inside = ev
                .target()
                .is_some_and(|target| target_closest(Some(target), &selector));

            if !inside {
                set_open.set(false);
            }
        },
        UseEventListenerOptions::default().capture(true),
    );
}

/// Close a dropdown when any ancestor scrolls. The menu is portaled and uses
/// viewport-relative positioning, so external scrolling should dismiss it
/// rather than leaving it visually detached from the trigger. Scrolls that
/// originate inside the dropdown's own subtree (matched by `class_name`,
/// which is set on both the trigger wrapper and the portaled panel) are
/// ignored — otherwise scrolling the options list would close the menu.
pub(super) fn install_scroll_close_handler(
    class_name: String,
    is_open: ReadSignal<bool>,
    set_open: WriteSignal<bool>,
) {
    let Some(win) = window() else {
        return;
    };
    let selector = format!(".{class_name}");

    // Use capture phase to catch scroll events from any descendant.
    let _ = use_event_listener_with_options(
        win,
        ev::scroll,
        move |ev: web_sys::Event| {
            if !is_open.get_untracked() {
                return;
            }
            let inside = ev
                .target()
                .is_some_and(|target| target_closest(Some(target), &selector));
            if inside {
                return;
            }
            set_open.set(false);
        },
        UseEventListenerOptions::default()
            .capture(true)
            .passive(true),
    );
}

/// A box on screen, in viewport pixels.
#[derive(Clone, Copy)]
struct Edges {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

const PICKER_WIDTH: f64 = 252.0;
/// The picker's height, near enough to tell whether it fits.
const PICKER_HEIGHT: f64 = 332.0;
const PICKER_MARGIN: f64 = 8.0;

/// Where the color picker opens for the chip at `chip`, as a style.
///
/// Under the chip where it fits. Otherwise beside the panel, whose left edge
/// is `panel_left`: the picture the color belongs to usually sits above the
/// controls, and a picker over it would hide the change being made. Above
/// the chip is what a narrow screen has left.
fn color_picker_style(chip: Edges, panel_left: f64, (width, height): (f64, f64)) -> String {
    let within = |start: f64, size: f64, room: f64| {
        start.clamp(
            PICKER_MARGIN,
            (room - size - PICKER_MARGIN).max(PICKER_MARGIN),
        )
    };
    let centered = within(
        f64::midpoint(chip.left, chip.right) - PICKER_WIDTH / 2.0,
        PICKER_WIDTH,
        width,
    );
    let beside = panel_left - PICKER_MARGIN - PICKER_WIDTH;
    let place = if height - chip.bottom >= PICKER_HEIGHT + 2.0 * PICKER_MARGIN {
        format!("left: {centered}px; top: {}px", chip.bottom + PICKER_MARGIN)
    } else if beside >= PICKER_MARGIN {
        let top = within(
            f64::midpoint(chip.top, chip.bottom) - PICKER_HEIGHT / 2.0,
            PICKER_HEIGHT,
            height,
        );
        format!("left: {beside}px; top: {top}px")
    } else if chip.top >= height - chip.bottom {
        format!(
            "left: {centered}px; bottom: {}px",
            height - chip.top + PICKER_MARGIN
        )
    } else {
        format!("left: {centered}px; top: {}px", chip.bottom + PICKER_MARGIN)
    };
    format!("{place}; width: {PICKER_WIDTH}px")
}

/// [`color_picker_style`] for a mounted chip.
pub(super) fn color_picker_panel_style(chip: Option<web_sys::HtmlButtonElement>) -> String {
    let Some(chip) = chip else {
        return String::new();
    };
    let rect = chip.get_bounding_client_rect();
    let panel_left = chip
        .closest("[data-control-panel]")
        .ok()
        .flatten()
        .map_or(0.0, |panel| panel.get_bounding_client_rect().left());
    color_picker_style(
        Edges {
            left: rect.left(),
            top: rect.top(),
            right: rect.right(),
            bottom: rect.bottom(),
        },
        panel_left,
        (
            browser_viewport_width(1024.0),
            browser_viewport_height(768.0),
        ),
    )
}

/// Close the color picker popover on any ancestor scroll, for the reason
/// `install_scroll_close_handler` gives.
fn install_scroll_close_handler_for_picker(open_picker: RwSignal<Option<String>>) {
    let Some(win) = window() else {
        return;
    };

    let _ = use_event_listener_with_options(
        win,
        ev::scroll,
        move |_: web_sys::Event| {
            if !color_wheel_drag_active() {
                open_picker.set(None);
            }
        },
        UseEventListenerOptions::default()
            .capture(true)
            .passive(true),
    );
}

pub fn dropdown_panel_style(trigger: Option<web_sys::HtmlButtonElement>) -> String {
    trigger
        .map(|el| {
            let rect = el.get_bounding_client_rect();
            let viewport_width = browser_viewport_width(rect.right());
            let viewport_height = browser_viewport_height(rect.bottom());

            let horizontal_margin = 12.0;
            let vertical_margin = 12.0;
            let desired_max_height = 320.0;
            let width = rect.width();
            let max_left = (viewport_width - width - horizontal_margin).max(horizontal_margin);
            let left = rect.left().clamp(horizontal_margin, max_left);
            let available_below = (viewport_height - rect.bottom() - vertical_margin).max(0.0);
            let available_above = (rect.top() - vertical_margin).max(0.0);
            let open_upward = available_below < 160.0 && available_above > available_below;
            let max_height = if open_upward {
                available_above
            } else {
                available_below
            }
            .min(desired_max_height)
            .max(96.0);

            if open_upward {
                let bottom = (viewport_height - rect.top() + 1.0).max(vertical_margin);
                format!(
                    "left: {left}px; bottom: {bottom}px; width: {width}px; max-height: {max_height}px"
                )
            } else {
                let top = (rect.bottom() - 1.0).max(vertical_margin);
                format!("top: {top}px; left: {left}px; width: {width}px; max-height: {max_height}px")
            }
        })
        .unwrap_or_default()
}

// ── Shared hex / color helpers ───────────────────────────────────────

pub(in crate::components) fn control_value_to_hex(value: &ControlValue) -> String {
    match value {
        ControlValue::ColorLinear(color) => {
            Rgb::new(to_byte(color.r), to_byte(color.g), to_byte(color.b)).to_hex()
        }
        ControlValue::Text(hex) if hex.starts_with('#') && hex.len() >= 7 => hex[..7].to_string(),
        _ => "#ffffff".to_string(),
    }
}

pub(super) fn normalize_hex(raw_hex: &str) -> Option<String> {
    let trimmed = raw_hex.trim();
    let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let expanded = match trimmed.len() {
        3 => trimmed
            .chars()
            .flat_map(|ch| [ch, ch])
            .collect::<String>()
            .to_ascii_lowercase(),
        6 => trimmed.to_ascii_lowercase(),
        _ => return None,
    };

    if expanded.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Some(format!("#{expanded}"))
    } else {
        None
    }
}

pub(super) fn hex_to_opaque_rgba(hex: &str) -> Option<[f32; 4]> {
    // normalize_hex still gates the grammar to 3 and 6 digits, so the
    // alpha-bearing forms the kernel would otherwise accept stay out.
    let color = LinearRgba::from_hex_srgb(&normalize_hex(hex)?).ok()?;
    Some([color.r, color.g, color.b, 1.0])
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions
)]
fn to_byte(channel: f32) -> u8 {
    (linear_to_srgb(channel.clamp(0.0, 1.0)) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::{Edges, color_picker_style};

    const DESK: (f64, f64) = (1440.0, 900.0);

    fn chip(left: f64, top: f64) -> Edges {
        Edges {
            left,
            top,
            right: left + 100.0,
            bottom: top + 30.0,
        }
    }

    #[test]
    fn the_color_picker_opens_under_its_chip_where_it_fits() {
        let style = color_picker_style(chip(1000.0, 200.0), 920.0, DESK);
        assert_eq!(style, "left: 924px; top: 238px; width: 252px");
    }

    #[test]
    fn the_color_picker_keeps_off_the_picture_above_the_controls() {
        let style = color_picker_style(chip(1000.0, 700.0), 920.0, DESK);
        assert!(style.starts_with("left: 660px; top:"), "{style}");
    }

    #[test]
    fn a_narrow_screen_opens_the_color_picker_above_a_low_chip() {
        let style = color_picker_style(chip(30.0, 640.0), 30.0, (390.0, 844.0));
        assert_eq!(style, "left: 8px; bottom: 212px; width: 252px");
    }
}
