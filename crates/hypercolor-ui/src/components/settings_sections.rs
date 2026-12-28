//! Settings section components — one per config domain.

use std::net::IpAddr;

use hypercolor_types::config::{HypercolorConfig, NetworkAccessMode, NetworkClientScope};
use hypercolor_types::session::{OffOutputBehavior, SleepBehavior};
use leptos::prelude::*;

use crate::api::{
    DaemonRunMode, InputStatus, ServiceIdentity, ServiceManager, SystemStatus,
    SystemStatusServiceExt,
};
use crate::components::settings_controls::*;
use crate::config_state::{ConfigLock, INSTALLATION_LOCK_NOTICE, config_write_lock};
use crate::icons::*;
use crate::input_access::screen_status_line;
use crate::render_presets::{
    CANVAS_PRESETS, MAX_CUSTOM_CANVAS_HEIGHT, MAX_CUSTOM_CANVAS_WIDTH, canvas_preset_key,
};

/// The size the daemon draws effects at out of the box.
const DEFAULT_CANVAS_PRESET: &str = "640x480";

/// One lifecycle snapshot serves all three capture sections.
pub(crate) type SettingsStatus = LocalResource<crate::api::ApiResult<SystemStatus>>;

mod about;
mod appearance;
mod audio;
mod backups;
mod developer;
mod discovery;
mod input;
mod openrgb;
mod session;

use input::MacosPermissionRow;

pub use about::AboutSection;
pub use appearance::AppearanceSection;
pub use audio::AudioSection;
pub use backups::BackupsSection;
pub use developer::DeveloperSection;
pub use discovery::DiscoverySection;
pub use input::InputSection;
pub use session::SessionSection;

fn read_config<T>(
    config: Signal<Option<HypercolorConfig>>,
    selector: impl FnOnce(&HypercolorConfig) -> T,
) -> T
where
    T: Default,
{
    config.with(|cfg| cfg.as_ref().map(selector).unwrap_or_default())
}

fn stored_options(options: &[(&str, &str)]) -> Signal<Vec<(String, String)>> {
    Signal::stored(
        options
            .iter()
            .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
            .collect(),
    )
}

fn listen_scope_value(address: &str, remote_access: bool) -> String {
    if remote_access && is_loopback_listen_address(address) {
        return "all".to_owned();
    }

    if is_all_interfaces_listen_address(address) {
        "all".to_owned()
    } else if is_loopback_listen_address(address) {
        "local".to_owned()
    } else {
        "custom".to_owned()
    }
}

fn network_access_mode_value(mode: NetworkAccessMode) -> String {
    match mode {
        NetworkAccessMode::LocalOnly => "local_only",
        NetworkAccessMode::LanTrusted => "lan_trusted",
        NetworkAccessMode::LanProtected => "lan_protected",
        NetworkAccessMode::Custom => "custom",
    }
    .to_owned()
}

fn network_client_scope_value(scope: NetworkClientScope) -> String {
    match scope {
        NetworkClientScope::LocalSubnets => "local_subnets",
        NetworkClientScope::PrivateRanges => "private_ranges",
        NetworkClientScope::Custom => "custom",
    }
    .to_owned()
}

fn is_loopback_listen_address(address: &str) -> bool {
    let trimmed = address.trim();
    let lower = trimmed.to_ascii_lowercase();
    matches!(lower.as_str(), "localhost" | "local" | "loopback")
        || trimmed
            .parse::<IpAddr>()
            .is_ok_and(|addr| addr.is_loopback())
}

fn is_all_interfaces_listen_address(address: &str) -> bool {
    let trimmed = address.trim();
    let lower = trimmed.to_ascii_lowercase();
    matches!(lower.as_str(), "all" | "any" | "*")
        || trimmed
            .parse::<IpAddr>()
            .is_ok_and(|addr| addr.is_unspecified())
}

fn sleep_behavior_value(behavior: SleepBehavior) -> String {
    match behavior {
        SleepBehavior::Off => "off",
        SleepBehavior::Dim => "dim",
        SleepBehavior::Scene => "scene",
        SleepBehavior::Ignore => "ignore",
    }
    .to_owned()
}

fn off_output_behavior_value(behavior: OffOutputBehavior) -> String {
    match behavior {
        OffOutputBehavior::Static => "static",
        OffOutputBehavior::Release => "release",
    }
    .to_owned()
}

// ── Screen Capture ─────────────────────────────────────────────────────────

#[component]
pub fn CaptureSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let enabled = Signal::derive(move || read_config(config, |cfg| cfg.capture.enabled));
    let source = Signal::derive(move || read_config(config, |cfg| cfg.capture.source.clone()));
    let capture_fps =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.capture_fps)));
    let grid_cols =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.grid_cols)));
    let grid_rows =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.grid_rows)));
    let smoothing =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.smoothing)));
    let scene_cut = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.capture.scene_cut_threshold))
    });
    let letterbox = Signal::derive(move || read_config(config, |cfg| cfg.capture.letterbox));
    let letterbox_threshold = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.capture.letterbox_threshold))
    });
    let saturation =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.saturation)));
    let brightness =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.brightness)));
    let gamma = Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.gamma)));
    let target_led_white_x = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.capture.target_led_white_x))
    });
    let target_led_white_y = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.capture.target_led_white_y))
    });
    let target_led_reference_white_nits = Signal::derive(move || {
        read_config(config, |cfg| {
            f64::from(cfg.capture.target_led_reference_white_nits)
        })
    });
    let target_led_peak_nits = Signal::derive(move || {
        read_config(config, |cfg| f64::from(cfg.capture.target_led_peak_nits))
    });
    let exposure_ev =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.capture.exposure_ev)));
    let reset_calibration = Callback::new(move |()| {
        on_reset.run("capture.calibration".to_owned());
    });
    let capture_status = expect_context::<SettingsStatus>();
    let screen_diagnostics = Memo::new(move |_| {
        capture_status
            .get()
            .and_then(Result::ok)
            .map(|status| input::source_diagnostics_fields(&status.input, "screen"))
            .unwrap_or_default()
    });
    let source_lock = config_write_lock("capture.source");

    // Monitor picker data. Empty means the platform's backend owns source
    // selection (the XDG portal on Linux), so the portal button renders
    // instead of a dropdown.
    let monitors_resource = crate::api::daemon_resource(crate::api::fetch_capture_monitors);
    let monitors = Signal::derive(move || {
        monitors_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
    });
    let has_monitor_picker = Signal::derive(move || !monitors.get().is_empty());
    // Asking the desktop what to mirror is a request of its own rather than
    // a config write, so it still works where only the installation can
    // change settings.
    let can_choose_source =
        Signal::derive(move || enabled.get() && source_lock.get() != Some(ConfigLock::Credential));
    let note = Signal::derive(move || {
        (source_lock.get() == Some(ConfigLock::Installation)).then(|| {
            if can_choose_source.get() && !has_monitor_picker.get() {
                "Choose what to mirror here. Change the rest on the installation itself."
            } else {
                INSTALLATION_LOCK_NOTICE
            }
        })
    });
    let monitor_options = Signal::derive(move || {
        let mut options = vec![("auto".to_owned(), "Main monitor".to_owned())];
        for monitor in monitors.get() {
            let primary = if monitor.primary { " · main" } else { "" };
            options.push((
                monitor.value.clone(),
                format!(
                    "Monitor {} · {}\u{d7}{}{}",
                    monitor.index + 1,
                    monitor.width,
                    monitor.height,
                    primary
                ),
            ));
        }
        options
    });

    let (picking, set_picking) = signal(false);
    let (authorizing, set_authorizing) = signal(false);
    let (action_error, set_action_error) = signal(None::<String>);
    let pick_source = move |_| {
        if picking.get_untracked() {
            return;
        }
        set_picking.set(true);
        set_action_error.set(None);
        leptos::task::spawn_local(async move {
            if let Err(e) = crate::api::pick_capture_source().await {
                set_action_error.set(Some(e.to_string()));
            }
            set_picking.set(false);
            capture_status.refetch();
        });
    };
    let authorize_screen = Callback::new(move |()| {
        if authorizing.get_untracked() {
            return;
        }
        set_authorizing.set(true);
        set_action_error.set(None);
        leptos::task::spawn_local(async move {
            if let Err(error) = crate::api::authorize_screen_recording().await {
                set_action_error.set(Some(error.to_string()));
            }
            set_authorizing.set(false);
            capture_status.refetch();
        });
    });

    view! {
        <SettingsSection id="capture" title="Screen capture" icon=LuMonitor note=note>
            <SettingToggle
                label="Screen capture"
                description="Lets effects like Ambilight and Screen Cast mirror what's on your screen."
                key="capture.enabled"
                value=enabled
                on_change=on_change
            />
            <Show when=move || {
                capture_status
                    .get()
                    .and_then(Result::ok)
                    .is_some_and(|status| macos_screen_needs_authorization(&status.input))
            }>
                <MacosPermissionRow
                    pane=crate::tauri_bridge::MacosSystemSettingsPane::ScreenRecording
                    key="capture.enabled"
                    asking=authorizing
                    disabled=Signal::derive(move || !enabled.get())
                    on_allow=authorize_screen
                />
            </Show>
            {move || capture_status
                .get()
                .and_then(Result::ok)
                .and_then(|status| macos_screen_restart_coordinates(&status))
                .map(|(owner, epoch)| view! {
                    <MacosCaptureOwnerRestartAction
                        owner=owner
                        epoch=epoch
                        on_complete=Callback::new(move |()| capture_status.refetch())
                    />
                })}
            <Show when=move || has_monitor_picker.get()>
                <SettingDropdown
                    label="Monitor"
                    description="Which display to mirror."
                    key="capture.source"
                    value=source
                    options=monitor_options
                    on_change=on_change
                />
            </Show>
            <Show when=move || !has_monitor_picker.get()>
                <SettingRow
                    label="What to mirror"
                    description="Pick a display, a window, or an app. Hypercolor remembers a display after a restart, but not a window or an app."
                    policy=RowPolicy::local()
                    keywords="capture source monitor"
                >
                    <button
                        type="button"
                        class=SETTINGS_BUTTON
                        disabled=move || !can_choose_source.get() || picking.get()
                        on:click=pick_source
                    >
                        {move || if picking.get() { "Opening…" } else { "Choose" }}
                    </button>
                </SettingRow>
            </Show>
            {move || action_error.get().map(|error| view! {
                <p class="mt-2 text-xs text-status-error" role="alert">{error}</p>
            })}
            {move || {
                let status = capture_status.get().and_then(Result::ok)?;
                if !enabled.get() || macos_screen_needs_authorization(&status.input) {
                    return None;
                }
                screen_status_line(&status.input)
                    .map(|(tone, text)| input::status_line_view(tone, text))
            }}

            // Everything below is tuning most users never need: color
            // shaping, movie handling, and the sampling grid layouts depend
            // on. Collapsed so the section reads as two decisions: on, and
            // which screen.
            <AdvancedDisclosure>
                <SettingSlider
                    label="Color response"
                    description="Lower values glide from color to color. Higher values follow the screen right away."
                    key="capture.smoothing"
                    value=smoothing
                    on_change=on_change
                    min=0.05 max=1.0 step=0.05
                />
                <SettingSlider
                    label="Saturation"
                    description="How vivid screen colors look on your lights."
                    key="capture.saturation"
                    value=saturation
                    on_change=on_change
                    min=0.0 max=2.5 step=0.05
                />
                <SettingSlider
                    label="Brightness"
                    description="How bright screen colors look on your lights."
                    key="capture.brightness"
                    value=brightness
                    on_change=on_change
                    min=0.0 max=2.0 step=0.05
                />
                <SettingSlider
                    label="Gamma"
                    description="Above 1.00, dark parts of the screen get darker. Below 1.00, they get lighter."
                    key="capture.gamma"
                    value=gamma
                    on_change=on_change
                    min=0.4 max=2.5 step=0.05
                />
                <SettingNumberInput
                    label="Screen updates"
                    description="How often Hypercolor looks at your screen."
                    key="capture.capture_fps"
                    value=capture_fps
                    on_change=on_change
                    min=1.0 max={u32::MAX as f64} step=1.0
                    unit="per second"
                />
                <SettingToggle
                    label="Ignore black bars"
                    description="Skips the bars above and below a movie. Leave it off for games and the desktop, where dark areas can look like bars."
                    key="capture.letterbox"
                    value=letterbox
                    on_change=on_change
                />
                <Show when=move || letterbox.get()>
                    <SettingSlider
                        label="Black bar cutoff"
                        description="How dark the edge of the picture has to be to count as a bar."
                        key="capture.letterbox_threshold"
                        value=letterbox_threshold
                        on_change=on_change
                        min=0.0 max=0.2 step=0.005
                        decimals=3
                    />
                </Show>
                <SettingSlider
                    label="Hard cut threshold"
                    description="When the picture changes by more than this, colors jump instead of gliding. Higher values jump less often."
                    key="capture.scene_cut_threshold"
                    value=scene_cut
                    on_change=on_change
                    min=0.0 max=500.0 step=10.0
                    decimals=0
                />
                <SettingSlider
                    label="Color areas across"
                    description="How many areas the screen is split into, left to right. Layouts built on these areas shift when this changes."
                    key="capture.grid_cols"
                    value=grid_cols
                    on_change=on_change
                    min=2.0 max=32.0 step=1.0
                    decimals=0
                    integer=true
                />
                <SettingSlider
                    label="Color areas down"
                    description="How many areas the screen is split into, top to bottom. Layouts built on these areas shift when this changes."
                    key="capture.grid_rows"
                    value=grid_rows
                    on_change=on_change
                    min=2.0 max=32.0 step=1.0
                    decimals=0
                    integer=true
                />
                <AdvancedDisclosure label="Measured color calibration">
                    <p class="pb-2 text-xs leading-relaxed text-fg-secondary">
                        "For HDR screens, with numbers from a light meter. The defaults suit everyone else."
                    </p>
                    <SettingNumberInput
                        label="White point x"
                        description="CIE x coordinate of your lights' white. Daylight (D65) is 0.3127."
                        key="capture.target_led_white_x"
                        value=target_led_white_x
                        on_change=on_change
                        min={f64::from(f32::MIN_POSITIVE)} max=0.9999999403953552 step=0.0001
                        integer=false
                    />
                    <SettingNumberInput
                        label="White point y"
                        description="CIE y coordinate of your lights' white. Daylight (D65) is 0.3290."
                        key="capture.target_led_white_y"
                        value=target_led_white_y
                        on_change=on_change
                        min={f64::from(f32::MIN_POSITIVE)} max=0.9999999403953552 step=0.0001
                        integer=false
                    />
                    <SettingNumberInput
                        label="Reference white"
                        description="How bright ordinary white is on your lights."
                        key="capture.target_led_reference_white_nits"
                        value=target_led_reference_white_nits
                        on_change=on_change
                        min=1.0 max=5000.0 step=1.0
                        unit="nits"
                    />
                    <SettingNumberInput
                        label="Peak brightness"
                        description="The brightest your lights go. Must be higher than reference white."
                        key="capture.target_led_peak_nits"
                        value=target_led_peak_nits
                        on_change=on_change
                        min=1.0 max=10000.0 step=1.0
                        unit="nits"
                    />
                    <SettingNumberInput
                        label="Exposure"
                        description="Brightens or darkens HDR content."
                        key="capture.exposure_ev"
                        value=exposure_ev
                        on_change=on_change
                        min=-8.0 max=8.0 step=0.1
                        unit="stops"
                        integer=false
                    />
                    <SectionReset
                        section_label="calibration"
                        policy_key="capture.calibration"
                        on_reset=reset_calibration
                    />
                </AdvancedDisclosure>
                <input::SourceDiagnostics fields=screen_diagnostics />
            </AdvancedDisclosure>
            <SectionReset
                section_label="Screen capture"
                policy_key="capture"
                on_reset=Callback::new(move |()| on_reset.run("capture".to_string()))
            />
        </SettingsSection>
    }
}

fn macos_screen_needs_authorization(status: &InputStatus) -> bool {
    input::source_needs_action(
        status,
        "screen",
        &[
            "authorization_required",
            "authorization_denied",
            "authorization_revoked",
        ],
    )
}

fn macos_screen_needs_restart(status: &InputStatus) -> bool {
    input::source_needs_action(status, "screen", &["process_restart_required"])
}

fn macos_screen_restart_coordinates(status: &SystemStatus) -> Option<(ServiceIdentity, u64)> {
    macos_screen_needs_restart(&status.input)
        .then(|| status.service_status())
        .flatten()
        .and_then(|service| {
            Some((
                validate_macos_restart_owner(service.identity)?,
                service.owner_epoch,
            ))
        })
}

/// Only the launchers the native app can restart are offered; foreign
/// service managers never become a restart target.
pub(super) fn validate_macos_restart_owner(owner: ServiceIdentity) -> Option<ServiceIdentity> {
    match (owner.run_mode, owner.manager) {
        (DaemonRunMode::SupervisedChild | DaemonRunMode::Standalone, None)
        | (DaemonRunMode::UserService, Some(ServiceManager::Launchd | ServiceManager::Homebrew)) => {
            Some(owner)
        }
        _ => None,
    }
}

#[component]
pub(super) fn MacosCaptureOwnerRestartAction(
    owner: ServiceIdentity,
    epoch: u64,
    on_complete: Callback<()>,
) -> impl IntoView {
    let native_available = crate::tauri_bridge::is_tauri_available();
    let owner_for_action = StoredValue::new(owner.clone());
    let (restarting, set_restarting) = signal(false);
    let (result_message, set_result_message) = signal(None::<String>);
    let restart = move |_| {
        if restarting.get_untracked() || !native_available {
            return;
        }
        set_restarting.set(true);
        set_result_message.set(None);
        let owner = owner_for_action.get_value();
        leptos::task::spawn_local(async move {
            match crate::tauri_bridge::restart_macos_capture_owner(&owner, epoch).await {
                Ok(Some(crate::tauri_bridge::MacosCaptureOwnerRestartOutcome::Restarted {
                    owner,
                    ..
                })) => {
                    let _ = owner;
                    let message = "Hypercolor restarted.".to_owned();
                    crate::toasts::toast_success(&message);
                    set_result_message.set(Some(message));
                }
                Ok(Some(
                    crate::tauri_bridge::MacosCaptureOwnerRestartOutcome::UserActionRequired {
                        remedy,
                        ..
                    },
                )) => set_result_message.set(Some(match remedy {
                    crate::tauri_bridge::MacosOwnerRemedy::StopStandaloneOwner { pid } => {
                        format!(
                            "Quit the Hypercolor running in a terminal (process {pid}), then try again."
                        )
                    }
                    _ => "Restart Hypercolor yourself to finish.".to_owned(),
                })),
                Ok(Some(crate::tauri_bridge::MacosCaptureOwnerRestartOutcome::Unknown)) => {
                    set_result_message.set(Some(
                        "Couldn't tell whether the restart worked. Refresh to check.".to_owned(),
                    ));
                }
                Ok(None) => set_result_message.set(Some(
                    "Open the Hypercolor app to finish this restart.".to_owned(),
                )),
                Err(error) => {
                    set_result_message.set(Some(format!("Couldn't restart: {error}")))
                }
            }
            set_restarting.set(false);
            on_complete.run(());
        });
    };

    view! {
        <SettingRow
            label="Restart to finish"
            description="Permission granted. Hypercolor needs a quick restart to start using it."
            policy=RowPolicy::local()
        >
            <div class="space-y-1.5 @md:max-w-60 @md:text-right">
                <button
                    type="button"
                    class=SETTINGS_BUTTON_ACCENT
                    disabled=move || !native_available || restarting.get()
                    on:click=restart
                >
                    {move || if restarting.get() { "Restarting…" } else { "Restart" }}
                </button>
                <Show when=move || !native_available>
                    <p class="text-xs text-fg-secondary">"Open the Hypercolor app to restart it."</p>
                </Show>
                {move || result_message.get().map(|message| view! {
                    <p class="text-xs text-fg-secondary" role="status">{message}</p>
                })}
            </div>
        </SettingRow>
    }
}

#[cfg(test)]
mod macos_capture_tests {
    use crate::api::{
        InputSourceIssueStatus, InputSourceStatus, InputStatus, MacosCapabilityOwner,
        MacosDaemonOwnershipStatus, ServiceIdentity, SystemStatus,
    };

    use super::{macos_screen_restart_coordinates, validate_macos_restart_owner};

    fn action_issue(code: &str) -> InputSourceIssueStatus {
        InputSourceIssueStatus {
            code: code.to_owned(),
            message: "Action required".to_owned(),
            remediation: None,
            retryable: true,
        }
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
    fn screen_restart_coordinates_require_exact_restart_state() {
        let mut status = system_status(
            InputStatus {
                sources: vec![InputSourceStatus {
                    kind: "screen".to_owned(),
                    action_issue: Some(action_issue("process_restart_required")),
                    ..InputSourceStatus::default()
                }],
                ..InputStatus::default()
            },
            Some(MacosDaemonOwnershipStatus {
                active_owner: MacosCapabilityOwner::LaunchdService,
                owner_epoch: 31,
                ..MacosDaemonOwnershipStatus::default()
            }),
        );

        assert_eq!(
            macos_screen_restart_coordinates(&status),
            Some((ServiceIdentity::launchd_direct(), 31))
        );
        status.input.sources[0].retired = true;
        assert_eq!(macos_screen_restart_coordinates(&status), None);
        status.input.sources[0].retired = false;
        status.input.sources.clear();
        assert_eq!(macos_screen_restart_coordinates(&status), None);
    }

    #[test]
    fn owner_restart_targets_are_closed() {
        assert_eq!(
            validate_macos_restart_owner(ServiceIdentity::homebrew()),
            Some(ServiceIdentity::homebrew())
        );
        assert_eq!(
            validate_macos_restart_owner(ServiceIdentity::STANDALONE),
            Some(ServiceIdentity::STANDALONE)
        );
        assert_eq!(
            validate_macos_restart_owner(ServiceIdentity::systemd_user()),
            None
        );
        assert_eq!(
            validate_macos_restart_owner(ServiceIdentity::windows_scm()),
            None
        );
    }
}

// ── Network ────────────────────────────────────────────────────────────────

#[component]
pub fn NetworkSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let listen_addr =
        Signal::derive(move || read_config(config, |cfg| cfg.daemon.listen_address.clone()));
    let port = Signal::derive(move || read_config(config, |cfg| f64::from(cfg.daemon.port)));
    let remote_access =
        Signal::derive(move || read_config(config, |cfg| cfg.network.remote_access));
    let access_mode = Signal::derive(move || {
        network_access_mode_value(read_config(config, |cfg| cfg.network.access_mode))
    });
    let client_scope = Signal::derive(move || {
        network_client_scope_value(read_config(config, |cfg| cfg.network.client_scope))
    });
    let allow_unauthenticated_remote_access = Signal::derive(move || {
        read_config(config, |cfg| {
            cfg.network.allow_unauthenticated_remote_access
        })
    });
    let allowed_clients =
        Signal::derive(move || read_config(config, |cfg| cfg.network.allowed_clients.join(", ")));
    let open_browser = Signal::derive(move || read_config(config, |cfg| cfg.web.open_browser));
    let mcp_enabled = Signal::derive(move || read_config(config, |cfg| cfg.mcp.enabled));
    let access_mode_options = stored_options(&[
        ("local_only", "Only where Hypercolor runs"),
        ("lan_trusted", "Anyone on my network"),
        ("lan_protected", "My network, with an API key"),
        ("custom", "Custom"),
    ]);
    let client_scope_options = stored_options(&[
        ("local_subnets", "The network I'm on"),
        ("private_ranges", "Any private network"),
        ("custom", "Only addresses I list"),
    ]);
    let scope_options = stored_options(&[
        ("local", "Where Hypercolor runs"),
        ("all", "Every network"),
        ("custom", "One address"),
    ]);
    let (custom_scope_open, set_custom_scope_open) = signal(false);
    let listen_scope = Signal::derive(move || {
        if custom_scope_open.get() {
            "custom".to_owned()
        } else {
            listen_scope_value(&listen_addr.get(), remote_access.get())
        }
    });
    let scope_change = on_change;
    let apply_access_mode = Callback::new(move |(_, value): (String, serde_json::Value)| {
        let Some(mode) = value.as_str() else {
            return;
        };

        scope_change.run(("network.access_mode".to_string(), serde_json::json!(mode)));
        match mode {
            "local_only" => {
                scope_change.run((
                    "network.remote_access".to_string(),
                    serde_json::json!(false),
                ));
                scope_change.run((
                    "network.allow_unauthenticated_remote_access".to_string(),
                    serde_json::json!(false),
                ));
                scope_change.run((
                    "daemon.listen_address".to_string(),
                    serde_json::json!("127.0.0.1"),
                ));
            }
            "lan_trusted" => {
                scope_change.run(("network.remote_access".to_string(), serde_json::json!(true)));
                scope_change.run((
                    "network.allow_unauthenticated_remote_access".to_string(),
                    serde_json::json!(true),
                ));
                scope_change.run((
                    "daemon.listen_address".to_string(),
                    serde_json::json!("127.0.0.1"),
                ));
            }
            "lan_protected" => {
                scope_change.run(("network.remote_access".to_string(), serde_json::json!(true)));
                scope_change.run((
                    "network.allow_unauthenticated_remote_access".to_string(),
                    serde_json::json!(false),
                ));
                scope_change.run((
                    "daemon.listen_address".to_string(),
                    serde_json::json!("127.0.0.1"),
                ));
            }
            "custom" => {}
            _ => {}
        }
    });
    let apply_listen_scope = Callback::new(move |(_, value): (String, serde_json::Value)| {
        let Some(scope) = value.as_str() else {
            return;
        };

        match scope {
            "local" => {
                set_custom_scope_open.set(false);
                scope_change.run((
                    "network.remote_access".to_string(),
                    serde_json::json!(false),
                ));
                scope_change.run((
                    "daemon.listen_address".to_string(),
                    serde_json::json!("127.0.0.1"),
                ));
            }
            "all" => {
                set_custom_scope_open.set(false);
                scope_change.run((
                    "daemon.listen_address".to_string(),
                    serde_json::json!("127.0.0.1"),
                ));
                scope_change.run(("network.remote_access".to_string(), serde_json::json!(true)));
            }
            "custom" => set_custom_scope_open.set(true),
            _ => {}
        }
    });
    let custom_address_change = Callback::new(move |(key, value)| {
        on_change.run((
            "network.remote_access".to_string(),
            serde_json::json!(false),
        ));
        on_change.run((key, value));
    });
    let allowed_clients_change = Callback::new(move |(key, value): (String, serde_json::Value)| {
        let clients = value.as_str().map_or_else(Vec::new, |raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        });
        on_change.run((key, serde_json::json!(clients)));
    });

    view! {
        <SettingsSection
            id="network"
            title="Network"
            icon=LuGlobe
            note=installation_note("network")
        >
            <SettingDropdown
                label="Who can connect"
                description="Open Hypercolor to your network to use it from your phone or another computer."
                key="network.access_mode"
                value=access_mode
                options=access_mode_options
                on_change=apply_access_mode
            />
            <Show when=move || matches!(access_mode.get().as_str(), "lan_trusted" | "lan_protected")>
                <SettingDropdown
                    label="Which networks"
                    description="Hypercolor turns away devices from anywhere else."
                    key="network.client_scope"
                    value=client_scope
                    options=client_scope_options
                    on_change=on_change
                />
            </Show>
            <Show when=move || access_mode.get() == "custom">
                <SettingDropdown
                    label="Accept connections from"
                    description="Pick one address to use a single network card."
                    key="daemon.listen_scope"
                    policy_key="daemon.listen_address"
                    value=listen_scope
                    options=scope_options
                    on_change=apply_listen_scope
                />
            </Show>
            <Show when=move || listen_scope.get() == "custom">
                <SettingTextInput
                    label="Address to use"
                    description="The address of the network card Hypercolor should use."
                    key="daemon.listen_address"
                    value=listen_addr
                    on_change=custom_address_change
                    placeholder="192.168.1.42"
                />
            </Show>
            <Show when=move || access_mode.get() == "custom" || client_scope.get() == "custom">
                <SettingTextInput
                    label="Allowed addresses"
                    description="Single addresses or ranges, separated by commas."
                    key="network.allowed_clients"
                    value=allowed_clients
                    on_change=allowed_clients_change
                    placeholder="192.168.1.0/24"
                />
            </Show>
            <Show when=move || access_mode.get() == "custom">
                <SettingToggle
                    label="Allow without an API key"
                    description="Any device that can connect can control your lights."
                    key="network.allow_unauthenticated_remote_access"
                    value=allow_unauthenticated_remote_access
                    on_change=on_change
                />
            </Show>
            <AdvancedDisclosure>
                <SettingToggle
                    label="AI assistants"
                    description="Lets AI assistants that support MCP see and change your lighting."
                    key="mcp.enabled"
                    value=mcp_enabled
                    on_change=on_change
                />
                <SettingToggle
                    label="Open the browser at startup"
                    description="Opens this page whenever Hypercolor starts."
                    key="web.open_browser"
                    value=open_browser
                    on_change=on_change
                />
                <SettingNumberInput
                    label="Port"
                    description="The number after the colon in Hypercolor's web address. Change it if another program already uses it."
                    key="daemon.port"
                    value=port
                    on_change=on_change
                    min=1024.0 max=65535.0 step=1.0
                />
            </AdvancedDisclosure>
            <SectionReset section_label="Network" policy_key="network.access_mode" on_reset=Callback::new(move |()| {
                for key in &[
                    "daemon.listen_address", "daemon.port", "network.access_mode",
                    "network.client_scope", "network.remote_access",
                    "network.allow_unauthenticated_remote_access",
                    "network.allowed_clients", "web.open_browser", "mcp.enabled",
                ] {
                    on_reset.run(key.to_string());
                }
            }) />
        </SettingsSection>
    }
}

// ── Rendering ──────────────────────────────────────────────────────────────

#[component]
pub fn RenderingSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let fps_policy = RowPolicy::for_key("daemon.target_fps");
    let target_fps =
        Signal::derive(move || read_config(config, |cfg| cfg.daemon.target_fps.to_string()));
    let canvas_width =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.daemon.canvas_width)));
    let canvas_height =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.daemon.canvas_height)));
    let canvas_preset = Signal::derive(move || {
        read_config(config, |cfg| {
            canvas_preset_key(cfg.daemon.canvas_width, cfg.daemon.canvas_height)
        })
    });
    let render_acceleration = Signal::derive(move || {
        read_config(config, |cfg| {
            match cfg.effect_engine.compositor_acceleration_mode {
                hypercolor_types::config::RenderAccelerationMode::Cpu => "cpu".to_string(),
                hypercolor_types::config::RenderAccelerationMode::Auto => "auto".to_string(),
                hypercolor_types::config::RenderAccelerationMode::Gpu => "gpu".to_string(),
            }
        })
    });
    let effect_error_fallback = Signal::derive(move || {
        read_config(config, |cfg| {
            match cfg.effect_engine.effect_error_fallback {
                hypercolor_types::config::EffectErrorFallbackPolicy::None => "none".to_string(),
                hypercolor_types::config::EffectErrorFallbackPolicy::ClearZones => {
                    "clear_zones".to_string()
                }
            }
        })
    });

    let preset_options: Vec<(String, String)> = CANVAS_PRESETS
        .iter()
        .map(|(key, width, height)| {
            let default = if *key == DEFAULT_CANVAS_PRESET {
                " (default)"
            } else {
                ""
            };
            ((*key).to_owned(), format!("{width}\u{d7}{height}{default}"))
        })
        .chain(std::iter::once(("custom".to_owned(), "Custom".to_owned())))
        .collect();

    let accel_options = stored_options(&[
        ("auto", "Automatic"),
        ("gpu", "Graphics card only"),
        ("cpu", "Processor only"),
    ]);
    let fallback_options = stored_options(&[
        ("none", "Leave it in place"),
        ("clear_zones", "Take it off its zones"),
    ]);

    // Apply a preset by issuing two config writes. "custom" is a UI-only
    // sentinel — don't echo it back to the daemon.
    let apply_preset = Callback::new(move |(_, value): (String, serde_json::Value)| {
        let Some(selected) = value.as_str() else {
            return;
        };
        if selected == "custom" {
            return;
        }
        if let Some((_, w, h)) = CANVAS_PRESETS
            .iter()
            .find(|(label, _, _)| *label == selected)
        {
            on_change.run(("daemon.canvas_width".to_string(), serde_json::json!(*w)));
            on_change.run(("daemon.canvas_height".to_string(), serde_json::json!(*h)));
        }
    });

    view! {
        <SettingsSection
            id="rendering"
            title="Performance"
            icon=LuGauge
            note=installation_note("daemon")
        >
            <SettingRow
                label="Frame rate"
                description="Higher is smoother. Hypercolor slows down on its own when it can't keep up."
                policy=fps_policy
                keywords="daemon.target_fps frames per second"
            >
                // The tiers the render loop steps between.
                <Segmented
                    label="Frame rate"
                    value=target_fps
                    options=vec![("10", "10"), ("20", "20"), ("30", "30"), ("45", "45"), ("60", "60")]
                    disabled=fps_policy.locked
                    on_pick=Callback::new(move |fps: &'static str| {
                        if let Ok(fps) = fps.parse::<u32>() {
                            on_change.run(("daemon.target_fps".to_owned(), serde_json::json!(fps)));
                        }
                    })
                />
            </SettingRow>
            <AdvancedDisclosure>
                <SettingDropdown
                    label="Effect resolution"
                    description="The size effects are drawn at before they reach your lights. Bigger is smoother across large setups and takes more work."
                    key="daemon.canvas_preset"
                    policy_key="daemon.canvas_width"
                    value=canvas_preset
                    options=Signal::stored(preset_options)
                    on_change=apply_preset
                />
                <Show when=move || canvas_preset.get() == "custom">
                    <SettingNumberInput
                        label="Effect width"
                        description="How wide effects are drawn."
                        key="daemon.canvas_width"
                        value=canvas_width
                        on_change=on_change
                        min=1.0 max=MAX_CUSTOM_CANVAS_WIDTH step=1.0
                        unit="pixels"
                    />
                    <SettingNumberInput
                        label="Effect height"
                        description="How tall effects are drawn."
                        key="daemon.canvas_height"
                        value=canvas_height
                        on_change=on_change
                        min=1.0 max=MAX_CUSTOM_CANVAS_HEIGHT step=1.0
                        unit="pixels"
                    />
                </Show>
                <SettingDropdown
                    label="Blend layers with"
                    description="Automatic uses your graphics card when it can."
                    key="effect_engine.compositor_acceleration_mode"
                    value=render_acceleration
                    options=accel_options
                    on_change=on_change
                />
                <SettingDropdown
                    label="When an effect crashes"
                    description="What happens to the zones it was lighting."
                    key="effect_engine.effect_error_fallback"
                    value=effect_error_fallback
                    options=fallback_options
                    on_change=on_change
                />
            </AdvancedDisclosure>
            <SectionReset section_label="Performance" policy_key="daemon.target_fps" on_reset=Callback::new(move |()| {
                for key in &[
                    "daemon.target_fps",
                    "daemon.canvas_width", "daemon.canvas_height",
                    "effect_engine.compositor_acceleration_mode",
                    "effect_engine.effect_error_fallback",
                ] {
                    on_reset.run(key.to_string());
                }
            }) />
        </SettingsSection>
    }
}
