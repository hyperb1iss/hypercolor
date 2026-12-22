//! What can be done with a preset, and the inline forms that ask for the
//! rest.

use leptos::prelude::*;
use leptos_icons::Icon;

use hypercolor_leptos_ext::events::Input;

use crate::icons::*;

/// An icon button on the preset strip, which is dark in both themes.
const ICON_BUTTON: &str = "inline-flex size-7 shrink-0 items-center justify-center rounded-lg toolbar-action \
     text-[var(--text-secondary)] hover:bg-[var(--accent-subtle)] hover:text-[var(--text-primary)] \
     pointer-coarse:size-[44px]";

/// A button that carries words.
const TEXT_BUTTON: &str = "inline-flex h-7 shrink-0 items-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium \
     toolbar-action pointer-coarse:h-[44px]";

/// [`TEXT_BUTTON`] for the action the row is waiting for.
const PRIMARY: &str = "border-[var(--accent)] bg-[var(--accent-muted)] text-[var(--text-primary)]";

/// [`TEXT_BUTTON`] for everything else.
const QUIET: &str = "border-[var(--border-subtle)] text-[var(--text-secondary)] \
     hover:border-[var(--border-default)] hover:text-[var(--text-primary)]";

/// The buttons beside the preset list. A preset of the user's own can be
/// saved over, renamed, and deleted; anything can be saved as a new one.
#[component]
pub(super) fn PresetActionButtons(
    /// Whether the selected preset is the user's own.
    #[prop(into)]
    editable: Signal<bool>,
    /// Whether the live controls differ from the selected preset.
    #[prop(into)]
    modified: Signal<bool>,
    on_save: Callback<()>,
    on_new: Callback<()>,
    on_rename: Callback<()>,
    on_delete: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="ml-auto flex shrink-0 items-center gap-1">
            <Show when=move || editable.get()>
                <button
                    type="button"
                    class=move || format!("{TEXT_BUTTON} {}", if modified.get() { PRIMARY } else { QUIET })
                    title=move || if modified.get() {
                        "Save your changes to this preset"
                    } else {
                        "This preset is up to date"
                    }
                    disabled=move || !modified.get()
                    on:click=move |_| on_save.run(())
                >
                    "Save"
                </button>
            </Show>
            {move || if editable.get() {
                view! {
                    <button
                        type="button"
                        class=ICON_BUTTON
                        title="Save as a new preset"
                        aria-label="Save as a new preset"
                        on:click=move |_| on_new.run(())
                    >
                        <Icon icon=LuPlus width="15px" height="15px" />
                    </button>
                    <button
                        type="button"
                        class=ICON_BUTTON
                        title="Rename preset"
                        aria-label="Rename preset"
                        on:click=move |_| on_rename.run(())
                    >
                        <Icon icon=LuSquarePen width="14px" height="14px" />
                    </button>
                    <button
                        type="button"
                        class=ICON_BUTTON
                        title="Delete preset"
                        aria-label="Delete preset"
                        on:click=move |_| on_delete.run(())
                    >
                        <Icon icon=LuTrash2 width="14px" height="14px" />
                    </button>
                }
                    .into_any()
            } else {
                view! {
                    <button
                        type="button"
                        class=move || format!("{TEXT_BUTTON} {}", if modified.get() { PRIMARY } else { QUIET })
                        title="Save these controls as a new preset"
                        on:click=move |_| on_new.run(())
                    >
                        <Icon icon=LuPlus width="14px" height="14px" />
                        "Save as new"
                    </button>
                }
                    .into_any()
            }}
        </div>
    }
}

/// Asks before a preset goes away for good.
#[component]
pub(super) fn DeletePrompt(
    name: String,
    on_confirm: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let keep_ref = NodeRef::<leptos::html::Button>::new();
    Effect::new(move |_| {
        if let Some(keep) = keep_ref.get() {
            let _ = keep.focus();
        }
    });
    view! {
        <div
            class="flex items-center gap-2"
            role="group"
            aria-label="Delete preset"
            on:keydown=move |ev| {
                if ev.key() == "Escape" {
                    on_cancel.run(());
                }
            }
        >
            <span class="min-w-0 flex-1 truncate text-xs text-[var(--text-primary)]">
                {format!("Delete {name}?")}
            </span>
            <button
                type="button"
                class=format!("{TEXT_BUTTON} {QUIET}")
                node_ref=keep_ref
                on:click=move |_| on_cancel.run(())
            >
                "Keep"
            </button>
            <button
                type="button"
                class=format!(
                    "{TEXT_BUTTON} border-[var(--status-error)] text-[var(--status-error)] \
                     hover:bg-[var(--status-error)] hover:text-[var(--surface-sunken)]",
                )
                on:click=move |_| on_confirm.run(())
            >
                "Delete"
            </button>
        </div>
    }
}

/// Asks for a preset's name.
#[component]
pub(super) fn InlineNameInput(
    /// What the field is for, read out and shown while it is empty.
    prompt: &'static str,
    #[prop(into)] initial: String,
    on_submit: Callback<String>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let (value, set_value) = signal(initial);
    let input_ref = NodeRef::<leptos::html::Input>::new();
    let submit = move || {
        let name = value.with_untracked(|name| name.trim().to_owned());
        if !name.is_empty() {
            on_submit.run(name);
        }
    };
    Effect::new(move |_| {
        if let Some(input) = input_ref.get() {
            let _ = input.focus();
            input.select();
        }
    });

    view! {
        <div class="flex items-center gap-2">
            <input
                type="text"
                node_ref=input_ref
                placeholder=prompt
                aria-label=prompt
                class="min-w-0 flex-1 rounded-lg border border-[var(--border-default)] bg-[var(--surface-sunken)] \
                       px-2.5 py-[7px] text-xs text-[var(--text-primary)] placeholder-[var(--text-tertiary)] \
                       focus:border-[var(--accent)] focus:outline-none glow-ring transition-colors \
                       pointer-coarse:min-h-[44px]"
                prop:value=move || value.get()
                on:input=move |ev| {
                    if let Some(next) = Input::from_event(ev).value_string() {
                        set_value.set(next);
                    }
                }
                on:keydown=move |ev| match ev.key().as_str() {
                    "Enter" => submit(),
                    "Escape" => on_cancel.run(()),
                    _ => {}
                }
            />
            <button
                type="button"
                class=format!("{TEXT_BUTTON} {QUIET}")
                on:click=move |_| on_cancel.run(())
            >
                "Cancel"
            </button>
            <button
                type="button"
                class=format!("{TEXT_BUTTON} {PRIMARY}")
                disabled=move || value.with(|name| name.trim().is_empty())
                on:click=move |_| submit()
            >
                "Save"
            </button>
        </div>
    }
}
