//! Text input renderer for free-form text controls (`ControlType::TextInput`).

use leptos::prelude::*;
use serde_json::json;

use hypercolor_leptos_ext::events::Change;
use hypercolor_types::control::ControlValue;

use super::{FIELD, LABEL};

pub(super) fn render_text_input(
    name: String,
    control_id: String,
    tooltip: Option<String>,
    value: Signal<ControlValue>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let written = |value: &ControlValue| match value {
        ControlValue::Text(text) | ControlValue::Enum(text) => text.clone(),
        _ => String::new(),
    };
    let (text, set_text) = signal(value.with_untracked(written));

    Effect::new(move |_| {
        let next = value.with(written);
        if text.get_untracked() != next {
            set_text.set(next);
        }
    });

    view! {
        <label class="block space-y-1 py-1.5" title=tooltip>
            <span class=format!("block {LABEL}")>{name}</span>
            <input
                type="text"
                class=format!(
                    "w-full rounded-lg {FIELD} pointer-coarse:min-h-[44px] \
                     focus:border-accent-muted focus:outline-none glow-ring transition-colors",
                )
                prop:value=move || text.get()
                on:change=move |ev| {
                    let event = Change::from_event(ev);
                    if let Some(val) = event.value_string() {
                        set_text.set(val.clone());
                        on_change.run((control_id.clone(), json!(val)));
                    }
                }
            />
        </label>
    }
}
