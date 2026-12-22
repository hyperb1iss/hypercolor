use leptos::prelude::*;

use crate::components::settings_controls::*;
use crate::icons::*;
use crate::theme::{ThemeChoice, ThemeContext};

// ── Appearance ─────────────────────────────────────────────────────────────

#[component]
pub fn AppearanceSection() -> impl IntoView {
    let theme = expect_context::<ThemeContext>();
    let choice = theme.choice();
    view! {
        <SettingsSection id="appearance" title="Appearance" icon=LuPalette>
            <SettingRow
                label="Theme"
                description="Match system follows this device when it switches between light and dark. Each device keeps its own choice."
                policy=RowPolicy::local()
                keywords="dark light mode color"
            >
                <Segmented
                    label="Theme"
                    value=Signal::derive(move || choice.get().as_str().to_owned())
                    options=[ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System]
                        .map(|choice| (choice.as_str(), theme_label(choice)))
                        .to_vec()
                    on_pick=Callback::new(move |picked: &'static str| {
                        theme.choose(ThemeChoice::from_stored(Some(picked)));
                    })
                />
            </SettingRow>
        </SettingsSection>
    }
}

const fn theme_label(choice: ThemeChoice) -> &'static str {
    match choice {
        ThemeChoice::Dark => "Dark",
        ThemeChoice::Light => "Light",
        ThemeChoice::System => "Match system",
    }
}
