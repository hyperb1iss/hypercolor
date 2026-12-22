//! One channel: its name, how to find it, and the components on it.

use hypercolor_leptos_ext::events::Input;
use hypercolor_types::attachment::{
    ComponentCanvasSize, ComponentCategory, ComponentOrigin, ComponentTemplate,
};
use hypercolor_types::spatial::{Corner, LedTopology, StripDirection};
use leptos::prelude::*;
use leptos_icons::Icon;

use super::channels::{Channel, component_name};
use super::wiring::{Unwired, Wired, rebind, rewire};
use super::{
    WIRING_DEADLINE, WIRING_WRITES, sync_channel_name_to_active_layout, sync_wiring_to_layout,
};
use crate::api::client::answered_within;
use crate::api::{self, ApiResult};
use crate::async_helpers::spawn_identify;
use crate::channel_names;
use crate::components::attachment_editor::{
    ComponentDraft, DraftRow, expand_bindings_to_drafts, persisted_targets, readdress_rows,
    summarize_channel,
};
use crate::components::component_picker::ComponentPicker;
use crate::components::device_card::{ACCENT_BUTTON, ACTION_BUTTON, ICON_BUTTON, TopologyShape};
use crate::icons::*;
use crate::toasts;

/// The widest and tallest matrix a person can describe by hand.
const MATRIX_SIDE: u32 = 64;

/// A field for one whole number.
const NUMBER_FIELD: &str = "rounded-md border border-edge-subtle bg-surface-base px-1.5 py-1 text-right text-xs \
     tabular-nums text-fg-primary outline-none focus:border-accent-muted pointer-coarse:min-h-11";

const TEXT_FIELD: &str = "rounded-md border border-edge-subtle bg-surface-base px-2 py-1 text-xs font-medium \
     text-fg-primary placeholder:text-fg-tertiary outline-none focus:border-accent-muted pointer-coarse:min-h-11";

type Templates = StoredValue<Vec<api::TemplateSummary>>;

/// A template for a strip or matrix described by hand, or `None` for a row
/// that already names one from the library.
fn custom_template(row: &DraftRow) -> Option<ComponentTemplate> {
    let (name, category, topology, description) = match row.kind {
        ComponentDraft::Strip { led_count } => (
            format!("Custom Strip - {led_count} LEDs"),
            ComponentCategory::Strip,
            LedTopology::Strip {
                count: led_count,
                direction: StripDirection::LeftToRight,
            },
            format!("Custom strip, {led_count} LEDs"),
        ),
        ComponentDraft::Matrix { cols, rows } => (
            format!("Custom Matrix - {cols}\u{d7}{rows}"),
            ComponentCategory::Matrix,
            LedTopology::Matrix {
                width: cols,
                height: rows,
                serpentine: true,
                start_corner: Corner::TopLeft,
            },
            format!("Custom {cols}\u{d7}{rows} matrix"),
        ),
        ComponentDraft::Component { .. } => return None,
    };
    Some(ComponentTemplate {
        id: format!("custom-{}-{}", category.as_str(), uuid::Uuid::new_v4()),
        name: if row.name.is_empty() {
            name
        } else {
            row.name.clone()
        },
        category,
        origin: ComponentOrigin::User,
        description,
        vendor: "Custom".to_owned(),
        default_size: ComponentCanvasSize {
            width: 0.24,
            height: 0.08,
        },
        topology,
        compatible_slots: Vec::new(),
        tags: vec!["custom".to_owned()],
        led_names: None,
        led_mapping: None,
        image_url: None,
        physical_size_mm: None,
    })
}

/// One channel's rows as the device takes them, chained from its first
/// light. A strip or matrix described by hand becomes a template first.
async fn place_rows(
    slot_id: &str,
    rows: &[DraftRow],
    templates: &[api::TemplateSummary],
) -> ApiResult<Vec<api::ComponentBinding>> {
    let mut placed = Vec::with_capacity(rows.len());
    let mut led_offset = 0_u32;
    for row in rows {
        let template_id = match (&row.kind, custom_template(row)) {
            (_, Some(template)) => {
                api::create_attachment_template(&template).await?;
                template.id
            }
            (ComponentDraft::Component { template_id }, None) => template_id.clone(),
            (_, None) => continue,
        };
        placed.push(api::ComponentBinding {
            slot_id: slot_id.to_owned(),
            template_id,
            name: (!row.name.is_empty()).then(|| row.name.clone()),
            enabled: true,
            instances: 1,
            led_offset,
        });
        led_offset = led_offset.saturating_add(row.led_count(templates).unwrap_or(0));
    }
    Ok(placed)
}

/// Write one channel's rows, leaving every other channel as it is.
async fn save_channel(
    device_id: &str,
    slot_id: &str,
    placed: Vec<api::ComponentBinding>,
) -> Result<Wired, Unwired> {
    rewire(device_id, |current| {
        current
            .bindings
            .iter()
            .filter(|binding| binding.slot_id != slot_id)
            .map(rebind)
            .chain(placed)
            .collect()
    })
    .await
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

#[component]
pub(super) fn ChannelRow(
    channel: Channel,
    /// The name its owner gave it in this browser.
    given_name: Option<String>,
    /// The name it has in the layout, which anybody may have given it.
    #[prop(into)]
    layout_name: Signal<Option<String>>,
    /// Everything saved on the device, after the last save of any channel.
    bindings: RwSignal<Vec<api::ComponentBindingSummary>>,
    templates: Templates,
    device: Signal<Option<api::DeviceSummary>>,
    layouts: LocalResource<ApiResult<Vec<api::LayoutSummary>>>,
) -> impl IntoView {
    let Channel {
        slot,
        segment_id,
        shape,
        name: default_name,
        takes_components,
        ..
    } = channel;
    let body_id = format!("channel-body-{}", slot.id);
    let body_id_attr = StoredValue::new(body_id.clone());
    let led_count = slot.led_count;
    let slot = StoredValue::new(slot);
    let given_name = RwSignal::new(given_name);
    let name = Memo::new({
        let default_name = default_name.clone();
        move |_| {
            given_name
                .get()
                .or_else(|| layout_name.get())
                .unwrap_or_else(|| default_name.clone())
        }
    });
    let renaming = RwSignal::new(false);
    let expanded = RwSignal::new(false);

    let saved = RwSignal::new(templates.with_value(|templates| {
        expand_bindings_to_drafts(
            &slot.with_value(|slot| slot.id.clone()),
            &bindings.get_untracked(),
            templates,
        )
    }));
    let drafts = RwSignal::new(saved.get_untracked());

    let rename = Callback::new(move |next: String| {
        renaming.set(false);
        let next = match next.trim() {
            "" => default_name.clone(),
            next => next.to_owned(),
        };
        let previous = name.get_untracked();
        let Some(device) = device.get_untracked().filter(|_| next != previous) else {
            return;
        };
        let slot_id = slot.with_value(|slot| slot.id.clone());
        channel_names::save_channel_name(&device.id, &slot_id, &default_name, &next);
        given_name.set(Some(next.clone()));
        sync_channel_name_to_active_layout(device, slot_id, default_name.clone(), previous, next);
    });

    let summary = move || {
        let lights = plural(
            usize::try_from(led_count).unwrap_or(usize::MAX),
            "LED",
            "LEDs",
        );
        if !takes_components {
            return lights;
        }
        match saved.with(Vec::len) {
            0 => format!("{lights} \u{b7} nothing added"),
            count => format!(
                "{lights} \u{b7} {}",
                plural(count, "component", "components")
            ),
        }
    };
    let label = move || {
        view! {
            <span class="inline-flex shrink-0 text-fg-tertiary"><TopologyShape kind=shape size=14 /></span>
            <span class="min-w-0 flex-1">
                <span class="block text-sm leading-tight text-fg-primary [overflow-wrap:anywhere]">
                    {move || name.get()}
                </span>
                <span class="mt-0.5 block text-caption leading-tight text-fg-tertiary tabular-nums">{summary}</span>
            </span>
        }
    };

    view! {
        <div class="flex items-center gap-1 pl-2 pr-3">
            {move || if renaming.get() {
                view! { <ChannelNameField name=name.get_untracked() on_done=rename on_cancel=Callback::new(move |()| renaming.set(false)) /> }.into_any()
            } else if takes_components {
                view! {
                    <button
                        type="button"
                        class="glow-ring flex min-h-11 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-left hover:bg-surface-hover/40"
                        aria-expanded=move || expanded.get().to_string()
                        aria-controls=body_id_attr.get_value()
                        on:click=move |_| expanded.update(|open| *open = !*open)
                    >
                        <span class="inline-flex shrink-0 text-fg-tertiary transition-transform duration-150" class=("rotate-90", move || expanded.get())>
                            <Icon icon=LuChevronRight width="14px" height="14px" />
                        </span>
                        {label()}
                    </button>
                }.into_any()
            } else {
                view! { <div class="flex min-h-11 min-w-0 flex-1 items-center gap-2 px-2 py-1.5">{label()}</div> }.into_any()
            }}
            <Show when=move || !renaming.get() && (expanded.get() || !takes_components)>
                <button
                    type="button"
                    class=ICON_BUTTON
                    aria-label=move || format!("Rename {}", name.get())
                    title="Rename"
                    on:click=move |_| renaming.set(true)
                >
                    <Icon icon=LuPencil width="13px" height="13px" />
                </button>
            </Show>
            {segment_id.map(|segment_id| view! {
                <button
                    type="button"
                    class=ICON_BUTTON
                    aria-label=move || format!("Identify {}", name.get())
                    title="Flash its lights so you can find it"
                    on:click=move |_| {
                        let Some(device) = device.get_untracked() else {
                            return;
                        };
                        let segment_id = segment_id.clone();
                        spawn_identify("channel", async move {
                            api::identify_segment(&device.id, &segment_id).await
                        });
                    }
                >
                    <Icon icon=LuZap width="14px" height="14px" />
                </button>
            })}
        </div>
        {takes_components.then(|| view! {
            <div id=body_id class="pb-3 pl-10 pr-3" class=("hidden", move || !expanded.get())>
                <ComponentList
                    port=slot
                    saved=saved
                    drafts=drafts
                    bindings=bindings
                    templates=templates
                    device=device
                    layouts=layouts
                />
            </div>
        })}
    }
}

/// The channel's name as a field. Enter or leaving it saves; Escape does not.
#[component]
fn ChannelNameField(
    name: String,
    on_done: Callback<String>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let draft = RwSignal::new(name);
    let field = NodeRef::<leptos::html::Input>::new();
    // Taking the field away also blurs it, so one edit ends once.
    let ended = StoredValue::new(false);
    let finish = move |keep: bool| {
        if ended.try_get_value() != Some(false) {
            return;
        }
        ended.set_value(true);
        if keep {
            on_done.run(draft.get_untracked());
        } else {
            on_cancel.run(());
        }
    };
    Effect::new(move |_| {
        if let Some(field) = field.get() {
            let _ = field.focus();
            field.select();
        }
    });
    view! {
        <input
            node_ref=field
            type="text"
            aria-label="Channel name"
            class="mx-2 my-1.5 min-w-0 flex-1 rounded-md border border-accent-muted bg-surface-overlay px-2 py-1 text-sm text-fg-primary outline-none pointer-coarse:min-h-11"
            prop:value=move || draft.get()
            on:input=move |ev| {
                if let Some(value) = Input::from_event(ev).value_string() {
                    draft.set(value);
                }
            }
            on:keydown=move |ev| match ev.key().as_str() {
                "Enter" => {
                    ev.prevent_default();
                    finish(true);
                }
                "Escape" => {
                    ev.prevent_default();
                    ev.stop_propagation();
                    finish(false);
                }
                _ => {}
            }
            on:blur=move |_| finish(true)
        />
    }
}

/// The components on a channel, in the order they are chained.
#[component]
fn ComponentList(
    port: StoredValue<hypercolor_types::attachment::ComponentSlot>,
    saved: RwSignal<Vec<DraftRow>>,
    drafts: RwSignal<Vec<DraftRow>>,
    bindings: RwSignal<Vec<api::ComponentBindingSummary>>,
    templates: Templates,
    device: Signal<Option<api::DeviceSummary>>,
    layouts: LocalResource<ApiResult<Vec<api::LayoutSummary>>>,
) -> impl IntoView {
    // A component is flashed by its place in the device's whole list, and
    // saving any channel changes the places of the rest.
    Effect::new(move |first: Option<()>| {
        let targets =
            bindings.with(|bindings| port.with_value(|slot| persisted_targets(&slot.id, bindings)));
        if first.is_none() {
            return;
        }
        let mut rows = saved.get_untracked();
        let mut edited = drafts.get_untracked();
        readdress_rows(&mut rows, &mut edited, &targets);
        saved.set(rows);
        drafts.set(edited);
    });
    let saving = RwSignal::new(false);
    let edited = Memo::new(move |_| drafts.with(|drafts| saved.with(|saved| drafts != saved)));
    let fit = Memo::new(move |_| {
        drafts.with(|rows| {
            port.with_value(|slot| {
                templates.with_value(|templates| summarize_channel(slot, rows, templates))
            })
        })
    });

    let save = move |_| {
        let Some(device) = device.get_untracked() else {
            return;
        };
        let rows = drafts.get_untracked();
        let slot_id = port.with_value(|slot| slot.id.clone());
        let templates = templates.get_value();
        saving.set(true);
        leptos::task::spawn_local(async move {
            let place = place_rows(&slot_id, &rows, &templates);
            let placed = answered_within(place, WIRING_DEADLINE).await;
            // Templates belong to no device, so only what follows takes turns.
            let _turn = WIRING_WRITES.lock().await;
            let result = match placed {
                Ok(placed) => save_channel(&device.id, &slot_id, placed).await,
                Err(error) => Err(Unwired {
                    error,
                    bindings: None,
                }),
            };
            let _ = saving.try_set(false);
            match result {
                Ok(wired) => {
                    // What was sent is what is saved. Anything changed since
                    // is still an edit, and the rows stay where they are.
                    let _ = saved.try_set(rows);
                    let _ = bindings.try_set(wired.bindings);
                    toasts::toast_success("Channel saved");
                    sync_wiring_to_layout(device, wired.suggested_zones, layouts).await;
                }
                Err(Unwired {
                    error,
                    bindings: held,
                }) => {
                    // Identify goes by a component's place in this list.
                    if let Some(held) = held {
                        let _ = bindings.try_set(held);
                    }
                    toasts::toast_error(&format!("Could not save the channel: {error}"));
                }
            }
        });
    };

    view! {
        <ul class="divide-y divide-edge-subtle/60">
            <For
                each=move || drafts.get()
                key=|row| row.row_id
                children=move |row| view! {
                    <ComponentRow row=row drafts=drafts port=port templates=templates device=device />
                }
            />
        </ul>
        <div class="mt-2 flex flex-wrap items-center gap-2">
            <button
                type="button"
                class=ACTION_BUTTON
                on:click=move |_| drafts.update(|rows| {
                    let room = port.with_value(|slot| slot.led_count).clamp(1, 60);
                    rows.push(DraftRow::new_strip(room));
                })
            >
                <Icon icon=LuPlus width="12px" height="12px" />
                "Strip"
            </button>
            <button
                type="button"
                class=ACTION_BUTTON
                on:click=move |_| drafts.update(|rows| rows.push(DraftRow::new_matrix(8, 8)))
            >
                <Icon icon=LuPlus width="12px" height="12px" />
                "Matrix"
            </button>
            <ComponentPicker
                components=templates.get_value()
                on_select=Callback::new(move |(template_id, name): (String, String)| {
                    drafts.update(|rows| rows.push(DraftRow::from_component(template_id, name)));
                })
            />
        </div>
        <Show when=move || !drafts.with(Vec::is_empty)>
            <p
                class="mt-2 text-caption leading-snug tabular-nums"
                class=("text-fg-tertiary", move || fit.with(|fit| fit.overflow_leds == 0))
                class=("text-status-error", move || fit.with(|fit| fit.overflow_leds > 0))
            >
                {move || fit.with(|fit| {
                    let used = format!("{} of {} LEDs used", fit.total_leds, fit.available_leds);
                    if fit.overflow_leds > 0 {
                        format!("{used}. Remove a component or lower a count.")
                    } else {
                        used
                    }
                })}
            </p>
        </Show>
        <Show when=move || edited.get()>
            <div class="mt-2 flex items-center gap-2">
                <button
                    type="button"
                    class=ACCENT_BUTTON
                    disabled=move || saving.get() || !fit.with(|fit| fit.is_valid())
                    on:click=save
                >
                    {move || if saving.get() { "Saving" } else { "Save channel" }}
                </button>
                <button
                    type="button"
                    class=ACTION_BUTTON
                    disabled=move || saving.get()
                    on:click=move |_| drafts.set(saved.get_untracked())
                >
                    "Undo changes"
                </button>
            </div>
        </Show>
    }
}

/// One component: what it is, how many lights, find it, take it off.
#[component]
fn ComponentRow(
    row: DraftRow,
    drafts: RwSignal<Vec<DraftRow>>,
    port: StoredValue<hypercolor_types::attachment::ComponentSlot>,
    templates: Templates,
    device: Signal<Option<api::DeviceSummary>>,
) -> impl IntoView {
    let row_id = row.row_id;
    // Looked up by id, never by position: rows come and go around this one.
    let current = Memo::new(move |_| {
        drafts.with(|rows| rows.iter().find(|row| row.row_id == row_id).cloned())
    });
    let change = move |edit: &dyn Fn(&mut DraftRow)| {
        drafts.update(|rows| {
            if let Some(row) = rows.iter_mut().find(|row| row.row_id == row_id) {
                edit(row);
            }
        });
    };
    let target =
        Memo::new(move |_| current.with(|row| row.as_ref().and_then(|row| row.persisted_target)));
    let max_leds = port.with_value(|slot| slot.led_count.max(1));

    let (icon, kind) = match row.kind {
        ComponentDraft::Strip { .. } => (LuMinus, "Strip"),
        ComponentDraft::Matrix { .. } => (LuGrid2x2, "Matrix"),
        ComponentDraft::Component { .. } => (LuCircleDot, "Component"),
    };
    let library_name = match &row.kind {
        ComponentDraft::Component { template_id } => templates.with_value(|templates| {
            templates
                .iter()
                .find(|template| template.id == *template_id)
                .map(|template| component_name(&template.name).to_owned())
        }),
        _ => None,
    };
    let shown_name = move || {
        current
            .with(|row| row.as_ref().map(|row| row.name.clone()))
            .filter(|name| !name.is_empty())
            .map(|name| component_name(&name).to_owned())
            .or_else(|| library_name.clone())
            .unwrap_or_else(|| kind.to_owned())
    };
    let shown_name = Signal::derive(shown_name);
    // A library component has its own name. A strip or matrix described by
    // hand is whatever its owner calls it, and says so in Studio.
    let made_by_hand = !matches!(row.kind, ComponentDraft::Component { .. });

    let leds = move || {
        current.with(|row| {
            row.as_ref()
                .and_then(|row| templates.with_value(|templates| row.led_count(templates)))
        })
    };
    let details = match row.kind {
        ComponentDraft::Strip { .. } => view! {
            <label class="flex items-center gap-1.5">
                <input
                    type="number"
                    min="1"
                    max=max_leds.to_string()
                    class=format!("w-16 {NUMBER_FIELD}")
                    prop:value=move || leds().unwrap_or(0).to_string()
                    on:input=move |ev| {
                        if let Some(count) = Input::from_event(ev).value::<u32>() {
                            let led_count = count.clamp(1, max_leds);
                            change(&|row| row.kind = ComponentDraft::Strip { led_count });
                        }
                    }
                />
                "LEDs"
            </label>
        }
        .into_any(),
        ComponentDraft::Matrix { .. } => {
            let side = move |of_rows: bool| {
                let value = move || {
                    current.with(|row| match row.as_ref().map(|row| &row.kind) {
                        Some(ComponentDraft::Matrix { cols, rows }) => {
                            if of_rows {
                                *rows
                            } else {
                                *cols
                            }
                        }
                        _ => 1,
                    })
                };
                view! {
                    <input
                        type="number"
                        min="1"
                        max=MATRIX_SIDE.to_string()
                        class=format!("w-14 {NUMBER_FIELD}")
                        aria-label=if of_rows { "Rows" } else { "Columns" }
                        prop:value=move || value().to_string()
                        on:input=move |ev| {
                            let Some(next) = Input::from_event(ev).value::<u32>() else {
                                return;
                            };
                            let next = next.clamp(1, MATRIX_SIDE);
                            change(&|row| {
                                if let ComponentDraft::Matrix { cols, rows } = &mut row.kind {
                                    *(if of_rows { rows } else { cols }) = next;
                                }
                            });
                        }
                    />
                }
            };
            view! {
                <div class="flex items-center gap-1.5">
                    {side(false)}
                    <span aria-hidden="true">"\u{d7}"</span>
                    {side(true)}
                    <span class="tabular-nums">{move || format!("{} LEDs", leds().unwrap_or(0))}</span>
                </div>
            }
            .into_any()
        }
        ComponentDraft::Component { .. } => view! {
            <span class="tabular-nums">
                {move || leds().map_or_else(
                    || "No longer in the library".to_owned(),
                    |leds| format!("{leds} LEDs"),
                )}
            </span>
        }
        .into_any(),
    };

    view! {
        <li class="flex items-start gap-2 py-2">
            <span class="mt-0.5 inline-flex shrink-0 text-fg-tertiary">
                <Icon icon=icon width="14px" height="14px" />
            </span>
            <div class="min-w-0 flex-1 space-y-1">
                {if made_by_hand {
                    view! {
                        <input
                            type="text"
                            class=format!("w-full max-w-56 {TEXT_FIELD}")
                            aria-label=format!("{kind} name")
                            placeholder=kind
                            maxlength="64"
                            prop:value=move || {
                                current.with(|row| {
                                    row.as_ref().map(|row| row.name.clone()).unwrap_or_default()
                                })
                            }
                            on:input=move |ev| {
                                if let Some(name) = Input::from_event(ev).value::<String>() {
                                    change(&|row| row.name.clone_from(&name));
                                }
                            }
                        />
                    }.into_any()
                } else {
                    view! {
                        <p class="text-xs font-medium leading-snug text-fg-primary [overflow-wrap:anywhere]">
                            {move || shown_name.get()}
                        </p>
                    }.into_any()
                }}
                <div class="text-caption text-fg-tertiary">{details}</div>
            </div>
            <Show when=move || target.get().is_some()>
                <button
                    type="button"
                    class=format!("-my-1 {ICON_BUTTON}")
                    aria-label=move || format!("Identify {}", shown_name.get())
                    title="Flash its lights so you can find it"
                    on:click=move |_| {
                        let (Some(target), Some(device)) = (target.get_untracked(), device.get_untracked()) else {
                            return;
                        };
                        let slot_id = port.with_value(|slot| slot.id.clone());
                        spawn_identify("component", async move {
                            api::identify_attachment(
                                &device.id,
                                &slot_id,
                                Some(target.binding_index),
                                Some(target.instance),
                            )
                            .await
                        });
                    }
                >
                    <Icon icon=LuZap width="14px" height="14px" />
                </button>
            </Show>
            <button
                type="button"
                class=format!("-my-1 {ICON_BUTTON} hover:text-status-error!")
                aria-label=move || format!("Remove {}", shown_name.get())
                title="Remove"
                on:click=move |_| drafts.update(|rows| rows.retain(|row| row.row_id != row_id))
            >
                <Icon icon=LuX width="14px" height="14px" />
            </button>
        </li>
    }
}

#[cfg(test)]
mod tests {
    use super::{DraftRow, custom_template};

    /// Two channels can be saved at once, and the daemon refuses an id it has.
    #[test]
    fn parts_described_in_the_same_moment_get_ids_of_their_own() {
        let id = || custom_template(&DraftRow::new_strip(8)).map(|template| template.id);
        assert!(id().is_some());
        assert_ne!(id(), id());
    }
}
