//! Picking one light out of a pile: every output under the last press on
//! the canvas, by name.

use std::collections::HashSet;

use leptos::prelude::*;

use crate::app::{DeviceNames, DevicesContext};
use crate::components::layout_builder::{LayoutEditorContext, LayoutZoneDisplayContext};
use crate::components::layout_canvas::labels::pile_label;
use crate::components::layout_canvas::output_name;
use crate::components::layout_canvas::picking::selection_depth;
use crate::components::silk_select::SilkSelect;

/// A menu of the outputs piled up where the canvas was last pressed. An
/// option lights its box while it is pointed at, and choosing it selects
/// that output alone and brings it to the top. Renders nothing for a spot
/// that held one output.
#[component]
pub(super) fn StackPicker() -> impl IntoView {
    let editor = expect_context::<LayoutEditorContext>();
    let devices = expect_context::<DevicesContext>().devices_resource;
    let device_names = expect_context::<DeviceNames>();
    let profiles = expect_context::<LayoutZoneDisplayContext>().attachment_profiles;
    let options = Memo::new(move |_| {
        let stack = editor.press_stack.get();
        if stack.len() < 2 {
            return Vec::new();
        }
        let devices = devices.get().and_then(Result::ok).unwrap_or_default();
        editor.layout.with(|layout| {
            let outputs = layout.iter().flat_map(|layout| &layout.zones);
            profiles.with(|profiles| {
                stack
                    .iter()
                    .filter_map(|id| outputs.clone().find(|output| output.id == *id))
                    .map(|output| {
                        let device = device_names.find(&output.device_id, &devices);
                        let name = output_name(output, device.as_deref(), &devices, profiles);
                        (output.id.clone(), pile_label(device.as_deref(), &name))
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    let picked = Memo::new(move |_| {
        editor.selected_zone_ids.with(|ids| {
            let mut ids = ids.iter();
            match (ids.next(), ids.next()) {
                (Some(only), None) => only.clone(),
                _ => String::new(),
            }
        })
    });
    let pick = Callback::new(move |id: String| {
        let alone = HashSet::from([id.clone()]);
        let depth = editor.layout.with_untracked(|layout| {
            layout
                .as_ref()
                .map(|layout| selection_depth(layout, &alone))
                .unwrap_or_default()
        });
        editor.set_compound_depth.set(depth);
        editor.primary_zone_id.set(Some(id));
        editor.set_selected_zone_ids.set(alone);
    });
    let light = Callback::new(move |id: Option<String>| {
        editor.stack_lit.set(id);
    });
    let unlight = move || {
        if editor
            .stack_lit
            .try_with_untracked(Option::is_some)
            .unwrap_or(false)
        {
            editor.stack_lit.try_set(None);
        }
    };
    // A pile that comes apart takes its menu away while it is open.
    Effect::new(move |_| {
        if options.with(Vec::len) < 2 {
            unlight();
        }
    });
    // The bar rebuilds with every selection, menu closed or not.
    on_cleanup(unlight);
    view! {
        <Show when=move || { options.with(Vec::len) > 1 }>
            <div class="shrink-0" title="Every light under the spot you clicked" data-stack-picker="">
                <SilkSelect
                    value=picked
                    options=options
                    on_change=pick
                    on_highlight=light
                    fit_options=true
                    aria_label="Lights under the spot you clicked"
                    class="h-7 border border-edge-subtle px-2 text-caption font-medium text-fg-secondary hover:border-accent-muted hover:text-fg-primary"
                >
                    <span class="tabular-nums">{move || format!("{} stacked", options.with(Vec::len))}</span>
                </SilkSelect>
            </div>
        </Show>
    }
}
