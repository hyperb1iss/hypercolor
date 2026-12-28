use hypercolor_types::config::{HypercolorConfig, InteractionRoutePolicy};
use leptos::prelude::*;

use super::{
    MacosCaptureOwnerRestartAction, SettingsStatus, read_config, stored_options,
    validate_macos_restart_owner,
};
use crate::api::{self, InputStatus, SourceDiagnosticsDisplayField, SystemStatusServiceExt};
use crate::components::settings_controls::*;
use crate::config_state::{ConfigLock, config_write_lock};
use crate::icons::LuKeyboard;
use crate::input_access::{StatusLineTone, input_status_line};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MacosSystemSettingsRemedy {
    /// What macOS calls the permission.
    permission: &'static str,
    label: &'static str,
    pane: crate::tauri_bridge::MacosSystemSettingsPane,
}

pub(super) const fn macos_system_settings_remedy(
    pane: crate::tauri_bridge::MacosSystemSettingsPane,
) -> MacosSystemSettingsRemedy {
    match pane {
        crate::tauri_bridge::MacosSystemSettingsPane::InputMonitoring => {
            MacosSystemSettingsRemedy {
                permission: "Input Monitoring",
                label: "Open Input Monitoring",
                pane,
            }
        }
        crate::tauri_bridge::MacosSystemSettingsPane::ScreenRecording => {
            MacosSystemSettingsRemedy {
                permission: "Screen Recording",
                label: "Open Screen Recording",
                pane,
            }
        }
    }
}

/// A macOS permission Hypercolor still needs, and how to grant it. macOS
/// lists an app under a permission only once the app has asked for it, so
/// Allow, which asks, comes before the way to System Settings.
#[component]
pub(super) fn MacosPermissionRow(
    pane: crate::tauri_bridge::MacosSystemSettingsPane,
    /// The setting the permission serves.
    key: &'static str,
    /// While macOS is being asked.
    asking: ReadSignal<bool>,
    #[prop(into)] disabled: Signal<bool>,
    on_allow: Callback<()>,
) -> impl IntoView {
    let lock = config_write_lock(key);
    // macOS asks on its own screen, so only the installation can allow it.
    let at_installation = move || lock.get() == Some(ConfigLock::Installation);
    view! {
        <SettingRow
            label=macos_system_settings_remedy(pane).permission
            description="Press Allow, then turn on Hypercolor in System Settings."
            policy=RowPolicy::local()
        >
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class=SETTINGS_BUTTON_ACCENT
                    disabled=move || at_installation() || disabled.get() || asking.get()
                    on:click=move |_| on_allow.run(())
                >
                    {move || if asking.get() { "Asking…" } else { "Allow" }}
                </button>
                <MacosSystemSettingsButton pane=pane />
            </div>
        </SettingRow>
    }
}

#[component]
fn MacosSystemSettingsButton(pane: crate::tauri_bridge::MacosSystemSettingsPane) -> impl IntoView {
    let remedy = macos_system_settings_remedy(pane);
    let native_available = crate::tauri_bridge::is_tauri_available();
    let open_settings = move |_| {
        leptos::task::spawn_local(async move {
            match crate::tauri_bridge::open_macos_system_settings(remedy.pane).await {
                Ok(true) => {}
                Ok(false) => {
                    leptos::logging::warn!("macOS System Settings opener is unavailable");
                }
                Err(error) => {
                    leptos::logging::warn!("macOS System Settings opener failed: {error}");
                }
            }
        });
    };

    view! {
        <button
            type="button"
            class=SETTINGS_BUTTON
            disabled=move || !native_available
            on:click=open_settings
        >
            {remedy.label}
        </button>
    }
}

#[component]
pub fn InputSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let enabled = Signal::derive(move || read_config(config, |cfg| cfg.input.enabled));
    let keyboard = Signal::derive(move || read_config(config, |cfg| cfg.input.keyboard));
    let mouse = Signal::derive(move || read_config(config, |cfg| cfg.input.mouse));
    let daemon_route = Signal::derive(move || {
        route_value(config.with(|current| {
            current
                .as_ref()
                .map_or(InteractionRoutePolicy::Host, |cfg| cfg.input.daemon_route)
        }))
    });
    let preview_route = Signal::derive(move || {
        route_value(config.with(|current| {
            current
                .as_ref()
                .map_or(InteractionRoutePolicy::Browser, |cfg| {
                    cfg.input.preview_route
                })
        }))
    });
    let route_options = stored_options(&[
        ("host", "Hypercolor's computer"),
        ("browser", "The browser preview"),
        ("merge", "Both"),
    ]);

    let input_status = expect_context::<SettingsStatus>();
    let interaction_diagnostics = Memo::new(move |_| {
        input_status
            .get()
            .and_then(Result::ok)
            .map(|status| source_diagnostics_fields(&status.input, "interaction"))
            .unwrap_or_default()
    });
    let (authorizing, set_authorizing) = signal(false);
    let (authorization_error, set_authorization_error) = signal(None::<String>);
    let authorize_keyboard = Callback::new(move |()| {
        if authorizing.get_untracked() {
            return;
        }
        set_authorizing.set(true);
        set_authorization_error.set(None);
        leptos::task::spawn_local(async move {
            match api::authorize_input_monitoring().await {
                Ok(()) => input_status.refetch(),
                Err(error) => set_authorization_error.set(Some(error.to_string())),
            }
            set_authorizing.set(false);
        });
    });

    view! {
        <SettingsSection
            id="input"
            title="Keyboard and mouse"
            icon=LuKeyboard
            note=installation_note("input")
        >
            <SettingToggle
                label="Keyboard and mouse input"
                description="Lets effects react to your typing and mouse. Hypercolor only pays attention while one of those effects is running."
                key="input.enabled"
                value=enabled
                on_change=on_change
            />
            <Show when=move || {
                input_status
                    .get()
                    .and_then(Result::ok)
                    .is_some_and(|status| keyboard_needs_authorization(&status.input))
            }>
                <MacosPermissionRow
                    pane=crate::tauri_bridge::MacosSystemSettingsPane::InputMonitoring
                    key="input.enabled"
                    asking=authorizing
                    disabled=false
                    on_allow=authorize_keyboard
                />
            </Show>
            {move || input_status
                .get()
                .and_then(Result::ok)
                .and_then(|status| macos_keyboard_restart_coordinates(&status))
                .map(|(owner, epoch)| view! {
                    <MacosCaptureOwnerRestartAction
                        owner=owner
                        epoch=epoch
                        on_complete=Callback::new(move |()| input_status.refetch())
                    />
                })}
            {move || authorization_error.get().map(|error| view! {
                <p class="mt-2 text-xs text-status-error" role="alert">{error}</p>
            })}
            {move || {
                let status = input_status.get().and_then(Result::ok)?;
                if keyboard_needs_authorization(&status.input) {
                    return None;
                }
                input_status_line(&status.input)
                    .map(|(tone, text)| status_line_view(tone, text))
            }}
            <AdvancedDisclosure>
                <SettingToggle
                    label="Keyboard"
                    description="React to key presses."
                    key="input.keyboard"
                    value=keyboard
                    on_change=on_change
                />
                <SettingToggle
                    label="Mouse"
                    description="React to movement, clicks, and scrolling."
                    key="input.mouse"
                    value=mouse
                    on_change=on_change
                />
                <SettingDropdown
                    label="Your lights react to"
                    description="Whose keyboard and mouse effects follow on your devices."
                    key="input.daemon_route"
                    value=daemon_route
                    options=route_options
                    on_change=on_change
                />
                <SettingDropdown
                    label="Previews react to"
                    description="Whose keyboard and mouse effects follow in an interactive preview."
                    key="input.preview_route"
                    value=preview_route
                    options=route_options
                    on_change=on_change
                />
                <SourceDiagnostics fields=interaction_diagnostics />
            </AdvancedDisclosure>
            <SectionReset
                section_label="Keyboard and mouse"
                policy_key="input"
                on_reset=Callback::new(move |()| on_reset.run("input".to_owned()))
            />
        </SettingsSection>
    }
}

pub(super) fn status_line_view(tone: StatusLineTone, text: String) -> impl IntoView {
    let (dot_class, text_class) = match tone {
        StatusLineTone::Active => ("bg-status-success", "text-fg-secondary"),
        StatusLineTone::Ready => ("bg-fg-tertiary", "text-fg-secondary"),
        StatusLineTone::Warn => ("bg-status-warning", "text-status-warning"),
    };
    view! {
        <div class="flex items-center gap-2 pb-3 text-xs">
            <span class=format!("h-1.5 w-1.5 shrink-0 rounded-full {dot_class}") />
            <span class=text_class>{text}</span>
        </div>
    }
}

const AUTHORIZATION_ACTION_CODES: [&str; 3] = [
    "authorization_required",
    "authorization_denied",
    "authorization_revoked",
];

pub(super) fn source_needs_action(
    status: &InputStatus,
    source_kind: &str,
    action_codes: &[&str],
) -> bool {
    status.sources.iter().any(|source| {
        !source.retired
            && source.kind == source_kind
            && source
                .action_issue
                .as_ref()
                .is_some_and(|issue| action_codes.contains(&issue.code.as_str()))
    })
}

pub(super) fn keyboard_needs_authorization(status: &InputStatus) -> bool {
    source_needs_action(status, "interaction", &AUTHORIZATION_ACTION_CODES)
}

pub(super) fn source_diagnostics_fields(
    status: &InputStatus,
    source_kind: &str,
) -> Vec<SourceDiagnosticsDisplayField> {
    status
        .sources
        .iter()
        .filter(|source| !source.retired && source.kind == source_kind)
        .filter_map(|source| source.diagnostics.as_ref())
        .flat_map(|diagnostics| diagnostics.display().iter().cloned())
        .collect()
}

/// What a source reports about itself. Its rows follow each status update,
/// and an open disclosure stays open through them.
#[component]
pub(super) fn SourceDiagnostics(
    #[prop(into)] fields: Signal<Vec<SourceDiagnosticsDisplayField>>,
) -> impl IntoView {
    let reported = Memo::new(move |_| fields.with(|fields| !fields.is_empty()));
    view! {
        <Show when=move || reported.get()>
            <AdvancedDisclosure label="Technical details">
                <SettingBlock keywords="technical details diagnostics">
                <dl class="space-y-1.5 pb-3 text-xs">
                    {move || fields
                        .get()
                        .into_iter()
                        .map(|field| view! {
                            <div class="flex items-start justify-between gap-4">
                                <dt class="text-fg-secondary">{field.label}</dt>
                                <dd class="min-w-0 text-right wrap-anywhere text-fg-primary">{field.value}</dd>
                            </div>
                        })
                        .collect_view()}
                </dl>
                </SettingBlock>
            </AdvancedDisclosure>
        </Show>
    }
}

fn macos_keyboard_restart_coordinates(
    status: &crate::api::SystemStatus,
) -> Option<(crate::api::ServiceIdentity, u64)> {
    let needs_restart =
        source_needs_action(&status.input, "interaction", &["process_restart_required"]);
    needs_restart
        .then(|| status.service_status())
        .flatten()
        .and_then(|service| {
            Some((
                validate_macos_restart_owner(service.identity)?,
                service.owner_epoch,
            ))
        })
}

fn route_value(route: InteractionRoutePolicy) -> String {
    match route {
        InteractionRoutePolicy::Host => "host",
        InteractionRoutePolicy::Browser => "browser",
        InteractionRoutePolicy::Merge => "merge",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::api::{
        InputSourceIssueStatus, InputSourceStatus, InputStatus, MacosCapabilityOwner,
        MacosDaemonOwnershipStatus, SourceDiagnosticsDisplayField, SourceDiagnosticsEnvelope,
        SystemStatus,
    };
    use serde_json::json;

    use super::{
        keyboard_needs_authorization, macos_keyboard_restart_coordinates,
        macos_system_settings_remedy, source_diagnostics_fields,
    };

    fn action_issue(code: &str) -> InputSourceIssueStatus {
        InputSourceIssueStatus {
            code: code.to_owned(),
            message: "Action required".to_owned(),
            remediation: None,
            retryable: true,
        }
    }

    fn diagnostics(
        schema: &str,
        fields: &[(&str, &str, &str)],
        payload: serde_json::Value,
    ) -> SourceDiagnosticsEnvelope {
        SourceDiagnosticsEnvelope::try_new(
            schema,
            1,
            fields
                .iter()
                .map(|(key, label, value)| SourceDiagnosticsDisplayField::new(*key, *label, *value))
                .collect(),
            payload,
        )
        .expect("fixture diagnostics should be bounded")
    }

    fn system_status(
        input: InputStatus,
        macos_daemon_ownership: Option<MacosDaemonOwnershipStatus>,
    ) -> SystemStatus {
        SystemStatus {
            running: true,
            version: "test".to_owned(),
            config_path: String::new(),
            uptime_seconds: 1,
            device_count: 0,
            effect_count: 0,
            active_effect: None,
            active_scene: None,
            active_scene_snapshot_locked: false,
            global_brightness: 100,
            compositor_acceleration: crate::api::RenderAccelerationStatus::default(),
            render_loop: crate::api::RenderLoopStatus::default(),
            capabilities: Vec::new(),
            input,
            macos_daemon_ownership,
            ..SystemStatus::default()
        }
    }

    #[test]
    fn keyboard_authorization_action_uses_only_neutral_kind_and_action_code() {
        let mut status = InputStatus {
            sources: vec![InputSourceStatus {
                kind: "interaction".to_owned(),
                action_issue: Some(action_issue("authorization_required")),
                ..InputSourceStatus::default()
            }],
            ..InputStatus::default()
        };
        assert!(keyboard_needs_authorization(&status));

        status.sources[0].retired = true;
        assert!(!keyboard_needs_authorization(&status));
        status.sources[0].retired = false;

        status.sources[0].kind = "screen".to_owned();
        assert!(!keyboard_needs_authorization(&status));
        status.sources[0].kind = "interaction".to_owned();

        for code in ["authorization_denied", "authorization_revoked"] {
            status.sources[0].action_issue = Some(action_issue(code));
            assert!(keyboard_needs_authorization(&status));
        }

        status.sources[0].action_issue = None;
        status.sources[0].diagnostics = Some(diagnostics(
            "fixture.input",
            &[("permission", "Permission", "Denied")],
            json!({"authorization": "denied"}),
        ));
        assert!(!keyboard_needs_authorization(&status));
    }

    #[test]
    fn screen_authorization_action_tracks_only_screen_recording_state() {
        let mut status = InputStatus {
            sources: vec![InputSourceStatus {
                kind: "screen".to_owned(),
                action_issue: Some(action_issue("authorization_denied")),
                ..InputSourceStatus::default()
            }],
            ..InputStatus::default()
        };
        assert!(super::super::macos_screen_needs_authorization(&status));

        status.sources[0].retired = true;
        assert!(!super::super::macos_screen_needs_authorization(&status));
        status.sources[0].retired = false;

        status.sources[0].action_issue = None;
        assert!(!super::super::macos_screen_needs_authorization(&status));
    }

    #[test]
    fn diagnostics_keep_source_and_display_order_while_filtering_retired_sources() {
        let status = InputStatus {
            sources: vec![
                InputSourceStatus {
                    kind: "interaction".to_owned(),
                    diagnostics: Some(diagnostics(
                        "fixture.first",
                        &[("first", "First", "1"), ("second", "Second", "2")],
                        json!({"ignored": true}),
                    )),
                    ..InputSourceStatus::default()
                },
                InputSourceStatus {
                    kind: "screen".to_owned(),
                    diagnostics: Some(diagnostics(
                        "fixture.screen",
                        &[("screen", "Screen", "excluded")],
                        json!({}),
                    )),
                    ..InputSourceStatus::default()
                },
                InputSourceStatus {
                    kind: "interaction".to_owned(),
                    diagnostics: Some(diagnostics(
                        "fixture.retired",
                        &[("retired", "Retired", "excluded")],
                        json!({}),
                    )),
                    retired: true,
                    ..InputSourceStatus::default()
                },
                InputSourceStatus {
                    kind: "interaction".to_owned(),
                    diagnostics: Some(diagnostics(
                        "fixture.last",
                        &[("third", "Third", "3")],
                        json!({}),
                    )),
                    ..InputSourceStatus::default()
                },
            ],
            ..InputStatus::default()
        };

        let fields = source_diagnostics_fields(&status, "interaction");
        assert_eq!(
            fields
                .iter()
                .map(|field| (
                    field.key.as_str(),
                    field.label.as_str(),
                    field.value.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("first", "First", "1"),
                ("second", "Second", "2"),
                ("third", "Third", "3"),
            ]
        );
    }

    #[test]
    fn macos_permission_remedies_keep_exact_labels_and_deep_links() {
        let input = macos_system_settings_remedy(
            crate::tauri_bridge::MacosSystemSettingsPane::InputMonitoring,
        );
        assert_eq!(input.permission, "Input Monitoring");
        assert_eq!(input.label, "Open Input Monitoring");
        assert_eq!(
            input.pane,
            crate::tauri_bridge::MacosSystemSettingsPane::InputMonitoring
        );

        let screen = macos_system_settings_remedy(
            crate::tauri_bridge::MacosSystemSettingsPane::ScreenRecording,
        );
        assert_eq!(screen.permission, "Screen Recording");
        assert_eq!(screen.label, "Open Screen Recording");
        assert_eq!(
            screen.pane,
            crate::tauri_bridge::MacosSystemSettingsPane::ScreenRecording
        );
    }

    #[test]
    fn restart_coordinates_require_exact_state_owner_and_epoch() {
        let mut status = system_status(
            InputStatus {
                sources: vec![InputSourceStatus {
                    kind: "interaction".to_owned(),
                    action_issue: Some(action_issue("process_restart_required")),
                    ..InputSourceStatus::default()
                }],
                ..InputStatus::default()
            },
            Some(MacosDaemonOwnershipStatus {
                active_owner: MacosCapabilityOwner::HomebrewService,
                owner_epoch: 29,
                ..MacosDaemonOwnershipStatus::default()
            }),
        );

        assert_eq!(
            macos_keyboard_restart_coordinates(&status),
            Some((crate::api::ServiceIdentity::homebrew(), 29))
        );
        status.input.sources[0].retired = true;
        assert_eq!(macos_keyboard_restart_coordinates(&status), None);
        status.input.sources[0].retired = false;
        status.input.sources[0].action_issue = Some(action_issue("authorization_denied"));
        assert_eq!(macos_keyboard_restart_coordinates(&status), None);
    }
}
