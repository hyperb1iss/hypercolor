//! The owner's answer about an address at home, shown under the URL of the
//! web viewport that points there.
//!
//! A host name is only known to lead home once the viewport has tried it.
//! The daemon reports the failure and every answer as events, and both fetch
//! this again.

use std::collections::BTreeMap;

use hypercolor_types::api::effects::SetWebViewportHomeAddressRequest;
use hypercolor_types::event::LayerHealth;
use leptos::prelude::*;

use crate::api;
use crate::app::WsContext;
use crate::async_helpers::{spawn_mutation, with_rollback};
use crate::components::network_access_banner::{NetworkAnswer, answer_from};
use crate::network_access::{AnswerFrom, HomeAddressNotice, home_address_notices, viewport_site};
use crate::ws::effect_registry::EffectRegistryChanges;

/// What the owner can be told about the site in `url`, with the site it is
/// about: an answer about the previous URL can still be here.
type Found = Option<(String, Vec<HomeAddressNotice>)>;

fn find_home_addresses(site: Memo<String>) -> LocalResource<Found> {
    let ws = expect_context::<WsContext>();
    let answers = expect_context::<EffectRegistryChanges>().generation;
    let failures = Memo::new(move |_| {
        ws.layer_health.with(|layers| {
            layers
                .iter()
                .filter_map(|(layer, health)| match health {
                    LayerHealth::Failed { reason } => Some((layer.clone(), reason.clone())),
                    _ => None,
                })
                .collect::<BTreeMap<_, _>>()
        })
    });
    LocalResource::new(move || {
        ws.connection_generation.track();
        answers.track();
        failures.track();
        let site = site.get();
        async move {
            if site.is_empty() {
                return None;
            }
            let addresses = api::fetch_web_viewport_home_addresses(&site).await.ok()?;
            Some((site, home_address_notices(&addresses)))
        }
    })
}

/// What keeps a web viewport at `url` from showing its page, when that is an
/// address at home. Asks nothing for an empty URL.
pub fn home_address_problem(url: Signal<String>) -> Memo<Option<String>> {
    let site = Memo::new(move |_| url.with(|url| viewport_site(url)));
    let found = find_home_addresses(site);
    Memo::new(move |_| {
        let (found_for, notices) = found.get().flatten()?;
        (found_for == site.get())
            .then(|| notices.iter().find_map(HomeAddressNotice::problem))
            .flatten()
    })
}

#[component]
pub fn HomeAddressBanner(
    /// The text of the viewport's URL control.
    #[prop(into)]
    url: Signal<String>,
) -> impl IntoView {
    let site = Memo::new(move |_| url.with(|url| viewport_site(url)));
    let found = find_home_addresses(site);

    // Waving off one notice leaves the next one to be seen, and so does an
    // answer that changes what this one says.
    let dismissed = RwSignal::new(Vec::<HomeAddressNotice>::new());
    let shown = Memo::new(move |_| {
        let (found_for, notices) = found.get().flatten()?;
        (found_for == site.get()).then(|| {
            dismissed.with(|dismissed| {
                notices
                    .into_iter()
                    .filter(|notice| !dismissed.contains(notice))
                    .collect::<Vec<_>>()
            })
        })
    });

    let answer_from = answer_from();
    let saving = RwSignal::new(false);
    let answer = move |notice: &HomeAddressNotice, allowed: bool| {
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        let answer = SetWebViewportHomeAddressRequest {
            address: notice.address().clone(),
            allowed,
        };
        spawn_mutation(
            async move { api::set_web_viewport_home_address(&answer).await },
            move |_| {
                saving.set(false);
                found.refetch();
            },
            with_rollback(
                move || {
                    saving.set(false);
                    found.refetch();
                },
                |error| {
                    crate::toasts::toast_error(&format!(
                        "Couldn't change what web viewports can show: {error}"
                    ));
                },
            ),
        );
    };

    view! {
        {move || shown.get().unwrap_or_default().into_iter().map(|notice| {
            let offered = match &notice {
                HomeAddressNotice::Asking(_) => Some(true),
                HomeAddressNotice::Allowed(_) => Some(false),
                HomeAddressNotice::OwnApi(_) => None,
            };
            let answered = notice.clone();
            let waved_off = notice.clone();
            view! {
                <NetworkAnswer
                    message=notice.message(answer_from.get())
                    offer=Signal::derive(move || {
                        offered.filter(|_| answer_from.get() == AnswerFrom::Here)
                    })
                    saving=saving
                    on_answer=Callback::new(move |allowed| answer(&answered, allowed))
                    on_dismiss=Callback::new(move |()| {
                        dismissed.update(|dismissed| dismissed.push(waved_off.clone()));
                    })
                />
            }
        }).collect_view()}
    }
}
