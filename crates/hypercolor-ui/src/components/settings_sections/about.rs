use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api;
use crate::components::settings_controls::*;
use crate::icons::*;
use crate::live_uptime::{format_uptime, use_live_uptime};

// ── About ──────────────────────────────────────────────────────────────────

#[component]
pub fn AboutSection() -> impl IntoView {
    let status = api::daemon_resource(api::fetch_status);

    view! {
        <SettingsSection id="about" title="About" icon=LuInfo>
            <SettingBlock keywords="version update release uptime devices effects settings file config github license">
            {move || {
                let stat = status.get().and_then(|r| r.ok());
                let live_uptime = stat.as_ref().map(|s| use_live_uptime(s.uptime_seconds));
                let uptime = Signal::derive(move || {
                    live_uptime.map_or_else(|| "\u{2013}".to_string(), |uptime| format_uptime(uptime.get()))
                });
                let fact = move |read: fn(&api::SystemStatus) -> String| {
                    stat.as_ref().map_or_else(|| "\u{2013}".to_owned(), read)
                };
                view! {
                    <dl>
                        <AboutRow label="Version" value=fact(|status| status.version.clone()) />
                        <AboutRow label="Running for" value=uptime />
                        <AboutRow label="Devices" value=fact(|status| status.device_count.to_string()) />
                        <AboutRow label="Effects" value=fact(|status| status.effect_count.to_string()) />
                        <AboutRow label="Settings file" value=fact(|status| status.config_path.clone()) />
                    </dl>
                }
            }}

            <crate::components::release_notifications::ReleaseSettings />

            <div class="flex items-center gap-4 border-t border-edge-subtle py-3 text-xs">
                <a
                    href="https://github.com/hyperb1iss/hypercolor"
                    target="_blank"
                    rel="noopener"
                    class="relative touch-hit-y flex min-h-6 items-center gap-1.5 text-fg-secondary transition-colors hover:text-accent"
                >
                    <Icon icon=LuExternalLink width="12px" height="12px" />
                    "Source code on GitHub"
                </a>
                <span class="text-fg-secondary">"Apache 2.0 license"</span>
            </div>
            </SettingBlock>
        </SettingsSection>
    }
}

#[component]
fn AboutRow(label: &'static str, #[prop(into)] value: Signal<String>) -> impl IntoView {
    view! {
        <div class="flex items-baseline justify-between gap-4 py-1.5">
            <dt class="shrink-0 text-sm text-fg-secondary">{label}</dt>
            // A long config path wraps rather than pushing the page wider
            // than a phone.
            <dd class="min-w-0 break-all text-right text-sm text-fg-primary">{value}</dd>
        </div>
    }
}
