//! Toggle renderer for boolean controls (`ControlType::Toggle`).

use leptos::prelude::*;
use serde_json::json;

use hypercolor_types::control::ControlValue;

use super::LABEL;

/// The track of a switch that is off, mixed from the theme's own text
/// color so it shows on a light surface as well as a dark one.
const OFF_TRACK: &str = "background: color-mix(in srgb, var(--color-fg-tertiary) 34%, transparent)";

pub(super) fn render_toggle(
    name: String,
    control_id: String,
    tooltip: Option<String>,
    value: Signal<ControlValue>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let is_on = |value: &ControlValue| matches!(value, ControlValue::Bool(true));
    let (checked, set_checked) = signal(value.with_untracked(is_on));

    Effect::new(move |_| {
        let next = value.with(is_on);
        if checked.get_untracked() != next {
            set_checked.set(next);
        }
    });

    let title = tooltip.unwrap_or_else(|| name.clone());
    view! {
        // The whole row is the switch, so the label is part of the target.
        <button
            type="button"
            role="switch"
            aria-checked=move || checked.get().to_string()
            class="flex min-h-8 w-full items-center gap-2.5 py-1 text-left pointer-coarse:min-h-[44px]"
            title=title
            on:click=move |_| {
                let next = !checked.get_untracked();
                set_checked.set(next);
                on_change.run((control_id.clone(), json!(next)));
            }
        >
            <span
                class="relative h-4 w-7 shrink-0 rounded-full toggle-track"
                class=("bg-accent", move || checked.get())
                style=move || if checked.get() { "" } else { OFF_TRACK }
                aria-hidden="true"
            >
                <span
                    class="absolute left-0.5 top-0.5 h-3 w-3 rounded-full bg-white toggle-thumb"
                    class=("translate-x-3", move || checked.get())
                />
            </span>
            <span class=LABEL>{name}</span>
        </button>
    }
}
