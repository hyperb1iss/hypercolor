//! The properties bar with nothing selected: what the zone holds, what is
//! hidden from its canvas, and how to pick a light apart from the others.

use std::collections::HashSet;

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::components::layout_builder::LayoutEditorContext;
use crate::components::layout_canvas::labels::canvas_summary;
use crate::icons::LuEyeOff;
use crate::layout_utils::suppressed_attachment_source_zone_ids;
use crate::pages::studio::{StudioContext, hidden_outputs_storage_key};

#[component]
pub(super) fn RestingBar() -> impl IntoView {
    let editor = expect_context::<LayoutEditorContext>();
    let studio = use_context::<StudioContext>();
    let held = Memo::new(move |_| {
        editor.layout.with(|layout| {
            let Some(layout) = layout.as_ref() else {
                return (0, 0);
            };
            let suppressed = suppressed_attachment_source_zone_ids(layout);
            let outputs: Vec<&str> = layout
                .zones
                .iter()
                .filter(|output| !suppressed.contains(&output.id))
                .map(|output| output.device_id.as_str())
                .collect();
            let devices: HashSet<&str> = outputs.iter().copied().collect();
            (devices.len(), outputs.len())
        })
    });
    let hidden = Memo::new(move |_| {
        editor.hidden_zones.with(|hidden| {
            editor.layout.with(|layout| {
                layout.as_ref().map_or(0, |layout| {
                    layout
                        .zones
                        .iter()
                        .filter(|output| hidden.contains(&output.id))
                        .count()
                })
            })
        })
    });
    let show_all = move |_| {
        let Some(studio) = studio else {
            return;
        };
        let key = studio.active_scene.with_untracked(|scene| {
            Some(hidden_outputs_storage_key(
                &scene.as_ref()?.id.to_string(),
                &studio.selected_surface_id.get_untracked()?,
            ))
        });
        if let Some(key) = key {
            studio.hidden_outputs.update(|hidden| {
                hidden.remove(&key);
            });
        }
    };
    view! {
        <Show when=move || held.with(|(_, outputs)| *outputs > 0)>
            <div class="flex w-full min-w-0 items-center gap-3 text-xs text-fg-tertiary" data-canvas-summary="">
                <span class="shrink-0 tabular-nums text-fg-secondary">
                    {move || {
                        let (devices, outputs) = held.get();
                        canvas_summary(devices, outputs)
                    }}
                </span>
                <Show when=move || { hidden.get() > 0 }>
                    <button
                        type="button"
                        class="btn-press flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-edge-subtle px-2 text-caption font-medium text-fg-secondary transition-colors hover:border-accent-muted hover:text-fg-primary"
                        title="Bring every hidden output back to the canvas"
                        on:click=show_all
                    >
                        <Icon icon=LuEyeOff width="12px" height="12px" />
                        {move || format!("{} hidden. Show all", hidden.get())}
                    </button>
                </Show>
                // The gestures a pile of lights needs, told where the
                // controls for a picked one will be.
                <span class="ml-auto hidden min-w-0 truncate @2xl:inline pointer-coarse:hidden">
                    "Click a light for its device, double-click for one output, Alt+click for the one beneath"
                </span>
                <span class="ml-auto hidden min-w-0 truncate pointer-coarse:@sm:inline">
                    "Tap a light for its device, double-tap for one output"
                </span>
            </div>
        </Show>
    }
}
