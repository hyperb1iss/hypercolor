use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api;
use crate::app::DeviceNames;
use crate::components::device_card::identity::offline_device_name;
use crate::components::layout_builder::LayoutEditorContext;
use crate::compound_selection::CompoundDepth;
use crate::icons::LuChevronLeft;
use crate::layout_utils;

/// Which device the canvas is inside of, and the way back out. Escape does
/// the same; the button is there for a hand with no keyboard.
#[component]
pub(super) fn CanvasDepthBreadcrumb(
    #[prop(into)] compound_depth: Signal<CompoundDepth>,
    devices_resource: LocalResource<api::ApiResult<Vec<api::DeviceSummary>>>,
    on_step_out: Callback<()>,
) -> impl IntoView {
    let device_names = expect_context::<DeviceNames>();
    let editor = expect_context::<LayoutEditorContext>();
    let trail = Memo::new(move |_| {
        let (device_id, slot_id) = match compound_depth.get() {
            CompoundDepth::Root => return None,
            CompoundDepth::Device { device_id } => (device_id, None),
            CompoundDepth::Slot { device_id, slot_id } => (device_id, Some(slot_id)),
        };
        let devices = devices_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default();
        let device = device_names.find(&device_id, &devices).unwrap_or_else(|| {
            editor.layout.with(|layout| {
                offline_device_name(
                    &device_id,
                    layout
                        .iter()
                        .flat_map(|layout| &layout.zones)
                        .filter(|output| output.device_id == device_id)
                        .map(|output| (output.name.as_str(), output.zone_name.as_deref())),
                )
            })
        });
        Some(match slot_id {
            None => device,
            Some(slot_id) => {
                let slot = layout_utils::effective_slot_name(&device_id, &slot_id, &devices)
                    .unwrap_or_else(|| slot_id.replace('-', " "));
                format!("{device} \u{203a} {slot}")
            }
        })
    });
    view! {
        {move || trail.get().map(|trail| view! {
            <button
                type="button"
                class="absolute left-2 top-2 flex max-w-[calc(100%-1rem)] items-center gap-1.5 rounded-md bg-black/75 py-1.5 pl-2 pr-2.5 text-caption font-medium text-white transition-colors hover:bg-black"
                style="z-index: 40000"
                title="Step back out to the whole device (Esc)"
                data-canvas-depth=""
                on:pointerdown=|ev| ev.stop_propagation()
                on:click=move |ev| {
                    ev.stop_propagation();
                    on_step_out.run(());
                }
            >
                <Icon icon=LuChevronLeft width="14px" height="14px" />
                <span class="min-w-0 truncate">{trail}</span>
            </button>
        })}
    }
}
