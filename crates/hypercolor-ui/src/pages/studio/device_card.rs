//! The device card for the Studio device pane.
//!
//! Each physical device renders as a card on a neutral surface. Its brand
//! is a thin duotone strip and the vendor mark, no more: the canvas beside
//! it is where the color is. A device with several outputs lists them
//! under a line that counts them, with live component data. In the active
//! zone the card body lights the device's outputs on the canvas, and two
//! trailing icons hide every output and open the operations menu. A screen
//! names the face it shows, on a button that opens the face's settings. A
//! device split across zones lists only this zone's channels, plus a quiet
//! line naming where the rest live. An Unassigned card offers identify and
//! a one-tap add into the active zone instead.

use std::collections::HashSet;
use std::slice::from_ref;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_types::scene::ZoneRole;
use hypercolor_types::spatial::Output;

use crate::api::{self, DeviceSummary, SegmentTopologySummary};
use crate::app::DeviceNames;
use crate::channel_names;
use crate::components::device_card::{
    TopologyShape, TopologyShapeKind, brand_colors, brand_label, brand_vendor, classify_brand,
    classify_device, device_class_icon, driver_identifier_label, topology_shape_kind,
};
use crate::components::layer_panel::layers_refusal;
use crate::icons::*;
use crate::layout_utils;
use crate::pointer_gesture::listener_element;
use crate::toasts;
use crate::vendors::{VendorMark, VendorMarkSize};

use super::device_assignment::ZoneDeviceRow;
use super::device_pane::reveal_pane_zone;
use super::drag::{DragController, FocusReturn};
use super::drag_model::{DropAction, MovePayload, Origin};
use super::layer_target::{add_layer_to_outputs, offers_layer};
use super::move_menu::{MoveMenuAnchor, is_menu_key};
use super::moves::{assignable_segment_count, light_segment_count, perform, zone_name_in};
use super::pane_model::{elsewhere_label, fold_label, found_outputs, selects_part_of};
use super::screen_model::UnplacedDisplay;
use super::{StudioContext, hidden_outputs_storage_key, zone_id_from_storage_key};

/// Element id of a device card's body, keyed by the zone it speaks for
/// (`"unassigned"` for an Unassigned card).
#[must_use]
pub fn device_card_dom_id(zone_key: &str, device_id: &str) -> String {
    format!("device-card-{zone_key}-{device_id}")
}

/// The zone key an Unassigned card's ids use.
pub const UNASSIGNED_KEY: &str = "unassigned";

/// Element id of a placed device card's kebab.
#[must_use]
pub fn device_menu_dom_id(zone_id: &str, device_id: &str) -> String {
    format!("device-menu-{zone_id}-{device_id}")
}

/// Element id of a channel row.
#[must_use]
pub fn channel_row_dom_id(zone_key: &str, device_id: &str, slot_id: &str) -> String {
    format!("channel-row-{zone_key}-{device_id}-{slot_id}")
}

/// How a device card behaves, which decides its trailing actions and
/// whether it carries an in-zone layout (hidden state, per-output toggles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardMode {
    /// The device has outputs in the zone named by `select`: hide-all and
    /// the operations kebab (identify, move, remove).
    #[default]
    Placed,
    /// The device is in no zone: identify, plus a one-tap add into the
    /// zone named by `select`, the active tab.
    Unassigned,
}

/// Outputs of a split device that another zone claims, as the card's
/// "more outputs" line names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elsewhere {
    pub zone_id: String,
    pub zone_name: String,
    pub outputs: usize,
}

/// One row in the per-channel breakdown beneath the card body.
///
/// Captures the channel's identity (slot id, zone name, and the name shown
/// for it) so the component-binding match helper can surface live
/// attachment data against the channel's aliases, plus the output id
/// when the channel has an output in this zone so the row can be
/// hidden individually.
struct ComponentRow {
    /// What the channel is called: the name its owner gave it, else its own.
    name: String,
    shape: TopologyShapeKind,
    led_count: usize,
    /// `Output.id` when this channel has an output in the current zone;
    /// `None` for an Unassigned card or a channel with no placed output,
    /// in which case the row offers no hide toggle.
    output_id: Option<String>,
    /// What the search knows the channel's outputs in this zone by. A name
    /// one was given in the layout need not be the channel's.
    output_names: Vec<String>,
    slot_id: String,
    zone_name: Option<String>,
    /// What dragging the row, or choosing it in "Move to", moves.
    payload: MovePayload,
    dom_id: String,
}

/// One physical device. `select` names the zone the card speaks for: the
/// zone holding its outputs, or, for an Unassigned card, the active tab
/// its "+" adds into.
#[component]
pub fn StudioDeviceCard(
    row: ZoneDeviceRow,
    device: Option<DeviceSummary>,
    select: String,
    /// Placed by default; the Unassigned section passes `Unassigned`.
    #[prop(optional)]
    mode: CardMode,
    /// Other zones holding the rest of a split device's outputs.
    #[prop(optional)]
    elsewhere: Vec<Elsewhere>,
    /// The normalized search filtering the pane; empty when none is. It
    /// can match some of the device's outputs, and while it does the card
    /// lists those alone.
    #[prop(optional)]
    query: String,
    /// Whether the card's output list starts folded.
    #[prop(optional)]
    folds: bool,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let row_device_id = row.device_id.clone();
    // The segments an Unassigned row stands for when it is not the whole
    // device: a screen whose device's lights sit in a zone.
    let part = row.segments.clone();

    let Some(device) = device else {
        return view! {
            <super::offline_device_card::OfflineDeviceCard row=row select=select placed=matches!(mode, CardMode::Placed) />
        }
        .into_any();
    };

    let brand = classify_brand(&device);
    let (primary, secondary) = brand_colors(&brand);
    let vendor = brand_vendor(&brand);
    // A daemon-reported display topology hint is the authoritative
    // "this is a screen" signal, and it carries the real resolution.
    let resolution = display_resolution(&device);
    let class_icon = if resolution.is_some() {
        LuMonitor
    } else {
        device_class_icon(&classify_device(&device))
    };
    // The driver label is the card's identity only when there is no
    // vendor mark to carry it.
    let driver_label = vendor.is_none().then(|| {
        brand_label(&brand).unwrap_or_else(|| {
            let id = if device.origin.driver_id.trim().is_empty() {
                device.origin.backend_id.as_str()
            } else {
                device.origin.driver_id.as_str()
            };
            driver_identifier_label(id).unwrap_or_else(|| id.to_owned())
        })
    });
    let names = expect_context::<DeviceNames>();
    let shown_name = {
        let device = device.clone();
        Signal::derive(move || names.of(&device))
    };
    let name_title = device.name.clone();
    // A screen has no addressable LED tally: its layout topology is a
    // pixel grid. Show the real resolution; LED devices show the count.
    let leds = match resolution {
        Some((width, height)) => format!("{width} \u{d7} {height}"),
        None => led_label(row.led_count),
    };
    let has_screen = resolution.is_some();
    // A screen's card carries a screen glyph and names the face it shows,
    // whether a zone places it or not: a screen no zone places goes on
    // showing its face. `None` for a device with no screen.
    let screen_face = {
        let layout_id = device.layout_device_id.clone();
        let physical_id = device.id.clone();
        let zone_id = select.clone();
        let is_screen = has_screen;
        let is_placed = mode == CardMode::Placed;
        let effects = use_context::<crate::app::EffectsContext>();
        Memo::new(move |_| {
            if !is_screen {
                return None;
            }
            let effect_name = |effect_id: &str| {
                effects?.effects_index.with(|index| {
                    index
                        .iter()
                        .find(|entry| entry.effect.id == effect_id)
                        .map(|entry| entry.effect.name.clone())
                })
            };
            if !is_placed {
                return Some(
                    studio
                        .screens
                        .unplaced_face_name(studio, &physical_id, effect_name),
                );
            }
            let screen = studio.screens.placed.with(|placed| {
                placed
                    .iter()
                    .find(|screen| screen.layout_id == layout_id && screen.zone_id == zone_id)
                    .cloned()
            });
            Some(
                screen
                    .and_then(|screen| studio.screens.card_face_name(studio, &screen, effect_name)),
            )
        })
    };

    // Project the current zone's placements once to resolve channel ids and
    // gather the bulk-hide id set, plus the outputs other zones hold so a
    // split device lists only this zone's channels. An Unassigned card has
    // no placements.
    let placed = mode == CardMode::Placed;
    let (zone_outputs, outputs_elsewhere): (Option<Vec<Output>>, Vec<Output>) = if placed {
        studio.active_scene.with_untracked(|scene| {
            let Some(scene) = scene.as_ref() else {
                return (None, Vec::new());
            };
            let here = scene
                .zones
                .iter()
                .find(|zone| zone.id.to_string() == select)
                .map(api::zone_outputs);
            let elsewhere = scene
                .zones
                .iter()
                .filter(|zone| zone.id.to_string() != select && zone.role != ZoneRole::Display)
                .flat_map(api::zone_outputs)
                .filter(|output| output.device_id == device.layout_device_id)
                .collect();
            (here, elsewhere)
        })
    } else {
        (None, Vec::new())
    };
    let scene_key: Option<String> = placed
        .then(|| {
            studio.active_scene.with_untracked(|scene| {
                scene
                    .as_ref()
                    .map(|scene| hidden_outputs_storage_key(&scene.id.to_string(), &select))
            })
        })
        .flatten();
    let device_output_ids: Vec<String> = zone_outputs
        .as_ref()
        .map(|outputs| {
            outputs
                .iter()
                .filter(|output| output.device_id == device.layout_device_id)
                .map(|output| output.id.clone())
                .collect()
        })
        .unwrap_or_default();

    let total_components = device.segments.len();
    let zone_key = if placed {
        select.clone()
    } else {
        UNASSIGNED_KEY.to_owned()
    };
    let claimed_elsewhere = |channel_name: &str| {
        outputs_elsewhere.iter().any(|output| {
            layout_utils::channel_name_matches_slot_alias(
                output.zone_name.as_deref(),
                Some(channel_name),
            )
        })
    };
    let component_rows: Vec<ComponentRow> = device
        .segments
        .iter()
        .filter_map(|channel| {
            let display_name = channel_names::effective_channel_name(&device, channel);
            let outputs: Vec<&Output> = zone_outputs
                .iter()
                .flatten()
                .filter(|output| {
                    output.device_id == device.layout_device_id
                        && layout_utils::channel_name_matches_slot_alias(
                            output.zone_name.as_deref(),
                            Some(channel.name.as_str()),
                        )
                })
                .collect();
            let output_id = outputs.first().map(|output| output.id.clone());
            let output_names = outputs
                .iter()
                .flat_map(|output| {
                    layout_utils::searched_output_names(output, from_ref(&device), &query)
                })
                .collect();
            // A channel another zone holds belongs to that zone's card; one
            // no zone holds still shows, as it always has.
            if output_id.is_none() && claimed_elsewhere(&channel.name) {
                return None;
            }
            // A channel this zone holds moves as its output; one no zone
            // holds is claimed by its segment.
            let origin = if output_id.is_some() {
                Origin::Zone(select.clone())
            } else {
                Origin::Unassigned
            };
            let payload = MovePayload::channel(
                &device.layout_device_id,
                &device.name,
                &display_name,
                origin,
                output_id.clone(),
                Some(channel.name.clone()),
            );
            Some(ComponentRow {
                name: display_name,
                shape: topology_shape_kind(&channel.topology),
                led_count: channel.led_count as usize,
                output_id,
                output_names,
                dom_id: channel_row_dom_id(&zone_key, &device.layout_device_id, &channel.id),
                slot_id: channel.id.clone(),
                zone_name: Some(channel.name.clone()),
                payload,
            })
        })
        .collect();
    // A row that is a device's screen alone has no channels to list.
    let show_components = part.is_empty() && layout_utils::card_lists_channels(total_components);
    let channels_id = format!("studio-channels-{zone_key}-{row_device_id}");
    // The outputs a search found, once it found any of them.
    let search_keys: Vec<(String, Option<String>, Vec<String>)> = component_rows
        .iter()
        .map(|row| {
            let mut names = vec![row.name.clone()];
            names.extend(row.zone_name.clone());
            names.extend(row.output_names.iter().cloned());
            (row.slot_id.clone(), row.zone_name.clone(), names)
        })
        .collect();
    let physical_id_for_search = device.id.clone();
    let found = Memo::new(move |_| {
        if query.is_empty() {
            return None;
        }
        let names: Vec<Vec<String>> = studio.attachment_cache.with(|cache| {
            let bindings = cache
                .get(&physical_id_for_search)
                .map(Vec::as_slice)
                .unwrap_or_default();
            search_keys
                .iter()
                .map(|(slot_id, zone_name, own)| {
                    let mut names = own.clone();
                    for binding in bindings.iter().filter(|binding| {
                        layout_utils::attachment_binding_matches_slot_alias(
                            &binding.slot_id,
                            [Some(slot_id.as_str()), zone_name.as_deref()],
                        )
                    }) {
                        names.push(binding.template_name.clone());
                        names.extend(binding.name.clone());
                    }
                    names
                })
                .collect()
        });
        found_outputs(&query, &names)
    });
    // The pane rebuilds its cards on scene events, so what the user opened
    // or shut is remembered on the page.
    let list_key = StoredValue::new(channels_id.clone());
    let channels_open = Signal::derive(move || {
        found.with(Option::is_some)
            || studio.output_lists.with(|lists| {
                list_key
                    .with_value(|key| lists.get(key).copied())
                    .unwrap_or(!folds)
            })
    });
    let toggle_channels = move || {
        let open = !channels_open.get_untracked();
        studio.output_lists.update(|lists| {
            lists.insert(list_key.get_value(), open);
        });
    };

    // What the card moves as a whole, then each channel it lists, for the
    // drag and its "Move to" menu.
    let whole = if placed {
        MovePayload::zone_device(
            &device.layout_device_id,
            &device.name,
            &select,
            device_output_ids.clone(),
        )
    } else if part.is_empty() {
        MovePayload::unassigned_device(
            &device.layout_device_id,
            &device.name,
            assignable_segment_count(&device),
        )
    } else {
        // The device's screen alone: its lights sit in a zone already, and
        // adding the screen must not move them.
        MovePayload::unassigned_segments(
            &device.layout_device_id,
            &device.name,
            &format!("{}: screen", device.name),
            part.clone(),
        )
    };
    let add_payload = (mode == CardMode::Unassigned).then(|| whole.clone());
    let mut scopes = vec![(
        if part.is_empty() {
            "Whole device"
        } else {
            "Screen"
        }
        .to_owned(),
        whole.clone(),
    )];
    if show_components {
        scopes.extend(
            component_rows
                .iter()
                .map(|row| (row.name.clone(), row.payload.clone())),
        );
    }
    let scopes = StoredValue::new(scopes);
    // A display with no boxes here has nothing to drag.
    let draggable = !placed || !device_output_ids.is_empty();
    let body_dom_id = device_card_dom_id(&zone_key, &device.layout_device_id);
    let body_focus = StoredValue::new(body_dom_id.clone());

    // Live component bindings for this device, fetched once per card
    // mount and shared via the Studio context cache so each row reads it
    // reactively without re-fetching.
    let physical_id_for_fetch = device.id.clone();
    Effect::new(move |_| {
        fetch_attachments_if_needed(studio, &physical_id_for_fetch);
    });
    let physical_id_for_rows = device.id.clone();

    let strip_style =
        format!("background: linear-gradient(180deg, rgb({primary}), rgb({secondary}))");

    let select_body = select.clone();
    let physical_id = device.id.clone();
    // The Placed card's operations menu (identify / move / remove) expands
    // inline below the body and is toggled by the action cluster's kebab.
    // Capture what it needs before `select` and `device_output_ids` move
    // into `card_actions`.
    let ops_open = super::keyed_disclosure(
        studio.rail_disclosure,
        format!("device-menu::{select}::{row_device_id}"),
    );
    let menu_physical_id = device.id.clone();
    let menu_zone_id = select.clone();
    let hardware_device = zone_outputs.as_ref().and_then(|outputs| {
        let mut probe = outputs.clone();
        super::placement::restore_hardware_layout(
            &mut probe,
            &device,
            studio.render_canvas_size.get_untracked(),
        )
        .then(|| device.clone())
    });
    let kebab_id = device_menu_dom_id(&select, &row_device_id);
    let menu_kebab_id = kebab_id.clone();
    // An Unassigned card carries the device record so its add action can
    // mint outputs and assign them into the zone.
    let add_device = (mode == CardMode::Unassigned).then(|| device.clone());

    // The device's outputs in this zone drive the canvas highlight: clicking
    // selects them, hovering previews them. Empty for an Unassigned device,
    // which owns no box on the spatial canvas.
    let click_outputs = device_output_ids.clone();
    let card_outputs = StoredValue::new(device_output_ids.clone());
    release_hover_on_unmount(studio, device_output_ids.clone());
    // Picking one output on the canvas opens the list it sits in, so the
    // row that lights up is on screen. A list shut again while its output
    // stays picked stays shut, whatever is picked on other cards.
    if placed && show_components {
        Effect::new(move |seen: Option<HashSet<String>>| {
            let selected = studio.selected_output_ids.get();
            let picked = card_outputs.with_value(|outputs| selects_part_of(outputs, &selected));
            let here = card_outputs.with_value(|outputs| {
                outputs
                    .iter()
                    .filter(|id| selected.contains(*id))
                    .cloned()
                    .collect::<HashSet<_>>()
            });
            let untouched = studio
                .output_lists
                .with_untracked(|lists| list_key.with_value(|key| !lists.contains_key(key)));
            if picked && seen.map_or(untouched, |seen| seen != here) {
                studio.output_lists.update(|lists| {
                    lists.insert(list_key.get_value(), true);
                });
            }
            here
        });
    }
    // A screen no zone places has no box to select, so its card opens its
    // layers itself: the face and its settings are edited where the scene
    // keeps them, placed or not.
    let unplaced_display = (mode == CardMode::Unassigned
        && device.segments.iter().any(|segment| {
            matches!(
                segment.topology_hint,
                Some(api::SegmentTopologySummary::Display { .. })
            )
        }))
    .then(|| UnplacedDisplay {
        device_id: device.id.clone(),
        layout_id: device.layout_device_id.clone(),
        name: device.name.clone(),
    });
    let open_display = unplaced_display.clone();
    let open_face_display = unplaced_display.clone();
    let unplaced_id = unplaced_display.map(|display| display.device_id);
    let is_card_selected = Memo::new(move |_| {
        if let Some(device_id) = &unplaced_id {
            return studio.screens.selected.with(|selected| {
                selected.iter().any(|screen| {
                    !screen.placed && screen.device_id.as_deref() == Some(device_id.as_str())
                })
            });
        }
        card_outputs.with_value(|outputs| {
            !outputs.is_empty()
                && studio
                    .selected_output_ids
                    .with(|selected| outputs.iter().all(|id| selected.contains(id)))
        })
    });
    let is_part_selected = Memo::new(move |_| {
        card_outputs.with_value(|outputs| {
            studio
                .selected_output_ids
                .with(|selected| selects_part_of(outputs, selected))
        })
    });
    // Canvas hover, mirrored back: the pointer resting on one of this
    // device's boxes softly lights the card, the counterpart of rail
    // hover lifting the box.
    let is_under_canvas_pointer = Memo::new(move |_| {
        studio.pointer_output_id.with(|under| {
            under
                .as_ref()
                .is_some_and(|id| card_outputs.with_value(|outputs| outputs.contains(id)))
        })
    });
    let look = move || {
        if is_card_selected.get() {
            "border-accent bg-accent/10"
        } else if is_part_selected.get() {
            "border-accent-muted bg-surface-overlay/60"
        } else if is_under_canvas_pointer.get() {
            "border-edge-strong bg-surface-hover/70"
        } else {
            "border-edge-subtle/60 bg-surface-overlay/40 hover:bg-surface-hover/50"
        }
    };

    // Opens the screen's layers: the face it shows and that face's
    // settings, or the picker when it shows none. Selecting the screen is
    // what points the panel at it.
    let face_layout_id = device.layout_device_id.clone();
    let face_zone_id = select.clone();
    let open_face = move |add: bool| {
        if let Some(display) = open_face_display.clone() {
            studio.screens.open_unplaced(studio, display);
        } else {
            let output_id = studio.screens.placed.with_untracked(|placed| {
                placed
                    .iter()
                    .find(|screen| {
                        screen.layout_id == face_layout_id && screen.zone_id == face_zone_id
                    })
                    .map(|screen| screen.output_id.clone())
            });
            let Some(output_id) = output_id else {
                return;
            };
            studio.selected_output_ids.set(HashSet::from([output_id]));
        }
        studio.screens.open(studio, add);
    };
    let open_face = StoredValue::new_local(open_face);
    let list_summary = {
        let outputs = fold_label(placed, component_rows.len());
        // A screen among them has a resolution, which counts none of the
        // lights beside it.
        if has_screen {
            outputs
        } else {
            format!("{outputs} \u{b7} {leds}")
        }
    };

    view! {
        <div
            class=move || format!(
                "group/card relative w-full overflow-hidden rounded-lg border transition-colors duration-150 {}",
                look(),
            )
            on:mouseenter=move |_| {
                studio.hovered_output_ids.set(card_outputs.with_value(|ids| ids.iter().cloned().collect()));
            }
            on:mouseleave=move |_| studio.hovered_output_ids.set(HashSet::new())
        >
            <span
                class="pointer-events-none absolute inset-y-2 left-0 w-[3px] rounded-r-full"
                style=strip_style
                aria-hidden="true"
            />
            <div class="flex items-stretch">
                <button
                    type="button"
                    id=body_dom_id
                    class="flex min-w-0 flex-1 touch-pan-y select-none flex-col justify-center gap-1 py-2 pl-3 pr-1 text-left [-webkit-touch-callout:none]"
                    class=("pb-1", show_components || has_screen)
                    on:pointerdown=move |ev: web_sys::PointerEvent| {
                        if draggable {
                            drag.press(&ev, whole.clone());
                        }
                    }
                    on:contextmenu=move |ev: web_sys::MouseEvent| {
                        if drag.holds_touch() {
                            return;
                        }
                        ev.prevent_default();
                        drag.menu.set(Some(MoveMenuAnchor::at(
                            f64::from(ev.client_x()),
                            f64::from(ev.client_y()),
                            scopes.get_value(),
                            0,
                            FocusReturn { target: body_focus.get_value(), fallback: None },
                        )));
                    }
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if !is_menu_key(&ev) {
                            return;
                        }
                        ev.prevent_default();
                        if let Some(element) = listener_element(&ev) {
                            drag.menu.set(Some(MoveMenuAnchor::below(
                                &element,
                                scopes.get_value(),
                                0,
                                FocusReturn { target: body_focus.get_value(), fallback: None },
                            )));
                        }
                    }
                    on:click=move |_| {
                        if let Some(display) = open_display.clone() {
                            studio.screens.open_unplaced(studio, display);
                            return;
                        }
                        if studio.selected_surface_id.get_untracked().as_deref() != Some(select_body.as_str()) {
                            studio.selected_surface_id.set(Some(select_body.clone()));
                        }
                        studio.selected_output_ids.set(click_outputs.iter().cloned().collect());
                    }
                >
                    // Names wrap to a second line before they truncate:
                    // the pane is narrow and model suffixes matter.
                    <div class="flex items-start gap-1.5">
                        <span class="mt-0.5 flex shrink-0 text-fg-tertiary">
                            {match vendor {
                                Some(v) => {
                                    view! { <VendorMark vendor=v size=VendorMarkSize::Xs /> }
                                        .into_any()
                                }
                                None => {
                                    view! { <Icon icon=class_icon width="13px" height="13px" /> }
                                        .into_any()
                                }
                            }}
                        </span>
                        <span
                            class="line-clamp-2 min-w-0 flex-1 break-words text-xs font-medium leading-4 text-fg-primary"
                            title=name_title
                        >
                            {shown_name}
                        </span>
                    </div>
                    // A card that lists its outputs counts them, LEDs and
                    // all, on the line that opens the list.
                    {(!show_components).then(|| view! {
                        <div class="flex min-w-0 items-center gap-1.5 text-caption text-fg-tertiary">
                            <span class="shrink-0 whitespace-nowrap tabular-nums">{leds}</span>
                            {driver_label.map(|label| view! {
                                <span class="shrink-0">"\u{b7}"</span>
                                <span class="min-w-0 truncate">{label}</span>
                            })}
                        </div>
                    })}
                </button>
                {card_actions(CardActionsArgs {
                    studio,
                    drag,
                    mode,
                    select,
                    physical_id: Some(physical_id),
                    output_ids: device_output_ids,
                    scene_key: scene_key.clone(),
                    add_device,
                    add_payload,
                    ops_open,
                    kebab_id,
                })}
            </div>
            {(mode == CardMode::Placed)
                .then(move || {
                    view! {
                        <div class=("hidden", move || !ops_open.get())>
                            {card_ops_menu(
                                studio,
                                drag,
                                ops_open,
                                menu_physical_id,
                                menu_kebab_id,
                                scopes,
                                hardware_device.map(|device| (menu_zone_id, device)),
                            )}
                        </div>
                    }
                })}
            // The face a screen shows, and the way to its settings.
            {has_screen.then(|| view! {
                <button
                    type="button"
                    class="flex min-h-6 w-full items-center gap-1.5 pb-0.5 pl-3 pr-2.5 text-left text-caption text-fg-secondary transition-colors hover:text-fg-primary pointer-coarse:min-h-11"
                    title=move || if screen_face.with(|face| matches!(face, Some(Some(_)))) {
                        "Open this screen's face and its settings"
                    } else {
                        "Give this screen a face"
                    }
                    aria-label=move || match screen_face.get().flatten() {
                        Some(face) => format!("{face}: face settings for {}", shown_name.get()),
                        None => format!("Choose a face for {}", shown_name.get()),
                    }
                    data-card-face=""
                    on:click=move |_| {
                        let add = screen_face.with_untracked(|face| matches!(face, Some(None)));
                        open_face.with_value(|open| open(add));
                    }
                >
                    <span class="flex shrink-0 text-accent">
                        <Icon icon=LuMonitor width="12px" height="12px" />
                    </span>
                    <span class="min-w-0 flex-1 truncate">
                        {move || screen_face.get().flatten().unwrap_or_else(|| "Choose a face".to_owned())}
                    </span>
                    <span class="flex shrink-0 text-fg-tertiary">
                        <Icon icon=LuSlidersHorizontal width="12px" height="12px" />
                    </span>
                </button>
            })}
            {show_components
                .then(move || {
                    let scene_key = scene_key.clone();
                    view! {
                        <button
                            type="button"
                            class="flex min-h-6 w-full items-center gap-1 pb-1 pl-2.5 pr-2.5 text-left text-caption tabular-nums text-fg-tertiary transition-colors hover:text-fg-primary pointer-coarse:min-h-11"
                            aria-expanded=move || channels_open.get().to_string()
                            aria-controls=channels_id.clone()
                            on:click=move |_| toggle_channels()
                        >
                            <Icon
                                icon=LuChevronRight
                                width="12px"
                                height="12px"
                                {..}
                                class="shrink-0 transition-transform duration-200"
                                class=("rotate-90", move || channels_open.get())
                            />
                            <span class="min-w-0 truncate">{list_summary}</span>
                        </button>
                        <div
                            id=channels_id.clone()
                            class="studio-disclosure"
                            data-open=move || channels_open.get().to_string()
                            inert=move || (!channels_open.get()).then_some("")
                            aria-hidden=move || (!channels_open.get()).to_string()
                        >
                            <div class="min-h-0 overflow-hidden">
                                <div class="space-y-px border-t border-edge-subtle/45 px-1.5 py-1">
                                    {component_rows
                                        .into_iter()
                                        .enumerate()
                                        .map(|(index, row)| {
                                            let row = component_row_view(
                                                studio,
                                                drag,
                                                scene_key.clone(),
                                                physical_id_for_rows.clone(),
                                                row,
                                                scopes,
                                                card_outputs,
                                            );
                                            view! {
                                                <div class:hidden=move || found.with(|found| {
                                                    found.as_ref().is_some_and(|found| !found[index])
                                                })>
                                                    {row}
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>
                        </div>
                    }
                })}
            {(!elsewhere.is_empty())
                .then(move || {
                    view! {
                        <div class="border-t border-edge-subtle/45 px-3 py-0.5">
                            {elsewhere
                                .into_iter()
                                .map(|hint| {
                                    let zone_id = hint.zone_id.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="flex min-h-6 w-full items-center gap-1 text-left text-caption text-fg-tertiary transition-colors hover:text-fg-primary pointer-coarse:min-h-11"
                                            on:click=move |_| reveal_pane_zone(studio, &zone_id)
                                        >
                                            <span class="min-w-0 truncate">
                                                {elsewhere_label(hint.outputs, &hint.zone_name)}
                                            </span>
                                            <Icon icon=LuChevronRight width="10px" height="10px" />
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    }
                })}
        </div>
    }
    .into_any()
}

/// A trailing icon button on a card.
const CARD_ACTION: &str = "btn-press flex h-7 w-7 items-center justify-center rounded-md \
                           transition-[color,background-color,opacity] pointer-coarse:h-11 pointer-coarse:w-9";

/// Classes for a control a card shows once it is pointed at, focused, or
/// touched, or at all times while `held`: a state worth seeing.
fn quiet_until_hover(held: bool) -> &'static str {
    if held {
        "opacity-100"
    } else {
        "opacity-0 focus-visible:opacity-100 group-hover/card:opacity-100 pointer-coarse:opacity-100"
    }
}

struct CardActionsArgs {
    studio: StudioContext,
    drag: DragController,
    mode: CardMode,
    select: String,
    physical_id: Option<String>,
    output_ids: Vec<String>,
    scene_key: Option<String>,
    add_device: Option<DeviceSummary>,
    /// What an Unassigned card's "+" adds: the whole device, or the part
    /// of it the card stands for.
    add_payload: Option<MovePayload>,
    ops_open: RwSignal<bool>,
    kebab_id: String,
}

/// The trailing-edge action cluster, capped at two icons. A placed device
/// gets hide-all, which toggles every output in unison, and a kebab that
/// opens the inline operations menu (identify / move / remove). An
/// Unassigned device gets identify and a one-tap add into the active tab.
fn card_actions(args: CardActionsArgs) -> impl IntoView {
    let CardActionsArgs {
        studio,
        drag,
        mode,
        select,
        physical_id,
        output_ids,
        scene_key,
        add_device,
        add_payload,
        ops_open,
        kebab_id,
    } = args;
    let (identifying, set_identifying) = signal(false);
    // Only an Unassigned card shows identify, and it carries the device.
    let identify_label = add_device.as_ref().map_or_else(
        || "Identify".to_owned(),
        |device| format!("Identify {}", expect_context::<DeviceNames>().of(device)),
    );
    // Hide-all is only meaningful when the card sits in a real zone
    // (so it has a scene_key) and the device actually owns outputs
    // there (otherwise there is nothing to toggle).
    let hide_all_pair: Option<(String, Vec<String>)> = scene_key
        .filter(|_| !output_ids.is_empty())
        .map(|key| (key, output_ids));
    view! {
        <div class="flex shrink-0 items-center self-start pr-1 pt-0.5">
            {hide_all_pair
                .map(|(key, ids)| {
                    let probe_key = key.clone();
                    let probe_ids = ids.clone();
                    let all_hidden = Signal::derive(move || {
                        studio.hidden_outputs.with(|map| {
                            map.get(&probe_key).is_some_and(|hidden| {
                                probe_ids.iter().all(|id| hidden.contains(id))
                            })
                        })
                    });
                    let toggle_key = key;
                    let toggle_ids = ids;
                    view! {
                        <button
                            type="button"
                            // At rest the eye waits for the pointer, the
                            // keyboard, or a finger; shut, it says so.
                            class=move || format!(
                                "{CARD_ACTION} text-fg-tertiary hover:text-fg-primary {}",
                                quiet_until_hover(all_hidden.get()),
                            )
                            title=move || {
                                if all_hidden.get() {
                                    "Show every output for this device"
                                } else {
                                    "Hide every output for this device"
                                }
                            }
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                let currently_all = all_hidden.get();
                                let key = toggle_key.clone();
                                let ids = toggle_ids.clone();
                                studio
                                    .hidden_outputs
                                    .update(|map| {
                                        let entry = map.entry(key).or_default();
                                        for id in ids {
                                            if currently_all {
                                                entry.remove(&id);
                                            } else {
                                                entry.insert(id);
                                            }
                                        }
                                    });
                            }
                        >
                            {move || {
                                if all_hidden.get() {
                                    view! { <Icon icon=LuEyeOff width="14px" height="14px" /> }
                                        .into_any()
                                } else {
                                    view! { <Icon icon=LuEye width="14px" height="14px" /> }
                                        .into_any()
                                }
                            }}
                        </button>
                    }
                })}
            {physical_id
                .filter(|_| !matches!(mode, CardMode::Placed))
                .map(|id| {
                    let identify_id = id.clone();
                    view! {
                        <button
                            type="button"
                            class=format!("{CARD_ACTION} text-fg-tertiary hover:text-fg-primary disabled:cursor-wait disabled:opacity-60")
                            title="Identify (flash the hardware)"
                            aria-label=identify_label.clone()
                            disabled=move || identifying.get()
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                if identifying.get_untracked() {
                                    return;
                                }
                                identify_device_now(&identify_id, set_identifying);
                            }
                        >
                            <span class=move || if identifying.get() { "animate-pulse" } else { "" }>
                                <Icon icon=LuZap width="14px" height="14px" />
                            </span>
                        </button>
                    }
                })}
            {match mode {
                CardMode::Placed => Some(
                    view! {
                        <button
                            type="button"
                            id=kebab_id
                            class=format!("{CARD_ACTION} text-fg-tertiary hover:text-fg-primary aria-expanded:text-fg-primary")
                            aria-expanded=move || ops_open.get().to_string()
                            title="Device options"
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                ops_open.update(|open| *open = !*open);
                            }
                        >
                            <Icon icon=LuEllipsis width="14px" height="14px" />
                        </button>
                    }
                    .into_any(),
                ),
                CardMode::Unassigned => add_device.zip(add_payload).map(|(device, payload)| {
                    // Read live, so a zone renamed after this card mounted
                    // is the one the button names.
                    let target = {
                        let select = select.clone();
                        Memo::new(move |_| {
                            studio
                                .active_scene
                                .with(|scene| zone_name_in(scene.as_ref(), &select))
                        })
                    };
                    let device_name = expect_context::<DeviceNames>().of(&device);
                    // A screen placed on its own is what was asked for, so
                    // it is selected where it lands and the chip and the
                    // panel follow it. A device that brings lights too
                    // keeps the selection where it was.
                    let screen_alone = device.segments.iter().any(|segment| {
                        matches!(
                            segment.topology_hint,
                            Some(api::SegmentTopologySummary::Display { .. })
                        )
                    }) && (light_segment_count(&device) == 0 || !payload.segments.is_empty());
                    view! {
                        <button
                            type="button"
                            class=format!("{CARD_ACTION} text-accent hover:bg-accent-subtle disabled:opacity-40")
                            title=move || format!("Add to {}", target.get())
                            aria-label=move || format!("Add {device_name} to {}", target.get())
                            disabled=move || studio.history.busy.get()
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                let payload = payload.clone();
                                let focus = FocusReturn {
                                    target: device_card_dom_id(&select, &device.layout_device_id),
                                    fallback: None,
                                };
                                perform(drag, payload, DropAction::MoveTo(select.clone()), Some(focus));
                                if screen_alone {
                                    studio.screens.placing.set(Some(device.layout_device_id.clone()));
                                }
                            }
                        >
                            <Icon icon=LuPlus width="14px" height="14px" />
                        </button>
                    }
                    .into_any()
                }),
            }}
        </div>
    }
}

/// The Placed device card's operations menu, folded behind the card's
/// kebab so the action cluster stays at two icons. Expands inline below
/// the card body. "Move to" opens the shared menu of what moves and where;
/// "Remove from this zone" releases the whole device.
fn card_ops_menu(
    studio: StudioContext,
    drag: DragController,
    ops_open: RwSignal<bool>,
    physical_id: String,
    kebab_id: String,
    scopes: StoredValue<Vec<(String, MovePayload)>>,
    hardware_layout: Option<(String, DeviceSummary)>,
) -> impl IntoView {
    let (identifying, set_identifying) = signal(false);
    let identify_id = StoredValue::new(physical_id);
    let kebab_id = StoredValue::new(kebab_id);
    let layer_refusal = Memo::new(move |_| {
        scopes.with_value(|scopes| match &scopes.first()?.1.origin {
            Origin::Zone(zone_id) => layers_refusal(studio.active_scene, zone_id),
            Origin::Unassigned => None,
        })
    });

    let row = "btn-press flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left \
               text-caption transition-colors pointer-coarse:min-h-11";

    view! {
        <div class="space-y-0.5 border-y border-edge-subtle/45 bg-surface-sunken/60 px-1.5 py-1.5">
            <button
                type="button"
                class=format!("{row} text-fg-secondary hover:bg-surface-hover/40 disabled:opacity-60")
                disabled=move || identifying.get()
                on:click=move |ev: web_sys::MouseEvent| {
                    ev.stop_propagation();
                    ops_open.set(false);
                    identify_device_now(&identify_id.get_value(), set_identifying);
                }
            >
                <Icon icon=LuZap width="12px" height="12px" />
                <span>"Identify"</span>
            </button>
            // A layer for this device alone: its outputs in this zone become
            // the new layer's target.
            <Show when=move || {
                scopes.with_value(|scopes| {
                    scopes.first().is_some_and(|(_, whole)| match &whole.origin {
                        Origin::Zone(zone_id) => offers_layer(studio, zone_id, &whole.outputs),
                        Origin::Unassigned => false,
                    })
                })
            }>
                <button
                    type="button"
                    class=format!("{row} text-fg-secondary hover:bg-surface-hover/40 disabled:cursor-not-allowed disabled:opacity-40")
                    disabled=move || layer_refusal.with(Option::is_some)
                    title=move || layer_refusal.get()
                    on:click=move |ev: web_sys::MouseEvent| {
                        ev.stop_propagation();
                        ops_open.set(false);
                        scopes.with_value(|scopes| {
                            if let Some((_, whole)) = scopes.first()
                                && let Origin::Zone(zone_id) = &whole.origin
                            {
                                add_layer_to_outputs(studio, zone_id, &whole.outputs);
                            }
                        });
                    }
                >
                    <Icon icon=LuLayers width="12px" height="12px" />
                    <span>"Add layer to this device"</span>
                </button>
            </Show>
            <button
                type="button"
                class=format!("{row} text-fg-secondary hover:bg-surface-hover/40 disabled:opacity-40")
                aria-haspopup="menu"
                disabled=move || studio.history.busy.get()
                on:click=move |ev: web_sys::MouseEvent| {
                    ev.stop_propagation();
                    // Hang the menu under the kebab: this drawer collapses as
                    // the menu opens, so a menu hung from this row would
                    // float over the next card.
                    let kebab = browser_document()
                        .and_then(|doc| doc.get_element_by_id(&kebab_id.get_value()));
                    let Some(element) = kebab.or_else(|| listener_element(&ev)) else {
                        return;
                    };
                    let anchor = MoveMenuAnchor::below(
                        &element,
                        scopes.get_value(),
                        0,
                        FocusReturn { target: kebab_id.get_value(), fallback: None },
                    );
                    ops_open.set(false);
                    drag.menu.set(Some(anchor));
                }
            >
                <Icon icon=LuArrowRightLeft width="12px" height="12px" />
                <span class="flex-1">"Move to"</span>
                <Icon icon=LuChevronRight width="11px" height="11px" />
            </button>
            {hardware_layout.map(|(zone_id, device)| {
                let hardware_zone_id = StoredValue::new(zone_id);
                view! {
                <button
                    type="button"
                    class=format!("{row} text-fg-secondary hover:bg-surface-hover/40 disabled:opacity-40")
                    title=move || if studio.selected_surface_id.get().as_deref() == Some(&hardware_zone_id.get_value()) {
                        "Restore the arrangement detected from this device"
                    } else {
                        "Select this zone to restore its hardware layout"
                    }
                    disabled=move || studio.history.busy.get()
                        || studio.selected_surface_id.get().as_deref() != Some(&hardware_zone_id.get_value())
                    on:click=move |ev: web_sys::MouseEvent| {
                        ev.stop_propagation();
                        ops_open.set(false);
                        studio.history.restore_hardware_layout(hardware_zone_id.get_value(), device.clone());
                    }
                >
                    <Icon icon=LuGrid2x2 width="12px" height="12px" />
                    <span>"Hardware layout"</span>
                </button>
                }
            })}
            <button
                type="button"
                class=format!("{row} text-status-error hover:bg-surface-hover/40 disabled:opacity-40")
                disabled=move || studio.history.busy.get()
                on:click=move |ev: web_sys::MouseEvent| {
                    ev.stop_propagation();
                    ops_open.set(false);
                    let Some(whole) = scopes.with_value(|scopes| scopes.first().map(|(_, whole)| whole.clone())) else {
                        return;
                    };
                    let focus = FocusReturn { target: kebab_id.get_value(), fallback: None };
                    perform(drag, whole, DropAction::Unassign, Some(focus));
                }
            >
                <Icon icon=LuTrash2 width="12px" height="12px" />
                <span>"Remove from this zone"</span>
            </button>
        </div>
    }
}

/// Render one per-channel row beneath the card body.
///
/// Each row shows the channel's topology shape and name, a live
/// component badge listing what is bound to this channel, the channel's
/// LED count, and a per-output hide toggle when the channel has an output
/// in the current zone. Hidden state is per-(scene, zone) client UI state,
/// not the daemon's `layout_auto_exclusions`. The row drags on its own,
/// and its context menu (or Shift+F10) opens "Move to" for this channel.
fn component_row_view(
    studio: StudioContext,
    drag: DragController,
    scene_key: Option<String>,
    physical_device_id: String,
    row: ComponentRow,
    scopes: StoredValue<Vec<(String, MovePayload)>>,
    // Every output of the row's card: what the pointer is on again once it
    // leaves the row for the rest of the card.
    card_outputs: StoredValue<Vec<String>>,
) -> impl IntoView {
    let ComponentRow {
        name,
        shape,
        led_count,
        output_id,
        slot_id,
        zone_name,
        payload,
        dom_id,
        ..
    } = row;
    // The row's own entry in the card's "Move to" scopes.
    let scope =
        scopes.with_value(|scopes| scopes.iter().position(|(_, scoped)| *scoped == payload));
    let focus = StoredValue::new(FocusReturn {
        target: dom_id.clone(),
        fallback: None,
    });

    // Bindings that target THIS channel, filtered through the shared
    // alias helper so its slot id and its channel name both match.
    let binding_device = physical_device_id;
    let binding_slot_id = slot_id;
    let binding_zone_name = zone_name;
    let bindings = Signal::derive(move || {
        studio.attachment_cache.with(|cache| {
            cache
                .get(&binding_device)
                .map(|all| {
                    all.iter()
                        .filter(|binding| {
                            layout_utils::attachment_binding_matches_slot_alias(
                                &binding.slot_id,
                                [Some(binding_slot_id.as_str()), binding_zone_name.as_deref()],
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    // The eye toggle only renders when both the scene_key and the
    // output id are known, so the row sits in a real zone and the
    // channel has a placed output to hide.
    let hide_pair: Option<(String, String)> = match (&scene_key, &output_id) {
        (Some(key), Some(id)) => Some((key.clone(), id.clone())),
        _ => None,
    };
    // A channel with nothing to hide keeps the toggle's place, so the
    // counts line up down the card.
    let holds_toggle_place = scene_key.is_some() && output_id.is_none();
    let row_probe_pair = hide_pair.clone();
    let is_hidden = Signal::derive(move || {
        let Some((key, id)) = row_probe_pair.as_ref() else {
            return false;
        };
        studio
            .hidden_outputs
            .with(|map| map.get(key).is_some_and(|hidden| hidden.contains(id)))
    });

    // A channel with a placed output is interactive: click highlights it on
    // the canvas, hover previews it. A channel with no output in this zone
    // (an Unassigned card, an unplaced segment) just reads as a label.
    let interactive = output_id.is_some();
    let click_output = output_id.clone();
    let key_output = output_id.clone();
    let enter_output = output_id.clone();
    let row_selected_id = output_id.clone();
    // The row's zone is the scene_key's zone half; a click from a card
    // expanded under another zone brings that zone onto the Stage first.
    let row_zone_id = scene_key.as_deref().and_then(zone_id_from_storage_key);
    let key_zone_id = row_zone_id.clone();
    let row_output_id = output_id.clone();
    let pointer_row_id = output_id.clone();
    let is_row_under_canvas_pointer = Memo::new(move |_| {
        pointer_row_id.as_ref().is_some_and(|id| {
            studio
                .pointer_output_id
                .with(|under| under.as_deref() == Some(id.as_str()))
        })
    });
    let is_row_selected = Signal::derive(move || {
        row_selected_id
            .as_ref()
            .is_some_and(|id| studio.selected_output_ids.with(|sel| sel.contains(id)))
    });

    view! {
        <div
            id=dom_id
            data-output-id=row_output_id
            class=move || format!(
                "group/row flex min-h-7 touch-pan-y select-none items-center gap-2 rounded-md pl-1.5 pr-0.5 transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent [-webkit-touch-callout:none] pointer-coarse:min-h-11 {}",
                if is_row_selected.get() {
                    "cursor-pointer bg-accent/15 text-fg-primary"
                } else if is_row_under_canvas_pointer.get() {
                    "cursor-pointer bg-surface-hover text-fg-primary"
                } else if interactive {
                    "cursor-pointer text-fg-secondary hover:bg-surface-hover"
                } else {
                    "text-fg-tertiary"
                },
            )
            aria-pressed=move || interactive.then(|| is_row_selected.get().to_string())
            role=interactive.then_some("button")
            tabindex=interactive.then_some("0")
            on:click=move |_| {
                if let Some(id) = click_output.clone() {
                    select_output_in_zone(studio, row_zone_id.as_deref(), id);
                }
            }
            on:pointerdown=move |ev: web_sys::PointerEvent| drag.press(&ev, payload.clone())
            on:contextmenu=move |ev: web_sys::MouseEvent| {
                let Some(index) = scope.filter(|_| !drag.holds_touch()) else {
                    return;
                };
                ev.prevent_default();
                drag.menu.set(Some(
                    MoveMenuAnchor::at(
                        f64::from(ev.client_x()),
                        f64::from(ev.client_y()),
                        scopes.get_value(),
                        index,
                        focus.get_value(),
                    )
                    .with_layer(),
                ));
            }
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                if is_menu_key(&ev) {
                    ev.prevent_default();
                    if let (Some(index), Some(element)) = (scope, listener_element(&ev)) {
                        drag.menu.set(Some(
                            MoveMenuAnchor::below(
                                &element,
                                scopes.get_value(),
                                index,
                                focus.get_value(),
                            )
                            .with_layer(),
                        ));
                    }
                    return;
                }
                if matches!(ev.key().as_str(), "Enter" | " ")
                    && let Some(id) = key_output.clone()
                {
                    ev.prevent_default();
                    select_output_in_zone(studio, key_zone_id.as_deref(), id);
                }
            }
            on:mouseenter=move |_| {
                if let Some(id) = enter_output.clone() {
                    studio.hovered_output_ids.set(HashSet::from([id]));
                }
            }
            on:mouseleave=move |_| {
                studio.hovered_output_ids.set(card_outputs.with_value(|ids| ids.iter().cloned().collect()));
            }
        >
            <div class="h-3 w-3 shrink-0 text-fg-tertiary">
                <TopologyShape kind=shape size=12 />
            </div>
            <div class="min-w-0 flex-1">
                <div class="truncate text-caption">{name}</div>
                {move || {
                    let bindings = bindings.get();
                    if bindings.is_empty() {
                        return None;
                    }
                    let total: u32 = bindings.iter().map(|b| b.instances.max(1)).sum();
                    let label = if total == 1 {
                        bindings[0]
                            .name
                            .clone()
                            .unwrap_or_else(|| bindings[0].template_name.clone())
                    } else {
                        format!("{total} components")
                    };
                    let title = bindings
                        .iter()
                        .map(|b| {
                            let name = b
                                .name
                                .clone()
                                .unwrap_or_else(|| b.template_name.clone());
                            if b.instances > 1 {
                                format!(
                                    "{name} \u{d7}{} ({} LEDs)",
                                    b.instances, b.effective_led_count,
                                )
                            } else {
                                format!("{name} ({} LEDs)", b.effective_led_count)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    Some(
                        view! {
                            <div class="truncate pb-0.5 text-micro text-fg-tertiary" title=title>{label}</div>
                        },
                    )
                }}
            </div>
            // An empty channel has no count to give.
            {(led_count > 0).then(|| view! {
                <span class="shrink-0 text-micro tabular-nums text-fg-tertiary" title=led_label(u32::try_from(led_count).unwrap_or(u32::MAX))>
                    {led_count}
                </span>
            })}
            {holds_toggle_place.then(|| view! {
                <span class="w-6 shrink-0 pointer-coarse:w-9" aria-hidden="true" />
            })}
            {hide_pair
                .map(|(key, id)| {
                    view! {
                        <button
                            type="button"
                            class=move || format!(
                                "btn-press flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-fg-tertiary transition-[color,opacity] hover:text-fg-primary pointer-coarse:h-11 pointer-coarse:w-9 {}",
                                if is_hidden.get() {
                                    "opacity-100"
                                } else {
                                    "opacity-0 focus-visible:opacity-100 group-hover/row:opacity-100 pointer-coarse:opacity-100"
                                },
                            )
                            title=move || {
                                if is_hidden.get() { "Show output" } else { "Hide output" }
                            }
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                let key = key.clone();
                                let id = id.clone();
                                studio
                                    .hidden_outputs
                                    .update(|map| {
                                        let entry = map.entry(key).or_default();
                                        if !entry.remove(&id) {
                                            entry.insert(id);
                                        }
                                    });
                            }
                        >
                            {move || {
                                if is_hidden.get() {
                                    view! { <Icon icon=LuEyeOff width="12px" height="12px" /> }
                                        .into_any()
                                } else {
                                    view! { <Icon icon=LuEye width="12px" height="12px" /> }
                                        .into_any()
                                }
                            }}
                        </button>
                    }
                })}
        </div>
    }
}

/// Lazily populate the Studio-wide attachment cache for one device.
///
/// Cards trigger this once on mount, and the pane's search for every
/// device once. The check on the cache lets the same device's card
/// unmount and remount without re-fetching, and lets every card share one
/// cache entry per physical device.
pub(super) fn fetch_attachments_if_needed(studio: StudioContext, physical_device_id: &str) {
    if physical_device_id.is_empty() {
        return;
    }
    if studio
        .attachment_cache
        .with_untracked(|cache| cache.contains_key(physical_device_id))
    {
        return;
    }
    let id = physical_device_id.to_owned();
    spawn_local(async move {
        if let Ok(profile) = api::fetch_device_attachments(&id).await {
            studio.attachment_cache.update(|cache| {
                cache.insert(id, profile.bindings);
            });
        }
    });
}

/// Flash a device's LEDs so the user can locate it physically.
fn identify_device_now(device_id: &str, set_identifying: WriteSignal<bool>) {
    let device_id = device_id.to_owned();
    set_identifying.set(true);
    spawn_local(async move {
        match api::identify_device(&device_id).await {
            Ok(()) => toasts::toast_success("Flashing device"),
            Err(error) => toasts::toast_error(&format!("Identify failed: {error}")),
        }
        set_identifying.set(false);
    });
}

/// Group a number's digits in threes: `230400` → `"230,400"`.
fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && (bytes.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(*byte));
    }
    out
}

/// A device's display resolution in pixels, from the first segment the
/// daemon tags with a `Display` topology hint. Ordinary LED segments are
/// strips, rings, and matrices.
fn display_resolution(device: &DeviceSummary) -> Option<(u32, u32)> {
    device
        .segments
        .iter()
        .find_map(|zone| match zone.topology_hint {
            Some(SegmentTopologySummary::Display { width, height, .. }) => Some((width, height)),
            _ => None,
        })
}

/// Vendor stand-in word for a device that is placed in the layout but
/// absent from the registry. The raw backend id (`razer:1532:…`) is never
/// shown (§4); this maps its leading backend token to a vendor name, or
/// the neutral "Device" when the token is unrecognized.
pub(super) fn friendly_offline_label(device_id: &str) -> &'static str {
    let token = device_id.split(':').next().unwrap_or("");
    match token.to_ascii_lowercase().as_str() {
        "razer" => "Razer",
        "corsair" => "Corsair",
        "asus" | "aura" => "ASUS",
        "nzxt" => "NZXT",
        "lianli" | "ene" => "Lian Li",
        "wled" => "WLED",
        "hue" | "philips" => "Philips Hue",
        "govee" => "Govee",
        "ite" => "Gigabyte",
        "nanoleaf" => "Nanoleaf",
        "dygma" => "Dygma",
        "nollie" => "Nollie",
        "prismrgb" | "prism" => "PrismRGB",
        "qmk" => "QMK",
        "ableton" | "push" => "Ableton",
        _ => "Device",
    }
}

/// "1 LED" / "1,406 LEDs".
fn led_label(count: u32) -> String {
    if count == 1 {
        "1 LED".to_owned()
    } else {
        format!("{} LEDs", group_digits(u64::from(count)))
    }
}

/// Select one output on the canvas, bringing its zone onto the Stage
/// first when the row was clicked under a zone that is not the current
/// surface. The surface switch clears the selection, so the output is
/// selected after it.
fn select_output_in_zone(studio: StudioContext, zone_id: Option<&str>, output_id: String) {
    match zone_id {
        Some(zone_id) => select_outputs_in_zone(studio, zone_id, HashSet::from([output_id])),
        None => studio.selected_output_ids.set(HashSet::from([output_id])),
    }
}

/// Select outputs on the canvas, bringing their zone onto the Stage first
/// when it is not the current surface. The switch's effects (which clear
/// the selection and reload the canvas) run after the calling handler, so
/// the outputs land a frame later, and only if nothing newer claimed the
/// selection in between.
fn select_outputs_in_zone(studio: StudioContext, zone_id: &str, outputs: HashSet<String>) {
    if studio.selected_surface_id.get_untracked().as_deref() != Some(zone_id) {
        studio.selected_surface_id.set(Some(zone_id.to_owned()));
        request_animation_frame(move || {
            let untouched = studio
                .selected_output_ids
                .try_with_untracked(HashSet::is_empty)
                .unwrap_or(false);
            if untouched {
                studio.selected_output_ids.try_set(outputs);
            }
        });
        return;
    }
    studio.selected_output_ids.set(outputs);
}

/// A hovered card or row can unmount without a `mouseleave` (collapse,
/// search, scene refresh); drop its hover so the canvas does not stay
/// dimmed around a phantom highlight.
fn release_hover_on_unmount(studio: StudioContext, outputs: Vec<String>) {
    on_cleanup(move || {
        let held = studio
            .hovered_output_ids
            .try_with_untracked(|hovered| {
                !hovered.is_empty() && outputs.iter().any(|id| hovered.contains(id))
            })
            .unwrap_or(false);
        if held {
            studio.hovered_output_ids.try_set(HashSet::new());
        }
    });
}
