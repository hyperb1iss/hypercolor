//! Reusable setting control components for the Settings page.
//!
//! Every row lays itself out from the width of its card, not the window:
//! the label and its control share a line when the card has room and stack
//! when it doesn't. Every row also answers the page's search on its own, so
//! a setting is findable wherever it sits, Advanced included.

use hypercolor_leptos_ext::events::{Change, Input};
use leptos::context::Provider;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::components::silk_select::SilkSelect;
use crate::config_state::{
    ConfigLock, ConfigSchemaContext, INSTALLATION_LOCK_NOTICE, config_write_lock,
};
use crate::icons::*;

/// A quiet action inside a settings card.
pub const SETTINGS_BUTTON: &str = "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-md border border-edge-default bg-surface-raised px-2.5 py-1.5 text-xs font-medium text-fg-primary transition-colors hover:bg-surface-hover glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]";

/// The action a card is asking for.
pub const SETTINGS_BUTTON_ACCENT: &str = "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-md border border-accent-muted bg-accent-subtle px-2.5 py-1.5 text-xs font-medium text-accent transition-colors hover:bg-accent-muted glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]";

const FIELD: &str = "rounded-lg border border-edge-default bg-surface-raised text-sm text-fg-primary placeholder-fg-tertiary focus:outline-none focus:border-accent disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]";

const ICON_BUTTON: &str = "flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg-primary glow-ring disabled:cursor-not-allowed disabled:opacity-40 pointer-coarse:h-11 pointer-coarse:w-11";

// ── Search ─────────────────────────────────────────────────────────────────

/// What the page's search box holds. Rows outside a page that provides it
/// always match.
#[derive(Clone, Copy)]
pub struct SettingsSearch(pub Signal<String>);

/// The title of the section a row sits in, so searching for a section finds
/// everything inside it.
#[derive(Clone, Copy)]
struct SectionTitle(&'static str);

/// Whether every word of `query` appears in `text`, ignoring case. The
/// dots and underscores of a config key count as spaces, so a setting is
/// still found by the technical name it has in the config file.
#[must_use]
pub fn setting_matches(query: &str, text: &str) -> bool {
    let words = |text: &str| text.to_lowercase().replace(['.', '_'], " ");
    let text = words(text);
    words(query)
        .split_whitespace()
        .all(|word| text.contains(word))
}

fn search_match(words: String) -> Signal<bool> {
    let Some(SettingsSearch(query)) = use_context::<SettingsSearch>() else {
        return Signal::stored(true);
    };
    let section = use_context::<SectionTitle>().map_or("", |title| title.0);
    let words = format!("{section} {words}");
    Memo::new(move |_| query.with(|query| setting_matches(query, &words))).into()
}

fn searching() -> Signal<bool> {
    use_context::<SettingsSearch>().map_or_else(
        || Signal::stored(false),
        |SettingsSearch(query)| {
            Memo::new(move |_| query.with(|query| !query.trim().is_empty())).into()
        },
    )
}

/// Content that isn't a row but should still be found by a search:
/// `keywords` are the words people would type to get to it.
#[component]
pub fn SettingBlock(
    #[prop(into)] keywords: String,
    #[prop(optional)] class: &'static str,
    children: Children,
) -> impl IntoView {
    let matched = search_match(keywords);
    view! {
        <div class=class data-match=move || matched.get().then_some("")>
            {children()}
        </div>
    }
}

// ── Section ────────────────────────────────────────────────────────────────

/// A section's title line.
#[component]
pub fn SectionHeader(title: &'static str, icon: icondata_core::Icon) -> impl IntoView {
    view! {
        <div class="setting-title mb-2 flex items-center gap-2.5">
            <span class="text-accent">
                <Icon icon=icon width="16px" height="16px" />
            </span>
            <h2 class="text-base font-semibold text-fg-primary">{title}</h2>
        </div>
    }
}

/// One settings card: the scroll and deep-link target `section-{id}`, its
/// title, and its rows.
#[component]
pub fn SettingsSection(
    id: &'static str,
    title: &'static str,
    icon: icondata_core::Icon,
    /// Why settings in this card can't be changed here, said once under its
    /// title. A card that writes config passes [`installation_note`].
    #[prop(into, default = Signal::stored(None))]
    note: Signal<Option<&'static str>>,
    children: Children,
) -> impl IntoView {
    view! {
        <section
            id=format!("section-{id}")
            class="settings-card @container pt-5 pb-3 focus:outline-none"
        >
            <SectionHeader title=title icon=icon />
            // Part of the title, so a search that keeps the card keeps this.
            {move || note.get().map(|note| view! {
                <p
                    class="setting-title mb-1 flex items-start gap-1.5 text-xs leading-relaxed text-fg-secondary"
                    role="note"
                >
                    <span class="mt-0.5 shrink-0 text-fg-tertiary">
                        <Icon icon=LuLock width="12px" height="12px" />
                    </span>
                    {note}
                </p>
            })}
            <Provider value=SectionTitle(title)>{children()}</Provider>
        </section>
    }
}

/// What a card of config settings says while only the installation can
/// change them.
#[must_use]
pub fn installation_note(key: &str) -> Signal<Option<&'static str>> {
    let lock = config_write_lock(key);
    Signal::derive(move || {
        (lock.get() == Some(ConfigLock::Installation)).then_some(INSTALLATION_LOCK_NOTICE)
    })
}

// ── Rows ───────────────────────────────────────────────────────────────────

/// What is known about writing a key: whether a change waits for a restart,
/// and whether this session may change it at all.
///
/// What the daemon decides stays open until the schema arrives, so a row
/// states what the daemon reports rather than what the UI guesses.
#[derive(Clone, Copy)]
pub struct RowPolicy {
    restart: Signal<bool>,
    lock: Signal<Option<ConfigLock>>,
    pub locked: Signal<bool>,
}

impl RowPolicy {
    #[must_use]
    pub fn for_key(key: &str) -> Self {
        let schema = use_context::<ConfigSchemaContext>();
        let lock = config_write_lock(key);
        let key = key.to_owned();
        Self {
            restart: Signal::derive(move || {
                schema.is_some_and(|schema| schema.requires_restart(&key))
            }),
            lock,
            locked: Signal::derive(move || lock.get().is_some()),
        }
    }

    /// A setting this browser or app owns, with no daemon key behind it.
    #[must_use]
    pub fn local() -> Self {
        Self {
            restart: Signal::stored(false),
            lock: Signal::stored(None),
            locked: Signal::stored(false),
        }
    }
}

/// A label, one line about it, and a control.
#[component]
pub fn SettingRow(
    #[prop(into)] label: String,
    #[prop(into)] description: String,
    policy: RowPolicy,
    /// Words a search finds this row by, beyond the ones it shows.
    #[prop(into, optional)]
    keywords: String,
    /// Keep a small control on the label's line at every width.
    #[prop(default = false)]
    beside: bool,
    children: Children,
) -> impl IntoView {
    let matched = search_match(format!("{label} {description} {keywords}"));
    let layout = if beside {
        "items-start justify-between"
    } else {
        "flex-col @md:flex-row @md:items-start @md:justify-between"
    };
    view! {
        <div
            class=format!("setting-row flex gap-x-6 gap-y-2.5 py-3 {layout}")
            data-match=move || matched.get().then_some("")
        >
            <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
                    <span class="text-sm font-medium text-fg-primary">{label}</span>
                    {move || policy.restart.get().then(restart_mark)}
                    {move || (policy.lock.get() == Some(ConfigLock::Credential)).then(lock_mark)}
                </div>
                <p class="mt-0.5 text-xs leading-relaxed text-fg-secondary">{description}</p>
            </div>
            {children()}
        </div>
    }
}

/// Tells a locked row from the open ones around it. A card only the
/// installation can change says so under its title instead.
fn lock_mark() -> impl IntoView {
    view! {
        <span
            class="inline-flex items-center text-fg-tertiary"
            title="Locked in this browser. Change it from the Hypercolor app."
        >
            <Icon icon=LuLock width="12px" height="12px" />
        </span>
    }
}

fn restart_mark() -> impl IntoView {
    view! {
        <span
            class="rounded bg-surface-hover px-1.5 py-0.5 text-micro text-fg-secondary"
            title="Takes effect the next time Hypercolor starts."
        >
            "needs restart"
        </span>
    }
}

/// Why some rows on the page carry a lock, said once. Renders only while
/// this session cannot write capture settings for want of a credential.
#[component]
pub fn CaptureLockNotice() -> impl IntoView {
    let lock = config_write_lock("capture.enabled");
    view! {
        <Show when=move || lock.get() == Some(ConfigLock::Credential)>
            <div
                class="flex items-start gap-2.5 rounded-lg border border-edge-subtle bg-surface-overlay px-4 py-3 text-xs leading-relaxed text-fg-secondary"
                role="note"
            >
                <span class="mt-0.5 shrink-0 text-fg-tertiary">
                    <Icon icon=LuLock width="13px" height="13px" />
                </span>
                <span>
                    {crate::config_state::capture_lock_notice(
                        "Audio, screen, and keyboard and mouse settings",
                        cfg!(debug_assertions),
                    )}
                </span>
            </div>
        </Show>
    }
}

// ── Switch ─────────────────────────────────────────────────────────────────

#[component]
pub fn Switch(
    /// The switch's accessible name.
    #[prop(into)]
    label: String,
    #[prop(into)] checked: Signal<bool>,
    #[prop(into, default = Signal::stored(false))] disabled: Signal<bool>,
    on_toggle: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            role="switch"
            aria-label=label
            aria-checked=move || checked.get().to_string()
            disabled=move || disabled.get()
            class="relative touch-hit-y mt-0.5 h-6 w-11 shrink-0 cursor-pointer rounded-full transition-colors duration-200 glow-ring disabled:cursor-not-allowed disabled:opacity-60"
            class=("bg-accent/50", move || checked.get())
            class=("bg-surface-active", move || !checked.get())
            on:click=move |_| on_toggle.run(())
        >
            <span
                class="absolute left-0.5 top-0.5 h-5 w-5 rounded-full transition-[translate,background-color] duration-200"
                class=("translate-x-5", move || checked.get())
                class=("bg-accent", move || checked.get())
                class=("bg-fg-tertiary", move || !checked.get())
            />
        </button>
    }
}

#[component]
pub fn SettingToggle(
    #[prop(into)] label: String,
    #[prop(into)] description: String,
    #[prop(into)] key: String,
    #[prop(into)] value: Signal<bool>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let policy = RowPolicy::for_key(&key);
    view! {
        <SettingRow
            label=label.clone()
            description=description
            policy=policy
            keywords=key.clone()
            beside=true
        >
            <Switch
                label=label
                checked=value
                disabled=policy.locked
                on_toggle=Callback::new(move |()| {
                    on_change.run((key.clone(), serde_json::json!(!value.get_untracked())));
                })
            />
        </SettingRow>
    }
}

// ── Slider ─────────────────────────────────────────────────────────────────

#[component]
pub fn SettingSlider(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<f64>,
    on_change: Callback<(String, serde_json::Value)>,
    min: f64,
    max: f64,
    step: f64,
    #[prop(default = 2)] decimals: usize,
    /// Read a fraction out as a percentage.
    #[prop(default = false)]
    percent: bool,
    #[prop(default = false)] integer: bool,
) -> impl IntoView {
    let policy = RowPolicy::for_key(key);
    // The readout follows the thumb; the write waits for the release.
    let dragging = RwSignal::new(None::<f64>);
    let shown = move || dragging.get().unwrap_or_else(|| value.get());
    let readout = move || {
        let value = shown();
        if percent {
            format!("{:.0}%", value * 100.0)
        } else {
            format!("{value:.decimals$}")
        }
    };
    view! {
        <SettingRow label=label description=description policy=policy keywords=key>
            <div class="flex w-full items-center gap-3 @md:mt-0.5 @md:w-52 @md:shrink-0">
                <input
                    type="range"
                    aria-label=label
                    aria-valuetext=readout
                    class="h-6 min-w-0 flex-1 cursor-pointer disabled:cursor-not-allowed disabled:opacity-60"
                    disabled=move || policy.locked.get()
                    prop:value=move || shown().to_string()
                    min=min.to_string()
                    max=max.to_string()
                    step=step.to_string()
                    on:input=move |ev| {
                        dragging.set(Input::from_event(ev).value::<f64>());
                    }
                    on:change=move |ev| {
                        if let Some(picked) = Change::from_event(ev).value::<f64>() {
                            let json = if integer {
                                serde_json::json!(picked as i64)
                            } else {
                                serde_json::json!(picked)
                            };
                            on_change.run((key.to_owned(), json));
                        }
                        dragging.set(None);
                    }
                />
                <span class="w-11 shrink-0 text-right font-mono text-xs tabular-nums text-fg-secondary">
                    {readout}
                </span>
            </div>
        </SettingRow>
    }
}

// ── Segmented ──────────────────────────────────────────────────────────────

/// A short list of choices, all visible at once.
#[component]
pub fn Segmented(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    options: Vec<(&'static str, &'static str)>,
    #[prop(into, default = Signal::stored(false))] disabled: Signal<bool>,
    on_pick: Callback<&'static str>,
) -> impl IntoView {
    view! {
        <div
            role="group"
            aria-label=label
            class="flex max-w-full shrink-0 flex-wrap gap-0.5 self-start rounded-lg border border-edge-subtle bg-surface-raised p-0.5"
        >
            {options
                .into_iter()
                .map(|(option, text)| {
                    let selected = Memo::new(move |_| value.with(|value| value == option));
                    view! {
                        <button
                            type="button"
                            aria-pressed=move || selected.get().to_string()
                            disabled=move || disabled.get()
                            class="cursor-pointer rounded-md px-2.5 py-1 text-xs font-medium tabular-nums transition-colors duration-150 glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px] pointer-coarse:min-w-[44px]"
                            class=("bg-accent-muted", selected)
                            class=("text-fg-primary", selected)
                            class=("text-fg-secondary", move || !selected.get())
                            class=("hover:text-fg-primary", move || !selected.get())
                            on:click=move |_| on_pick.run(option)
                        >
                            {text}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

// ── Dropdown ───────────────────────────────────────────────────────────────

#[component]
pub fn SettingDropdown(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(into, optional)] placeholder: MaybeProp<String>,
    #[prop(into, optional)] disabled: MaybeProp<bool>,
    /// The key to ask the daemon about when `key` is a stand-in this page
    /// fans out to several real ones.
    #[prop(optional)]
    policy_key: Option<&'static str>,
    #[prop(default = false)] numeric: bool,
) -> impl IntoView {
    let policy = RowPolicy::for_key(policy_key.unwrap_or(key));
    view! {
        <SettingRow label=label description=description policy=policy keywords=key>
            <div class="w-full @md:w-60 @md:shrink-0">
                <SilkSelect
                    value=value
                    options=options
                    aria_label=label
                    placeholder=placeholder
                    disabled=Signal::derive(move || {
                        policy.locked.get() || disabled.get().unwrap_or(false)
                    })
                    on_change=Callback::new(move |picked: String| {
                        let json = if numeric {
                            picked
                                .parse::<i64>()
                                .map(|number| serde_json::json!(number))
                                .unwrap_or_else(|_| serde_json::json!(picked))
                        } else {
                            serde_json::json!(picked)
                        };
                        on_change.run((key.to_owned(), json));
                    })
                    fit_options=true
                    class="bg-surface-raised border border-edge-default px-3 py-1.5 text-sm text-fg-primary"
                />
            </div>
        </SettingRow>
    }
}

// ── Text and numbers ───────────────────────────────────────────────────────

#[component]
pub fn SettingTextInput(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<String>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(default = "")] placeholder: &'static str,
) -> impl IntoView {
    let policy = RowPolicy::for_key(key);
    view! {
        <SettingRow label=label description=description policy=policy keywords=key>
            <input
                type="text"
                aria-label=label
                class=format!("{FIELD} w-full px-3 py-1.5 @md:w-60 @md:shrink-0")
                disabled=move || policy.locked.get()
                prop:value=move || value.get()
                placeholder=placeholder
                on:change=move |ev| {
                    if let Some(value) = Change::from_event(ev).value_string() {
                        on_change.run((key.to_owned(), serde_json::json!(value)));
                    }
                }
            />
        </SettingRow>
    }
}

#[component]
pub fn SettingNumberInput(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<f64>,
    on_change: Callback<(String, serde_json::Value)>,
    min: f64,
    max: f64,
    step: f64,
    /// What the number counts, shown after it.
    #[prop(default = "")]
    unit: &'static str,
    #[prop(default = true)] integer: bool,
) -> impl IntoView {
    let policy = RowPolicy::for_key(key);
    let commit = move |next: f64| {
        let next = next.clamp(min, max);
        let json = if integer {
            serde_json::json!(next as i64)
        } else {
            serde_json::json!(next)
        };
        on_change.run((key.to_owned(), json));
    };
    view! {
        <SettingRow label=label description=description policy=policy keywords=key>
            <div class="flex shrink-0 items-center gap-1">
                <button
                    type="button"
                    aria-label=format!("Decrease {label}")
                    class=ICON_BUTTON
                    disabled=move || { policy.locked.get() || value.get() <= min }
                    on:click=move |_| commit(value.get_untracked() - step)
                >
                    <Icon icon=LuMinus width="12px" height="12px" />
                </button>
                <input
                    type="number"
                    aria-label=label
                    class=format!(
                        "{FIELD} w-20 px-2 py-1 text-center font-mono tabular-nums [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
                    )
                    disabled=move || policy.locked.get()
                    prop:value=move || {
                        if integer {
                            format!("{:.0}", value.get())
                        } else {
                            value.get().to_string()
                        }
                    }
                    min=min.to_string()
                    max=max.to_string()
                    step=step.to_string()
                    on:change=move |ev| {
                        if let Some(typed) = Change::from_event(ev).value::<f64>() {
                            commit(typed);
                        }
                    }
                />
                <button
                    type="button"
                    aria-label=format!("Increase {label}")
                    class=ICON_BUTTON
                    disabled=move || { policy.locked.get() || value.get() >= max }
                    on:click=move |_| commit(value.get_untracked() + step)
                >
                    <Icon icon=LuPlus width="12px" height="12px" />
                </button>
                {(!unit.is_empty()).then(|| view! {
                    <span class="ml-1 text-xs text-fg-secondary">{unit}</span>
                })}
            </div>
        </SettingRow>
    }
}

// ── Folder list ────────────────────────────────────────────────────────────

#[component]
pub fn SettingPathList(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] paths: Signal<Vec<String>>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let policy = RowPolicy::for_key(key);
    let new_path = RwSignal::new(String::new());
    let add = move || {
        let path = new_path.with_untracked(|path| path.trim().to_owned());
        if path.is_empty() {
            return;
        }
        let mut updated = paths.get_untracked();
        updated.push(path);
        on_change.run((key.to_owned(), serde_json::json!(updated)));
        new_path.set(String::new());
    };

    view! {
        <SettingRow label=label description=description policy=policy keywords=key>
            <div class="w-full space-y-1.5 @md:w-72 @md:shrink-0">
                {move || {
                    paths
                        .get()
                        .into_iter()
                        .enumerate()
                        .map(|(index, path)| view! {
                            <div class="flex items-center gap-2 rounded-lg bg-surface-raised py-1 pl-3 pr-1">
                                <span class="shrink-0 text-fg-tertiary">
                                    <Icon icon=LuFolder width="13px" height="13px" />
                                </span>
                                <span
                                    class="min-w-0 flex-1 truncate font-mono text-xs text-fg-secondary"
                                    title=path.clone()
                                >
                                    {path.clone()}
                                </span>
                                <button
                                    type="button"
                                    aria-label=format!("Remove {path}")
                                    class=ICON_BUTTON
                                    disabled=move || policy.locked.get()
                                    on:click=move |_| {
                                        let mut updated = paths.get_untracked();
                                        if index < updated.len() {
                                            updated.remove(index);
                                            on_change.run((key.to_owned(), serde_json::json!(updated)));
                                        }
                                    }
                                >
                                    <Icon icon=LuX width="12px" height="12px" />
                                </button>
                            </div>
                        })
                        .collect_view()
                }}
                <div class="flex items-center gap-2">
                    <input
                        type="text"
                        aria-label=label
                        class=format!("{FIELD} min-w-0 flex-1 px-3 py-1.5 font-mono text-xs")
                        placeholder="Folder path"
                        disabled=move || policy.locked.get()
                        prop:value=move || new_path.get()
                        on:input=move |ev| {
                            if let Some(value) = Input::from_event(ev).value_string() {
                                new_path.set(value);
                            }
                        }
                        on:keydown=move |ev| {
                            if ev.key() == "Enter" {
                                add();
                            }
                        }
                    />
                    <button
                        type="button"
                        class=SETTINGS_BUTTON
                        disabled=move || {
                            policy.locked.get() || new_path.with(|path| path.trim().is_empty())
                        }
                        on:click=move |_| add()
                    >
                        "Add"
                    </button>
                </div>
            </div>
        </SettingRow>
    }
}

// ── Section Reset ──────────────────────────────────────────────────────────

/// Put a section back to its defaults, after a second press.
#[component]
pub fn SectionReset(
    section_label: &'static str,
    /// The key the reset writes, or one of them when it writes several.
    /// Nothing is offered while this session can't write it.
    policy_key: &'static str,
    on_reset: Callback<()>,
) -> impl IntoView {
    let (confirming, set_confirming) = signal(false);
    let locked = RowPolicy::for_key(policy_key).locked;
    view! {
        <Show when=move || !locked.get()>
            <div class="flex min-h-9 flex-wrap items-center gap-x-3 gap-y-2 pt-3">
                <Show
                    when=move || confirming.get()
                    fallback=move || view! {
                        <button
                            type="button"
                            class="relative touch-hit-y flex min-h-6 items-center gap-1.5 text-xs text-fg-secondary transition-colors hover:text-fg-primary glow-ring rounded-md"
                            on:click=move |_| set_confirming.set(true)
                        >
                            <Icon icon=LuUndo2 width="12px" height="12px" />
                            {format!("Reset {section_label} to defaults")}
                        </button>
                    }
                >
                    <span class="text-xs text-fg-primary">
                        {format!("Reset everything under {section_label}?")}
                    </span>
                    <button
                        type="button"
                        class="inline-flex items-center rounded-md border border-status-error/40 px-2.5 py-1 text-xs font-medium text-status-error transition-colors hover:bg-status-error/10 glow-ring pointer-coarse:min-h-[44px]"
                        on:click=move |_| {
                            on_reset.run(());
                            set_confirming.set(false);
                        }
                    >
                        "Reset"
                    </button>
                    <button
                        type="button"
                        class="rounded-md px-2.5 py-1 text-xs text-fg-secondary transition-colors hover:text-fg-primary glow-ring pointer-coarse:min-h-[44px]"
                        on:click=move |_| set_confirming.set(false)
                    >
                        "Cancel"
                    </button>
                </Show>
            </div>
        </Show>
    }
}

// ── Disclosures ────────────────────────────────────────────────────────────

/// Collapsed container for what most people never need: a section's tuning,
/// or the technical details behind a plain sentence.
///
/// It starts closed every visit, and a search opens it, so a match inside
/// is never hidden behind it.
#[component]
pub fn AdvancedDisclosure(
    #[prop(default = "Advanced")] label: &'static str,
    children: Children,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let searching = searching();

    view! {
        <div class="setting-row">
            <button
                type="button"
                class="flex min-h-9 w-full items-center gap-1.5 rounded-md text-xs font-medium text-fg-secondary transition-colors hover:text-fg-primary glow-ring pointer-coarse:min-h-[44px]"
                aria-expanded=move || open.get().to_string()
                class:hidden=move || searching.get()
                on:click=move |_| open.update(|open| *open = !*open)
            >
                <span
                    class="flex h-4 w-4 items-center justify-center transition-[rotate] duration-200"
                    class:rotate-90=move || open.get()
                >
                    <Icon icon=LuChevronRight width="13px" height="13px" />
                </span>
                {label}
            </button>
            <div class="setting-group" class:hidden=move || !open.get() && !searching.get()>
                {children()}
            </div>
        </div>
    }
}
