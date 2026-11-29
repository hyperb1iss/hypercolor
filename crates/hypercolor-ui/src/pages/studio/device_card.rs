//! The device card for the Studio device pane.
//!
//! Each physical device renders as a card carrying its brand identity: a
//! duotone accent strip, the vendor mark, the LED count, and a
//! per-channel breakdown with live component data. In the active zone
//! the card body lights the device's outputs on the canvas, and two
//! trailing icons hide every output and open the operations menu. A
//! device split across zones lists only this zone's channels, plus a
//! quiet line naming where the rest live. An Unassigned card offers
//! identify and a one-tap add into the active zone instead.

use std::collections::HashSet;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_types::attachment::ComponentSuggestedZone;
use hypercolor_types::scene::ZoneRole;
use hypercolor_types::spatial::{LedTopology, Output};

use crate::api::{self, DeviceSummary, SegmentTopologySummary};
use crate::channel_names;
use crate::components::device_card::{
    TopologyShape, TopologyShapeKind, brand_colors, brand_label, brand_vendor, classify_brand,
    classify_device, device_class_icon, driver_identifier_label, topology_shape_kind,
};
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
use super::pane_model::{
    card_rows, elsewhere_label, fold_label, output_list_folds, selects_part_of,
};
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

/// One row in the per-channel breakdown beneath the card body: a whole
/// channel, or one bound component of a channel.
///
/// Captures the channel's identity (slot id, zone name, and display
/// name) so the component-binding match helper can surface live
/// attachment data against the channel's aliases, plus the output ids
/// the row has in this zone so the row can be hidden individually.
struct ComponentRow {
    /// What the row is called: the channel's label, or the component's
    /// name.
    name: String,
    shape: TopologyShapeKind,
    led_count: usize,
    /// `Output.id`s the row has in the current zone. Empty for an
    /// Unassigned card or a row with no placed output, in which case the
    /// row offers no hide toggle.
    outputs: Vec<String>,
    slot_id: String,
    zone_name: Option<String>,
    display_name: String,
    /// Whether the row is one component, which names its channel beneath
    /// it instead of the channel's bindings.
    component: bool,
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
    /// Whether a search is filtering the pane. A search can match one of
    /// the device's outputs, so a folded list opens while it runs.
    #[prop(optional)]
    searching: bool,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let Some(device) = device else {
        return view! {
            <super::offline_device_card::OfflineDeviceCard row=row select=select placed=matches!(mode, CardMode::Placed) />
        }
        .into_any();
    };

    // Live component bindings for this device, fetched once per card
    // mount and shared via the Studio context cache so each row reads it
    // reactively without re-fetching. The card lists one row per bound
    // component, so it renders again once the device's components arrive.
    let physical_id_for_fetch = device.id.clone();
    Effect::new(move |_| {
        fetch_attachments_if_needed(studio, &physical_id_for_fetch);
    });
    let physical_id = device.id.clone();
    let components = Memo::new(move |_| {
        studio.attachment_cache.with(|cache| {
            cache
                .get(&physical_id)
                .map(layout_utils::active_suggested_zones)
                .unwrap_or_default()
        })
    });
    // Only the components rebuild the card; whatever the body reads as
    // it builds stays untracked, as it was when the body was the
    // component itself.
    (move || {
        let components = components.get();
        untrack(|| {
            card_body(CardBodyArgs {
                row: row.clone(),
                device: device.clone(),
                select: select.clone(),
                mode,
                elsewhere: elsewhere.clone(),
                searching,
                components,
            })
        })
    })
    .into_any()
}

/// What one render of a connected device's card reads.
struct CardBodyArgs {
    row: ZoneDeviceRow,
    device: DeviceSummary,
    select: String,
    mode: CardMode,
    elsewhere: Vec<Elsewhere>,
    searching: bool,
    /// The device's enabled attachment components.
    components: Vec<ComponentSuggestedZone>,
}

fn card_body(args: CardBodyArgs) -> AnyView {
    let CardBodyArgs {
        row,
        device,
        select,
        mode,
        elsewhere,
        searching,
        components,
    } = args;
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let row_device_id = row.device_id.clone();
    // The segments an Unassigned row stands for when it is not the whole
    // device: a screen whose device's lights sit in a zone.
    let part = row.segments.clone();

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
    let transport = transport_label(&device.connection.transport);
    let device_name = device.name.clone();
    let name_title = device.name.clone();
    // A screen has no addressable LED tally: its layout topology is a
    // pixel grid. Show the real resolution; LED devices show the count.
    let leds = match resolution {
        Some((width, height)) => format!("{width} \u{d7} {height}"),
        None => led_label(row.led_count),
    };
    // A screen's card carries a screen glyph and names the face it shows,
    // whether a zone places it or not: a screen no zone places goes on
    // showing its face. `None` for a device with no screen.
    let screen_face = {
        let layout_id = device.layout_device_id.clone();
        let physical_id = device.id.clone();
        let zone_id = select.clone();
        let is_screen = resolution.is_some();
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
    // A row another zone holds belongs to that zone's card; one no zone
    // holds still shows, as it always has. A row this zone holds moves as
    // its outputs; one no zone holds is claimed by its segment, or a
    // component by the output the daemon mints for it.
    let component_rows: Vec<ComponentRow> = card_rows(
        &device.layout_device_id,
        &device.segments,
        &components,
        zone_outputs.as_deref(),
        &outputs_elsewhere,
    )
    .into_iter()
    .filter_map(|plan| {
        let channel = device
            .segments
            .iter()
            .find(|segment| segment.id == plan.slot_id)?;
        let display_name =
            channel_names::effective_channel_name(&device.id, &channel.id, &channel.name);
        let origin = if plan.outputs.is_empty() {
            Origin::Unassigned
        } else {
            Origin::Zone(select.clone())
        };
        Some(match plan.component {
            Some(component) => ComponentRow {
                payload: MovePayload::component(
                    &device.layout_device_id,
                    &device.name,
                    &component.name,
                    origin,
                    component.output_id.clone(),
                ),
                shape: components
                    .iter()
                    .find(|zone| zone.output_id(&device.layout_device_id) == component.output_id)
                    .map_or(TopologyShapeKind::Other, |zone| {
                        component_shape_kind(&zone.topology)
                    }),
                led_count: component.led_count as usize,
                dom_id: channel_row_dom_id(
                    &zone_key,
                    &device.layout_device_id,
                    &component.output_id,
                ),
                name: component.name,
                outputs: plan.outputs,
                slot_id: channel.id.clone(),
                zone_name: Some(channel.name.clone()),
                display_name,
                component: true,
            },
            None => ComponentRow {
                payload: MovePayload::channel(
                    &device.layout_device_id,
                    &device.name,
                    &display_name,
                    origin,
                    plan.outputs.clone(),
                    Some(channel.name.clone()),
                ),
                name: display_name.clone(),
                shape: topology_shape_kind(&channel.topology),
                led_count: channel.led_count as usize,
                outputs: plan.outputs,
                dom_id: channel_row_dom_id(&zone_key, &device.layout_device_id, &channel.id),
                slot_id: channel.id.clone(),
                zone_name: Some(channel.name.clone()),
                display_name,
                component: false,
            },
        })
    })
    .collect();
    // A row that is a device's screen alone has no channels to list.
    let show_components = part.is_empty() && layout_utils::card_lists_channels(total_components);
    let channels_id = format!("studio-channels-{zone_key}-{row_device_id}");
    // A placed card lists its outputs unless there are many; an Unassigned
    // card folds them until asked. The pane rebuilds its cards on scene
    // events, so what the user opened is remembered on the page.
    let folds = output_list_folds(placed, component_rows.len());
    let fold_key = StoredValue::new(channels_id.clone());
    let channels_open = Signal::derive(move || {
        !folds
            || searching
            || studio
                .open_output_lists
                .with(|open| fold_key.with_value(|key| open.contains(key)))
    });
    let toggle_channels = move || {
        studio.open_output_lists.update(|open| {
            fold_key.with_value(|key| {
                if !open.remove(key) {
                    open.insert(key.clone());
                }
            });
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

    let physical_id_for_rows = device.id.clone();

    // A single smooth diagonal brand wash; the duotone left strip carries
    // the hardware identity. Low-alpha radial gradients banded and
    // pixelated against the dark surface, so the card stays linear.
    let card_style = format!(
        "border: 1px solid rgba({primary}, 0.20); \
         background: linear-gradient(135deg, rgba({primary}, 0.11), \
         rgba({secondary}, 0.045) 58%, transparent 90%); \
         box-shadow: 0 1px 2px rgba(0, 0, 0, 0.22)"
    );
    let strip_style =
        format!("background: linear-gradient(180deg, rgb({primary}), rgb({secondary}))");
    let icon_style = format!("color: rgba({primary}, 0.9)");
    let list_style = format!("border-color: rgba({primary}, 0.12)");
    let hint_style = list_style.clone();
    let shape_style = format!("color: rgba({primary}, 0.7)");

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
    let enter_outputs = device_output_ids.clone();
    let sel_check_ids = device_output_ids.clone();
    release_hover_on_unmount(studio, device_output_ids.clone());
    // Picking one output on the canvas opens the folded list it sits in,
    // so the row that lights up is on screen.
    if folds && placed {
        let outputs = device_output_ids.clone();
        Effect::new(move |_| {
            let picked = studio
                .selected_output_ids
                .with(|selected| selects_part_of(&outputs, selected));
            if picked {
                studio.open_output_lists.update(|open| {
                    fold_key.with_value(|key| {
                        open.insert(key.clone());
                    });
                });
            }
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
    let unplaced_id = unplaced_display.map(|display| display.device_id);
    let is_card_selected = Signal::derive(move || {
        if let Some(device_id) = &unplaced_id {
            return studio.screens.selected.with(|selected| {
                selected.iter().any(|screen| {
                    !screen.placed && screen.device_id.as_deref() == Some(device_id.as_str())
                })
            });
        }
        !sel_check_ids.is_empty()
            && studio
                .selected_output_ids
                .with(|sel| sel_check_ids.iter().all(|id| sel.contains(id)))
    });
    // Canvas hover, mirrored back: the pointer resting on one of this
    // device's boxes softly lights the card, the counterpart of rail
    // hover lifting the box.
    let pointer_check_ids = device_output_ids.clone();
    let is_under_canvas_pointer = Memo::new(move |_| {
        studio.pointer_output_id.with(|under| {
            under
                .as_ref()
                .is_some_and(|id| pointer_check_ids.contains(id))
        })
    });
    let card_outline_style = move || {
        if is_card_selected.get() {
            format!(
                "{card_style}; outline: 1.5px solid rgba(225, 53, 255, 0.55); outline-offset: -1px"
            )
        } else {
            card_style.clone()
        }
    };

    view! {
        <div
            class="group/card relative w-full overflow-hidden rounded-lg transition-[border-color,box-shadow,outline-color] duration-150"
            style=card_outline_style
        >
            // A flat low-alpha hover wash: clean and bandless, no scale,
            // no brightness pump. Replaces card-hover, which squished the
            // whole card on click and pumped a janky radial glow. The same
            // wash answers the canvas: pointing at a box lights its card.
            <div
                class="pointer-events-none absolute inset-0 bg-white/0 transition-colors duration-150 group-hover/card:bg-white/[0.03]"
                class=("bg-white/[0.04]", move || is_under_canvas_pointer.get())
            />
            <div class="flex items-stretch">
                <button
                    type="button"
                    id=body_dom_id
                    class="flex min-w-0 flex-1 touch-pan-y select-none items-stretch gap-2.5 px-2.5 py-2 text-left [-webkit-touch-callout:none]"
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
                    on:mouseenter=move |_| {
                        studio.hovered_output_ids.set(enter_outputs.iter().cloned().collect());
                    }
                    on:mouseleave=move |_| studio.hovered_output_ids.set(HashSet::new())
                >
                    <div class="w-1 shrink-0 self-stretch rounded-full" style=strip_style />
                    <div class="min-w-0 flex-1 space-y-1">
                        // Names wrap to a second line before they truncate:
                        // the pane is narrow and model suffixes matter.
                        <div class="flex items-start gap-1.5">
                            <span class="mt-0.5 flex shrink-0">
                                {match vendor {
                                    Some(v) => {
                                        view! { <VendorMark vendor=v size=VendorMarkSize::Xs /> }
                                            .into_any()
                                    }
                                    None => {
                                        view! {
                                            <Icon
                                                icon=class_icon
                                                width="13px"
                                                height="13px"
                                                style=icon_style
                                            />
                                        }
                                            .into_any()
                                    }
                                }}
                            </span>
                            <span
                                class="line-clamp-2 min-w-0 flex-1 break-words text-[12px] font-medium leading-4 text-fg-primary"
                                title=name_title
                            >
                                {device_name}
                            </span>
                        </div>
                        // The count and its unit stay on one line, and so does
                        // the transport: a long driver label is what gives
                        // way, by truncating.
                        // A screen leads with the face it shows, under a
                        // screen glyph; the face's name is what gives way.
                        {move || screen_face.get().map(|face| {
                            let named = face.is_some();
                            let words = face.unwrap_or_else(|| "No face".to_owned());
                            view! {
                                <div class="flex min-w-0 items-center gap-1 text-[11px]" data-card-face="">
                                    <span class="flex shrink-0 text-accent/75">
                                        <Icon icon=LuMonitor width="11px" height="11px" />
                                    </span>
                                    <span
                                        class="min-w-0 truncate"
                                        class=("text-fg-secondary", named)
                                        class=("text-fg-tertiary", !named)
                                    >
                                        {words}
                                    </span>
                                </div>
                            }
                        })}
                        <div class="flex min-w-0 items-center gap-1.5 font-mono text-[10px] text-fg-tertiary/70">
                            <span class="shrink-0 whitespace-nowrap tabular-nums">{leds}</span>
                            {transport
                                .map(|t| {
                                    view! {
                                        <>
                                            <span class="shrink-0 text-fg-tertiary/30">"\u{b7}"</span>
                                            <span class="shrink-0 whitespace-nowrap">{t}</span>
                                        </>
                                    }
                                })}
                            {driver_label
                                .map(|label| {
                                    view! {
                                        <>
                                            <span class="shrink-0 text-fg-tertiary/30">"\u{b7}"</span>
                                            <span class="min-w-0 truncate uppercase tracking-wide">
                                                {label}
                                            </span>
                                        </>
                                    }
                                })}
                        </div>
                    </div>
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
            {show_components
                .then(move || {
                    let scene_key = scene_key.clone();
                    let channel_count = component_rows.len();
                    view! {
                        {folds
                            .then(|| {
                                view! {
                                    <button
                                        type="button"
                                        class="flex w-full items-center gap-1.5 border-t px-2.5 py-1 text-left text-[10px] text-fg-tertiary/80 transition-colors hover:text-fg-secondary"
                                        style=list_style.clone()
                                        aria-expanded=move || channels_open.get().to_string()
                                        aria-controls=channels_id.clone()
                                        on:click=move |_| toggle_channels()
                                    >
                                        <Icon
                                            icon=LuChevronRight
                                            width="10px"
                                            height="10px"
                                            {..}
                                            class="transition-transform duration-200"
                                            class=("rotate-90", move || channels_open.get())
                                        />
                                        {fold_label(placed, channel_count)}
                                    </button>
                                }
                            })}
                        <div
                            id=channels_id.clone()
                            class="studio-disclosure"
                            data-open=move || channels_open.get().to_string()
                            inert=move || (!channels_open.get()).then_some("")
                            aria-hidden=move || (!channels_open.get()).to_string()
                        >
                            <div class="min-h-0 overflow-hidden">
                                <div class="space-y-0.5 border-t px-1.5 py-1.5" style=list_style.clone()>
                            {component_rows
                                .into_iter()
                                .map(|row| {
                                    component_row_view(
                                        studio,
                                        drag,
                                        scene_key.clone(),
                                        physical_id_for_rows.clone(),
                                        row,
                                        shape_style.clone(),
                                        scopes,
                                    )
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
                        <div class="space-y-0.5 border-t px-2.5 py-1" style=hint_style>
                            {elsewhere
                                .into_iter()
                                .map(|hint| {
                                    let zone_id = hint.zone_id.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="flex w-full items-center gap-1 text-left text-[10px] text-fg-tertiary/80 transition-colors hover:text-fg-secondary"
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
        |device| format!("Identify {}", device.name),
    );
    // Hide-all is only meaningful when the card sits in a real zone
    // (so it has a scene_key) and the device actually owns outputs
    // there (otherwise there is nothing to toggle).
    let hide_all_pair: Option<(String, Vec<String>)> = scene_key
        .filter(|_| !output_ids.is_empty())
        .map(|key| (key, output_ids));
    view! {
        <div class="flex shrink-0 items-center gap-0.5 self-center pr-1.5">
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
                            class="btn-press flex h-6 w-6 items-center justify-center rounded-md text-fg-tertiary/55 transition-colors hover:text-fg-secondary"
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
            {physical_id
                .filter(|_| !matches!(mode, CardMode::Placed))
                .map(|id| {
                    let identify_id = id.clone();
                    view! {
                        <button
                            type="button"
                            class="btn-press flex h-6 w-6 items-center justify-center rounded-md text-fg-tertiary/55 transition-colors hover:text-fg-secondary disabled:cursor-wait disabled:opacity-60"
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
                                <Icon icon=LuZap width="12px" height="12px" />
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
                            class="btn-press flex h-6 w-6 items-center justify-center rounded-md text-fg-tertiary/55 transition-colors hover:text-fg-secondary"
                            class=("text-fg-secondary", move || ops_open.get())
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
                    let device_name = device.name.clone();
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
                            class="btn-press flex h-6 w-6 items-center justify-center rounded-md text-accent transition-colors hover:bg-accent-subtle disabled:opacity-40"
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
                            <Icon icon=LuPlus width="13px" height="13px" />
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

    let row = "btn-press flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left \
               text-[11px] transition-colors";

    view! {
        <div class="space-y-0.5 border-t border-edge-subtle/45 bg-surface-sunken/60 px-1.5 py-1.5">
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
                    class=format!("{row} text-fg-secondary hover:bg-surface-hover/40")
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
    shape_style: String,
    scopes: StoredValue<Vec<(String, MovePayload)>>,
) -> impl IntoView {
    let ComponentRow {
        name,
        shape,
        led_count,
        outputs,
        slot_id,
        zone_name,
        display_name,
        component,
        payload,
        dom_id,
    } = row;
    // A component row names its channel beneath it; a channel row lists
    // the components bound to it.
    let channel_label = component.then(|| display_name.clone());
    // The row's own entry in the card's "Move to" scopes.
    let scope =
        scopes.with_value(|scopes| scopes.iter().position(|(_, scoped)| *scoped == payload));
    let focus = StoredValue::new(FocusReturn {
        target: dom_id.clone(),
        fallback: None,
    });

    // Bindings that target THIS channel, filtered through the shared
    // alias helper so slot id, zone name, and display name are all
    // accepted as matches.
    let binding_device = physical_device_id;
    let binding_slot_id = slot_id;
    let binding_zone_name = zone_name;
    let binding_display = display_name;
    let bindings = Signal::derive(move || {
        if component {
            return Vec::new();
        }
        studio.attachment_cache.with(|cache| {
            cache
                .get(&binding_device)
                .map(|profile| {
                    profile
                        .bindings
                        .iter()
                        .filter(|binding| {
                            layout_utils::attachment_binding_matches_slot_alias(
                                &binding.slot_id,
                                Some(&binding_slot_id),
                                binding_zone_name.as_deref(),
                                &binding_display,
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    // The eye toggle only renders when both the scene_key and the
    // row's outputs are known, so the row sits in a real zone and has
    // placed outputs to hide. It hides and shows them together.
    let hide_pair: Option<(String, Vec<String>)> = scene_key
        .as_ref()
        .filter(|_| !outputs.is_empty())
        .map(|key| (key.clone(), outputs.clone()));
    let row_probe_pair = hide_pair.clone();
    let is_hidden = Signal::derive(move || {
        let Some((key, ids)) = row_probe_pair.as_ref() else {
            return false;
        };
        studio.hidden_outputs.with(|map| {
            map.get(key)
                .is_some_and(|hidden| ids.iter().all(|id| hidden.contains(id)))
        })
    });

    // A row with a placed output is interactive: click highlights it on
    // the canvas, hover previews it. A row with no output in this zone
    // (an Unassigned card, an unplaced segment) just reads as a label.
    let interactive = !outputs.is_empty();
    let row_set: HashSet<String> = outputs.iter().cloned().collect();
    let click_outputs = row_set.clone();
    let key_outputs = row_set.clone();
    let enter_outputs = row_set.clone();
    let row_selected_ids = row_set.clone();
    // The row's zone is the scene_key's zone half; a click from a card
    // expanded under another zone brings that zone onto the Stage first.
    let row_zone_id = scene_key.as_deref().and_then(zone_id_from_storage_key);
    let key_zone_id = row_zone_id.clone();
    release_hover_on_unmount(studio, outputs.clone());
    let pointer_row_ids = row_set;
    let is_row_under_canvas_pointer = Memo::new(move |_| {
        studio.pointer_output_id.with(|under| {
            under
                .as_ref()
                .is_some_and(|id| pointer_row_ids.contains(id))
        })
    });
    let is_row_selected = Signal::derive(move || {
        !row_selected_ids.is_empty()
            && studio
                .selected_output_ids
                .with(|sel| row_selected_ids.iter().all(|id| sel.contains(id)))
    });

    view! {
        <div
            id=dom_id
            class="flex touch-pan-y select-none items-center gap-2 rounded px-1 py-1 transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent/60 [-webkit-touch-callout:none]"
            class=("cursor-pointer", move || interactive)
            class=("bg-accent/12", move || is_row_selected.get())
            class=("bg-surface-hover/30", move || is_row_under_canvas_pointer.get())
            class=("hover:bg-surface-hover/30", move || interactive)
            role=interactive.then_some("button")
            tabindex=interactive.then_some("0")
            on:click=move |_| {
                if !click_outputs.is_empty() {
                    select_row_outputs(studio, row_zone_id.as_deref(), click_outputs.clone());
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
                if matches!(ev.key().as_str(), "Enter" | " ") && !key_outputs.is_empty() {
                    ev.prevent_default();
                    select_row_outputs(studio, key_zone_id.as_deref(), key_outputs.clone());
                }
            }
            on:mouseenter=move |_| {
                if !enter_outputs.is_empty() {
                    studio.hovered_output_ids.set(enter_outputs.clone());
                }
            }
            on:mouseleave=move |_| studio.hovered_output_ids.set(HashSet::new())
        >
            <div class="h-3 w-3 shrink-0" style=shape_style>
                <TopologyShape kind=shape size=12 />
            </div>
            <div class="min-w-0 flex-1">
                <div class="truncate text-[10px] text-fg-tertiary">{name}</div>
                {channel_label.map(|channel| view! {
                    <div class="truncate font-mono text-[8px] text-fg-tertiary/55">{channel}</div>
                })}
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
                            <span
                                class="mt-0.5 inline-flex max-w-[140px] items-center gap-1 truncate rounded px-1 py-0.5 font-mono text-[8px]"
                                style="color: rgb(128, 255, 234); background: rgba(128, 255, 234, 0.08); border: 1px solid rgba(128, 255, 234, 0.12)"
                                title=title
                            >
                                <Icon icon=LuCable width="8px" height="8px" />
                                <span class="truncate">{label}</span>
                            </span>
                        },
                    )
                }}
            </div>
            <span class="shrink-0 font-mono text-[9px] tabular-nums text-fg-tertiary/55">
                {led_count}
            </span>
            {hide_pair
                .map(|(key, ids)| {
                    view! {
                        <button
                            type="button"
                            class="btn-press flex h-5 w-5 shrink-0 items-center justify-center rounded text-fg-tertiary/50 transition-colors hover:text-fg-secondary"
                            title=move || {
                                if is_hidden.get() { "Show output" } else { "Hide output" }
                            }
                            on:click=move |ev: web_sys::MouseEvent| {
                                ev.stop_propagation();
                                let key = key.clone();
                                studio
                                    .hidden_outputs
                                    .update(|map| {
                                        let entry = map.entry(key).or_default();
                                        if ids.iter().all(|id| entry.contains(id)) {
                                            for id in &ids {
                                                entry.remove(id);
                                            }
                                        } else {
                                            entry.extend(ids.iter().cloned());
                                        }
                                    });
                            }
                        >
                            {move || {
                                if is_hidden.get() {
                                    view! { <Icon icon=LuEyeOff width="10px" height="10px" /> }
                                        .into_any()
                                } else {
                                    view! { <Icon icon=LuEye width="10px" height="10px" /> }
                                        .into_any()
                                }
                            }}
                        </button>
                    }
                })}
        </div>
    }
}

/// The shape glyph a component row draws for its template's topology.
fn component_shape_kind(topology: &LedTopology) -> TopologyShapeKind {
    match topology {
        LedTopology::Strip { .. } => TopologyShapeKind::Strip,
        LedTopology::Ring { .. } | LedTopology::ConcentricRings { .. } => TopologyShapeKind::Ring,
        LedTopology::Matrix { .. } | LedTopology::PerimeterLoop { .. } => TopologyShapeKind::Matrix,
        LedTopology::Point => TopologyShapeKind::Point,
        LedTopology::Custom { .. } => TopologyShapeKind::Other,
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
                cache.insert(id, profile);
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

/// Short transport name for the card's meta line, or `None` to omit it.
fn transport_label(transport: &str) -> Option<&'static str> {
    match transport.trim() {
        "network" => Some("Network"),
        "usb" => Some("USB"),
        "smbus" => Some("SMBus"),
        "bridge" => Some("Bridge"),
        "midi" => Some("MIDI"),
        "serial" => Some("Serial"),
        _ => None,
    }
}

/// Select a row's outputs on the canvas, bringing their zone onto the
/// Stage first when the row was clicked under a zone that is not the
/// current surface. The surface switch clears the selection, so the
/// outputs are selected after it.
fn select_row_outputs(studio: StudioContext, zone_id: Option<&str>, outputs: HashSet<String>) {
    match zone_id {
        Some(zone_id) => select_outputs_in_zone(studio, zone_id, outputs),
        None => studio.selected_output_ids.set(outputs),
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
