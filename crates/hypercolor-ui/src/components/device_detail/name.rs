//! The device's name, and the field that changes it.

use hypercolor_leptos_ext::events::Input;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api::{self, ApiResult, DeviceSummary};
use crate::app::DevicesContext;
use crate::components::device_card::ICON_BUTTON;
use crate::icons::LuPencil;
use crate::toasts;

/// Rename a device. `Err` holds what to tell the person.
async fn rename_device(device: &DeviceSummary, name: &str) -> Result<(), String> {
    let change = api::UpdateDeviceRequest {
        name: Some(name.to_owned()),
        ..api::UpdateDeviceRequest::default()
    };
    api::update_device(&device.id, &change)
        .await
        .map_err(|error| format!("Could not rename this device: {error}"))?;
    rename_in_layout(device, name)
        .await
        .map_err(|error| format!("Renamed, but the layout kept the old name: {error}"))
}

/// Carry a new name to the outputs of the active layout named after the
/// device. Ones a person named are left alone.
async fn rename_in_layout(device: &DeviceSummary, name: &str) -> ApiResult<()> {
    let mut layout = api::fetch_active_layout().await?;
    let renamed = crate::layout_utils::sync_device_display_name_in_layout(
        &mut layout,
        &device.layout_device_id,
        &device.name,
        name,
    );
    if !renamed {
        return Ok(());
    }
    let id = layout.id.clone();
    let change = api::UpdateLayoutRequest {
        name: None,
        description: None,
        zones: Some(layout.zones),
    };
    api::update_layout(&id, &change).await?;
    api::apply_layout(&id).await
}

/// The name as a heading, with a button that turns it into a field. Enter
/// or leaving the field saves; Escape puts the name back.
#[component]
pub(super) fn DeviceName(
    device: Memo<Option<DeviceSummary>>,
    title: Memo<String>,
) -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    let editing = RwSignal::new(false);
    let draft = RwSignal::new(String::new());
    // The name while the daemon has yet to answer with it.
    let saving = RwSignal::new(None::<String>);
    let field = NodeRef::<leptos::html::Input>::new();
    let button = NodeRef::<leptos::html::Button>::new();

    Effect::new(move |_| {
        if let Some(field) = field.get() {
            let _ = field.focus();
            field.select();
        }
    });
    Effect::new(move |_| {
        let _ = title.get();
        saving.set(None);
    });

    let save = move || {
        // Taking the field away also blurs it, so one edit ends once.
        if !editing.get_untracked() {
            return;
        }
        editing.set(false);
        let name = draft.get_untracked().trim().to_owned();
        if name.is_empty() || name == title.get_untracked() {
            return;
        }
        let Some(device) = device.get_untracked() else {
            return;
        };
        saving.set(Some(name.clone()));
        leptos::task::spawn_local(async move {
            if let Err(message) = rename_device(&device, &name).await {
                toasts::toast_error(&message);
                let _ = saving.try_set(None);
            }
            devices.refetch();
        });
    };
    let to_button = move || {
        request_animation_frame(move || {
            if let Some(button) = button.get_untracked() {
                let _ = button.focus();
            }
        });
    };

    view! {
        <Show
            when=move || editing.get()
            fallback=move || view! {
                <div class="flex items-center gap-1">
                    <h2 class="min-w-0 text-base font-semibold leading-snug text-fg-primary [overflow-wrap:anywhere]">
                        {move || saving.get().unwrap_or_else(|| title.get())}
                    </h2>
                    <button
                        node_ref=button
                        type="button"
                        class=format!("-my-1 pointer-coarse:-my-2.5 {ICON_BUTTON}")
                        aria-label="Rename this device"
                        title="Rename"
                        on:click=move |_| {
                            draft.set(title.get_untracked());
                            editing.set(true);
                        }
                    >
                        <Icon icon=LuPencil width="13px" height="13px" />
                    </button>
                </div>
            }
        >
            <input
                node_ref=field
                type="text"
                aria-label="Device name"
                class="w-full rounded-md border border-accent-muted bg-surface-overlay px-2 py-1 text-base font-semibold text-fg-primary outline-none pointer-coarse:min-h-11"
                prop:value=move || draft.get()
                on:input=move |ev| {
                    if let Some(value) = Input::from_event(ev).value_string() {
                        draft.set(value);
                    }
                }
                on:keydown=move |ev| match ev.key().as_str() {
                    "Enter" => {
                        ev.prevent_default();
                        save();
                        to_button();
                    }
                    "Escape" => {
                        // The field closes; the detail around it does not.
                        ev.prevent_default();
                        ev.stop_propagation();
                        editing.set(false);
                        to_button();
                    }
                    _ => {}
                }
                on:blur=move |_| save()
            />
        </Show>
    }
}
