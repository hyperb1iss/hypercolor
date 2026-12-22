//! The scene picker: one control for which scenes are on, mounted in the
//! title row of every page header that depends on it.
//!
//! The trigger names the scene put on last. Its portaled panel lists
//! Default and every saved scene, each saved one with its own way to rename
//! and delete it, then the action that makes a scene; names, the zone
//! checklists, and the delete confirmation happen inside the panel. Everything reads
//! [`ScenesContext`], and a switch has no optimistic flip: the trigger's
//! name changes only when the shared scene resource confirms it, while a
//! spinner marks the scene being switched.
//!
//! Once the rig has a second zone, a row also says which zones its scene
//! is for and where it is on, and offers to put it on in the zone being
//! edited alone or to take it off. The rules behind all of it are pure
//! ([`model`]), so they are testable without a DOM.

pub mod model;
pub(crate) mod parts;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use hypercolor_leptos_ext::events::{Input, document as browser_document};
use hypercolor_leptos_ext::prelude::{
    viewport_height as browser_viewport_height, viewport_width as browser_viewport_width,
};
use leptos::portal::Portal;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;
use web_sys::KeyboardEvent;

use crate::api;
use crate::components::control_panel::ControlDropdownDismissHandlers;
use crate::components::highlight::Press;
use crate::components::silk_select::next_highlight;
use crate::icons::*;
use crate::toasts;
use crate::zones::{ScenesContext, ZonesContext};
use model::{
    MenuItem, NewSceneStart, SceneRow, SceneZones, ZoneMark, ZonesGap, active_scene_label,
    can_take_off, highlighted_at, menu_items, press, scene_rows, take_off_ticks, ticked_zones,
    trigger_locked,
};
use parts::{
    EditButton, FORM_NOTE, FORM_TITLE, LockGlyph, MenuItemProps, QUIET_BUTTON, SUBMIT_BUTTON,
    TakeOffButton, TakeOffForm, ThisZoneButton, ZoneChecklist, ZoneDots,
};

const PANEL_WIDTH: f64 = 272.0;
/// The panel once its rows carry zones beside their names.
const ZONES_PANEL_WIDTH: f64 = 360.0;
const PANEL_MAX_HEIGHT: f64 = 560.0;
const PANEL_MARGIN: f64 = 12.0;
const PANEL_GAP: f64 = 6.0;

fn next_scene_picker_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// What the open panel shows. Every view but the list and the new scene
/// remembers the scene it was opened for and acts on that one, whatever is
/// on by then.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PanelView {
    List,
    Create,
    TakeOff { scene_id: String, name: String },
    Edit { scene_id: String, name: String },
    ConfirmDelete { scene_id: String, name: String },
}

impl PanelView {
    /// Whether there is still something for the view to act on: the scene,
    /// to edit or delete it, and a zone that shows it, to take it off.
    fn stands(&self, rows: &[SceneRow]) -> bool {
        match self {
            Self::Edit { scene_id, .. } | Self::ConfirmDelete { scene_id, .. } => {
                rows.iter().any(|row| row.token() == scene_id)
            }
            Self::TakeOff { scene_id, .. } => can_take_off(rows, scene_id),
            Self::List | Self::Create => true,
        }
    }
}

/// Fixed-position style for the portaled panel. The trigger sits at the
/// trailing end of the page header, so the panel's right edge lines up
/// with the trigger's and the panel grows leftward.
fn panel_style(trigger: Option<web_sys::HtmlButtonElement>, width: f64) -> String {
    let Some(trigger) = trigger else {
        return String::new();
    };
    let rect = trigger.get_bounding_client_rect();
    let viewport_width = browser_viewport_width(rect.right());
    let viewport_height = browser_viewport_height(rect.bottom());
    let width = width
        .max(rect.width())
        .min((viewport_width - 2.0 * PANEL_MARGIN).max(160.0));
    let max_left = (viewport_width - width - PANEL_MARGIN).max(PANEL_MARGIN);
    let left = (rect.right() - width).clamp(PANEL_MARGIN, max_left);
    let top = rect.bottom() + PANEL_GAP;
    let max_height = (viewport_height - top - PANEL_MARGIN).clamp(160.0, PANEL_MAX_HEIGHT);
    format!("top: {top}px; left: {left}px; width: {width}px; max-height: {max_height}px")
}

/// The scene picker trigger and its panel.
#[component]
pub fn ScenePicker() -> impl IntoView {
    let scenes_ctx = expect_context::<ScenesContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let switching = scenes_ctx.switching;

    let (open, set_open) = signal(false);
    let panel_view = RwSignal::new(PanelView::List);
    let highlighted = RwSignal::new(None::<MenuItem>);
    let draft = RwSignal::new(String::new());
    let new_start = RwSignal::new(NewSceneStart::default());
    let new_some = RwSignal::new(false);
    let new_ticked = RwSignal::new(BTreeSet::<String>::new());
    let new_zones = Signal::derive(move || SceneZones {
        some: new_some.get(),
        ticked: new_ticked.get(),
    });
    let take_off_zones = RwSignal::new(BTreeSet::<String>::new());
    let busy = RwSignal::new(false);
    let trigger_ref = NodeRef::<leptos::html::Button>::new();
    let menu_ref = NodeRef::<leptos::html::Div>::new();

    let picker_id = next_scene_picker_id();
    let marker = StoredValue::new(format!("scene-picker-{picker_id}"));
    let menu_id = StoredValue::new(format!("scene-picker-{picker_id}-menu"));
    let item_id = move |index: usize| format!("scene-picker-{picker_id}-item-{index}");

    let focused = Memo::new(move |_| zones_ctx.target_zone().map(|zone| zone.id));
    // `None` until the rig has been read: its zones are unknown, not none.
    let rig = Memo::new(move |_| {
        zones_ctx.active_scene.with(Option::is_some).then(|| {
            zones_ctx
                .led_zones
                .with(|zones| zones.iter().map(ZoneMark::from).collect::<Vec<_>>())
        })
    });
    let zones_wanted =
        Memo::new(move |_| rig.with(|rig| new_zones.with(|zones| zones.request(rig.as_deref()))));
    let rows = use_scene_rows(scenes_ctx, zones_ctx);
    let label = Memo::new(move |_| {
        scenes_ctx
            .active
            .with(|active| active_scene_label(active.as_ref()))
    });
    let locked = Memo::new(move |_| {
        let target = zones_ctx.target_zone();
        scenes_ctx
            .active
            .with(|active| trigger_locked(active.as_ref(), target.as_ref()))
    });
    let items = Memo::new(move |_| rows.with(|rows| menu_items(rows)));
    let lit = Memo::new(move |_| {
        highlighted.with(|item| items.with(|items| highlighted_at(item.as_ref(), items)))
    });
    // The menu opens on the scene the trigger names.
    let top_item = move || {
        rows.with_untracked(|rows| {
            rows.iter()
                .find(|row| row.top)
                .map(|row| MenuItem::Scene(row.token().to_owned()))
        })
    };

    let focus_trigger = move || {
        if let Some(trigger) = trigger_ref.get_untracked() {
            let _ = trigger.focus();
        }
    };
    let close = move || {
        set_open.set(false);
        focus_trigger();
    };
    let back_to_list = move || {
        panel_view.set(PanelView::List);
        focus_trigger();
    };

    // Close once the switch has settled, which is when the trigger names
    // the new scene.
    Effect::new(move |previous: Option<Option<String>>| {
        let current = switching.get();
        if current.is_none() && previous.flatten().is_some() && open.get_untracked() {
            close();
        }
        current
    });

    // A closed panel always reopens on the list.
    Effect::new(move |_| {
        if open.get() {
            return;
        }
        if panel_view.with_untracked(|view| *view != PanelView::List) {
            panel_view.set(PanelView::List);
        }
        if highlighted.with_untracked(Option::is_some) {
            highlighted.set(None);
        }
    });

    // A view whose scene is gone, or off everywhere, quietly stands down.
    Effect::new(move |_| {
        let stands = rows.with(|rows| panel_view.with_untracked(|view| view.stands(rows)));
        if !stands {
            panel_view.set(PanelView::List);
        }
    });

    // The list takes focus as it opens, so its keys and its active item
    // belong to the menu rather than to the trigger. The frame can land
    // after the page has torn the picker down, so its read is fallible.
    Effect::new(move |_| {
        if open.get() && panel_view.with(|view| *view == PanelView::List) {
            request_animation_frame(move || {
                if let Some(menu) = menu_ref.try_get_untracked().flatten() {
                    let _ = menu.focus();
                }
            });
        }
    });

    // Keep the keyboard highlight scrolled into view. The rAF waits for
    // the portal to render the rows.
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        let Some(index) = lit.get() else {
            return;
        };
        let id = item_id(index);
        request_animation_frame(move || {
            if let Some(doc) = browser_document()
                && let Some(el) = doc.get_element_by_id(&id)
            {
                el.scroll_into_view_with_bool(false);
            }
        });
    });

    let run_switch = move |switch: Option<api::SceneSwitch>| {
        if switching.get_untracked().is_some() {
            return;
        }
        match switch {
            Some(switch) => scenes_ctx.switch.run(switch),
            None => close(),
        }
    };
    // One zone comes off at once; more of them go through the checklist.
    let take_off = move |row: &SceneRow| {
        let ticks = take_off_ticks(row.removable(), focused.get_untracked().as_deref());
        if row.removable().len() == 1 {
            run_switch(row.take_off(&ticks));
        } else {
            take_off_zones.set(ticks);
            panel_view.set(PanelView::TakeOff {
                scene_id: row.token().to_owned(),
                name: row.label.clone(),
            });
        }
    };
    let start_new = move || {
        draft.set(String::new());
        new_start.set(NewSceneStart::Duplicate);
        let zones = SceneZones::starting_at(focused.get_untracked().as_deref());
        new_some.set(zones.some);
        new_ticked.set(zones.ticked);
        panel_view.set(PanelView::Create);
    };
    // Runs `item` as the list has it now. An offer that is gone by the time
    // it is pressed does nothing.
    let choose_item = move |item: MenuItem| {
        if !items.with_untracked(|items| items.contains(&item)) {
            return;
        }
        let row = rows.with_untracked(|rows| {
            rows.iter()
                .find(|row| Some(row.token()) == item.scene())
                .cloned()
        });
        match (item, row) {
            (MenuItem::New, _) => start_new(),
            (MenuItem::Scene(_), Some(row)) if row.unavailable.is_some() => {}
            (MenuItem::Scene(_), Some(row)) => run_switch(row.choose()),
            (MenuItem::ThisZone { .. }, Some(row)) => run_switch(row.choose_this_zone()),
            (MenuItem::TakeOff { .. }, Some(row)) => take_off(&row),
            (MenuItem::Edit(scene_id), Some(row)) => {
                draft.set(row.label.clone());
                panel_view.set(PanelView::Edit {
                    scene_id,
                    name: row.label,
                });
            }
            (_, None) => {}
        }
    };

    let commit_take_off = move || {
        let switch = panel_view.with_untracked(|view| {
            let PanelView::TakeOff { scene_id, .. } = view else {
                return None;
            };
            rows.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.token() == scene_id)
                    .and_then(|row| take_off_zones.with_untracked(|zones| row.take_off(zones)))
            })
        });
        if switch.is_some() {
            run_switch(switch);
        }
    };

    let commit_create = move || {
        let name = draft.get_untracked().trim().to_owned();
        if name.is_empty() || busy.get_untracked() {
            return;
        }
        let Ok(zones) = zones_wanted.get_untracked() else {
            return;
        };
        let start = new_start.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let created = match start {
                NewSceneStart::Duplicate => {
                    api::snapshot_active_scene(&api::save_scene_request(&name, zones)).await
                }
                NewSceneStart::Blank => {
                    api::create_scene(&api::blank_scene_request(&name, zones)).await
                }
            };
            let summary = match created {
                Ok(summary) => summary,
                Err(error) => {
                    let _ = busy.try_set(false);
                    toasts::toast_error(&format!("Couldn't create the scene: {error}"));
                    return;
                }
            };
            if start == NewSceneStart::Duplicate
                && let Err(error) = api::unlock_scene(&summary.id).await
            {
                // The copy exists but refuses edits; show it in the list
                // rather than switching into a scene that cannot change.
                let _ = busy.try_set(false);
                scenes_ctx.refresh.run(());
                toasts::toast_error(&format!(
                    "Created \"{name}\", but it is still locked: {error}"
                ));
                return;
            }
            let _ = busy.try_set(false);
            toasts::toast_success("Scene created");
            let _ = panel_view.try_set(PanelView::List);
            scenes_ctx.put_on(Some(summary.id));
        });
    };

    let commit_rename = move || {
        let Some((scene_id, old_name)) = panel_view.with_untracked(|view| match view {
            PanelView::Edit { scene_id, name } => Some((scene_id.clone(), name.clone())),
            _ => None,
        }) else {
            return;
        };
        let name = draft.get_untracked().trim().to_owned();
        if busy.get_untracked() {
            return;
        }
        if name.is_empty() || name == old_name {
            back_to_list();
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let renamed = api::rename_scene(&scene_id, &name).await;
            let _ = busy.try_set(false);
            match renamed {
                Ok(()) => {
                    scenes_ctx.refresh.run(());
                    toasts::toast_success("Scene renamed");
                    let _ = set_open.try_set(false);
                }
                Err(error) => toasts::toast_error(&format!("Rename failed: {error}")),
            }
        });
    };

    let commit_delete = move || {
        let Some((scene_id, name)) = panel_view.with_untracked(|view| match view {
            PanelView::ConfirmDelete { scene_id, name } => Some((scene_id.clone(), name.clone())),
            _ => None,
        }) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let deleted = api::delete_scene(&scene_id).await;
            let _ = busy.try_set(false);
            match deleted {
                Ok(()) => {
                    scenes_ctx.refresh.run(());
                    toasts::toast_info(&format!("Deleted {name}"));
                    let _ = set_open.try_set(false);
                }
                Err(error) => toasts::toast_error(&format!("Delete failed: {error}")),
            }
        });
    };

    let on_trigger_keydown = move |ev: KeyboardEvent| {
        let key = ev.key();
        match key.as_str() {
            "Escape" if open.get_untracked() => {
                ev.prevent_default();
                set_open.set(false);
            }
            "ArrowDown" | "ArrowUp" | "Home" | "End" if !open.get_untracked() => {
                ev.prevent_default();
                set_open.set(true);
                highlighted.set(
                    top_item().or_else(|| items.with_untracked(|items| items.first().cloned())),
                );
            }
            _ => {}
        }
    };

    // Keys on the open list. Escape belongs to the panel, which closes
    // the list or backs out of a form.
    let on_menu_keydown = move |ev: KeyboardEvent| {
        let key = ev.key();
        match key.as_str() {
            "ArrowDown" | "ArrowUp" | "Home" | "End" => {
                ev.prevent_default();
                let next =
                    next_highlight(lit.get_untracked(), items.with_untracked(Vec::len), &key);
                highlighted.set(
                    next.and_then(|next| items.with_untracked(|items| items.get(next).cloned())),
                );
            }
            "Enter" | " " => {
                ev.prevent_default();
                let pressed = highlighted.with_untracked(|item| {
                    items.with_untracked(|items| press(item.as_ref(), items))
                });
                match pressed {
                    Press::Run(item) => choose_item(item),
                    Press::Moved(item) => highlighted.set(Some(item)),
                    Press::Nothing => close(),
                }
            }
            "Tab" => {
                ev.prevent_default();
                close();
            }
            _ => {}
        }
    };

    let on_panel_keydown = move |ev: KeyboardEvent| {
        if ev.key() != "Escape" {
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        if panel_view.with_untracked(|view| *view == PanelView::List) {
            close();
        } else {
            back_to_list();
        }
    };

    view! {
        <div class=move || format!("relative min-w-0 {}", marker.get_value())>
            <button
                type="button"
                node_ref=trigger_ref
                class="group flex min-w-0 max-w-full items-center gap-2 rounded-lg border \
                       border-edge-subtle bg-surface-sunken px-2.5 py-1.5 text-left \
                       transition-colors duration-150 hover:border-edge-strong btn-press \
                       max-md:min-h-[44px]"
                class=("border-accent-muted", move || open.get())
                aria-haspopup="menu"
                aria-expanded=move || open.get().to_string()
                aria-controls=move || {
                    (open.get() && panel_view.with(|view| *view == PanelView::List))
                        .then(|| menu_id.get_value())
                }
                title="Switch scene"
                on:click=move |_| {
                    set_open.update(|value| *value = !*value);
                    if open.get_untracked() && highlighted.with_untracked(Option::is_none) {
                        highlighted.set(top_item());
                    }
                }
                on:keydown=on_trigger_keydown
            >
                <span class="max-md:hidden shrink-0 text-caption font-semibold uppercase tracking-[0.14em] text-fg-tertiary">
                    "Scene"
                </span>
                {move || {
                    if zones_ctx.scene_resolved.get() {
                        view! {
                            <span class="min-w-0 max-w-[200px] max-md:max-w-[120px] truncate text-[13px] font-medium text-fg-primary">
                                {label.get()}
                            </span>
                        }
                            .into_any()
                    } else {
                        view! {
                            <span class="h-3 w-16 shrink-0 rounded bg-surface-hover" aria-hidden="true" />
                        }
                            .into_any()
                    }
                }}
                {move || locked.get().then(|| view! { <LockGlyph /> })}
                {move || switching.get().is_some().then(|| view! {
                    <span class="flex shrink-0 animate-spin text-fg-tertiary">
                        <Icon icon=LuLoader width="12px" height="12px" />
                        <span class="sr-only">"Switching scene"</span>
                    </span>
                })}
                <span
                    class="flex shrink-0 text-fg-tertiary transition-transform duration-200 group-hover:text-fg-secondary"
                    class=("rotate-180", move || open.get())
                >
                    <Icon icon=LuChevronDown width="12px" height="12px" />
                </span>
            </button>

            <Show when=move || open.get()>
                <ControlDropdownDismissHandlers
                    class_name=marker.get_value()
                    is_open=open
                    set_open=set_open
                />
                <Portal>
                    <div class=move || marker.get_value()>
                        <div
                            class="fixed z-[9999] flex flex-col overflow-hidden rounded-xl border \
                                   border-edge-subtle bg-surface-overlay/98 backdrop-blur-xl \
                                   dropdown-glow animate-enter-down"
                            style=move || {
                                let width = if zones_ctx.multi_zone.get() {
                                    ZONES_PANEL_WIDTH
                                } else {
                                    PANEL_WIDTH
                                };
                                panel_style(trigger_ref.get(), width)
                            }
                            on:pointerdown=|ev: leptos::ev::PointerEvent| ev.stop_propagation()
                            on:keydown=on_panel_keydown
                        >
                            {move || match panel_view.get() {
                                PanelView::List => view! {
                                    <SceneList
                                        rows=rows
                                        items=items
                                        lit=lit
                                        menu_id=menu_id.get_value()
                                        menu_ref=menu_ref
                                        on_keydown=Callback::new(on_menu_keydown)
                                        item_id=Callback::new(item_id)
                                        on_choose=Callback::new(choose_item)
                                    />
                                }
                                    .into_any(),
                                PanelView::Create => view! {
                                    <NameForm
                                        title="New scene"
                                        submit_label="Create scene"
                                        draft=draft
                                        busy=busy
                                        incomplete=Signal::derive(move || zones_wanted.with(Result::is_err))
                                        on_submit=Callback::new(move |()| commit_create())
                                        on_cancel=Callback::new(move |()| back_to_list())
                                    >
                                        <StartChoice
                                            start=new_start
                                            some=new_some
                                            ticked=new_ticked
                                            zones=new_zones
                                            gap=Signal::derive(move || zones_wanted.with(|zones| zones.as_ref().err().copied()))
                                            rig=rig
                                        />
                                    </NameForm>
                                }
                                    .into_any(),
                                PanelView::TakeOff { scene_id, name } => view! {
                                    <TakeOffForm
                                        scene=name
                                        zones=Signal::derive(move || {
                                            rows.with(|rows| {
                                                rows.iter()
                                                    .find(|row| row.token() == scene_id)
                                                    .map(|row| row.removable().to_vec())
                                                    .unwrap_or_default()
                                            })
                                        })
                                        ticked=take_off_zones
                                        busy=Signal::derive(move || switching.get().is_some())
                                        on_submit=Callback::new(move |()| commit_take_off())
                                        on_cancel=Callback::new(move |()| back_to_list())
                                    />
                                }
                                    .into_any(),
                                PanelView::Edit { scene_id, name } => view! {
                                    <NameForm
                                        title="Edit scene"
                                        submit_label="Save name"
                                        draft=draft
                                        busy=busy
                                        on_submit=Callback::new(move |()| commit_rename())
                                        on_cancel=Callback::new(move |()| back_to_list())
                                        on_delete=Callback::new(move |()| {
                                            panel_view.set(PanelView::ConfirmDelete {
                                                scene_id: scene_id.clone(),
                                                name: name.clone(),
                                            });
                                        })
                                    />
                                }
                                    .into_any(),
                                PanelView::ConfirmDelete { name, .. } => view! {
                                    <DeleteConfirm
                                        name=name
                                        busy=busy
                                        on_delete=Callback::new(move |()| commit_delete())
                                        on_keep=Callback::new(move |()| back_to_list())
                                    />
                                }
                                    .into_any(),
                            }}
                        </div>
                    </div>
                </Portal>
            </Show>
        </div>
    }
}

/// The scene rows for the live rig and the zone being edited.
pub(crate) fn use_scene_rows(
    scenes_ctx: ScenesContext,
    zones_ctx: ZonesContext,
) -> Memo<Vec<SceneRow>> {
    Memo::new(move |_| {
        let focused = zones_ctx.target_zone().map(|zone| zone.id);
        scenes_ctx.scenes.with(|scenes| {
            scenes_ctx.empty.with(|empty| {
                scenes_ctx
                    .active
                    .with(|active| scene_rows(scenes, empty, active.as_ref(), focused.as_deref()))
            })
        })
    })
}

/// One menu holding the scene rows and, after a divider, "New scene", each
/// group labelled. With one zone the scenes are radio items, one of them
/// checked; with more, several can be on, so they are checkbox items, and
/// a row's own offers follow it. The menu holds focus while open and names
/// the highlighted item through `aria-activedescendant`, so every item
/// carries an id.
#[component]
fn SceneList(
    rows: Memo<Vec<SceneRow>>,
    items: Memo<Vec<MenuItem>>,
    /// Where the highlight sits among `items`.
    lit: Memo<Option<usize>>,
    menu_id: String,
    menu_ref: NodeRef<leptos::html::Div>,
    on_keydown: Callback<KeyboardEvent>,
    item_id: Callback<usize, String>,
    on_choose: Callback<MenuItem>,
) -> impl IntoView {
    let multi_zone = expect_context::<ZonesContext>().multi_zone;
    // Where an item sits among the menu's stops.
    let props = move |item: &MenuItem| {
        let index = items.with_untracked(|items| items.iter().position(|other| other == item));
        let index = index.unwrap_or_default();
        MenuItemProps {
            id: item_id.run(index),
            highlighted: Signal::derive(move || lit.get() == Some(index)),
        }
    };

    view! {
        <div
            id=menu_id
            node_ref=menu_ref
            role="menu"
            aria-label="Scene picker"
            tabindex="-1"
            aria-activedescendant=move || lit.get().map(|index| item_id.run(index))
            class="flex min-h-0 flex-1 flex-col outline-none"
            on:keydown=move |ev| on_keydown.run(ev)
        >
        <div
            role="group"
            aria-label="Scenes"
            class="min-h-0 flex-1 overflow-y-auto py-1 scrollbar-dropdown"
        >
            {move || {
                let multi_zone = multi_zone.get();
                // The ids and the highlight go by each item's place.
                items.track();
                rows.get()
                    .into_iter()
                    .map(|row| view! {
                        <SceneListRow multi_zone=multi_zone props=Callback::new(move |item| props(&item)) row=row on_choose=on_choose />
                    })
                    .collect_view()
            }}
        </div>
        <div class="mx-2 h-px shrink-0 bg-edge-subtle/60" aria-hidden="true" />
        <div class="shrink-0 py-1" role="group" aria-label="Scene actions">
            {move || {
                items.track();
                let MenuItemProps { id, highlighted } = props(&MenuItem::New);
                view! {
                    <button
                        type="button"
                        id=id
                        role="menuitem"
                        tabindex="-1"
                        class="dropdown-option flex w-full items-center gap-2 px-3 py-[7px] text-left text-xs \
                               text-fg-secondary max-md:min-h-[44px]"
                        class=("dropdown-option-keyboard", highlighted)
                        on:click=move |_| on_choose.run(MenuItem::New)
                    >
                        <span class="flex h-3.5 w-3.5 shrink-0 items-center justify-center opacity-80">
                            <Icon icon=LuPlus width="12px" height="12px" />
                        </span>
                        <span class="min-w-0 flex-1 truncate">"New scene"</span>
                    </button>
                }
            }}
        </div>
        </div>
    }
}

/// One scene: the row that puts it on, then what it offers for zones, then
/// the way to rename or delete it.
#[component]
fn SceneListRow(
    row: SceneRow,
    multi_zone: bool,
    /// The id and the highlight of one of the row's items.
    props: Callback<MenuItem, MenuItemProps>,
    on_choose: Callback<MenuItem>,
) -> impl IntoView {
    let switching = expect_context::<ScenesContext>().switching;
    let waiting = Signal::derive(move || switching.get().is_some());
    // Putting Default on reports an empty token, as the Default row's is.
    let token = row.token().to_owned();
    let is_switching = move || switching.get().as_deref() == Some(token.as_str());
    let is_on = row.is_on();
    let unavailable = row.unavailable.is_some();
    let choose = MenuItem::Scene(row.token().to_owned());
    let item = props.run(choose.clone());
    let run = move |item: MenuItem| Callback::new(move |()| on_choose.run(item.clone()));

    view! {
        <div class="group/scene flex items-center gap-0.5" role="presentation">
            <button
                type="button"
                id=item.id
                role=if multi_zone { "menuitemcheckbox" } else { "menuitemradio" }
                aria-checked=row.checked()
                // Still a stop of the menu, so that its reason is heard.
                aria-disabled=unavailable.then_some("true")
                title=row.unavailable.clone()
                tabindex="-1"
                class="dropdown-option flex min-w-0 flex-1 items-center gap-2 px-3 py-[7px] max-md:min-h-[44px] \
                       text-left text-xs text-fg-secondary aria-disabled:cursor-not-allowed \
                       disabled:cursor-not-allowed disabled:opacity-50"
                class=("dropdown-option-active", row.top)
                class=("dropdown-option-keyboard", item.highlighted)
                disabled=waiting
                on:click=move |_| on_choose.run(choose.clone())
            >
                <span class="flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                    {move || {
                        if is_switching() {
                            Some(view! {
                                <span class="flex animate-spin text-fg-tertiary">
                                    <Icon icon=LuLoader width="12px" height="12px" />
                                    <span class="sr-only">"Switching"</span>
                                </span>
                            }.into_any())
                        } else if is_on {
                            Some(view! {
                                <span class="flex text-accent">
                                    <Icon icon=LuCheck width="12px" height="12px" />
                                </span>
                            }.into_any())
                        } else {
                            None
                        }
                    }}
                </span>
                <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span class="flex min-w-0 items-center gap-2" class:opacity-50=unavailable>
                        <span class="truncate" class:text-fg-primary=is_on>{row.label.clone()}</span>
                        <ZoneDots row=row.clone() />
                        {row.locked.then(|| view! { <LockGlyph /> })}
                    </span>
                    {row.note().map(|words| view! {
                        <span class="line-clamp-2 text-caption leading-tight text-fg-tertiary">{words.to_owned()}</span>
                    })}
                </span>
            </button>
            <span class="flex shrink-0 items-center pr-1.5 empty:hidden" role="presentation">
                {row.this_zone_item().map(|item| view! {
                    <ThisZoneButton
                        row=row.clone()
                        disabled=waiting
                        item=Some(props.run(item.clone()))
                        on_choose=run(item)
                    />
                })}
                {row.take_off_item().map(|item| view! {
                    <TakeOffButton
                        row=row.clone()
                        disabled=waiting
                        item=Some(props.run(item.clone()))
                        on_choose=run(item)
                    />
                })}
                {row.edit_item().map(|item| view! {
                    <EditButton row=row.clone() item=props.run(item.clone()) on_choose=run(item) />
                })}
            </span>
        </div>
    }
}

/// An inline name field with Cancel and a submit button, for a new scene
/// and for one that exists, which can be deleted from here as well. Enter
/// submits through the form; Escape is the panel's.
#[component]
fn NameForm(
    title: &'static str,
    submit_label: &'static str,
    draft: RwSignal<String>,
    busy: RwSignal<bool>,
    /// Whether the fields above the name still need a choice.
    #[prop(optional, into)]
    incomplete: Signal<bool>,
    on_submit: Callback<()>,
    on_cancel: Callback<()>,
    /// Asks to delete the scene being named, when there is one.
    #[prop(optional)]
    on_delete: Option<Callback<()>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let input_ref = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if let Some(input) = input_ref.get() {
            let _ = input.focus();
            input.select();
        }
    });
    let empty = move || draft.with(|value| value.trim().is_empty());

    view! {
        <form
            class="flex min-h-0 flex-col gap-2.5 p-3"
            on:submit=move |ev: leptos::ev::SubmitEvent| {
                ev.prevent_default();
                on_submit.run(());
            }
        >
            <div class=FORM_TITLE>{title}</div>
            // The choices scroll on a short screen; the name and the
            // buttons stay in view.
            {children.map(|children| view! {
                <div class="min-h-0 overflow-y-auto scrollbar-dropdown">{children()}</div>
            })}
            <input
                type="text"
                node_ref=input_ref
                aria-label="Scene name"
                placeholder="Scene name"
                class="w-full rounded-lg border border-edge-subtle bg-surface-sunken px-3 py-1.5 \
                       text-sm text-fg-primary placeholder-fg-tertiary transition-colors \
                       focus:border-accent-muted focus:outline-none glow-ring"
                prop:value=move || draft.get()
                on:input=move |ev| {
                    if let Some(value) = Input::from_event(ev).value_string() {
                        draft.set(value);
                    }
                }
            />
            <div class="flex items-center justify-end gap-2">
                {on_delete.map(|on_delete| view! {
                    <button
                        type="button"
                        class="mr-auto rounded-lg px-2.5 py-1.5 text-xs text-status-error/80 transition-colors \
                               hover:bg-status-error/10 hover:text-status-error btn-press max-md:min-h-11"
                        on:click=move |_| on_delete.run(())
                    >
                        "Delete\u{2026}"
                    </button>
                })}
                <button
                    type="button"
                    class=QUIET_BUTTON
                    on:click=move |_| on_cancel.run(())
                >
                    "Cancel"
                </button>
                <button
                    type="submit"
                    class=SUBMIT_BUTTON
                    disabled=move || busy.get() || empty() || incomplete.get()
                >
                    {submit_label}
                </button>
            </div>
        </form>
    }
}

/// What a new scene starts from and, once there is a choice of zones,
/// which it covers: the whole rig, or the ones ticked.
#[component]
fn StartChoice(
    start: RwSignal<NewSceneStart>,
    some: RwSignal<bool>,
    ticked: RwSignal<BTreeSet<String>>,
    /// `some` and `ticked` together.
    zones: Signal<SceneZones>,
    /// Why they can't be made a scene of yet, when they can't.
    gap: Signal<Option<ZonesGap>>,
    /// The rig's zones, once read.
    rig: Memo<Option<Vec<ZoneMark>>>,
) -> impl IntoView {
    let marks = Memo::new(move |_| rig.get().unwrap_or_default());
    // A choice already made stays in sight whatever happens to the rig.
    let multi_zone = Memo::new(move |_| marks.with(|marks| marks.len() > 1) || some.get());
    let forget_gone = move |_| {
        let held = marks
            .with_untracked(|marks| ticked.with_untracked(|ticked| ticked_zones(marks, ticked)));
        ticked.set(held.into_iter().collect());
    };
    view! {
        <div class="flex flex-col gap-2">
            <div class=CHOICE_GROUP role="group" aria-label="Start from">
                <ChoiceButton
                    text="Duplicate current"
                    chosen=Signal::derive(move || start.get() == NewSceneStart::Duplicate)
                    on_choose=Callback::new(move |()| start.set(NewSceneStart::Duplicate))
                />
                <ChoiceButton
                    text="Blank"
                    chosen=Signal::derive(move || start.get() == NewSceneStart::Blank)
                    on_choose=Callback::new(move |()| start.set(NewSceneStart::Blank))
                />
            </div>
            <Show when=move || multi_zone.get()>
                <div class=CHOICE_GROUP role="group" aria-label="Zones in the scene">
                    <ChoiceButton
                        text="Whole rig"
                        chosen=Signal::derive(move || !some.get())
                        on_choose=Callback::new(move |()| some.set(false))
                    />
                    <ChoiceButton
                        text="Some zones"
                        chosen=some
                        on_choose=Callback::new(move |()| some.set(true))
                    />
                </div>
                <Show when=move || some.get()>
                    <ZoneChecklist zones=marks ticked=ticked label="Zones in the scene" />
                </Show>
            </Show>
            {move || match gap.get().and_then(|gap| gap.words().map(|words| (gap, words))) {
                Some((gap, words)) => view! {
                    <p class="text-caption leading-snug text-status-warning max-md:text-xs" role="alert">
                        {words}
                        {(gap == ZonesGap::Gone).then(|| view! {
                            <button
                                type="button"
                                class="ml-1.5 underline underline-offset-2 hover:text-fg-primary max-md:min-h-11"
                                on:click=forget_gone
                            >
                                "Leave it out"
                            </button>
                        })}
                    </p>
                }
                    .into_any(),
                None => view! {
                    <p class=FORM_NOTE>
                        {zones.with(|zones| zones.describe(start.get(), multi_zone.get()))}
                    </p>
                }
                    .into_any(),
            }}
        </div>
    }
}

const CHOICE_GROUP: &str =
    "grid grid-cols-2 gap-0.5 rounded-lg border border-edge-subtle bg-surface-sunken p-0.5";

/// One side of a two-way choice.
#[component]
fn ChoiceButton(
    text: &'static str,
    #[prop(into)] chosen: Signal<bool>,
    on_choose: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            aria-pressed=move || chosen.get().to_string()
            class="rounded-md px-2 py-1 text-caption font-medium transition-colors max-md:min-h-10 max-md:text-xs"
            class=("bg-accent/15", move || chosen.get())
            class=("text-fg-primary", move || chosen.get())
            class=("text-fg-tertiary", move || !chosen.get())
            class=("hover:text-fg-secondary", move || !chosen.get())
            on:click=move |_| on_choose.run(())
        >
            {text}
        </button>
    }
}

/// The one confirmation a delete asks for, naming the scene, with
/// buttons labelled by outcome. Focus starts on the safe choice.
#[component]
fn DeleteConfirm(
    name: String,
    busy: RwSignal<bool>,
    on_delete: Callback<()>,
    on_keep: Callback<()>,
) -> impl IntoView {
    let keep_ref = NodeRef::<leptos::html::Button>::new();
    Effect::new(move |_| {
        if let Some(button) = keep_ref.get() {
            let _ = button.focus();
        }
    });

    view! {
        <div class="flex flex-col gap-3 p-3" role="group" aria-label="Delete scene">
            <div class="space-y-1">
                <p class="text-xs font-medium text-fg-primary break-words">
                    {format!("Delete \"{name}\"?")}
                </p>
                <p class="text-caption leading-snug text-fg-tertiary">
                    "Its layers go with it. This can't be undone."
                </p>
            </div>
            <div class="flex items-center justify-end gap-2">
                <button
                    type="button"
                    node_ref=keep_ref
                    class=QUIET_BUTTON
                    on:click=move |_| on_keep.run(())
                >
                    "Keep scene"
                </button>
                <button
                    type="button"
                    class="rounded-lg border border-status-error/35 bg-status-error/12 px-3 py-1.5 \
                           text-xs font-semibold text-status-error transition-colors \
                           hover:bg-status-error/20 btn-press disabled:cursor-not-allowed disabled:opacity-50"
                    disabled=move || busy.get()
                    on:click=move |_| on_delete.run(())
                >
                    "Delete scene"
                </button>
            </div>
        </div>
    }
}
