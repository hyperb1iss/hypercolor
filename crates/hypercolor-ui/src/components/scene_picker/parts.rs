//! What the scene picker's panel and the phone's scene list draw alike:
//! the lock, a scene's zone dots, and the zone checklists.

use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos_icons::Icon;

use super::model::{MAX_DOTS, SceneRow, ZoneMark, ticked_zones};
use crate::components::layer_panel::scope::Checked;
use crate::components::layer_panel::target_checklist::{CheckBox, ROW};
use crate::components::zone_tabs::ZoneDot;
use crate::icons::*;

pub(super) const FORM_TITLE: &str =
    "text-caption font-semibold uppercase tracking-[0.14em] text-fg-tertiary";
pub(super) const FORM_NOTE: &str = "text-caption leading-snug text-fg-tertiary max-md:text-xs";
pub(super) const QUIET_BUTTON: &str = "rounded-lg px-2.5 py-1.5 text-xs text-fg-secondary \
     transition-colors hover:bg-surface-hover hover:text-fg-primary btn-press max-md:min-h-11 \
     max-md:px-3.5";
pub(super) const SUBMIT_BUTTON: &str = "rounded-lg border border-accent-muted/40 bg-accent/15 px-3 \
     py-1.5 text-xs font-semibold text-accent transition-colors hover:bg-accent/25 btn-press \
     disabled:cursor-not-allowed disabled:opacity-50 max-md:min-h-11 max-md:px-3.5";
/// A row's own small button beside its name.
const OFFER_BUTTON: &str = "flex shrink-0 items-center rounded-md px-1.5 \
     py-1 text-caption text-fg-tertiary transition-colors hover:bg-surface-hover/50 \
     hover:text-fg-primary disabled:cursor-not-allowed disabled:opacity-50 max-md:min-h-11 \
     max-md:px-2 max-md:text-xs";

/// The glyph of a locked scene. Beside something the lock refuses, `title`
/// says what.
#[component]
pub fn LockGlyph(
    #[prop(default = "11px")] size: &'static str,
    #[prop(default = "Locked scene".to_owned(), into)] title: String,
) -> impl IntoView {
    view! {
        <span class="flex shrink-0 text-status-warning" title=title>
            <Icon icon=LuLock width=size height=size />
            <span class="sr-only">"Locked"</span>
        </span>
    }
}

/// The zones a scene for part of the rig covers: a dot each in the zone's
/// color, and the same in words.
#[component]
pub fn ZoneDots(row: SceneRow) -> impl IntoView {
    let words = row.dots_words()?;
    let more = row.dots.len().saturating_sub(MAX_DOTS);
    Some(view! {
        <span class="flex shrink-0 items-center gap-1 text-caption" title=words data-scene-zones="">
            {row
                .dots
                .iter()
                .take(MAX_DOTS)
                .map(|zone| view! { <ZoneDot color=Signal::stored(zone.color.clone()) /> })
                .collect_view()}
            {(more > 0).then(|| view! {
                <span class="text-caption tabular-nums text-fg-tertiary" aria-hidden="true">
                    {format!("+{more}")}
                </span>
            })}
            <span class="sr-only">{words.clone()}</span>
        </span>
    })
}

/// "This zone only": puts the row's scene on in the zone being edited and
/// changes no other.
#[component]
pub fn ThisZoneButton(
    row: SceneRow,
    #[prop(into)] disabled: Signal<bool>,
    /// The button's id and role as a menu item, when a menu holds it.
    #[prop(optional_no_strip)]
    item: Option<MenuItemProps>,
    on_choose: Callback<()>,
) -> impl IntoView {
    let zone = row.this_zone.clone()?;
    let words = if row.id.is_some() {
        format!(
            "Put {} on in {} and change no other zone",
            row.label, zone.name
        )
    } else {
        format!("Return {} to Default and change no other zone", zone.name)
    };
    Some(view! {
        <OfferButton words=words disabled=disabled item=item on_choose=on_choose>
            "This zone only"
        </OfferButton>
    })
}

/// "Take off": straight away for a scene that is on in one zone, through
/// the checklist for more.
#[component]
pub fn TakeOffButton(
    row: SceneRow,
    #[prop(into)] disabled: Signal<bool>,
    #[prop(optional_no_strip)] item: Option<MenuItemProps>,
    /// The button's id outside a menu, for whoever hands focus back to it.
    #[prop(optional, into)]
    id: Option<String>,
    on_choose: Callback<()>,
) -> impl IntoView {
    let (words, label) = match row.removable() {
        [] => return None,
        [zone] => (format!("Take {} off {}", row.label, zone.name), "Take off"),
        _ => (
            format!("Take {} off some of its zones", row.label),
            "Take off\u{2026}",
        ),
    };
    Some(view! {
        <OfferButton words=words disabled=disabled item=item id=id on_choose=on_choose>
            {label}
        </OfferButton>
    })
}

/// Rename or delete the row's scene. A pencil that shows as the row is
/// pointed at or reached by key, so a list at rest is names alone.
#[component]
pub fn EditButton(row: SceneRow, item: MenuItemProps, on_choose: Callback<()>) -> impl IntoView {
    row.id.as_ref()?;
    let words = format!("Rename or delete {}", row.label);
    let lit = item.highlighted;
    Some(view! {
        <button
            type="button"
            id=item.id
            role="menuitem"
            tabindex="-1"
            class=format!(
                "{OFFER_BUTTON} opacity-0 group-hover/scene:opacity-100 focus-visible:opacity-100 \
                 max-md:opacity-100 [@media(hover:none)]:opacity-100"
            )
            class=("opacity-100", move || lit.get())
            class=("bg-surface-hover/50", move || lit.get())
            class=("text-fg-primary", move || lit.get())
            title=words.clone()
            aria-label=words
            on:click=move |_| on_choose.run(())
        >
            <Icon icon=LuPencil width="12px" height="12px" />
        </button>
    })
}

/// What makes an offer a stop of a menu's arrow keys.
#[derive(Clone)]
pub struct MenuItemProps {
    pub id: String,
    pub highlighted: Signal<bool>,
}

#[component]
fn OfferButton(
    words: String,
    disabled: Signal<bool>,
    item: Option<MenuItemProps>,
    #[prop(optional_no_strip)] id: Option<String>,
    on_choose: Callback<()>,
    children: Children,
) -> impl IntoView {
    let in_menu = item.is_some();
    let highlighted = item.as_ref().map(|item| item.highlighted);
    let lit = move || highlighted.is_some_and(|highlighted| highlighted.get());
    view! {
        <button
            type="button"
            id=item.map(|item| item.id).or(id)
            role=in_menu.then_some("menuitem")
            tabindex=in_menu.then_some("-1")
            class=OFFER_BUTTON
            class=("bg-surface-hover/50", lit)
            class=("text-fg-primary", lit)
            title=words.clone()
            aria-label=words
            disabled=move || disabled.get()
            on:click=move |_| on_choose.run(())
        >
            {children()}
        </button>
    }
}

/// Zones to tick, in rig order. Its host decides how it scrolls.
#[component]
pub fn ZoneChecklist(
    #[prop(into)] zones: Signal<Vec<ZoneMark>>,
    ticked: RwSignal<BTreeSet<String>>,
    label: &'static str,
) -> impl IntoView {
    view! {
        <div role="group" aria-label=label>
            <For
                each=move || zones.get()
                key=|zone| (zone.id.clone(), zone.name.clone(), zone.color.clone())
                children=move |zone| {
                    let id = StoredValue::new(zone.id.clone());
                    let held = Memo::new(move |_| {
                        ticked.with(|ticked| id.with_value(|id| ticked.contains(id)))
                    });
                    let checked =
                        Signal::derive(move || if held.get() { Checked::All } else { Checked::None });
                    view! {
                        <button
                            type="button"
                            role="checkbox"
                            aria-checked=move || held.get().to_string()
                            class=ROW
                            on:click=move |_| {
                                ticked.update(|ticked| {
                                    let id = id.get_value();
                                    if !ticked.remove(&id) {
                                        ticked.insert(id);
                                    }
                                });
                            }
                        >
                            <CheckBox checked=checked />
                            <ZoneDot color=Signal::stored(zone.color.clone()) />
                            <span
                                class="min-w-0 flex-1 truncate"
                                class=("text-fg-primary", move || held.get())
                            >
                                {zone.name.clone()}
                            </span>
                        </button>
                    }
                }
            />
        </div>
    }
}

/// The checklist that takes a scene off some of the zones it is on in.
#[component]
pub fn TakeOffForm(
    scene: String,
    /// The zones that show the scene.
    #[prop(into)]
    zones: Signal<Vec<ZoneMark>>,
    ticked: RwSignal<BTreeSet<String>>,
    #[prop(into)] busy: Signal<bool>,
    on_submit: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let cancel_ref = NodeRef::<leptos::html::Button>::new();
    Effect::new(move |_| {
        if let Some(button) = cancel_ref.get() {
            let _ = button.focus();
        }
    });
    // A zone that stops showing the scene takes its tick along. Should the
    // scene come back to it, nobody has asked to take it off there.
    Effect::new(move |_| {
        let shown = zones.with(|zones| ticked.with_untracked(|ticked| ticked_zones(zones, ticked)));
        if shown.len() < ticked.with_untracked(BTreeSet::len) {
            ticked.set(shown.into_iter().collect());
        }
    });
    let nothing = move || ticked.with(BTreeSet::is_empty);
    let title = format!("Take {scene} off");
    view! {
        <div class="flex min-h-0 flex-col gap-2.5 p-3" role="group" aria-label=title>
            <div class="space-y-1">
                <p class="break-words text-xs font-medium text-fg-primary max-md:text-sm">{title.clone()}</p>
                <p class=FORM_NOTE>"Each zone you tick goes back to what it showed before."</p>
            </div>
            <div class="min-h-0 overflow-y-auto scrollbar-dropdown">
                <ZoneChecklist zones=zones ticked=ticked label="Zones" />
            </div>
            <div class="flex shrink-0 items-center justify-end gap-2">
                <button
                    type="button"
                    node_ref=cancel_ref
                    class=QUIET_BUTTON
                    on:click=move |_| on_cancel.run(())
                >
                    "Cancel"
                </button>
                <button
                    type="button"
                    class=SUBMIT_BUTTON
                    disabled=move || busy.get() || nothing()
                    on:click=move |_| on_submit.run(())
                >
                    "Take off"
                </button>
            </div>
        </div>
    }
}
