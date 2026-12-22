//! Color picker renderer (`ControlType::ColorPicker`): a chip that shows
//! the color and its name, and opens a wheel.

use leptos::portal::Portal;
use leptos::prelude::*;
use serde_json::json;

use hypercolor_leptos_ext::events::Input;
use hypercolor_types::control::ControlValue;

use crate::components::color_wheel::ColorWheel;

use super::{
    QUICK_COLOR_SWATCHES, color_picker_panel_style, control_value_to_hex, hex_to_opaque_rgba,
    normalize_hex,
};

pub(super) fn render_color_picker(
    name: String,
    control_id: String,
    tooltip: Option<String>,
    value: Signal<ControlValue>,
    on_change: Callback<(String, serde_json::Value)>,
    open_picker: RwSignal<Option<String>>,
) -> impl IntoView {
    let initial = value.with_untracked(control_value_to_hex);
    let (color, set_color) = signal(initial.clone());
    let (hex_input, set_hex_input) = signal(initial);
    let control_name = StoredValue::new(control_id);
    let is_open = Memo::new(move |_| {
        control_name.with_value(|id| open_picker.with(|open| open.as_ref() == Some(id)))
    });
    let swatch_ref = NodeRef::<leptos::html::Button>::new();
    let popover_ref = NodeRef::<leptos::html::Div>::new();
    let title = move || match &tooltip {
        Some(tooltip) => format!("{}. {tooltip}", color.get().to_uppercase()),
        None => color.get().to_uppercase(),
    };
    let label = StoredValue::new(name.clone());

    Effect::new(move |_| {
        let next = value.with(control_value_to_hex);
        if color.get_untracked() != next {
            set_color.set(next.clone());
            set_hex_input.set(next);
        }
    });
    // The picker opens at the end of the document, so the keyboard is taken
    // there, and brought back to the chip when it closes.
    Effect::new(move |was_open: Option<bool>| {
        let open = is_open.get();
        if open {
            request_animation_frame(move || {
                if let Some(popover) = popover_ref.try_get_untracked().flatten() {
                    let _ = popover.focus();
                }
            });
        } else if was_open == Some(true)
            && open_picker.with_untracked(Option::is_none)
            && let Some(swatch) = swatch_ref.get_untracked()
        {
            let _ = swatch.focus();
        }
        open
    });

    let choose = move |hex: &str| {
        let Some(normalized) = normalize_hex(hex) else {
            return;
        };
        set_color.set(normalized.clone());
        if let Some(rgba) = hex_to_opaque_rgba(&normalized) {
            on_change.run((control_name.get_value(), json!(rgba)));
        }
    };
    let pick = move |hex: &str| {
        choose(hex);
        set_hex_input.set(color.get_untracked());
    };
    let on_wheel_change = Callback::new(move |hex: String| pick(&hex));

    view! {
        <button
            type="button"
            node_ref=swatch_ref
            class="inline-flex h-7 min-w-0 max-w-full items-center gap-1.5 rounded-md border bg-surface-sunken \
                   py-1 pl-1 pr-2 text-xs text-fg-secondary transition-colors \
                   hover:border-edge-default hover:text-fg-primary btn-press pointer-coarse:h-11"
            class=("border-accent-muted", is_open)
            class=("border-edge-subtle", move || !is_open.get())
            title=title
            aria-haspopup="dialog"
            aria-expanded=move || is_open.get().to_string()
            aria-label=move || {
                label.with_value(|label| format!("{label}, {}", color.get().to_uppercase()))
            }
            data-color-trigger=""
            on:click=move |_| {
                open_picker.update(|open| {
                    let id = control_name.get_value();
                    *open = (open.as_ref() != Some(&id)).then_some(id);
                });
            }
        >
            <span
                class="h-5 w-5 shrink-0 rounded border border-edge-default pointer-coarse:h-7 pointer-coarse:w-7"
                style:background=move || color.get()
                aria-hidden="true"
            />
            <span class="min-w-0 truncate">{name}</span>
        </button>

        // Portaled, so no scroller or column clips it.
        <Show when=move || is_open.get()>
            <Portal>
                <div
                    node_ref=popover_ref
                    class="fixed z-[9999] space-y-2.5 rounded-xl border border-edge-subtle \
                           bg-surface-overlay p-3.5 outline-none \
                           color-picker-popover animate-picker-in"
                    style=move || color_picker_panel_style(swatch_ref.get())
                    role="dialog"
                    aria-label=move || label.get_value()
                    tabindex="-1"
                    on:pointerdown=|ev: leptos::ev::PointerEvent| ev.stop_propagation()
                >
                    <div class="flex justify-center">
                        <ColorWheel
                            color=Signal::derive(move || color.get())
                            on_change=on_wheel_change
                        />
                    </div>

                    <div class="flex items-center gap-2">
                        <span
                            class="h-7 w-7 shrink-0 rounded-md border border-edge-default"
                            style:background=move || color.get()
                            aria-hidden="true"
                        />
                        <input
                            type="text"
                            class="min-w-0 flex-1 rounded-md border border-edge-subtle bg-surface-sunken px-2.5 \
                                   py-1.5 font-mono text-xs uppercase text-fg-primary placeholder-fg-tertiary \
                                   transition-colors focus:border-accent-muted focus:outline-none \
                                   pointer-coarse:min-h-[44px]"
                            maxlength="7"
                            placeholder="#E135FF"
                            aria-label="Hex color"
                            prop:value=move || hex_input.get()
                            on:input=move |ev| {
                                if let Some(next) = Input::from_event(ev).value_string() {
                                    choose(&next);
                                    set_hex_input.set(next);
                                }
                            }
                            on:blur=move |_| {
                                let settled = normalize_hex(&hex_input.get_untracked())
                                    .unwrap_or_else(|| color.get_untracked());
                                set_hex_input.set(settled);
                            }
                        />
                    </div>

                    <div class="grid grid-cols-10 gap-1.5 pointer-coarse:grid-cols-5 pointer-coarse:gap-2">
                        {QUICK_COLOR_SWATCHES
                            .into_iter()
                            .map(|swatch| {
                                let is_active = Memo::new(move |_| color.with(|color| color == swatch));
                                view! {
                                    <button
                                        type="button"
                                        class="aspect-square rounded-md border transition-transform duration-150 \
                                               hover:scale-110 pointer-coarse:aspect-auto pointer-coarse:h-9"
                                        class=("border-fg-primary", is_active)
                                        class=("border-edge-default", move || !is_active.get())
                                        style:background=swatch
                                        aria-label=swatch.to_uppercase()
                                        aria-pressed=move || is_active.get().to_string()
                                        on:click=move |_| pick(swatch)
                                    />
                                }
                            })
                            .collect_view()}
                    </div>
                </div>
            </Portal>
        </Show>
    }
}
