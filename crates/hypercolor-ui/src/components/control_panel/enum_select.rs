//! Dropdown renderer for a choice among labels (`ControlType::Dropdown`).

use leptos::prelude::*;
use serde_json::json;

use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::ControlDefinition;

use super::{FIELD, FIELD_ROW, FIELD_ROW_FIELD, FIELD_ROW_LABEL, LABEL};
use crate::components::silk_select::SilkSelect;

pub(super) fn render_dropdown(
    def: &ControlDefinition,
    name: String,
    control_id: String,
    tooltip: Option<String>,
    value: Signal<ControlValue>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let first = def.labels.first().cloned().unwrap_or_default();
    let options = def
        .labels
        .iter()
        .map(|label| (label.clone(), label.clone()))
        .collect::<Vec<_>>();
    let selected = Signal::derive(move || match value.get() {
        ControlValue::Enum(label) | ControlValue::Text(label) => label,
        _ => first.clone(),
    });

    let title = tooltip.unwrap_or_else(|| name.clone());
    view! {
        <div class=FIELD_ROW title=title>
            <span class=format!("{FIELD_ROW_LABEL} {LABEL}")>{name.clone()}</span>
            <div class=FIELD_ROW_FIELD>
            <SilkSelect
                value=selected
                options=Signal::stored(options)
                on_change=Callback::new(move |label: String| {
                    on_change.run((control_id.clone(), json!(label)));
                })
                // A label the effect no longer offers still reads as itself.
                placeholder=selected
                aria_label=name
                class=FIELD
                fit_options=true
            />
            </div>
        </div>
    }
}
