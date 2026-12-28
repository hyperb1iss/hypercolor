use leptos::prelude::*;

use hypercolor_types::config::HypercolorConfig;

use crate::components::settings_controls::*;
use crate::icons::*;
use crate::tauri_bridge;
use crate::toasts;

use super::{read_config, stored_options};

// ── Developer ──────────────────────────────────────────────────────────────

#[component]
pub fn DeveloperSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let log_level = Signal::derive(move || {
        read_config(config, |cfg| {
            format!("{:?}", cfg.daemon.log_level).to_lowercase()
        })
    });
    let extra_dirs = Signal::derive(move || {
        read_config(config, |cfg| {
            cfg.effect_engine
                .extra_effect_dirs
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
        })
    });

    let log_options = stored_options(&[
        ("error", "Errors only"),
        ("warn", "Errors and warnings"),
        ("info", "Normal"),
        ("debug", "Detailed"),
        ("trace", "Everything"),
    ]);

    view! {
        <SettingsSection
            id="developer"
            title="Developer"
            icon=LuCode
            note=installation_note("daemon")
        >
            <SettingDropdown
                label="Log detail"
                description="How much Hypercolor writes to its log. Turn it up before reporting a problem."
                key="daemon.log_level"
                value=log_level
                options=log_options
                on_change=on_change
            />
            <SettingPathList
                label="Extra effect folders"
                description="More places to look for effects you made or downloaded."
                key="effect_engine.extra_effect_dirs"
                paths=extra_dirs
                on_change=on_change
            />
            <ShowWelcomeAgainRow />
            <SectionReset section_label="Developer" policy_key="daemon.log_level" on_reset=Callback::new(move |()| {
                for key in &[
                    "daemon.log_level",
                    "effect_engine.extra_effect_dirs",
                ] {
                    on_reset.run(key.to_string());
                }
            }) />
        </SettingsSection>
    }
}

/// Shows the first-run welcome again on the next launch. Hidden in a plain
/// browser, which has no native bridge to clear the marker through.
#[component]
fn ShowWelcomeAgainRow() -> impl IntoView {
    let native_available = tauri_bridge::is_tauri_available();
    let (resetting, set_resetting) = signal(false);
    let (done, set_done) = signal(false);

    let trigger = move |_| {
        if resetting.get_untracked() {
            return;
        }
        set_resetting.set(true);
        leptos::task::spawn_local(async move {
            let result = tauri_bridge::reset_first_run().await;
            set_resetting.set(false);
            match result {
                Ok(()) => {
                    set_done.set(true);
                    toasts::toast_success("The welcome screen will show at the next launch");
                }
                Err(error) => {
                    toasts::toast_error(&format!(
                        "Couldn't bring the welcome screen back: {error}"
                    ));
                }
            }
        });
    };

    view! {
        <Show when=move || native_available>
            <SettingRow
                label="Welcome screen"
                description="See it again the next time you open the app."
                policy=RowPolicy::local()
            >
                <button
                    type="button"
                    class=SETTINGS_BUTTON
                    disabled=move || resetting.get() || done.get()
                    on:click=trigger
                >
                    {move || if done.get() { "Shows at next launch" } else { "Show again" }}
                </button>
            </SettingRow>
        </Show>
    }
}
