use leptos::prelude::*;
use leptos_icons::Icon;

use hypercolor_types::config::HypercolorConfig;

use crate::api::{
    self, DaemonRunMode, ServiceIdentity, ServiceManager, ServiceStatus, SystemStatusServiceExt,
};
use crate::app::WsContext;
use crate::components::settings_controls::*;
use crate::icons::*;
use crate::tauri_bridge::{
    self, DaemonLauncherStatus, MacosDaemonOwnerChoice, MacosOwnerCoordinatorOutcome,
    MacosOwnerRemedy, managed_daemon_launcher_active,
};
use crate::toasts;

use super::{off_output_behavior_value, read_config, sleep_behavior_value, stored_options};

// ── Session & Power ────────────────────────────────────────────────────────

#[component]
pub fn SessionSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let enabled = Signal::derive(move || read_config(config, |cfg| cfg.session.enabled));
    let screen_lock_behavior = Signal::derive(move || {
        read_config(config, |cfg| {
            sleep_behavior_value(cfg.session.on_screen_lock)
        })
    });
    let screen_lock_brightness = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.session.screen_lock_brightness))
    });
    let suspend_behavior = Signal::derive(move || {
        read_config(config, |cfg| sleep_behavior_value(cfg.session.on_suspend))
    });
    let off_output_behavior = Signal::derive(move || {
        read_config(config, |cfg| {
            off_output_behavior_value(cfg.session.off_output_behavior)
        })
    });
    let off_output_color =
        Signal::derive(move || read_config(config, |cfg| cfg.session.off_output_color.clone()));

    let screen_behavior_options = stored_options(&[
        ("ignore", "Keep the lights on"),
        ("dim", "Dim the lights"),
        ("off", "Turn the lights off"),
    ]);
    let suspend_behavior_options = stored_options(&[
        ("ignore", "Keep the lights on"),
        ("dim", "Fade to black"),
        ("off", "Turn the lights off"),
    ]);
    let off_output_behavior_options = stored_options(&[
        ("static", "Hold one color"),
        ("release", "Use the device's own lighting"),
    ]);

    view! {
        <SettingsSection
            id="session"
            title="Startup, sleep, and lock"
            icon=LuPower
            note=installation_note("session")
        >
            <NativeStartupPanel />
            <MacosDaemonOwnershipPanel />
            <WindowsDaemonServicePanel />
            <SettingToggle
                label="React to sleep and lock"
                description="Lets your lights follow along when the computer sleeps or its screen locks."
                key="session.enabled"
                value=enabled
                on_change=on_change
            />
            <Show when=move || enabled.get()>
                <SettingDropdown
                    label="When the screen locks"
                    description="Also applies when the screen turns itself off."
                    key="session.on_screen_lock"
                    value=screen_lock_behavior
                    options=screen_behavior_options
                    on_change=on_change
                />
                <Show when=move || screen_lock_behavior.get() == "dim">
                    <SettingSlider
                        label="Brightness while locked"
                        description="Compared with your normal brightness."
                        key="session.screen_lock_brightness"
                        value=screen_lock_brightness
                        on_change=on_change
                        min=0.0 max=1.0 step=0.05
                        percent=true
                    />
                </Show>
                <SettingDropdown
                    label="When the computer sleeps"
                    description="Your lights come back when it wakes."
                    key="session.on_suspend"
                    value=suspend_behavior
                    options=suspend_behavior_options
                    on_change=on_change
                />
            </Show>
            <AdvancedDisclosure>
                <SettingDropdown
                    label="Lights that are off"
                    description="Hold one color, or hand each device back to the lighting built into it."
                    key="session.off_output_behavior"
                    value=off_output_behavior
                    options=off_output_behavior_options
                    on_change=on_change
                />
                <Show when=move || off_output_behavior.get() == "static">
                    <SettingTextInput
                        label="Color to hold"
                        description="A six digit color code. #000000 is fully dark. Device screens show it too."
                        key="session.off_output_color"
                        value=off_output_color
                        on_change=on_change
                        placeholder="#000000"
                    />
                </Show>
            </AdvancedDisclosure>
            <SectionReset
                section_label="Startup, sleep, and lock"
                policy_key="session"
                on_reset=Callback::new(move |()| on_reset.run("session".to_string()))
            />
        </SettingsSection>
    }
}

#[component]
fn MacosDaemonOwnershipPanel() -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let native_available = tauri_bridge::is_tauri_available();
    let ownership = LocalResource::new(move || {
        let generation = ws.connection_generation.get();
        let event = ws.last_service_identity_event.get();
        async move {
            let _ = (generation, event);
            api::fetch_status()
                .await
                .map(|status| status.service_status())
        }
    });
    let offline = LocalResource::new(tauri_bridge::macos_daemon_owner_offline_status);
    let (switching, set_switching) = signal(None::<MacosDaemonOwnerChoice>);
    let (result_message, set_result_message) = signal(None::<String>);
    let (starting_offline, set_starting_offline) = signal(false);
    let (offline_message, set_offline_message) = signal(None::<String>);
    let choose_owner = Callback::new(move |owner: MacosDaemonOwnerChoice| {
        if switching.get_untracked().is_some() {
            return;
        }
        set_switching.set(Some(owner));
        set_result_message.set(None);
        leptos::task::spawn_local(async move {
            let result = tauri_bridge::choose_macos_daemon_owner(owner).await;
            match result {
                Ok(Some(outcome)) => {
                    let message = macos_owner_outcome_message(&outcome);
                    if matches!(outcome, MacosOwnerCoordinatorOutcome::Active { .. }) {
                        toasts::toast_success(&message);
                    }
                    set_result_message.set(Some(message));
                }
                Ok(None) => set_result_message.set(Some(
                    "Open this page in the Hypercolor app to make this change.".to_owned(),
                )),
                Err(error) => set_result_message.set(Some(format!("The switch failed: {error}"))),
            }
            set_switching.set(None);
            ownership.refetch();
            offline.refetch();
        });
    });
    let start_offline_owner = Callback::new(move |remedy: MacosOwnerRemedy| {
        if starting_offline.get_untracked() {
            return;
        }
        set_starting_offline.set(true);
        set_offline_message.set(None);
        leptos::task::spawn_local(async move {
            match tauri_bridge::execute_macos_daemon_owner_offline_remedy(&remedy).await {
                Ok(Some(outcome)) => {
                    let message =
                        format!("{} started successfully.", humanize_owner(&outcome.owner),);
                    toasts::toast_success(&message);
                    set_offline_message.set(Some(message));
                }
                Ok(None) => set_offline_message.set(Some(
                    "Open this page in the Hypercolor app to start it.".to_owned(),
                )),
                Err(error) => set_offline_message.set(Some(format!("It couldn't start: {error}"))),
            }
            set_starting_offline.set(false);
            ownership.refetch();
            offline.refetch();
        });
    });

    view! {
        {move || match ownership.get() {
            Some(Ok(Some(status)))
                if status.conflict.is_some() || status.recovery_required.is_some() =>
            {
                view! {
                    <MacosDaemonOwnershipStatusPanel
                        status=status
                        native_available=native_available
                        switching=switching
                        result_message=result_message
                        on_choose=choose_owner
                    />
                }
                .into_any()
            }
            _ => ().into_any(),
        }}
        {move || match offline.get() {
            Some(Ok(Some(status))) => view! {
                <MacosDaemonOwnerOfflinePanel
                    status=status
                    native_available=native_available
                    starting=starting_offline
                    result_message=offline_message
                    on_start=start_offline_owner
                />
            }.into_any(),
            Some(Err(error)) if native_available => view! {
                <NativeStartupFrame>
                    <div class="text-xs text-status-error">
                        {format!("Couldn't check whether Hypercolor is running: {error}")}
                    </div>
                </NativeStartupFrame>
            }.into_any(),
            _ => ().into_any(),
        }}
    }
}

#[component]
fn MacosDaemonOwnerOfflinePanel(
    status: tauri_bridge::MacosDaemonOwnerOfflineStatus,
    native_available: bool,
    #[prop(into)] starting: Signal<bool>,
    #[prop(into)] result_message: Signal<Option<String>>,
    on_start: Callback<MacosOwnerRemedy>,
) -> impl IntoView {
    let remedy = status.remedy.clone();
    let actionable = matches!(
        remedy,
        MacosOwnerRemedy::StartLaunchdService | MacosOwnerRemedy::StartHomebrewService
    );
    let button_label = owner_remedy_button_label(&remedy);
    let remedy_for_action = StoredValue::new(remedy.clone());

    view! {
        <NativeStartupFrame>
            <div class="flex items-start justify-between gap-3 text-xs">
                <div class="flex items-start gap-2 text-status-warning">
                    <Icon icon=LuTriangleAlert width="14px" height="14px" />
                    <div>
                        <div class="font-medium">"Hypercolor isn't running your lights"</div>
                        <div class="mt-0.5 text-fg-secondary">
                            {format!(
                                "{} is meant to run them. {}",
                                humanize_owner(&status.selected_owner),
                                owner_remedy_label(&remedy),
                            )}
                        </div>
                    </div>
                </div>
                <Show when=move || actionable>
                    <button
                        type="button"
                        class=SETTINGS_BUTTON_ACCENT
                        disabled=move || !native_available || starting.get()
                        on:click=move |_| on_start.run(remedy_for_action.get_value())
                    >
                        {move || if starting.get() { "Starting…" } else { button_label }}
                    </button>
                </Show>
            </div>
            {move || result_message.get().map(|message| view! {
                <div class="mt-2 text-xs text-fg-secondary">{message}</div>
            })}
        </NativeStartupFrame>
    }
}

#[component]
fn MacosDaemonOwnershipStatusPanel(
    status: ServiceStatus,
    native_available: bool,
    #[prop(into)] switching: Signal<Option<MacosDaemonOwnerChoice>>,
    #[prop(into)] result_message: Signal<Option<String>>,
    on_choose: Callback<MacosDaemonOwnerChoice>,
) -> impl IntoView {
    let conflict = status.conflict.clone();
    let choices = macos_owner_choices(&status);
    let has_choices = !choices.is_empty();
    let recovery_pending = status.recovery_required.is_some();

    view! {
        <NativeStartupFrame>
            <div class="space-y-2.5">
                {conflict.map(|conflict| view! {
                    <div class="rounded-md border border-status-warning/30 bg-status-warning/8 px-3 py-2 text-xs text-status-warning">
                        <div class="font-medium">"Two copies of Hypercolor are trying to run your lights."</div>
                        <div class="mt-0.5 text-fg-secondary">
                            {format!(
                                "{} is running now; {} also tried to start. Pick the one you want to keep.",
                                humanize_identity(&conflict.active),
                                humanize_identity(&conflict.contender),
                            )}
                        </div>
                    </div>
                })}
                <Show when=move || recovery_pending>
                    <div class="rounded-md border border-status-warning/30 bg-status-warning/8 px-3 py-2 text-xs text-status-warning">
                        "A switch between Hypercolor installs was interrupted. Hypercolor is recovering; check back in a moment."
                    </div>
                </Show>
                <Show when=move || has_choices>
                    <div class="flex flex-wrap gap-2">
                        {choices.clone().into_iter().map(|choice| {
                            let label = owner_choice_label(choice);
                            view! {
                                <button
                                    type="button"
                                    class=SETTINGS_BUTTON_ACCENT
                                    disabled=move || !native_available || switching.get().is_some()
                                    on:click=move |_| on_choose.run(choice)
                                >
                                    {move || if switching.get() == Some(choice) {
                                        "Switching…"
                                    } else {
                                        label
                                    }}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    <Show when=move || !native_available>
                        <div class="text-xs text-fg-secondary">
                            "Open the Hypercolor app to make this choice."
                        </div>
                    </Show>
                </Show>
                {move || result_message.get().map(|message| view! {
                    <div class="text-xs text-fg-secondary">{message}</div>
                })}
            </div>
        </NativeStartupFrame>
    }
}

fn macos_owner_choices(status: &ServiceStatus) -> Vec<MacosDaemonOwnerChoice> {
    let mut choices = Vec::new();
    for identity in [
        Some(&status.identity),
        status.conflict.as_ref().map(|conflict| &conflict.contender),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(choice) = macos_owner_choice(identity)
            && !choices.contains(&choice)
        {
            choices.push(choice);
        }
    }
    choices
}

/// The managed owner a neutral identity can be switched to; standalone and
/// non-macOS launchers are never offered.
fn macos_owner_choice(identity: &ServiceIdentity) -> Option<MacosDaemonOwnerChoice> {
    match (identity.run_mode, identity.manager) {
        (DaemonRunMode::SupervisedChild, None) => Some(MacosDaemonOwnerChoice::AppSidecar),
        (DaemonRunMode::UserService, Some(ServiceManager::Launchd)) => {
            Some(MacosDaemonOwnerChoice::DirectLaunchd)
        }
        (DaemonRunMode::UserService, Some(ServiceManager::Homebrew)) => {
            Some(MacosDaemonOwnerChoice::Homebrew)
        }
        _ => None,
    }
}

/// Human name for a neutral launcher identity.
fn humanize_identity(identity: &ServiceIdentity) -> String {
    match (identity.run_mode, identity.manager) {
        (DaemonRunMode::SupervisedChild, _) => "The Hypercolor app".to_owned(),
        (DaemonRunMode::Standalone, _) => "Hypercolor running from a terminal".to_owned(),
        (_, Some(ServiceManager::Launchd)) => "launchd service".to_owned(),
        (_, Some(ServiceManager::Homebrew)) => "Homebrew service".to_owned(),
        (_, Some(ServiceManager::Systemd)) => "systemd service".to_owned(),
        (_, Some(ServiceManager::WindowsScm)) => "Windows service".to_owned(),
        (DaemonRunMode::UserService, None) => "a user service".to_owned(),
        (DaemonRunMode::SystemService, None) => "a system service".to_owned(),
    }
}

const fn owner_choice_label(owner: MacosDaemonOwnerChoice) -> &'static str {
    match owner {
        MacosDaemonOwnerChoice::AppSidecar => "Use the Hypercolor app",
        MacosDaemonOwnerChoice::DirectLaunchd => "Use launchd service",
        MacosDaemonOwnerChoice::Homebrew => "Use Homebrew service",
        MacosDaemonOwnerChoice::Standalone => "Use Hypercolor from the terminal",
    }
}

fn macos_owner_outcome_message(outcome: &MacosOwnerCoordinatorOutcome) -> String {
    match outcome {
        MacosOwnerCoordinatorOutcome::Active { owner, .. } => {
            format!("{} now runs your lighting.", humanize_owner(owner))
        }
        MacosOwnerCoordinatorOutcome::PendingStandalone { remedy, .. } => {
            format!("Almost there. {}", owner_remedy_label(remedy))
        }
        MacosOwnerCoordinatorOutcome::RolledBack { prior_owner, .. } => format!(
            "The switch didn't finish, so {} kept running your lighting.",
            humanize_owner(prior_owner),
        ),
        MacosOwnerCoordinatorOutcome::RecoveryRequired { .. } => {
            "The switch was interrupted. Hypercolor is recovering; check back in a moment."
                .to_owned()
        }
        MacosOwnerCoordinatorOutcome::Unknown => {
            "This version of the Hypercolor app couldn't read the result. Refresh to see the current state."
                .to_owned()
        }
    }
}

fn owner_remedy_label(remedy: &MacosOwnerRemedy) -> String {
    match remedy {
        MacosOwnerRemedy::StopStandaloneOwner { pid } => {
            format!("Quit Hypercolor running from the terminal (process {pid}), then try again.")
        }
        MacosOwnerRemedy::RestartStandalone { pid } => {
            format!("Restart Hypercolor running from the terminal (process {pid}), then try again.")
        }
        MacosOwnerRemedy::StartAppSidecar => "Start the Hypercolor app.".to_owned(),
        MacosOwnerRemedy::StartLaunchdService => "Start the launchd service.".to_owned(),
        MacosOwnerRemedy::StartHomebrewService => "Start the Homebrew service.".to_owned(),
        MacosOwnerRemedy::Unknown => "Update the Hypercolor app to finish this step.".to_owned(),
    }
}

const fn owner_remedy_button_label(remedy: &MacosOwnerRemedy) -> &'static str {
    match remedy {
        MacosOwnerRemedy::StartLaunchdService => "Start launchd service",
        MacosOwnerRemedy::StartHomebrewService => "Start Homebrew service",
        MacosOwnerRemedy::StopStandaloneOwner { .. }
        | MacosOwnerRemedy::RestartStandalone { .. }
        | MacosOwnerRemedy::StartAppSidecar
        | MacosOwnerRemedy::Unknown => "Unavailable",
    }
}

fn humanize_owner(owner: &str) -> String {
    match owner {
        "app_sidecar" => "The Hypercolor app".to_owned(),
        "launchd_service" | "direct_launchd" => "launchd service".to_owned(),
        "homebrew_service" | "homebrew" => "Homebrew service".to_owned(),
        "standalone" => "Hypercolor running from a terminal".to_owned(),
        value => {
            let mut value = value.replace('_', " ");
            if let Some(first) = value.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            value
        }
    }
}

#[component]
fn NativeStartupPanel() -> impl IntoView {
    let native_available = tauri_bridge::is_tauri_available();
    let autostart = LocalResource::new(tauri_bridge::get_autostart_enabled);
    let (updating, set_updating) = signal(false);
    let toggle = move |enabled: bool| {
        if updating.get_untracked() {
            return;
        }

        let next_enabled = !enabled;
        set_updating.set(true);
        leptos::task::spawn_local(async move {
            let result = tauri_bridge::set_autostart_enabled(next_enabled).await;
            set_updating.set(false);

            match result {
                Ok(()) => {
                    if next_enabled {
                        toasts::toast_success("Hypercolor will start at sign in");
                    } else {
                        toasts::toast_success("Hypercolor won't start at sign in");
                    }
                    autostart.refetch();
                }
                Err(error) => {
                    toasts::toast_error(&format!("Couldn't change the startup setting: {error}"));
                    autostart.refetch();
                }
            }
        });
    };

    view! {
        <Show when=move || native_available>
            {move || match autostart.get() {
                None => view! {
                    <NativeStartupFrame>
                        <div class="flex items-center gap-2 text-xs text-fg-secondary">
                            <Icon icon=LuLoader width="13px" height="13px" />
                            "Checking the startup setting"
                        </div>
                    </NativeStartupFrame>
                }.into_any(),
                Some(Ok(None)) => ().into_any(),
                Some(Err(error)) => view! {
                    <NativeStartupFrame>
                        <div class="flex items-center gap-2 text-xs text-status-error">
                            <Icon icon=LuTriangleAlert width="13px" height="13px" />
                            {format!("Couldn't read the startup setting: {error}")}
                        </div>
                    </NativeStartupFrame>
                }.into_any(),
                Some(Ok(Some(enabled))) => view! {
                    <NativeStartupToggle
                        enabled=enabled
                        updating=updating
                        on_toggle=Callback::new(move |()| toggle(enabled))
                    />
                }.into_any(),
            }}
        </Show>
    }
}

#[component]
fn NativeStartupToggle(
    enabled: bool,
    #[prop(into)] updating: Signal<bool>,
    on_toggle: Callback<()>,
) -> impl IntoView {
    view! {
        <SettingRow
            label="Start at sign in"
            description="Opens Hypercolor in the tray when you sign in to this computer."
            policy=RowPolicy::local()
            keywords="autostart startup boot launch"
            beside=true
        >
            <Switch
                label="Start at sign in"
                checked=Signal::stored(enabled)
                disabled=updating
                on_toggle=on_toggle
            />
        </SettingRow>
    }
}

#[component]
fn NativeStartupFrame(children: Children) -> impl IntoView {
    view! {
        <div
            class="my-2 rounded-lg border border-edge-subtle bg-surface-raised p-3"
        >
            {children()}
        </div>
    }
}

#[component]
fn WindowsDaemonServicePanel() -> impl IntoView {
    let native_available = tauri_bridge::is_tauri_available();
    let status = LocalResource::new(tauri_bridge::detect_daemon_launcher);
    let refresh = Callback::new(move |()| status.refetch());

    view! {
        <Show when=move || native_available>
            {move || match status.get() {
                Some(Ok(Some(current))) if managed_daemon_launcher_active(&current) => view! {
                    <ManagedDaemonLauncherPanel
                        status=current
                        on_refresh=refresh
                    />
                }.into_any(),
                Some(Err(error)) => view! {
                    <NativeStartupFrame>
                        <div class="flex items-center gap-2 text-xs text-status-error">
                            <Icon icon=LuTriangleAlert width="13px" height="13px" />
                            {format!("Couldn't read the service status: {error}")}
                        </div>
                    </NativeStartupFrame>
                }.into_any(),
                _ => ().into_any(),
            }}
        </Show>
    }
}

#[component]
fn ManagedDaemonLauncherPanel(
    status: DaemonLauncherStatus,
    on_refresh: Callback<()>,
) -> impl IntoView {
    let identity = status.identity.unwrap_or(ServiceIdentity::STANDALONE);
    let launcher_name = humanize_identity(&identity);
    let facts = [
        identity.unit.clone(),
        status.state.map(|state| state.to_lowercase()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    let facts = if facts.is_empty() {
        facts
    } else {
        format!(" ({facts})")
    };

    view! {
        <NativeStartupFrame>
            <div class="flex items-start justify-between gap-4">
                <div class="min-w-0 flex-1">
                    <div class="text-sm font-medium text-fg-primary">"Runs in the background"</div>
                    <p class="mt-0.5 text-xs text-fg-secondary">
                        {format!("Hypercolor runs as a {launcher_name}{facts}, so your lights stay on when the app is closed.")}
                    </p>
                </div>
                <button
                    type="button"
                    aria-label="Check the service again"
                    title="Check the service again"
                    class=SETTINGS_BUTTON
                    on:click=move |_| on_refresh.run(())
                >
                    <Icon icon=LuRefreshCw width="13px" height="13px" />
                </button>
            </div>
        </NativeStartupFrame>
    }
}

#[cfg(test)]
mod tests {
    use crate::api::{ServiceConflict, ServiceIdentity, ServiceStatus};
    use crate::tauri_bridge::MacosDaemonOwnerChoice;

    use super::{humanize_identity, humanize_owner, macos_owner_choices};

    #[test]
    fn owner_choices_follow_only_the_published_conflict() {
        let status = ServiceStatus {
            identity: ServiceIdentity::APP_SIDECAR,
            owner_epoch: 8,
            conflict: Some(ServiceConflict {
                active: ServiceIdentity::APP_SIDECAR,
                contender: ServiceIdentity::homebrew(),
                observed_at_ms: 42,
            }),
            recovery_required: None,
        };

        assert_eq!(
            macos_owner_choices(&status),
            vec![
                MacosDaemonOwnerChoice::AppSidecar,
                MacosDaemonOwnerChoice::Homebrew,
            ]
        );
    }

    #[test]
    fn standalone_owner_is_named_but_never_offered_as_a_managed_target() {
        let status = ServiceStatus {
            identity: ServiceIdentity::STANDALONE,
            owner_epoch: 3,
            conflict: Some(ServiceConflict {
                active: ServiceIdentity::STANDALONE,
                contender: ServiceIdentity::launchd_direct(),
                observed_at_ms: 43,
            }),
            recovery_required: None,
        };

        assert_eq!(
            humanize_owner("standalone"),
            "Hypercolor running from a terminal"
        );
        assert_eq!(
            humanize_identity(&ServiceIdentity::STANDALONE),
            "Hypercolor running from a terminal"
        );
        assert_eq!(
            macos_owner_choices(&status),
            vec![MacosDaemonOwnerChoice::DirectLaunchd]
        );
    }

    #[test]
    fn foreign_launchers_are_named_but_never_offered() {
        let status = ServiceStatus::new(ServiceIdentity::systemd_user(), 1);
        assert!(macos_owner_choices(&status).is_empty());
        assert_eq!(
            humanize_identity(&ServiceIdentity::systemd_user()),
            "systemd service"
        );
        assert_eq!(
            humanize_identity(&ServiceIdentity::windows_scm()),
            "Windows service"
        );
    }
}
