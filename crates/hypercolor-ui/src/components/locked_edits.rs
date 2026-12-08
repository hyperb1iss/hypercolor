//! Edits that belong to the scene a zone shows.
//!
//! A locked scene refuses them. A block of controls then goes inert with the
//! lock's words on it, as the settings rows do for settings a browser may not
//! write, so nobody is offered a change the daemon would turn down. A single
//! button is `disabled` with the same words for its title instead. What is
//! refused, and why, comes from [`crate::zones::shown::refusal`].
//!
//! Another scene that goes on in the zone takes the controls over. Whatever
//! was being dragged or typed was meant for the scene before it, and goes.

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::icons::LuLock;
use crate::zones::shown::EditTerms;

/// The terms a block of controls was mounted under, for the controls in it.
#[derive(Clone)]
pub struct EditMount {
    under: EditTerms,
    now: Signal<EditTerms>,
}

impl EditMount {
    /// Mount whatever is made from here on under `terms` as they are.
    pub fn provide(terms: Signal<EditTerms>) {
        provide_context(Self {
            under: terms.get_untracked(),
            now: terms,
        });
    }
}

/// `on_edit`, for as long as the [`LockedEdits`] it is called in stands. A
/// text field says what it held as it loses focus and a slider as it leaves,
/// and either can be the last word of controls that another scene replaced.
#[must_use]
pub fn while_mounted<T: 'static>(on_edit: Callback<T>) -> Callback<T> {
    let Some(EditMount { under, now }) = use_context::<EditMount>() else {
        return on_edit;
    };
    Callback::new(move |value: T| {
        if now
            .try_with_untracked(|now| under.stand(now))
            .unwrap_or(false)
        {
            let _ = on_edit.try_run(value);
        }
    })
}

/// Controls that edit what a zone shows, under `terms`. They go inert while
/// the terms say why they can't be used.
///
/// An inert element takes no pointer and is hidden from screen readers, so
/// the words sit on the wrapper around it, as its hover title and as a note.
///
/// The controls are built anew when the scene changes or its lock comes or
/// goes. One that was being dragged is gone with its drag, an open picker
/// closes, and what comes back shows the value the daemon has.
#[component]
pub fn LockedEdits(#[prop(into)] terms: Signal<EditTerms>, children: ChildrenFn) -> impl IntoView {
    let refusal = Memo::new(move |_| terms.with(|terms| terms.refusal.clone()));
    // Keyed, so that new terms mount new elements. The old ones would keep
    // what they were dragged to or had typed in them.
    let key = Memo::new(move |_| terms.with(|terms| (terms.scene, terms.refusal.is_some())));
    view! {
        <div title=move || refusal.get() data-locked=move || refusal.with(Option::is_some).then_some("")>
            {move || refusal.get().map(|words| view! {
                <span class="sr-only" role="note">{words}</span>
            })}
            <For
                each=move || [key.get()]
                key=|key| *key
                children=move |(_, locked)| {
                    EditMount::provide(terms);
                    view! { <div class:opacity-60=locked inert=locked>{children()}</div> }
                }
            />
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
