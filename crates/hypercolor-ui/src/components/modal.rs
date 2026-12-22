//! Shared modal behavior wrapper.
//!
//! Owns the *behavior* of every modal surface — backdrop dismissal,
//! `role="dialog"` + `aria-modal` semantics, Escape-to-close, initial focus,
//! Tab focus trapping, and focus restoration on close — while leaving the
//! visuals entirely to the caller. Callers pass their existing container and
//! backdrop classes through untouched and render their panel as children, so
//! adopting the wrapper never changes how a modal looks.

use std::cell::{Cell, RefCell};

use hypercolor_leptos_ext::events::document as browser_document;
use leptos::ev;
use leptos::portal::Portal;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// Selector matching everything keyboard focus can land on inside a dialog.
const FOCUSABLE_SELECTOR: &str = "a[href], button:not([disabled]), input:not([disabled]), \
     select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])";

/// Whether an element the focusable selector matched is a stop in the Tab
/// sequence. A negative tabindex takes it out of the sequence (a roving
/// tabindex group parks every member but one there), and an element that
/// is inert or not rendered cannot take focus at all. Disabled controls
/// never reach this check; the selector already leaves them out.
#[must_use]
pub fn is_tab_stop(tab_index: i32, inert: bool, rendered: bool) -> bool {
    tab_index >= 0 && !inert && rendered
}

/// The dialog's Tab sequence, in document order.
fn focusable_elements(dialog: &web_sys::HtmlElement) -> Vec<web_sys::HtmlElement> {
    let Ok(list) = dialog.query_selector_all(FOCUSABLE_SELECTOR) else {
        return Vec::new();
    };
    (0..list.length())
        .filter_map(|index| list.get(index))
        .filter_map(|node| node.dyn_into::<web_sys::HtmlElement>().ok())
        .filter(|element| {
            let inert = element.closest("[inert]").ok().flatten().is_some();
            let rendered = element.get_client_rects().length() > 0;
            is_tab_stop(element.tab_index(), inert, rendered)
        })
        .collect()
}

thread_local! {
    /// The dialogs open now, in the order they opened.
    static OPEN: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// One open dialog's place in the pile. Every dialog hears every key on the
/// window, so each asks whether it is the one on top before it answers.
#[derive(Debug, Clone, Copy)]
pub struct ModalPlace(u64);

impl ModalPlace {
    /// Join the pile, on top.
    #[must_use]
    pub fn open() -> Self {
        let id = NEXT_ID.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        OPEN.with_borrow_mut(|open| open.push(id));
        Self(id)
    }

    /// Leave the pile, from wherever in it this dialog is.
    pub fn close(self) {
        OPEN.with_borrow_mut(|open| open.retain(|id| *id != self.0));
    }

    /// Whether no dialog opened after this one is still open.
    #[must_use]
    pub fn is_on_top(self) -> bool {
        OPEN.with_borrow(|open| open.last() == Some(&self.0))
    }
}

fn active_element() -> Option<web_sys::Element> {
    browser_document().and_then(|doc| doc.active_element())
}

fn contains_element(container: &web_sys::HtmlElement, element: &web_sys::Element) -> bool {
    let node: &web_sys::Node = element;
    container.contains(Some(node))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Before,
    After,
    Same,
}

/// Where `other` sits relative to `reference` in document order.
fn relative_order(reference: &web_sys::Element, other: &web_sys::HtmlElement) -> Order {
    let other: &web_sys::Node = other;
    let position = reference.compare_document_position(other);
    if position & web_sys::Node::DOCUMENT_POSITION_PRECEDING != 0 {
        Order::Before
    } else if position & web_sys::Node::DOCUMENT_POSITION_FOLLOWING != 0 {
        Order::After
    } else {
        Order::Same
    }
}

fn is_same_element(a: &web_sys::Element, b: &web_sys::HtmlElement) -> bool {
    let a_value: &wasm_bindgen::JsValue = a.as_ref();
    let b_value: &wasm_bindgen::JsValue = b.as_ref();
    a_value == b_value
}

/// Behavior-only modal wrapper: backdrop + dialog semantics + keyboard
/// handling. Children render the visual panel exactly as before adoption.
///
/// The dialog mounts through a portal at `document.body`, so an ancestor
/// stacking context (entrance animations, transforms, filters) can never
/// layer page chrome above an open modal.
#[component]
pub fn Modal(
    /// Fires when the user asks to dismiss (Escape or a backdrop click).
    #[prop(into)]
    on_close: Callback<()>,
    /// Classes for the outer fixed-position container (centering, z-index,
    /// entrance animation). Owned by the caller for visual parity.
    #[prop(into)]
    container_class: String,
    /// Classes for the backdrop layer (dim + blur), rendered behind children.
    #[prop(into)]
    backdrop_class: String,
    /// Accessible name announced for the dialog.
    #[prop(into, optional)]
    label: MaybeProp<String>,
    /// When false, Escape and backdrop clicks are ignored (busy overlays).
    #[prop(into, optional)]
    dismissible: MaybeProp<bool>,
    /// When false, clicking the backdrop does not dismiss (Escape still can).
    #[prop(default = true)]
    close_on_backdrop: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let dialog_ref = NodeRef::<leptos::html::Div>::new();
    let can_dismiss = move || dismissible.get_untracked().unwrap_or(true);

    // Remember what had focus before the modal opened and give it back on
    // close. `_local` because DOM handles are not `Send`.
    let previous_focus = StoredValue::new_local(
        active_element().and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok()),
    );
    on_cleanup(move || {
        if let Some(el) = previous_focus.get_value() {
            let _ = el.focus();
        }
    });

    // Initial focus: the container itself (tabindex=-1) unless a child —
    // e.g. an autofocused input — already claimed focus during mount.
    Effect::new(move |_| {
        let Some(container) = dialog_ref.get() else {
            return;
        };
        let inside = active_element().is_some_and(|el| contains_element(&container, &el));
        if !inside {
            let _ = container.focus();
        }
    });

    // Escape closes; Tab cycles within the dialog instead of escaping it.
    // `default_prevented` lets inner widgets (dropdowns) consume Escape for
    // themselves without also dismissing the modal. Leptos 0.8 never
    // removes a window listener on its own, so the handle is removed when
    // the modal unmounts; a leaked one would keep answering Escape and Tab
    // for a dialog that is gone.
    let place = ModalPlace::open();
    let keydown = window_event_listener(ev::keydown, move |event| match event.key().as_str() {
        _ if !place.is_on_top() => {}
        "Escape" if !event.default_prevented() && can_dismiss() => {
            event.prevent_default();
            on_close.run(());
        }
        "Tab" => {
            let Some(container) = dialog_ref.get_untracked() else {
                return;
            };
            let focusables = focusable_elements(&container);
            let Some((first, last)) = focusables.first().zip(focusables.last()) else {
                event.prevent_default();
                let _ = container.focus();
                return;
            };
            let active = active_element();
            let inside = active
                .as_ref()
                .is_some_and(|el| contains_element(&container, el));
            // Focus can sit on something outside the Tab sequence: the
            // dialog itself, or a roving group member parked at -1. The
            // browser's next stop from there can lie past the dialog, so
            // step from its place in document order instead.
            let off_sequence = active
                .as_ref()
                .filter(|el| inside && !focusables.iter().any(|stop| is_same_element(el, stop)));
            if !inside {
                event.prevent_default();
                let _ = first.focus();
            } else if let Some(active) = off_sequence {
                let target = if event.shift_key() {
                    focusables
                        .iter()
                        .rev()
                        .find(|stop| relative_order(active, stop) == Order::Before)
                        .unwrap_or(last)
                } else {
                    focusables
                        .iter()
                        .find(|stop| relative_order(active, stop) == Order::After)
                        .unwrap_or(first)
                };
                event.prevent_default();
                let _ = target.focus();
            } else if event.shift_key()
                && active.as_ref().is_some_and(|el| is_same_element(el, first))
            {
                event.prevent_default();
                let _ = last.focus();
            } else if !event.shift_key()
                && active.as_ref().is_some_and(|el| is_same_element(el, last))
            {
                event.prevent_default();
                let _ = first.focus();
            }
        }
        _ => {}
    });
    on_cleanup(move || {
        place.close();
        keydown.remove();
    });

    view! {
        <Portal>
            <div
                node_ref=dialog_ref
                class=container_class.clone()
                role="dialog"
                aria-modal="true"
                aria-label=move || label.get()
                tabindex="-1"
            >
                <div
                    class=backdrop_class.clone()
                    on:click=move |_| {
                        if close_on_backdrop && can_dismiss() {
                            on_close.run(());
                        }
                    }
                />
                {children()}
            </div>
        </Portal>
    }
}
