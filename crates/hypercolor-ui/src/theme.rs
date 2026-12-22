//! Light and dark appearance.
//!
//! The choice lives in this browser's `localStorage`. `index.html` applies
//! it before first paint; this module applies it again when the app mounts,
//! changes it when the user picks another, and follows the operating system
//! while the choice is to match it. Dark is the default for anyone who has
//! never chosen.

use leptos::prelude::*;

use crate::storage;

/// Where the choice is stored. `index.html` reads the same key.
pub const THEME_STORAGE_KEY: &str = "hc-theme";

/// The media query that says the operating system prefers light.
pub const LIGHT_MEDIA_QUERY: &str = "(prefers-color-scheme: light)";

/// What the user asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    /// Follow the operating system, live.
    System,
}

impl ThemeChoice {
    /// The stored choice. Nothing stored, or a value this build doesn't
    /// know, is dark.
    #[must_use]
    pub fn from_stored(stored: Option<&str>) -> Self {
        match stored {
            Some("light") => Self::Light,
            Some("system") => Self::System,
            _ => Self::Dark,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }

    /// The `data-theme` value to show, given what the operating system
    /// prefers.
    #[must_use]
    pub const fn resolve(self, system_is_light: bool) -> &'static str {
        match self {
            Self::Light => "light",
            Self::System if system_is_light => "light",
            Self::Dark | Self::System => "dark",
        }
    }
}

/// App-wide theme choice, provided once at the app root.
#[derive(Clone, Copy)]
pub struct ThemeContext {
    choice: RwSignal<ThemeChoice>,
}

impl ThemeContext {
    #[must_use]
    pub fn choice(self) -> Signal<ThemeChoice> {
        self.choice.into()
    }

    /// Show `choice` now and remember it in this browser.
    pub fn choose(self, choice: ThemeChoice) {
        storage::set(THEME_STORAGE_KEY, choice.as_str());
        self.choice.set(choice);
    }
}

/// Apply the stored theme and keep it applied. Call once, at the app root,
/// inside the reactive owner that outlives every page.
pub fn provide_theme() {
    let choice = RwSignal::new(ThemeChoice::from_stored(
        storage::get(THEME_STORAGE_KEY).as_deref(),
    ));
    let system_is_light = system_is_light_signal();
    let shown = Memo::new(move |_| choice.get().resolve(system_is_light.get()));
    // Before the first view mounts, so a page whose inline script predates
    // the system choice is corrected before the app draws anything.
    show(shown.get_untracked());
    Effect::new(move |_| show(shown.get()));
    provide_context(ThemeContext { choice });
}

fn show(theme: &str) {
    if let Some(root) =
        hypercolor_leptos_ext::events::document().and_then(|document| document.document_element())
    {
        let _ = root.set_attribute("data-theme", theme);
    }
}

#[cfg(target_arch = "wasm32")]
fn system_is_light_signal() -> Signal<bool> {
    use leptos_use_event_listener::{UseEventListenerOptions, use_event_listener_with_options};

    let Some(query) =
        web_sys::window().and_then(|window| window.match_media(LIGHT_MEDIA_QUERY).ok().flatten())
    else {
        return Signal::stored(false);
    };
    let (matches, set_matches) = signal(query.matches());
    let source = query.clone();
    let _ = use_event_listener_with_options(
        query,
        leptos::ev::change,
        move |_| set_matches.set(source.matches()),
        UseEventListenerOptions::default().passive(true),
    );
    matches.into()
}

#[cfg(not(target_arch = "wasm32"))]
fn system_is_light_signal() -> Signal<bool> {
    Signal::stored(false)
}
