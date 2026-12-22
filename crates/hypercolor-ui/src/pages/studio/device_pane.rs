//! The device pane, the Studio workspace's left column.
//!
//! It answers one question about the active tab: what is in this zone,
//! and what could be? A search at the top filters every section. The
//! active zone's devices come first under a sticky header, with an
//! Offline subsection at the bottom; then one collapsed row per other LED
//! zone; then the Unassigned section with the scene's policy for
//! hardware no zone claims. A screen is a device like any other here: its
//! card sits in the zone that places it, or in Unassigned, and names the
//! face it shows.

use std::collections::{HashMap, HashSet};

use leptos::prelude::*;
use leptos_icons::Icon;
use wasm_bindgen::JsCast;

use hypercolor_types::scene::ZoneRole;
use hypercolor_types::spatial::Output;

use crate::api::{self, DeviceSummary};
use crate::app::{CapabilitiesContext, DeviceNames, DevicesContext, EffectsContext};
use crate::channel_names;
use crate::components::bottom_sheet::prefers_reduced_motion;
use crate::components::device_card::{brand_label, classify_brand};
use crate::components::page_search_bar::PAGE_SEARCH_INPUT_ID;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::silk_select::SilkSelect;
use crate::components::zone_tabs::ZoneDot;
use crate::icons::*;
use crate::layout_utils;
use crate::pointer_gesture::listener_element;
use crate::toasts;
use crate::zones::shown::{SceneEdit, primary_scene, refusal};

use super::StudioContext;
use super::device_assignment::{DeviceMeta, ZoneDeviceRow, saved_only_device_rows};
use super::device_card::{
    CardMode, Elsewhere, StudioDeviceCard, device_card_dom_id, fetch_attachments_if_needed,
};
use super::drag::{DragController, FocusReturn};
use super::drag_model::DropTarget;
use super::move_menu::{MoveMenuAnchor, is_menu_key};
use super::moves::zone_device_payload;
use super::offline_device_card::OfflineDeviceCard;
use super::pane_model::{
    PaneInputs, PaneModel, ZoneSection, build_pane, found_outputs, normalize_search,
    output_lists_fold, parse_unassigned_policy, section_count, selection_home, shows_unassigned,
    unassigned_policy_options, unassigned_policy_value,
};
use super::surface::{Surface, surfaces_from_zones};

/// Element id of an Other zones row, the target a split device's
/// "more outputs" hint scrolls to.
#[must_use]
pub fn pane_zone_dom_id(zone_id: &str) -> String {
    format!("pane-zone-{zone_id}")
}

/// Element id of an Other zones row's expand toggle.
#[must_use]
pub fn pane_zone_toggle_dom_id(zone_id: &str) -> String {
    format!("pane-zone-toggle-{zone_id}")
}

/// A row the user opened or closed is theirs: a new zone's automatic
/// expansion no longer closes it.
fn claim_pane_row(studio: StudioContext, zone_id: &str) {
    studio.pane_auto_expanded.update(|auto| {
        if let Some((_, rows)) = auto.as_mut() {
            rows.remove(zone_id);
        }
    });
}

/// Element id of a compact device row in an Other zones row.
#[must_use]
pub fn compact_row_dom_id(zone_id: &str, device_id: &str) -> String {
    format!("compact-row-{zone_id}-{device_id}")
}

/// Expand an Other zones row and bring it into view.
pub fn reveal_pane_zone(studio: StudioContext, zone_id: &str) {
    studio.pane_expanded.update(|expanded| {
        expanded.insert(zone_id.to_owned());
    });
    claim_pane_row(studio, zone_id);
    let dom_id = pane_zone_dom_id(zone_id);
    request_animation_frame(move || {
        if let Some(element) = document().get_element_by_id(&dom_id) {
            element.scroll_into_view();
        }
    });
}

/// How long a card's output list takes to open, in milliseconds; a row in
/// it has its place only then.
const LIST_OPENS_MS: u64 = 220;

/// Where the pane's cards sit: one column beside the canvas, two when the
/// pane runs the width of the page beneath it.
const CARD_GRID: &str = "grid grid-cols-1 items-start gap-1.5 @min-[480px]:grid-cols-2";

/// Height of the pane's sticky zone header, which covers whatever scrolls
/// under it.
const PANE_HEADER: f64 = 36.0;

/// Scroll the pane just far enough to show `element` whole, below the
/// sticky header. An element already in view does not move.
fn reveal_in_pane(element: &web_sys::Element) {
    let Some(pane) = element.closest("[data-pane-scroll]").ok().flatten() else {
        return;
    };
    let (view, item) = (
        pane.get_bounding_client_rect(),
        element.get_bounding_client_rect(),
    );
    let above = item.top() - (view.top() + PANE_HEADER);
    let below = item.bottom() - (view.bottom() - 8.0);
    let travel = if above < 0.0 {
        above
    } else if below > 0.0 {
        // Taller than the pane: its top is what to show.
        below.min(above)
    } else {
        return;
    };
    let options = web_sys::ScrollToOptions::new();
    options.set_top(f64::from(pane.scroll_top()) + travel);
    options.set_behavior(if prefers_reduced_motion() {
        web_sys::ScrollBehavior::Instant
    } else {
        web_sys::ScrollBehavior::Smooth
    });
    pane.scroll_to_with_scroll_to_options(&options);
}

/// The pane row of one output, if its card lists it and shows it: a row the
/// search has hidden has no place to scroll to.
fn output_row(output_id: &str) -> Option<web_sys::Element> {
    let rows = document()
        .query_selector_all("[data-pane-scroll] [data-output-id]")
        .ok()?;
    (0..rows.length())
        .filter_map(|index| rows.item(index)?.dyn_into::<web_sys::Element>().ok())
        .find(|row| row.get_attribute("data-output-id").as_deref() == Some(output_id))
        .filter(|row| row.get_bounding_client_rect().height() > 0.0)
}

#[component]
pub fn DevicePane() -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let devices = expect_context::<DevicesContext>();
    let device_names = expect_context::<DeviceNames>();
    let search = RwSignal::new(String::new());
    let query = Memo::new(move |_| normalize_search(&search.get()));
    provide_context(super::offline_device_card::SavedControllersRefresh(
        studio.refresh_rig_layout,
    ));

    let registry = Memo::new(move |_| {
        devices
            .devices_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
    });
    let registry_ready = Memo::new(move |_| matches!(devices.devices_resource.get(), Some(Ok(_))));
    let lights = Memo::new(move |_| {
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .map(|scene| surfaces_from_zones(&scene.zones))
                .unwrap_or_default()
        })
    });

    let effects = use_context::<EffectsContext>();
    // The face each placed screen shows, by its device's layout id.
    let shown_faces = Memo::new(move |_| {
        let effect_name = |effect_id: &str| {
            effects?.effects_index.with(|index| {
                index
                    .iter()
                    .find(|entry| entry.effect.id == effect_id)
                    .map(|entry| entry.effect.name.clone())
            })
        };
        studio.screens.placed.with(|placed| {
            placed
                .iter()
                .filter_map(|screen| {
                    let face = studio.screens.card_face_name(studio, screen, effect_name)?;
                    Some((screen.layout_id.clone(), face))
                })
                .collect::<HashMap<_, _>>()
        })
    });

    // Every name a device answers to in search beyond its own: who made
    // it, its channels (as the hardware and the user name them), the
    // components bound to them, and for a device with a screen, "screen"
    // and the face on it.
    let search_terms = Memo::new(move |_| {
        let attachments = studio.attachment_cache.get();
        let faces = shown_faces.get();
        registry
            .get()
            .into_iter()
            .map(|device| {
                let mut terms = vec![device_names.of(&device)];
                terms.extend(brand_label(&classify_brand(&device)));
                terms.extend(faces.get(&device.layout_device_id).cloned());
                for channel in &device.segments {
                    if matches!(
                        channel.topology_hint,
                        Some(api::SegmentTopologySummary::Display { .. })
                    ) {
                        terms.push("Screen".to_owned());
                    }
                    terms.push(channel.name.clone());
                    terms.push(channel_names::effective_channel_name(&device, channel));
                }
                for binding in attachments.get(&device.id).into_iter().flatten() {
                    terms.push(binding.template_name.clone());
                    terms.extend(binding.name.clone());
                }
                (device.layout_device_id, terms)
            })
            .collect::<HashMap<_, _>>()
    });
    // Component names live in the attachment cache, which cards fill as
    // they mount. A search must also reach devices in collapsed rows, so
    // starting a search fills the rest of the cache once.
    Effect::new(move |was_searching: Option<bool>| {
        let searching = !query.with(String::is_empty);
        if searching && was_searching != Some(true) {
            for device in registry.get_untracked() {
                fetch_attachments_if_needed(studio, &device.id);
            }
        }
        searching
    });

    let pane = Memo::new(move |_| {
        let Some(scene) = studio.active_scene.get() else {
            return PaneModel::default();
        };
        let metas: Vec<DeviceMeta> = registry
            .get()
            .into_iter()
            .map(|device| DeviceMeta {
                display_segments: device
                    .segments
                    .iter()
                    .filter(|segment| {
                        matches!(
                            segment.topology_hint,
                            Some(api::SegmentTopologySummary::Display { .. })
                        )
                    })
                    .map(|segment| segment.name.clone())
                    .collect(),
                layout_device_id: device.layout_device_id,
                name: device.name,
                total_leds: device.total_leds,
            })
            .collect();
        let saved_only = studio.rig_layout.with(|layout| {
            layout.as_ref().map_or_else(Vec::new, |layout| {
                saved_only_device_rows(
                    &scene.zones,
                    registry_ready.get().then_some(metas.as_slice()),
                    &layout.zones,
                )
            })
        });
        let active = studio.selected_surface_id.get().unwrap_or_default();
        search_terms.with(|terms| {
            build_pane(PaneInputs {
                zones: &scene.zones,
                active_zone_id: &active,
                devices: &metas,
                saved_only,
                search: &query.get(),
                terms,
            })
        })
    });

    // What the search finds in the open zone, for the canvas to light: the
    // outputs it names, or all of a device it names no output of.
    let found = Memo::new(move |_| {
        let query = query.get();
        if query.is_empty() {
            return HashSet::new();
        }
        let hits: HashSet<String> = pane.with(|pane| {
            pane.active
                .iter()
                .flat_map(|section| &section.devices)
                .map(|entry| entry.row.device_id.clone())
                .collect()
        });
        let outputs = studio.active_scene.with(|scene| {
            let active = studio.selected_surface_id.get();
            scene
                .iter()
                .flat_map(|scene| &scene.zones)
                .find(|zone| Some(zone.id.to_string()) == active)
                .map(api::zone_outputs)
                .unwrap_or_default()
        });
        registry.with(|devices| {
            studio.attachment_cache.with(|attachments| {
                devices
                    .iter()
                    .filter(|device| hits.contains(&device.layout_device_id))
                    .flat_map(|device| {
                        let own: Vec<_> = outputs
                            .iter()
                            .filter(|output| output.device_id == device.layout_device_id)
                            .collect();
                        let bindings = attachments
                            .get(&device.id)
                            .map(Vec::as_slice)
                            .unwrap_or_default();
                        let names: Vec<Vec<String>> = own
                            .iter()
                            .map(|output| output_names(output, devices, bindings, &query))
                            .collect();
                        let flags =
                            found_outputs(&query, &names).unwrap_or_else(|| vec![true; own.len()]);
                        own.into_iter()
                            .zip(flags)
                            .filter(|(_, found)| *found)
                            .map(|(output, _)| output.id.clone())
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
        })
    });
    Effect::new(move |_| studio.found_output_ids.set(found.get()));
    on_cleanup(move || {
        studio.found_output_ids.try_set(HashSet::new());
    });

    // A light picked on the canvas brings its card into view, or its own
    // row once the list it sits in has opened. One picked here is in view
    // already, and nothing moves.
    Effect::new(move |_| {
        let selected = studio.selected_output_ids.get();
        let home = studio.active_scene.with_untracked(|scene| {
            let active = studio.selected_surface_id.get_untracked()?;
            let zone = scene
                .as_ref()?
                .zones
                .iter()
                .find(|zone| zone.id.to_string() == active)?;
            let (device_id, output_id) = selection_home(&api::zone_outputs(zone), &selected)?;
            Some((device_card_dom_id(&active, &device_id), output_id))
        });
        let Some((card_id, output_id)) = home else {
            return;
        };
        set_timeout(
            move || {
                let element = output_id
                    .and_then(|id| output_row(&id))
                    .or_else(|| document().get_element_by_id(&card_id));
                if let Some(element) = element {
                    reveal_in_pane(&element);
                }
            },
            std::time::Duration::from_millis(LIST_OPENS_MS),
        );
    });

    view! {
        // Touch drags start here, so the pane listens for touchmove from
        // a touch's first move; see `DragController::on_touch_move`.
        <div
            class="flex h-full flex-col border-edge-subtle/70 bg-surface-raised/40 md:border-r"
            on:touchmove=move |ev| drag.on_touch_move(&ev)
        >
            <PaneSearch search=search found=found />
            <div class="studio-zone-content scrollbar-none @container flex-1 overflow-y-auto px-3 pb-3" data-pane-scroll="">
                <ActiveZoneSection pane=pane lights=lights registry=registry query=query />
                <OtherZones pane=pane lights=lights registry=registry />
                <UnassignedSection pane=pane lights=lights registry=registry query=query />
            </div>
        </div>
    }
}

fn surface_for(lights: &[Surface], zone_id: &str) -> Option<Surface> {
    lights.iter().find(|surface| surface.id == zone_id).cloned()
}

fn summary_for(registry: &[DeviceSummary], row: &ZoneDeviceRow) -> Option<DeviceSummary> {
    registry
        .iter()
        .find(|device| device.layout_device_id == row.device_id)
        .cloned()
}

/// Every name a search of the pane for `query` knows an output by.
fn output_names(
    output: &Output,
    devices: &[DeviceSummary],
    bindings: &[api::ComponentBindingSummary],
    query: &str,
) -> Vec<String> {
    let mut names = layout_utils::searched_output_names(output, devices, query);
    names.extend(output.zone_name.clone());
    let slot = output
        .attachment
        .as_ref()
        .map(|part| part.slot_id.as_str())
        .or(output.zone_name.as_deref());
    names.extend(
        slot.and_then(|slot| layout_utils::effective_slot_name(&output.device_id, slot, devices)),
    );
    // The driver and the layout can each spell a channel their own way, so
    // a component is found by whichever one it is saved under.
    let segment = slot
        .and_then(|slot| layout_utils::device_segment(&output.device_id, slot, devices))
        .map(|(_, segment)| segment.name.as_str());
    let spellings = [slot, output.zone_name.as_deref(), segment];
    for binding in bindings.iter().filter(|binding| {
        layout_utils::attachment_binding_matches_slot_alias(&binding.slot_id, spellings)
    }) {
        names.push(binding.template_name.clone());
        names.extend(binding.name.clone());
    }
    names
}

/// Section 1: the active zone. Its header names the zone and counts its
/// devices, sticks while the pane scrolls, and never collapses.
#[component]
fn ActiveZoneSection(
    pane: Memo<PaneModel>,
    lights: Memo<Vec<Surface>>,
    registry: Memo<Vec<DeviceSummary>>,
    query: Memo<String>,
) -> impl IntoView {
    let drag = expect_context::<DragController>();
    let section = Memo::new(move |_| pane.with(|pane| pane.active.clone()));
    let searching = Memo::new(move |_| pane.with(|pane| pane.searching));
    let surface = Memo::new(move |_| {
        let section = section.get()?;
        lights.with(|lights| surface_for(lights, &section.zone_id))
    });
    let zone_id =
        Memo::new(move |_| section.with(|section| section.as_ref().map(|s| s.zone_id.clone())));
    let look = move || {
        zone_id
            .get()
            .map(|id| drag.look(&DropTarget::PaneZone(id)).section_class())
            .unwrap_or_default()
    };
    view! {
        <section
            class=move || format!("rounded-lg pb-3 transition-colors {}", look())
            aria-label="Devices in this zone"
            data-pane-zone=move || zone_id.get()
        >
            // The pane is translucent over the page base, so the sticky
            // header layers the same two surfaces to stay opaque.
            <div class="sticky top-0 z-10 -mx-3 bg-surface-base">
                <div class="flex items-center gap-2 bg-surface-raised/40 px-4 py-2">
                    {move || {
                        surface
                            .get()
                            .map(|surface| {
                                view! {
                                    <ZoneDot color=Signal::stored(surface.color.clone()) />
                                    <span class=format!(
                                        "{} min-w-0 truncate",
                                        label_class(LabelSize::Small, LabelTone::Default),
                                    )>{surface.name}</span>
                                }
                            })
                    }}
                    <span class="font-mono text-caption tabular-nums text-fg-tertiary">
                        {move || {
                            section
                                .get()
                                .map(|section| {
                                    section_count(section.hits(), section.total, searching.get())
                                })
                        }}
                    </span>
                </div>
            </div>
            <div class="space-y-1.5">
                {move || {
                    let Some(section) = section.get() else {
                        return ().into_any();
                    };
                    let zone_id = section.zone_id.clone();
                    let names = lights.get();
                    let devices = registry.get();
                    let empty = section.devices.is_empty() && section.offline.is_empty();
                    let empty_note = empty
                        .then(|| {
                            let note = if searching.get() {
                                "No devices here match"
                            } else {
                                "No devices yet. Move some here from another zone, or add them from Unassigned."
                            };
                            view! {
                                <div class="rounded-lg border border-dashed border-edge-subtle/45 px-3 py-4 text-center text-caption text-fg-tertiary">
                                    {note}
                                </div>
                            }
                        });
                    let listed = section
                        .devices
                        .iter()
                        .filter_map(|entry| summary_for(&devices, &entry.row))
                        .map(|device| device.segments.len())
                        .filter(|channels| layout_utils::card_lists_channels(*channels))
                        .sum();
                    let folds = output_lists_fold(listed);
                    let cards = section
                        .devices
                        .iter()
                        .map(|entry| {
                            let elsewhere = entry
                                .elsewhere
                                .iter()
                                .map(|hint| Elsewhere {
                                    zone_name: surface_for(&names, &hint.zone_id)
                                        .map(|surface| surface.name)
                                        .unwrap_or_default(),
                                    zone_id: hint.zone_id.clone(),
                                    outputs: hint.outputs,
                                })
                                .collect::<Vec<_>>();
                            view! {
                                <StudioDeviceCard
                                    row=entry.row.clone()
                                    device=summary_for(&devices, &entry.row)
                                    select=zone_id.clone()
                                    elsewhere=elsewhere
                                    query=query.get()
                                    folds=folds
                                />
                            }
                        })
                        .collect_view();
                    let offline = (!section.offline.is_empty())
                        .then(|| {
                            let count = section.offline.len();
                            let rows = section
                                .offline
                                .iter()
                                .map(|entry| {
                                    view! {
                                        <OfflineDeviceCard
                                            row=entry.row.clone()
                                            select=zone_id.clone()
                                            placed=true
                                        />
                                    }
                                })
                                .collect_view();
                            view! {
                                <div class="space-y-1.5 pt-2">
                                    <div class="flex items-center gap-1.5 px-1">
                                        <span class=label_class(
                                            LabelSize::Micro,
                                            LabelTone::Default,
                                        )>"Offline"</span>
                                        <span class="font-mono text-micro tabular-nums text-fg-tertiary">
                                            {count}
                                        </span>
                                    </div>
                                    {rows}
                                </div>
                            }
                        });
                    view! { {empty_note} <div class=CARD_GRID>{cards}</div> {offline} }.into_any()
                }}
            </div>
        </section>
    }
}

/// Section 2: one collapsed row per other LED zone. A row click expands
/// it and never switches tabs; switching is the tab strip's job.
#[component]
fn OtherZones(
    pane: Memo<PaneModel>,
    lights: Memo<Vec<Surface>>,
    registry: Memo<Vec<DeviceSummary>>,
) -> impl IntoView {
    let others = Memo::new(move |_| pane.with(|pane| pane.others.clone()));
    let searching = Memo::new(move |_| pane.with(|pane| pane.searching));
    view! {
        <Show when=move || !others.with(Vec::is_empty)>
            <section class="space-y-1.5 border-t border-edge-subtle/45 py-3" aria-label="Other zones">
                <div class="px-1">
                    <span class=label_class(LabelSize::Small, LabelTone::Default)>"Other zones"</span>
                </div>
                {move || {
                    others
                        .get()
                        .into_iter()
                        .map(|section| {
                            let surface = lights.with(|lights| surface_for(lights, &section.zone_id));
                            view! {
                                <OtherZoneRow
                                    section=section
                                    surface=surface
                                    searching=searching.get()
                                    registry=registry
                                />
                            }
                        })
                        .collect_view()
                }}
            </section>
        </Show>
    }
}

/// One other zone: identity dot, name, and device count, expanding to
/// compact device rows. The row carries its zone id so a drag can drop
/// on it.
#[component]
fn OtherZoneRow(
    section: ZoneSection,
    surface: Option<Surface>,
    searching: bool,
    registry: Memo<Vec<DeviceSummary>>,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let zone_id = StoredValue::new(section.zone_id.clone());
    let target = DropTarget::PaneZone(section.zone_id.clone());
    let look = move || drag.look(&target).section_class();
    let expanded = Memo::new(move |_| {
        searching
            || studio
                .pane_expanded
                .with(|expanded| zone_id.with_value(|id| expanded.contains(id)))
    });
    let name = surface
        .as_ref()
        .map(|surface| surface.name.clone())
        .unwrap_or_default();
    let color = surface.as_ref().and_then(|surface| surface.color.clone());
    let dimmed = surface.as_ref().is_some_and(|surface| !surface.enabled);
    let count = section_count(section.hits(), section.total, searching);
    let list_id = format!("pane-zone-list-{}", section.zone_id);
    let rows: Vec<ZoneDeviceRow> = section
        .devices
        .into_iter()
        .chain(section.offline)
        .map(|entry| entry.row)
        .collect();

    view! {
        <div
            id=pane_zone_dom_id(&section.zone_id)
            data-pane-zone=section.zone_id.clone()
            class=move || format!(
                "overflow-hidden rounded-lg border border-edge-subtle/60 bg-surface-overlay/30 transition-colors {}",
                look(),
            )
            class=("opacity-60", move || dimmed)
        >
            <button
                type="button"
                id=pane_zone_toggle_dom_id(&section.zone_id)
                class="flex w-full items-center gap-2 px-2.5 py-2 text-left transition-colors hover:bg-surface-hover/30"
                aria-expanded=move || expanded.get().to_string()
                aria-controls=list_id.clone()
                on:click=move |_| {
                    if searching {
                        return;
                    }
                    studio
                        .pane_expanded
                        .update(|expanded| {
                            let id = zone_id.get_value();
                            if !expanded.remove(&id) {
                                expanded.insert(id);
                            }
                        });
                    claim_pane_row(studio, &zone_id.get_value());
                }
            >
                <Icon
                    icon=LuChevronRight
                    width="12px"
                    height="12px"
                    {..}
                    class="shrink-0 text-fg-tertiary transition-transform duration-150"
                    class=("rotate-90", move || expanded.get())
                />
                <ZoneDot color=Signal::stored(color) />
                <span class="min-w-0 flex-1 truncate text-[12px] font-medium text-fg-secondary">
                    {name}
                </span>
                <span class="shrink-0 font-mono text-caption tabular-nums text-fg-tertiary">
                    {count}
                </span>
            </button>
            <div
                class="studio-disclosure"
                data-open=move || expanded.get().to_string()
                inert=move || (!expanded.get()).then_some("")
                aria-hidden=move || (!expanded.get()).to_string()
            >
                <div class="min-h-0 overflow-hidden">
                <div
                    id=list_id.clone()
                    class="space-y-0.5 border-t border-edge-subtle/40 bg-surface-sunken/50 px-1.5 py-1.5"
                >
                    {if rows.is_empty() {
                        view! {
                            <div class="px-2 py-1 text-caption text-fg-tertiary">"No devices"</div>
                        }
                            .into_any()
                    } else {
                        rows.iter()
                            .map(|row| {
                                view! {
                                    <CompactDeviceRow
                                        row=row.clone()
                                        zone_id=zone_id.get_value()
                                        registry=registry
                                    />
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
                </div>
            </div>
        </div>
    }
}

/// A one-line device row inside an Other zones row: identity strip, name,
/// and LED count. It drags out to move the device, and a click (or Enter)
/// opens "Move to" for it.
#[component]
fn CompactDeviceRow(
    row: ZoneDeviceRow,
    zone_id: String,
    registry: Memo<Vec<DeviceSummary>>,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let device_id = row.device_id.clone();
    let accent = Memo::new(move |_| {
        registry.with(|registry| {
            registry
                .iter()
                .find(|device| device.layout_device_id == device_id)
                .map(|device| {
                    let brand = crate::components::device_card::classify_brand(device);
                    let (primary, secondary) = crate::components::device_card::brand_colors(&brand);
                    format!("background: linear-gradient(180deg, rgb({primary}), rgb({secondary}))")
                })
        })
    });
    let offline = !row.resolved;
    let label = if offline {
        super::device_card::friendly_offline_label(&row.device_id).to_owned()
    } else {
        row.name.clone()
    };
    let label_title = label.clone();
    let device_names = expect_context::<DeviceNames>();
    let shown_id = row.device_id.clone();
    let dom_id = compact_row_dom_id(&zone_id, &row.device_id);
    let payload = {
        let (zone_id, device_id, label) = (zone_id.clone(), row.device_id.clone(), label.clone());
        move || zone_device_payload(studio, &zone_id, &device_id, &label)
    };
    let menu_payload = payload.clone();
    let focus = FocusReturn {
        target: dom_id.clone(),
        fallback: Some(pane_zone_toggle_dom_id(&zone_id)),
    };
    let open_menu = move |element: &web_sys::Element| {
        let payload = menu_payload();
        drag.menu.set(Some(MoveMenuAnchor::below(
            element,
            vec![(payload.label.clone(), payload)],
            0,
            focus.clone(),
        )));
    };
    let key_menu = open_menu.clone();
    view! {
        <div
            id=dom_id
            role="button"
            tabindex="0"
            aria-haspopup="menu"
            title="Drag to move, or choose where to move it"
            class="flex cursor-grab touch-pan-y select-none items-center gap-2 rounded px-1.5 py-1 transition-colors hover:bg-surface-hover/30 [-webkit-touch-callout:none]"
            class=("opacity-60", move || offline)
            data-device-id=row.device_id.clone()
            data-zone-id=zone_id
            on:pointerdown=move |ev: web_sys::PointerEvent| drag.press(&ev, payload())
            on:click=move |ev: web_sys::MouseEvent| {
                if let Some(element) = listener_element(&ev) {
                    open_menu(&element);
                }
            }
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                if matches!(ev.key().as_str(), "Enter" | " ") || is_menu_key(&ev) {
                    ev.prevent_default();
                    if let Some(element) = listener_element(&ev) {
                        key_menu(&element);
                    }
                }
            }
        >
            <span
                class="h-3.5 w-0.5 shrink-0 rounded-full bg-fg-tertiary/40"
                style=move || accent.get().unwrap_or_default()
            />
            <span class="min-w-0 flex-1 truncate text-caption text-fg-secondary" title=label_title>
                {move || {
                    device_names
                        .get(&shown_id)
                        .filter(|_| !offline)
                        .unwrap_or_else(|| label.clone())
                }}
            </span>
            <span class="shrink-0 font-mono text-micro tabular-nums text-fg-tertiary">
                {(row.led_count > 0).then_some(row.led_count)}
            </span>
        </div>
    }
}

/// Section 3: hardware no zone claims. Expanded whenever it has rows; the
/// header carries the scene's policy for those outputs.
#[component]
fn UnassignedSection(
    pane: Memo<PaneModel>,
    lights: Memo<Vec<Surface>>,
    registry: Memo<Vec<DeviceSummary>>,
    query: Memo<String>,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let section = Memo::new(move |_| pane.with(|pane| pane.unassigned.clone()));
    let searching = Memo::new(move |_| pane.with(|pane| pane.searching));
    let look = move || drag.look(&DropTarget::Unassigned).section_class();
    let visible = Memo::new(move |_| {
        let total = section.with(|section| section.total);
        let hits = section.with(|section| section.rows.len());
        shows_unassigned(lights.with(Vec::len), total) && (!searching.get() || hits > 0)
    });
    view! {
        <Show when=move || visible.get()>
            <section
                class=move || format!(
                    "space-y-1.5 rounded-lg border-t border-edge-subtle/45 py-3 transition-colors {}",
                    look(),
                )
                aria-label="Unassigned"
                data-pane-unassigned="true"
            >
                <div class="flex items-center gap-1.5 px-1">
                    <span class=label_class(LabelSize::Small, LabelTone::Default)>"Unassigned"</span>
                    <span class="font-mono text-caption tabular-nums text-fg-tertiary">
                        {move || {
                            section
                                .with(|section| {
                                    section_count(section.rows.len(), section.total, searching.get())
                                })
                        }}
                    </span>
                    <div class="flex-1" />
                    <UnassignedPolicy lights=lights />
                </div>
                {move || {
                    let rows = section.with(|section| section.rows.clone());
                    if rows.is_empty() {
                        return view! {
                            <div class="px-1 text-caption text-fg-tertiary">"Nothing unassigned"</div>
                        }
                            .into_any();
                    }
                    let target = studio.selected_surface_id.get().unwrap_or_default();
                    let devices = registry.get();
                    let cards = rows
                        .into_iter()
                        .map(|row| {
                            match summary_for(&devices, &row) {
                                Some(device) => view! {
                                    <StudioDeviceCard
                                        row=row
                                        device=Some(device)
                                        select=target.clone()
                                        mode=CardMode::Unassigned
                                        query=query.get()
                                        // Its channels matter once it is placed.
                                        folds=true
                                    />
                                }
                                    .into_any(),
                                None => view! {
                                    <OfflineDeviceCard row=row select=target.clone() placed=false />
                                }
                                    .into_any(),
                            }
                        })
                        .collect_view();
                    view! { <div class=CARD_GRID>{cards}</div> }.into_any()
                }}
            </section>
        </Show>
    }
}

/// The scene's Unassigned policy as a compact select: Off, Hold last
/// colors, or Follow a zone. Read-only when the daemon does not advertise
/// `scene-unassigned-behavior-write`.
#[component]
fn UnassignedPolicy(lights: Memo<Vec<Surface>>) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let caps = expect_context::<CapabilitiesContext>();
    let writable = Memo::new(move |_| caps.has("scene-unassigned-behavior-write"));
    let value = Memo::new(move |_| {
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .map(|scene| unassigned_policy_value(&scene.unassigned_behavior))
                .unwrap_or_default()
        })
    });
    let options = Memo::new(move |_| {
        let names: Vec<(String, String)> = lights.with(|lights| {
            lights
                .iter()
                .map(|surface| (surface.id.clone(), surface.name.clone()))
                .collect()
        });
        unassigned_policy_options(&names)
    });
    let label = Memo::new(move |_| {
        let current = value.get();
        options.with(|options| {
            options
                .iter()
                .find(|(option, _)| *option == current)
                .map(|(_, label)| label.clone())
                .unwrap_or_default()
        })
    });
    // The scene in the primary zone says what belongs to no zone.
    let refused = Memo::new(move |_| {
        studio.active_scene.with(|live| {
            refusal(
                SceneEdit::UnassignedDevices,
                primary_scene(&live.as_ref()?.zones),
            )
        })
    });
    // The policy is a scene write like any other, so it waits its turn.
    let on_change = Callback::new(move |picked: String| {
        let Some(behavior) = parse_unassigned_policy(&picked) else {
            toasts::toast_error("Unrecognized Unassigned option");
            return;
        };
        studio.history.set_unassigned_behavior(behavior);
    });
    view! {
        <div
            class="w-32 min-w-0 shrink"
            title=move || refused.get().unwrap_or_else(|| "What outputs in no zone show".to_owned())
        >
            {move || refused.get().map(|words| view! {
                <span class="sr-only" role="note">{words}</span>
            })}
            {move || {
                if writable.get() {
                    view! {
                        <SilkSelect
                            value=Signal::derive(move || value.get())
                            options=Signal::derive(move || options.get())
                            on_change=on_change
                            disabled=Signal::derive(move || {
                                studio.history.busy.get() || refused.with(Option::is_some)
                            })
                            aria_label="Outputs in no zone"
                            fit_options=true
                            class="rounded-md border border-edge-subtle/60 bg-surface-overlay/40 px-2 py-1 text-caption text-fg-secondary"
                        />
                    }
                        .into_any()
                } else {
                    view! {
                        <span class="block truncate text-right text-caption text-fg-tertiary">
                            {move || label.get()}
                        </span>
                    }
                        .into_any()
                }
            }}
        </div>
    }
}

/// The pane's search field. It owns the page search id, so the shell's
/// `/` shortcut lands here; focusing it on a narrow viewport opens the
/// drawer it lives in. Enter selects what the search found in the open
/// zone, ready to drag or to take a layer. Escape clears a term, then
/// leaves the field.
#[component]
fn PaneSearch(search: RwSignal<String>, found: Memo<HashSet<String>>) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let placeholder = "Search devices";
    view! {
        <div class="relative shrink-0 px-3 pb-2 pt-3">
            <span class="pointer-events-none absolute left-5.5 top-1/2 mt-0.5 -translate-y-1/2 text-fg-tertiary">
                <Icon icon=LuSearch width="13px" height="13px" />
            </span>
            <input
                id=PAGE_SEARCH_INPUT_ID
                type="text"
                placeholder=placeholder
                aria-label=placeholder
                class="w-full rounded-lg border border-edge-subtle bg-surface-overlay/60 py-1.5 pl-8 pr-14 text-xs text-fg-primary placeholder-fg-tertiary transition-[border-color,box-shadow] duration-300 focus:border-accent-muted focus:outline-none search-glow glow-ring"
                prop:value=move || search.get()
                on:input=move |ev| search.set(event_target_value(&ev))
                on:focus=move |_| {
                    // Below Tailwind's `md` breakpoint the pane is a drawer.
                    let narrow = window()
                        .inner_width()
                        .ok()
                        .and_then(|width| width.as_f64())
                        .is_some_and(|width| width < 768.0);
                    if narrow {
                        studio.pane_drawer.set(true);
                    }
                }
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Enter" && found.with_untracked(|found| !found.is_empty()) {
                        ev.prevent_default();
                        studio.selected_output_ids.set(found.get_untracked());
                        return;
                    }
                    if ev.key() != "Escape" {
                        return;
                    }
                    ev.prevent_default();
                    if search.with_untracked(String::is_empty) {
                        if let Some(input) = ev
                            .target()
                            .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
                        {
                            let _ = input.blur();
                        }
                    } else {
                        search.set(String::new());
                    }
                }
            />
            <kbd class="pointer-events-none absolute right-5 top-1/2 mt-0.5 -translate-y-1/2 rounded border border-edge-subtle bg-surface-overlay/30 px-1.5 py-0.5 font-mono text-micro text-fg-tertiary">
                {move || if found.with(HashSet::is_empty) { "/" } else { "Enter" }}
            </kbd>
        </div>
    }
}

/// Every zone id the "+" opens in the pane: all LED zones but the new one.
#[must_use]
pub fn other_led_zone_ids(zones: &[api::ZoneResource]) -> HashSet<String> {
    zones
        .iter()
        .filter(|zone| zone.role != ZoneRole::Display)
        .map(|zone| zone.id.to_string())
        .collect()
}
