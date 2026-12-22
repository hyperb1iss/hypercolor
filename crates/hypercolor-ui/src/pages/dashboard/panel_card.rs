//! The surface every dashboard panel shares.

use leptos::prelude::*;

/// A panel: its title, an optional quiet note on the right, and its body.
/// The card is a size container, so a panel lays itself out for the width
/// it was given and not for the window. It fills its grid cell, so panels
/// that share a row end together.
#[component]
pub(super) fn PanelCard(
    title: &'static str,
    #[prop(optional, into)] note: Option<Signal<String>>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="@container h-full rounded-xl border border-edge-subtle bg-surface-overlay/40">
            <div class="flex items-baseline justify-between gap-3 px-4 pb-1 pt-3">
                <h2 class="shrink-0 text-[13px] font-medium text-fg-primary">{title}</h2>
                {note.map(|note| view! {
                    <span class="min-w-0 truncate text-caption tabular-nums text-fg-tertiary">
                        {move || note.get()}
                    </span>
                })}
            </div>
            <div class="px-4 pb-4 pt-2">{children()}</div>
        </div>
    }
}
