//! A device's channels, and what is plugged into each one.
//!
//! A controller cannot see the fans and strips on its channels, so the
//! owner lists them here. Saving a channel updates the device and the
//! layout; until then the edits stay on the page.

mod channel_row;
pub mod channels;

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use futures_util::lock::Mutex;
use hypercolor_types::attachment::ComponentSuggestedZone;
use leptos::prelude::*;

use self::channel_row::ChannelRow;
use self::channels::{device_channels, layout_channel_names, shown_first};
use crate::api;
use crate::api::client::answered_within;
use crate::app::{DevicesContext, WsContext};
use crate::channel_names;
use crate::components::device_card::{ACTION_BUTTON, DANGER_BUTTON};
use crate::components::device_detail::SectionTitle;
use crate::layout_geometry;
use crate::toasts;

/// Held while a device's components or the layout that follows them are read,
/// changed, and written back. Both are written whole, so two at once would
/// each put back what the other had just replaced.
static WIRING_WRITES: LazyLock<Mutex<()>> = LazyLock::new(Mutex::default);

/// How long the device or the layout may take to answer while
/// [`WIRING_WRITES`] is held, so one stalled request cannot hold up every
/// save after it. Each turn reads both afresh, so the next one builds on a
/// write that landed without its answer.
const WIRING_DEADLINE: Duration = Duration::from_secs(20);

fn binding_fits_slot(
    binding: &api::ComponentBindingSummary,
    slots: &[hypercolor_types::attachment::ComponentSlot],
) -> bool {
    slots.iter().any(|slot| {
        slot.id == binding.slot_id
            && binding
                .led_offset
                .checked_add(binding.effective_led_count)
                .is_some_and(|end| end <= slot.led_count)
    })
}

/// A binding as the daemon takes it back.
fn rebind(binding: &api::ComponentBindingSummary) -> api::ComponentBinding {
    api::ComponentBinding {
        slot_id: binding.slot_id.clone(),
        template_id: binding.template_id.clone(),
        name: binding.name.clone(),
        enabled: binding.enabled,
        instances: binding.instances,
        led_offset: binding.led_offset,
    }
}

/// Everything the channel list is built from, read together so the list is
/// built once and an edit in progress is never rebuilt under the user.
#[derive(Clone)]
struct Wiring {
    profile: api::DeviceComponentsResponse,
    templates: Vec<api::TemplateSummary>,
}

async fn fetch_wiring(id: String) -> api::ApiResult<Wiring> {
    let profile = api::fetch_device_attachments(&id).await?;
    let templates = api::fetch_attachment_templates(None).await?;
    Ok(Wiring { profile, templates })
}

/// The channels of one device. Renders nothing for a device that has none
/// worth listing.
#[component]
pub fn WiringPanel(
    #[prop(into)] device_id: Signal<String>,
    #[prop(into)] device: Signal<Option<api::DeviceSummary>>,
) -> impl IntoView {
    let ctx = expect_context::<DevicesContext>();
    // A new set of parts is new hardware. Nothing else about the device
    // changes its wiring, so a rename or a brightness drag reads nothing.
    let parts = Memo::new(move |_| device.with(|d| d.as_ref().map(|d| d.segments.clone())));
    let wiring = api::daemon_resource(move || {
        let id = device_id.get();
        parts.track();
        fetch_wiring(id)
    });
    // The layout names channels too, and changes often, by this panel's own
    // saves among others. So its names come in beside the list and never
    // rebuild it. They are a nicety: without them the channels keep the
    // driver's.
    let named = Memo::new(move |_| {
        device.with(|device| {
            device
                .as_ref()
                .map(|device| (device.layout_device_id.clone(), device.name.clone()))
        })
    });
    let layout_generation = expect_context::<WsContext>().layout_generation;
    let layout_names = api::daemon_resource(move || {
        layout_generation.track();
        let named = named.get();
        async move {
            match (named, api::fetch_active_layout().await) {
                (Some((id, name)), Ok(layout)) => layout_channel_names(&layout.zones, &id, &name),
                _ => HashMap::new(),
            }
        }
    });
    let names_read = Memo::new(move |read: Option<&bool>| {
        read == Some(&true) || layout_names.with(Option::is_some)
    });
    let show_all = RwSignal::new(false);

    move || {
        let read = match wiring.get() {
            Some(Ok(_)) if !names_read.get() => None,
            read => read,
        };
        match read {
        None => view! {
            <section class="px-4 py-4 text-xs text-fg-tertiary" role="status">"Loading channels"</section>
        }
        .into_any(),
        Some(Err(error)) => view! {
            <section class="space-y-2 px-4 py-4">
                <SectionTitle text="Channels" />
                <p class="text-xs text-status-error [overflow-wrap:anywhere]">
                    {format!("Could not load the channels: {error}")}
                </p>
                <button type="button" class=ACTION_BUTTON on:click=move |_| wiring.refetch()>
                    "Try again"
                </button>
            </section>
        }
        .into_any(),
        Some(Ok(loaded)) => {
            let Some(current) = device.get_untracked() else {
                return ().into_any();
            };
            let Wiring { profile, templates } = loaded;
            let stranded = profile
                .bindings
                .iter()
                .filter(|binding| !binding_fits_slot(binding, &profile.slots))
                .cloned()
                .collect::<Vec<_>>();
            let channels = device_channels(&current, &profile.slots, &profile.bindings);
            if channels.is_empty() && stranded.is_empty() {
                return ().into_any();
            }
            let wired = channels.iter().any(|channel| channel.takes_components);
            let first = shown_first(&channels);
            let hidden = first.iter().filter(|shown| !**shown).count();
            let templates = StoredValue::new(templates);
            let bindings = RwSignal::new(profile.bindings);
            view! {
                <section class="py-4">
                    <div class="space-y-1 px-4 pb-2">
                        <SectionTitle text=if wired { "Channels" } else { "Lights" } />
                        <p class="text-xs leading-relaxed text-fg-tertiary">
                            {if wired {
                                "Say what is plugged into each channel, so effects fit its shape."
                            } else {
                                "Flash each one to see which is which."
                            }}
                        </p>
                    </div>
                    {(!stranded.is_empty()).then(|| view! {
                        <StrandedComponents stranded=stranded device=device on_done=Callback::new(move |()| wiring.refetch()) />
                    })}
                    <ul>
                        {channels.into_iter().zip(first).map(|(channel, first)| {
                            let given_name =
                                channel_names::load_channel_name(&current.id, &channel.slot.id);
                            let slot_id = channel.slot.id.clone();
                            let layout_name = Signal::derive(move || {
                                layout_names.with(|names| names.as_ref()?.get(&slot_id).cloned())
                            });
                            view! {
                                <li class=("hidden", move || !first && !show_all.get())>
                                    <ChannelRow
                                        channel=channel
                                        given_name=given_name
                                        layout_name=layout_name
                                        bindings=bindings
                                        templates=templates
                                        device=device
                                        layouts=ctx.layouts_resource
                                    />
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    {(hidden > 0).then(|| view! {
                        <button
                            type="button"
                            class="glow-ring mx-2 mt-1 inline-flex min-h-8 cursor-pointer items-center rounded-lg px-2 text-xs text-accent hover:underline pointer-coarse:min-h-11"
                            aria-expanded=move || show_all.get().to_string()
                            on:click=move |_| show_all.update(|all| *all = !*all)
                        >
                            {move || if show_all.get() {
                                "Show fewer".to_owned()
                            } else {
                                format!("Show {hidden} more")
                            }}
                        </button>
                    })}
                </section>
            }
            .into_any()
        }
    }
    }
}

/// Components saved on a channel the device no longer has, or that no longer
/// fit it, with the way to clear them.
#[component]
fn StrandedComponents(
    stranded: Vec<api::ComponentBindingSummary>,
    device: Signal<Option<api::DeviceSummary>>,
    on_done: Callback<()>,
) -> impl IntoView {
    let layouts = expect_context::<DevicesContext>().layouts_resource;
    let names = stranded
        .iter()
        .map(|binding| {
            let name = binding.name.as_deref().unwrap_or(&binding.template_name);
            format!("{name} ({})", binding.slot_id)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let stranded = StoredValue::new(stranded);
    let busy = RwSignal::new(false);
    let remove = move |_| {
        let Some(device) = device.get_untracked() else {
            return;
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let _turn = WIRING_WRITES.lock().await;
            let write = async {
                let current = api::fetch_device_attachments(&device.id).await?;
                let bindings = current
                    .bindings
                    .iter()
                    .filter(|binding| {
                        !stranded.with_value(|stranded| stranded.contains(binding))
                            || binding_fits_slot(binding, &current.slots)
                    })
                    .map(rebind)
                    .collect();
                api::update_device_attachments(
                    &device.id,
                    &api::UpdateAttachmentsRequest {
                        bindings,
                        validate_only: false,
                    },
                )
                .await
            };
            match answered_within(write, WIRING_DEADLINE).await {
                Ok(updated) => {
                    let _ = on_done.try_run(());
                    sync_wiring_to_layout(device, updated.suggested_zones, layouts).await;
                }
                Err(error) => {
                    toasts::toast_error(&format!("Could not remove the components: {error}"));
                }
            }
            let _ = busy.try_set(false);
        });
    };
    view! {
        <div class="mx-4 mb-3 space-y-2 rounded-lg border border-status-warning/30 bg-status-warning/8 px-3 py-2.5 text-xs leading-relaxed">
            <p class="font-medium text-fg-primary">"Some components no longer fit"</p>
            <p class="text-fg-secondary [overflow-wrap:anywhere]">
                {format!("Their channel is missing or too short: {names}.")}
            </p>
            <button type="button" class=DANGER_BUTTON disabled=move || busy.get() on:click=remove>
                "Remove them"
            </button>
        </div>
    }
}

// ── Auto-sync wiring to layout ──────────────────────────────────────────────

async fn sync_wiring_to_layout(
    device: api::DeviceSummary,
    suggested_zones: Vec<ComponentSuggestedZone>,
    layouts_resource: LocalResource<api::ApiResult<Vec<api::LayoutSummary>>>,
) {
    let write = async {
        let mut layout = api::fetch_active_layout().await?;
        let layout_id = layout.id.clone();
        let mut seeded = layout_geometry::seeded_attachment_layout(
            &device.layout_device_id,
            &device.name,
            &suggested_zones,
            0,
            layout_geometry::canvas_pixel_aspect(layout.canvas_width, layout.canvas_height),
        );
        let slot_display_names = suggested_zones
            .iter()
            .filter_map(|zone| {
                channel_names::load_channel_name(&device.id, &zone.slot_id)
                    .map(|display_name| (zone.slot_id.clone(), display_name))
            })
            .collect::<std::collections::HashMap<_, _>>();
        crate::layout_utils::apply_slot_display_names_to_seeded_attachment_layout(
            &mut seeded,
            &device.name,
            &slot_display_names,
        );
        crate::layout_utils::replace_attachment_layout(
            &mut layout,
            &device.layout_device_id,
            seeded,
        );
        let req = api::UpdateLayoutRequest {
            name: None,
            description: None,
            zones: Some(layout.zones),
        };
        api::update_layout(&layout_id, &req).await?;
        api::apply_layout(&layout_id).await?;
        Ok(())
    };

    match answered_within(write, WIRING_DEADLINE).await {
        Ok(()) => layouts_resource.refetch(),
        Err(error) => toasts::toast_error(&format!(
            "Saved on the device, but the layout did not change: {error}"
        )),
    }
}

fn sync_channel_name_to_active_layout(
    device: api::DeviceSummary,
    slot_id: String,
    default_name: String,
    previous_name: String,
    new_name: String,
) {
    if previous_name == new_name {
        return;
    }

    leptos::task::spawn_local(async move {
        let _turn = WIRING_WRITES.lock().await;
        let write = async {
            let mut layout = api::fetch_active_layout().await?;
            let layout_id = layout.id.clone();
            let changed = crate::layout_utils::sync_channel_display_name_in_layout(
                &mut layout,
                &device.layout_device_id,
                &device.name,
                &slot_id,
                &default_name,
                &previous_name,
                &new_name,
            );
            if !changed {
                return Ok(false);
            }

            let req = api::UpdateLayoutRequest {
                name: None,
                description: None,
                zones: Some(layout.zones),
            };
            api::update_layout(&layout_id, &req).await?;
            api::apply_layout(&layout_id).await?;
            Ok(true)
        };

        if let Err(error) = answered_within(write, WIRING_DEADLINE).await {
            toasts::toast_error(&format!(
                "Renamed, but the layout kept the old name: {error}"
            ));
        }
    });
}
