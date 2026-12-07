//! Edits that a locked scene refuses, shown as unavailable.
//!
//! A block of controls goes inert with a lock's words on it, as the
//! settings rows do for settings a browser may not write, so nobody is
//! offered a change the daemon would turn down. A single button is
//! `disabled` with the same words for its title instead. What is refused,
//! and why, comes from [`crate::zones::shown::refusal`].

use leptos::either::Either;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::icons::LuLock;

/// Controls that go inert while `refusal` says why they can't be used.
///
/// An inert element takes no pointer and is hidden from screen readers, so
/// the words sit on the wrapper around it, as its hover title and as a note.
///
/// The controls are built anew each time the lock comes or goes. One that
/// was being dragged is gone with its drag, an open picker closes, and what
/// comes back shows the value the daemon has.
#[component]
pub fn LockedEdits(
    #[prop(into)] refusal: Signal<Option<String>>,
    children: ChildrenFn,
) -> impl IntoView {
    let locked = Memo::new(move |_| refusal.with(Option::is_some));
    view! {
        <div title=move || refusal.get() data-locked=move || locked.get().then_some("")>
            {move || refusal.get().map(|words| view! {
                <span class="sr-only" role="note">{words}</span>
            })}
            {move || {
                // Two branches, so that a switch between them mounts new
                // elements. One branch would keep the old ones, and a slider
                // keeps the value it was dragged to.
                if locked.get() {
                    Either::Left(view! { <div class="opacity-60" inert=true>{children()}</div> })
                } else {
                    Either::Right(view! { <div>{children()}</div> })
                }
            }}
        </div>
    }
}

/// The words over a panel whose edits are refused, for someone with no
/// pointer to hover them with.
#[component]
pub fn LockNote(#[prop(into)] refusal: Signal<Option<String>>) -> impl IntoView {
    move || {
        refusal.get().map(|words| {
            view! {
                <div
                    class="flex items-start gap-2 rounded-lg border border-edge-subtle bg-surface-overlay/40 px-3 py-2 text-xs text-fg-secondary"
                    role="note"
                    data-lock-note=""
                >
                    <span class="mt-px flex shrink-0 text-status-warning">
                        <Icon icon=LuLock width="12px" height="12px" />
                    </span>
                    <span>{words}</span>
                </div>
            }
        })
    }
}
