//! The preset list: the effect's defaults, its built-in presets, and the
//! user's own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use leptos::portal::Portal;
use leptos::prelude::*;
use leptos_icons::Icon;

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_leptos_ext::prelude::viewport_width as browser_viewport_width;
use hypercolor_types::control::ControlValue;

use crate::api;
use crate::components::control_panel::{
    ControlDropdownDismissHandlers, control_value_to_hex, dropdown_panel_style,
};
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::silk_select::next_highlight;
use crate::icons::{LuCheck, LuChevronDown, LuLock};

/// How many of a preset's colors its row shows.
const COLORS_SHOWN: usize = 5;

/// The narrowest list that shows a name, its description, and its colors
/// without crowding, where the window has the room.
const LIST_MIN_WIDTH: f64 = 340.0;

/// One row of the list. The effect's defaults have an empty id.
#[derive(Debug, Clone, Default, PartialEq)]
struct Choice {
    id: String,
    name: String,
    description: Option<String>,
    colors: Vec<String>,
    /// The heading this row starts a group under.
    heading: Option<&'static str>,
}

/// The rows, defaults first. Headings appear once both kinds of preset do.
fn choices(presets: &[api::EffectPresetSummary]) -> Vec<Choice> {
    let from = |origin: api::EffectPresetOrigin| {
        presets
            .iter()
            .filter(move |preset| preset.origin == origin)
            .map(|preset| Choice {
                id: preset.id.clone(),
                name: preset.name.clone(),
                description: preset
                    .description
                    .clone()
                    .filter(|text| !text.trim().is_empty()),
                colors: preset_colors(&preset.controls),
                heading: None,
            })
            .collect::<Vec<_>>()
    };
    let mut bundled = from(api::EffectPresetOrigin::Bundled);
    let mut saved = from(api::EffectPresetOrigin::Saved);
    if let (Some(first_bundled), Some(first_saved)) = (bundled.first_mut(), saved.first_mut()) {
        first_bundled.heading = Some("Built-in");
        first_saved.heading = Some("Yours");
    }
    let mut rows = vec![Choice {
        name: "Default".to_owned(),
        ..Choice::default()
    }];
    rows.append(&mut bundled);
    rows.append(&mut saved);
    rows
}

/// The distinct colors a preset sets, in a stable order.
fn preset_colors(controls: &HashMap<String, ControlValue>) -> Vec<String> {
    let mut colors = controls
        .iter()
        .filter(|(_, value)| matches!(value, ControlValue::ColorLinear(_)))
        .map(|(id, value)| (id, control_value_to_hex(value)))
        .collect::<Vec<_>>();
    colors.sort();
    let mut shown = Vec::new();
    for (_, color) in colors {
        if !shown.contains(&color) {
            shown.push(color);
        }
    }
    shown.truncate(COLORS_SHOWN);
    shown
}

pub(super) fn preset_display_label(
    selected_id: Option<&str>,
    selected_name: Option<&str>,
    modified: bool,
) -> String {
    let Some(_) = selected_id else {
        return "Default".to_owned();
    };
    let label = selected_name.unwrap_or("Preset unavailable");
    if modified {
        format!("{label} (edited)")
    } else {
        label.to_owned()
    }
}

/// The list and the button that opens it. The keyboard stays on the button
/// and moves a highlight through the rows.
#[component]
pub(super) fn PresetPicker(
    presets: ReadSignal<Vec<api::EffectPresetSummary>>,
    selected_id: ReadSignal<Option<String>>,
    /// Whether the live controls differ from the selected preset.
    modified: Signal<bool>,
    /// Why the defaults can't be restored, when they can't.
    reset_refusal: Memo<Option<String>>,
    /// The effect's own color, as "r, g, b".
    accent_rgb: Signal<String>,
    /// Called with the chosen preset's id, empty for the defaults.
    on_select: Callback<String>,
) -> impl IntoView {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    // On the wrapper and on the list, so a press in either is inside.
    let scope = StoredValue::new(format!("preset-picker-{number}"));
    let row_id = move |index: usize| format!("preset-picker-{number}-{index}");
    let list_id = StoredValue::new(format!("preset-picker-{number}-list"));

    let (is_open, set_is_open) = signal(false);
    let highlighted = RwSignal::new(None::<usize>);
    let trigger_ref = NodeRef::<leptos::html::Button>::new();

    let rows = Memo::new(move |_| presets.with(|presets| choices(presets)));
    let selected_index = Memo::new(move |_| {
        let id = selected_id.get().unwrap_or_default();
        rows.with(|rows| rows.iter().position(|row| row.id == id))
    });
    let label = Memo::new(move |_| {
        selected_id.with(|id| {
            let name = selected_index
                .get()
                .and_then(|index| rows.with(|rows| rows.get(index).map(|row| row.name.clone())));
            preset_display_label(id.as_deref(), name.as_deref(), modified.get())
        })
    });

    let choose = move |index: usize| {
        let Some(id) = rows.with_untracked(|rows| rows.get(index).map(|row| row.id.clone())) else {
            return;
        };
        if id.is_empty() && reset_refusal.with_untracked(Option::is_some) {
            return;
        }
        set_is_open.set(false);
        on_select.run(id);
    };
    let open = move || {
        highlighted.set(selected_index.get_untracked().or(Some(0)));
        set_is_open.set(true);
    };

    Effect::new(move |_| {
        let Some(index) = highlighted.get().filter(|_| is_open.get()) else {
            return;
        };
        request_animation_frame(move || {
            if let Some(row) =
                browser_document().and_then(|document| document.get_element_by_id(&row_id(index)))
            {
                let nearest = web_sys::ScrollIntoViewOptions::new();
                nearest.set_block(web_sys::ScrollLogicalPosition::Nearest);
                row.scroll_into_view_with_scroll_into_view_options(&nearest);
            }
        });
    });

    let list_style = move || {
        let trigger = trigger_ref.get();
        let left = trigger
            .as_ref()
            .map_or(0.0, |trigger| trigger.get_bounding_client_rect().left());
        let room = browser_viewport_width(LIST_MIN_WIDTH) - left - 12.0;
        format!(
            "{}; min-width: {}px",
            dropdown_panel_style(trigger),
            room.min(LIST_MIN_WIDTH)
        )
    };

    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        let key = ev.key();
        match key.as_str() {
            "Escape" if is_open.get_untracked() => {
                ev.prevent_default();
                set_is_open.set(false);
            }
            "Tab" => set_is_open.set(false),
            "ArrowDown" | "ArrowUp" | "Home" | "End" => {
                ev.prevent_default();
                if is_open.get_untracked() {
                    highlighted.set(next_highlight(
                        highlighted.get_untracked(),
                        rows.with_untracked(Vec::len),
                        &key,
                    ));
                } else {
                    open();
                }
            }
            // Enter on a button also clicks it, which would open the list
            // again.
            "Enter" | " " if is_open.get_untracked() => {
                ev.prevent_default();
                if let Some(index) = highlighted.get_untracked() {
                    choose(index);
                }
            }
            _ => {}
        }
    };

    view! {
        <div class=format!("min-w-[148px] flex-1 {}", scope.get_value())>
            <button
                type="button"
                role="combobox"
                node_ref=trigger_ref
                class="flex w-full cursor-pointer items-center gap-2 rounded-lg border bg-[var(--surface-sunken)] \
                       py-[7px] pl-2.5 pr-2 text-xs text-[var(--text-primary)] transition-colors \
                       hover:border-[var(--border-default)] pointer-coarse:min-h-[44px]"
                class=("border-[var(--accent)]", is_open)
                class=("border-[var(--border-subtle)]", move || !is_open.get())
                aria-label=move || format!("Preset: {}", label.get())
                aria-haspopup="listbox"
                aria-expanded=move || is_open.get().to_string()
                aria-controls=move || is_open.get().then(|| list_id.get_value())
                aria-activedescendant=move || {
                    highlighted.get().filter(|_| is_open.get()).map(row_id)
                }
                on:click=move |_| if is_open.get_untracked() { set_is_open.set(false) } else { open() }
                on:keydown=on_keydown
            >
                <span
                    class="h-1.5 w-1.5 shrink-0 rounded-full"
                    style=move || format!("background: rgb({})", accent_rgb.get())
                    aria-hidden="true"
                />
                // The strip's own label is hidden on phones.
                <span class="shrink-0 text-[var(--text-tertiary)] md:hidden">"Preset"</span>
                <span class="min-w-0 flex-1 truncate text-left font-medium">{label}</span>
                <span
                    class="flex shrink-0 text-[var(--text-tertiary)] transition-transform duration-200"
                    class=("rotate-180", is_open)
                >
                    <Icon icon=LuChevronDown width="13px" height="13px" />
                </span>
            </button>

            <Show when=move || is_open.get()>
                <ControlDropdownDismissHandlers
                    class_name=scope.get_value()
                    is_open=is_open
                    set_open=set_is_open
                />
                <Portal>
                    <div class=scope.get_value()>
                        <div
                            id=list_id.get_value()
                            role="listbox"
                            aria-label="Presets"
                            class="fixed z-[9999] overflow-y-auto rounded-lg border border-edge-default \
                                   bg-surface-overlay py-1 scrollbar-dropdown animate-enter-fade"
                            style=list_style
                            on:pointerdown=|ev: leptos::ev::PointerEvent| ev.stop_propagation()
                        >
                            {move || {
                                rows.get()
                                    .into_iter()
                                    .enumerate()
                                    .map(|(index, row)| view! {
                                        <PresetRow
                                            id=row_id(index)
                                            refusal=if row.id.is_empty() {
                                                reset_refusal.into()
                                            } else {
                                                Signal::stored(None)
                                            }
                                            row=row
                                            selected=Signal::derive(move || {
                                                selected_index.get() == Some(index)
                                            })
                                            highlighted=Signal::derive(move || {
                                                highlighted.get() == Some(index)
                                            })
                                            on_click=Callback::new(move |()| choose(index))
                                        />
                                    })
                                    .collect_view()
                            }}
                        </div>
                    </div>
                </Portal>
            </Show>
        </div>
    }
}

#[component]
fn PresetRow(
    id: String,
    row: Choice,
    selected: Signal<bool>,
    highlighted: Signal<bool>,
    /// Why the row can't be chosen, when it can't.
    refusal: Signal<Option<String>>,
    on_click: Callback<()>,
) -> impl IntoView {
    let description = row.description.clone();
    view! {
        {row.heading.map(|heading| view! {
            <div
                role="presentation"
                class=format!("px-3 pb-1 pt-2.5 {}", label_class(LabelSize::Micro, LabelTone::Default))
            >
                {heading}
            </div>
        })}
        <button
            type="button"
            id=id
            role="option"
            tabindex="-1"
            aria-selected=move || selected.get().to_string()
            class="dropdown-option flex w-full cursor-pointer items-center gap-2.5 px-3 py-[7px] text-left \
                   text-xs text-fg-secondary disabled:cursor-not-allowed disabled:text-fg-tertiary"
            class=("dropdown-option-active", selected)
            class=("dropdown-option-keyboard", highlighted)
            disabled=move || refusal.with(Option::is_some)
            title=move || refusal.get().or_else(|| description.clone())
            on:click=move |_| on_click.run(())
        >
            <span class="min-w-0 flex-1">
                <span class="block truncate">{row.name}</span>
                {row.description.map(|description| view! {
                    <span class="mt-0.5 line-clamp-2 text-caption leading-snug text-fg-tertiary">
                        {description}
                    </span>
                })}
            </span>
            {(!row.colors.is_empty()).then(|| view! {
                <span class="flex shrink-0 overflow-hidden rounded border border-edge-subtle" aria-hidden="true">
                    {row
                        .colors
                        .into_iter()
                        .map(|color| view! { <span class="h-3 w-2.5" style:background=color /> })
                        .collect_view()}
                </span>
            })}
            <span class="flex w-3.5 shrink-0 text-accent">
                {move || if refusal.with(Option::is_some) {
                    view! { <Icon icon=LuLock width="12px" height="12px" /> }.into_any()
                } else if selected.get() {
                    view! { <Icon icon=LuCheck width="14px" height="14px" /> }.into_any()
                } else {
                    ().into_any()
                }}
            </span>
        </button>
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use hypercolor_types::api::effects::EffectPresetSummary;
    use serde_json::json;

    use super::{Choice, choices, preset_display_label};

    fn preset(name: &str, origin: &str, controls: serde_json::Value) -> EffectPresetSummary {
        serde_json::from_value(json!({
            "id": name,
            "name": name,
            "description": "",
            "effect_id": "effect",
            "controls": controls,
            "origin": origin,
            "editable": origin == "saved",
        }))
        .expect("the fixture is a valid preset")
    }

    fn headings(rows: &[Choice]) -> HashMap<&str, &str> {
        rows.iter()
            .filter_map(|row| Some((row.name.as_str(), row.heading?)))
            .collect()
    }

    #[test]
    fn a_changed_preset_still_says_which_it_was() {
        assert_eq!(
            preset_display_label(Some("preset-id"), Some("Night Drive"), true),
            "Night Drive (edited)"
        );
        assert_eq!(
            preset_display_label(Some("missing-id"), None, true),
            "Preset unavailable (edited)"
        );
        assert_eq!(preset_display_label(None, None, false), "Default");
    }

    #[test]
    fn defaults_lead_and_saved_presets_follow_the_built_in_ones() {
        let rows = choices(&[
            preset("Mine", "saved", json!({})),
            preset("Reef", "bundled", json!({})),
            preset("Dusk", "bundled", json!({})),
        ]);
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["Default", "Reef", "Dusk", "Mine"]);
        assert_eq!(
            headings(&rows),
            HashMap::from([("Reef", "Built-in"), ("Mine", "Yours")])
        );
    }

    #[test]
    fn one_kind_of_preset_needs_no_heading() {
        let rows = choices(&[preset("Reef", "bundled", json!({}))]);
        assert!(headings(&rows).is_empty());
    }

    #[test]
    fn a_row_shows_each_color_once() {
        let red = json!({ "kind": "color_linear", "value": [1.0, 0.0, 0.0, 1.0] });
        let blue = json!({ "kind": "color_linear", "value": [0.0, 0.0, 1.0, 1.0] });
        let rows = choices(&[preset(
            "Reef",
            "bundled",
            json!({
                "a": red,
                "b": blue,
                "c": red,
                "speed": { "kind": "float", "value": 0.5 },
            }),
        )]);
        assert_eq!(rows[1].colors.len(), 2);
    }
}
