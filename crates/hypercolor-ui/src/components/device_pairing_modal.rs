//! Dialogs that pair a device and that undo a pairing.
//!
//! The daemon describes the steps and any fields it needs, so one dialog
//! covers a button press on a bridge and a password form alike.

use std::collections::HashMap;
use std::time::Duration;

use hypercolor_leptos_ext::events::Input;
use hypercolor_leptos_ext::prelude::sleep;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api::{self, DeviceSummary, PairDeviceStatus, PairingFlowKind};
use crate::app::DevicesContext;
use crate::components::device_card::{ACCENT_BUTTON, ACTION_BUTTON, DANGER_BUTTON, ICON_BUTTON};
use crate::components::modal::Modal;
use crate::icons::*;
use crate::toasts;

/// How long the good news stays up before the dialog closes.
const SUCCESS_PAUSE: Duration = Duration::from_millis(900);

#[derive(Clone, PartialEq, Eq)]
enum PairingStage {
    /// Showing the steps.
    Ready,
    /// Waiting for the device to answer.
    Submitting,
    /// The device wants something done by hand first, or refused.
    Waiting(String),
    Failed(String),
    Paired(String),
}

/// Title, device name, and close button of a dialog.
#[component]
fn DialogHeading(
    #[prop(into)] title: String,
    #[prop(into)] device_name: String,
    on_close: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="mb-4 flex items-start gap-3">
            <div class="min-w-0 flex-1">
                <h2 class="text-base font-semibold leading-snug text-fg-primary">{title}</h2>
                <p class="text-xs text-fg-secondary [overflow-wrap:anywhere]">{device_name}</p>
            </div>
            <button
                type="button"
                class=format!("-mr-2 -mt-1.5 {ICON_BUTTON}")
                aria-label="Close"
                on:click=move |_| on_close.run(())
            >
                <Icon icon=LuX width="16px" height="16px" />
            </button>
        </div>
    }
}

/// The answer to a pairing attempt.
#[component]
fn PairingAnswer(#[prop(into)] stage: Signal<PairingStage>) -> impl IntoView {
    move || {
        let (frame, tone, icon, message) = match stage.get() {
            PairingStage::Ready | PairingStage::Submitting => return None,
            PairingStage::Waiting(message) => (
                "border-status-warning/30 bg-status-warning/8",
                "text-status-warning",
                LuInfo,
                message,
            ),
            PairingStage::Failed(message) => (
                "border-status-error/30 bg-status-error/8",
                "text-status-error",
                LuTriangleAlert,
                message,
            ),
            PairingStage::Paired(message) => (
                "border-status-success/30 bg-status-success/8",
                "text-status-success",
                LuCircleCheck,
                message,
            ),
        };
        Some(view! {
            <div class=format!("mb-4 flex items-start gap-2 rounded-lg border px-3 py-2 {frame}")>
                <span class=format!("mt-0.5 inline-flex shrink-0 {tone}")>
                    <Icon icon=icon width="14px" height="14px" />
                </span>
                <p class="min-w-0 text-xs leading-relaxed text-fg-primary [overflow-wrap:anywhere]">{message}</p>
            </div>
        })
    }
}

#[component]
pub fn DevicePairingModal(
    device: DeviceSummary,
    #[prop(into)] on_close: Callback<()>,
    /// Fires with the device ID once paired, after the good news has been
    /// up for a moment. The dialog may be showing another device by then.
    #[prop(into)]
    on_paired: Callback<String>,
) -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    let device_name = device.name.clone();
    let device_id = StoredValue::new(device.id.clone());
    let stage = RwSignal::new(PairingStage::Ready);
    let answers = RwSignal::new(HashMap::<String, String>::new());

    let Some(flow) = device
        .auth
        .as_ref()
        .and_then(|auth| auth.descriptor.clone())
    else {
        return view! {
            <ModalBackdrop on_close=on_close label="Pair this device">
                <DialogHeading title="Cannot pair this device here" device_name=device_name.clone() on_close=on_close />
                <p class="text-sm leading-relaxed text-fg-secondary">
                    "Hypercolor does not know how to pair it. Check for an update, or pair it from its maker's app."
                </p>
            </ModalBackdrop>
        }
        .into_any();
    };

    let fields = if flow.kind == PairingFlowKind::CredentialsForm {
        flow.fields.clone()
    } else {
        Vec::new()
    };
    let required = fields
        .iter()
        .filter(|field| !field.optional)
        .map(|field| field.key.clone())
        .collect::<Vec<_>>();
    let complete = Memo::new(move |_| {
        answers.with(|answers| {
            required.iter().all(|key| {
                answers
                    .get(key)
                    .is_some_and(|value| !value.trim().is_empty())
            })
        })
    });
    let done = Memo::new(move |_| stage.with(|stage| matches!(stage, PairingStage::Paired(_))));
    let busy = Memo::new(move |_| stage.with(|stage| *stage == PairingStage::Submitting));

    let pair = move || {
        if busy.get_untracked() || done.get_untracked() || !complete.get_untracked() {
            return;
        }
        stage.set(PairingStage::Submitting);
        let request = api::PairDeviceRequest {
            values: answers.get_untracked(),
            activate_after_pair: true,
        };
        let id = device_id.get_value();
        // Every signal below may be gone: the dialog can close while the
        // device is still thinking.
        leptos::task::spawn_local(async move {
            let next = match api::pair_device(&id, &request).await {
                Ok(answer) => match answer.status {
                    PairDeviceStatus::Paired | PairDeviceStatus::AlreadyPaired => {
                        PairingStage::Paired(answer.message)
                    }
                    PairDeviceStatus::ActionRequired => PairingStage::Waiting(answer.message),
                    PairDeviceStatus::InvalidInput => PairingStage::Failed(answer.message),
                },
                Err(error) => PairingStage::Failed(error.to_string()),
            };
            let paired = matches!(next, PairingStage::Paired(_));
            let _ = stage.try_set(next);
            if paired {
                devices.refetch();
                sleep(SUCCESS_PAUSE).await;
                let _ = on_paired.try_run(id);
            }
        });
    };

    let title = flow.title.clone();
    let steps = flow.instructions.clone();
    let action = StoredValue::new(flow.action_label.clone());

    view! {
        <ModalBackdrop on_close=on_close label="Pair this device">
            <DialogHeading title=title.clone() device_name=device_name.clone() on_close=on_close />
            <form on:submit=move |ev| {
                ev.prevent_default();
                pair();
            }>
                <ol class="mb-4 space-y-2">
                    {steps.clone().into_iter().enumerate().map(|(index, step)| view! {
                        <li class="flex items-start gap-2.5">
                            <span class="mt-px inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-surface-overlay text-caption font-medium tabular-nums text-fg-secondary">
                                {index + 1}
                            </span>
                            <span class="min-w-0 text-sm leading-relaxed text-fg-primary">{step}</span>
                        </li>
                    }).collect_view()}
                </ol>

                {(!fields.is_empty()).then(|| view! {
                    <div class="mb-4 space-y-3">
                        {fields.clone().into_iter().map(|field| {
                            let key = field.key.clone();
                            view! {
                                <label class="block space-y-1">
                                    <span class="text-xs text-fg-secondary">
                                        {field.label.clone()}
                                        {field.optional.then_some(" (optional)")}
                                    </span>
                                    <input
                                        type=if field.secret { "password" } else { "text" }
                                        autocomplete="off"
                                        placeholder=field.placeholder.clone().unwrap_or_default()
                                        class="w-full rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-2 text-sm text-fg-primary placeholder-fg-tertiary outline-none focus:border-accent-muted pointer-coarse:min-h-11"
                                        on:input=move |ev| {
                                            if let Some(value) = Input::from_event(ev).value_string() {
                                                answers.update(|answers| {
                                                    answers.insert(key.clone(), value);
                                                });
                                            }
                                        }
                                    />
                                </label>
                            }
                        }).collect_view()}
                    </div>
                })}

                <div role="status"><PairingAnswer stage=stage /></div>

                <div class="flex items-center justify-end gap-2">
                    <button type="button" class=ACTION_BUTTON on:click=move |_| on_close.run(())>
                        {move || if done.get() { "Close" } else { "Cancel" }}
                    </button>
                    <Show when=move || !done.get()>
                        <button
                            type="submit"
                            class=ACCENT_BUTTON
                            disabled=move || busy.get() || !complete.get()
                        >
                            {move || if busy.get() {
                                "Waiting for the device".to_owned()
                            } else {
                                action.get_value()
                            }}
                        </button>
                    </Show>
                </div>
            </form>
        </ModalBackdrop>
    }
    .into_any()
}

#[component]
pub fn ForgetCredentialsModal(
    device: DeviceSummary,
    #[prop(into)] on_close: Callback<()>,
    /// Fires with the device ID once forgotten. The dialog may be showing
    /// another device by then.
    #[prop(into)]
    on_forgot: Callback<String>,
) -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    let device_id = StoredValue::new(device.id.clone());
    let device_name = device.name.clone();
    let busy = RwSignal::new(false);
    let forget = move |_| {
        busy.set(true);
        let id = device_id.get_value();
        leptos::task::spawn_local(async move {
            match api::unpair_device(&id).await {
                Ok(answer) => {
                    toasts::toast_success(&answer.message);
                    devices.refetch();
                    let _ = on_forgot.try_run(id);
                }
                Err(error) => {
                    toasts::toast_error(&format!("Could not forget the pairing: {error}"));
                    let _ = busy.try_set(false);
                }
            }
        });
    };

    view! {
        <ModalBackdrop on_close=on_close label="Forget pairing">
            <DialogHeading title="Forget this pairing?" device_name=device_name.clone() on_close=on_close />
            <p class="mb-5 text-sm leading-relaxed text-fg-secondary">
                "Hypercolor stops lighting this device until you pair it again. Your scenes keep its place."
            </p>
            <div class="flex items-center justify-end gap-2">
                <button type="button" class=ACTION_BUTTON on:click=move |_| on_close.run(())>
                    "Cancel"
                </button>
                <button type="button" class=DANGER_BUTTON disabled=move || busy.get() on:click=forget>
                    "Forget pairing"
                </button>
            </div>
        </ModalBackdrop>
    }
}

// ── Shared modal backdrop ──────────────────────────────────────────────────

#[component]
pub(crate) fn ModalBackdrop(
    #[prop(into)] on_close: Callback<()>,
    #[prop(into, optional)] label: MaybeProp<String>,
    children: ChildrenFn,
) -> impl IntoView {
    view! {
        <Modal
            on_close=on_close
            label=label
            container_class="fixed inset-0 z-50 grid place-items-center p-4 animate-enter-fade"
            backdrop_class="absolute inset-0 bg-black/60"
        >
            <div class="relative max-h-[calc(100dvh-2rem)] w-[min(28rem,calc(100vw-2rem))] overflow-y-auto rounded-xl border border-edge-default bg-surface-raised p-5 animate-enter-scale">
                {children()}
            </div>
        </Modal>
    }
}
