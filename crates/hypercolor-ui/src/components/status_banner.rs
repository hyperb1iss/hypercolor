//! Shared status banner — the tokenized warning/error strip shown under a
//! page header (named-scene warnings, degraded-effect notices).
//!
//! Color rides the `--status-warning` / `--status-error` semantic tokens, so
//! both themes stay correct without raw triplets in component source.

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::icons::LuTriangleAlert;

/// Visual tone of a [`StatusBanner`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusBannerTone {
    /// Yellow — cautionary state the user may want to undo (named scene
    /// active, snapshot lock).
    Warning,
    /// Red — something already went wrong (degraded effect/face).
    Error,
}

impl StatusBannerTone {
    /// Container classes: tokenized border and background.
    #[must_use]
    pub fn container_class(self) -> &'static str {
        match self {
            Self::Warning => {
                "rounded-xl border border-status-warning/30 bg-status-warning/8 px-4 py-3"
            }
            Self::Error => "rounded-xl border border-status-error/30 bg-status-error/10 px-4 py-3",
        }
    }

    /// Leading icon color class.
    #[must_use]
    pub fn icon_class(self) -> &'static str {
        match self {
            Self::Warning => "mt-0.5 shrink-0 text-status-warning",
            Self::Error => "mt-0.5 shrink-0 text-status-error",
        }
    }

    /// Title color class.
    #[must_use]
    pub fn title_class(self) -> &'static str {
        match self {
            Self::Warning => "text-xs font-semibold text-status-warning",
            Self::Error => "text-xs font-semibold text-status-error",
        }
    }
}

/// Tokenized warning/error banner: icon, title, emphasized subject
/// + detail body, and an optional trailing action passed as children.
#[component]
pub fn StatusBanner(
    /// Visual tone (warning yellow / error red).
    tone: StatusBannerTone,
    /// Short title line, in sentence case.
    #[prop(into)]
    title: String,
    /// Emphasized subject opening the body line.
    #[prop(into)]
    subject: String,
    /// Body text rendered immediately after the subject (include any
    /// leading space/punctuation).
    #[prop(into)]
    detail: String,
    /// Optional trailing action (e.g. a "Return to Default" button).
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    view! {
        <div class=tone.container_class()>
            // A phone has no width for the action beside the words, so it
            // goes under them, in line with the text.
            <div class="flex items-start gap-3 max-md:flex-wrap">
                <div class=tone.icon_class()>
                    <Icon icon=LuTriangleAlert width="14px" height="14px" />
                </div>
                <div class="min-w-0 flex-1">
                    <div class=tone.title_class()>{title}</div>
                    <div class="mt-1 text-sm leading-5 text-fg-secondary">
                        <span class="text-fg-primary">{subject}</span>
                        {detail}
                    </div>
                </div>
                {children.map(|render| view! {
                    <div class="shrink-0 empty:hidden max-md:basis-full max-md:pl-[26px]">{render()}</div>
                })}
            </div>
        </div>
    }
}
