//! The owner's answer to an effect that asks for network access, shown
//! above the controls of the effect that asks.
//!
//! The effect runs without a network until the owner allows it, so the
//! question waits and never blocks the page. An answer given anywhere
//! arrives here as an effect registry event.

use hypercolor_types::api::effects::{EffectNetworkAccess, SetEffectNetworkAccessRequest};
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::async_helpers::{spawn_mutation, with_rollback};
use crate::icons::{LuGlobe, LuX};
use crate::network_access::{AnswerFrom, network_access_message};

#[component]
pub fn NetworkAccessBanner(#[prop(into)] effect_id: Signal<Option<String>>) -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let fx = expect_context::<EffectsContext>();

    let request = Memo::new(move |_| {
        let id = effect_id.get()?;
        fx.effects_index.with(|effects| {
            effects
                .iter()
                .find(|entry| entry.effect.id == id)
                .and_then(|entry| entry.effect.network.clone())
                .map(|access| (id, access))
        })
    });
    let answer_from = Signal::derive(move || {
        ws.connection_generation.track();
        if crate::remote_bridge::is_available() {
            AnswerFrom::Installation
        } else if api::client::may_hold_protected_control() {
            AnswerFrom::Here
        } else {
            AnswerFrom::App
        }
    });

    // Waving off one question leaves the next one, and the same effect
    // asking for something else, to be seen.
    let dismissed = RwSignal::new(None::<(String, EffectNetworkAccess)>);
    let shown = Memo::new(move |_| {
        let request = request.get()?;
        (dismissed.get().as_ref() != Some(&request)).then_some(request)
    });

    let saving = RwSignal::new(false);
    let answer = move |allowed: bool| {
        let Some((id, access)) = request.get_untracked() else {
            return;
        };
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        let answer = SetEffectNetworkAccessRequest {
            allowed,
            sites: access.sites,
            private_inputs: access.private_inputs,
        };
        spawn_mutation(
            async move { api::set_effect_network_access(&id, &answer).await },
            move |_| {
                saving.set(false);
                fx.refresh_effects.run(());
            },
            with_rollback(
                move || {
                    saving.set(false);
                    // A refusal can mean the effect changed its question.
                    fx.refresh_effects.run(());
                },
                |error| {
                    crate::toasts::toast_error(&format!(
                        "Couldn't change this effect's network access: {error}"
                    ));
                },
            ),
        );
    };

    view! {
        {move || shown.get().map(|(_, access)| {
            let allowed = access.allowed;
            let message = network_access_message(&access, answer_from.get());
            view! {
                <div
                    class="glass-subtle rounded-xl border border-edge-subtle px-4 py-3 mb-3"
                    role="status"
                >
                    <div class="flex items-start gap-3">
                        <div class="mt-0.5 shrink-0 text-accent">
                            <Icon icon=LuGlobe width="14px" height="14px" />
                        </div>
                        <div class="min-w-0 flex-1 break-words text-sm leading-5 text-fg-secondary">
                            {message}
                        </div>
                        <Show when=move || answer_from.get() == AnswerFrom::Here>
                            <button
                                type="button"
                                class=if allowed {
                                    "shrink-0 rounded-lg border border-edge-subtle px-3 py-1.5 \
                                     text-caption font-medium text-fg-secondary transition \
                                     hover:text-fg-primary disabled:cursor-wait disabled:opacity-60"
                                } else {
                                    "shrink-0 rounded-lg bg-accent px-3 py-1.5 text-caption \
                                     font-medium text-white transition hover:bg-accent-hover \
                                     disabled:cursor-wait disabled:opacity-60"
                                }
                                disabled=move || saving.get()
                                on:click=move |_| answer(!allowed)
                            >
                                {if allowed { "Stop" } else { "Allow" }}
                            </button>
                        </Show>
                        <button
                            type="button"
                            class="shrink-0 rounded-md p-1 text-fg-tertiary transition-colors \
                                   hover:text-fg-primary"
                            aria-label="Dismiss network access notice"
                            on:click=move |_| dismissed.set(request.get_untracked())
                        >
                            <Icon icon=LuX width="12px" height="12px" />
                        </button>
                    </div>
                </div>
            }
        })}
    }
}
