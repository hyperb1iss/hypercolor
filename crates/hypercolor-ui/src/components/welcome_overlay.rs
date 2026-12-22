//! First-run welcome overlay.
//!
//! One card on first launch: what Hypercolor found, what to do first, and
//! whether to start at sign in. Leaving it applies the autostart choice
//! (when the native bridge is available) and persists a marker so the
//! overlay doesn't come back.

use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::NavigateOptions;
use leptos_router::hooks::use_navigate;

use crate::app::DevicesContext;
use crate::components::modal::Modal;
use crate::components::settings_controls::{SETTINGS_BUTTON, Switch};
use crate::icons::*;
use crate::tauri_bridge::{self, PawnIoSupportStatus, smbus_support_ready};

pub const WELCOME_MARK_SRC: &str = "/assets/brand/mark-color.png";

/// Where both hardware offers are taken up. The page opens at the section.
const DISCOVERY_SETTINGS: &str = "/settings?focus=discovery";

#[component]
pub fn WelcomeOverlay() -> impl IntoView {
    let pending = LocalResource::new(tauri_bridge::is_first_run_pending);
    // Defer the native PawnIO probe until first-run actually resolves to
    // true. Without this gate the dashboard pays a per-launch
    // sc.exe-query-fan-out + WMI motherboard query just to feed an
    // overlay that won't render after onboarding has been dismissed.
    let pawnio = LocalResource::new(move || async move {
        if !matches!(pending.get(), Some(Ok(Some(true)))) {
            return Ok(None::<PawnIoSupportStatus>);
        }
        tauri_bridge::detect_pawnio_support().await
    });
    let (dismissed, set_dismissed) = signal(false);
    let (dismissing, set_dismissing) = signal(false);
    // On by default: lights that go dark after every restart are the
    // surprise. The switch is right there, and in Settings afterwards.
    let (autostart_enabled, set_autostart_enabled) = signal(true);
    let navigate = use_navigate();
    let unclaimed = crate::api::daemon_resource(move || {
        let first_run = !dismissed.get() && matches!(pending.get(), Some(Ok(Some(true))));
        async move {
            if first_run {
                crate::api::fetch_unclaimed_devices().await
            } else {
                Ok(Vec::new())
            }
        }
    });
    let device_hint = expect_context::<crate::app::WsContext>().last_device_event;
    Effect::new(move |_| {
        if !dismissed.get()
            && matches!(pending.get(), Some(Ok(Some(true))))
            && device_hint
                .get()
                .is_some_and(|hint| hint.event_type == "unclaimed_devices_changed")
        {
            unclaimed.refetch();
        }
    });

    let show = Signal::derive(move || {
        if dismissed.get() {
            return false;
        }
        matches!(pending.get(), Some(Ok(Some(true))))
    });

    // Hardware-support offer triggers only when the user is on Windows,
    // their motherboard is from a vendor we know how to drive, and the
    // SMBus broker isn't already running. Avoids steering Mac/Linux
    // users (or Windows users on non-RGB hardware) toward a flow that
    // won't help them.
    let should_offer_hardware = Signal::derive(move || match pawnio.get() {
        Some(Ok(Some(status))) => hardware_offer_visible(&status),
        _ => false,
    });

    // Each way out saves the same choices first; they differ only in where
    // they lead.
    let leave = Callback::new(move |to: Option<&'static str>| {
        let navigate = navigate.clone();
        spawn_dismiss_task(
            dismissing,
            set_dismissing,
            set_dismissed,
            autostart_enabled.get_untracked(),
            to.map(|to| {
                Box::new(move || navigate(to, NavigateOptions::default())) as Box<dyn FnOnce()>
            }),
        );
    });
    // Hardware a native driver could light is a switch away, not a bridge.
    let may_need_bridge = Signal::derive(move || {
        unclaimed.get().is_some_and(|result| {
            result.is_ok_and(|devices| devices.iter().any(|device| device.claimable_by.is_none()))
        })
    });

    view! {
        <Show when=move || show.get()>
            // Escape leaves like "Look around first" unless that is already
            // under way; the backdrop stays inert so the first-run choice is
            // always an explicit click or key.
            <Modal
                on_close=Callback::new(move |()| leave.run(None))
                label="Welcome to Hypercolor"
                dismissible=Signal::derive(move || !dismissing.get())
                close_on_backdrop=false
                container_class="fixed inset-0 z-[200] flex items-center justify-center p-4"
                backdrop_class="absolute inset-0 bg-black/75"
            >
                <div class="relative flex max-h-full w-full max-w-md flex-col overflow-hidden rounded-xl border border-edge-default bg-surface-overlay animate-enter-fade">
                    <div class="min-h-0 space-y-5 overflow-y-auto p-6 max-md:p-5">
                        <div class="flex items-center gap-3.5">
                            <img
                                src=crate::route_ui::asset_href(WELCOME_MARK_SRC)
                                alt=""
                                class="h-11 w-11 shrink-0 object-contain"
                            />
                            <div class="min-w-0">
                                <h2 class="text-lg font-semibold text-fg-primary">
                                    "Welcome to Hypercolor"
                                </h2>
                                <FoundDevices />
                            </div>
                        </div>

                        <ul class="space-y-3.5">
                            <WelcomePoint
                                icon=LuZap
                                label="Pick an effect"
                                description="Choose a look and your lights play it right away."
                            />
                            <WelcomePoint
                                icon=LuLayoutTemplate
                                label="Match your desk"
                                description="Place your devices in Studio so colors move across them the way they really sit."
                            />
                            <WelcomePoint
                                icon=LuAudioLines
                                label="Make it react"
                                description="Effects can follow your music, your screen, or your typing. Turn each one on in Settings."
                            />
                        </ul>

                        <Show when=move || may_need_bridge.get()>
                            <WelcomeOffer
                                title="Is something still dark?"
                                detail="Some of what's plugged in isn't supported by Hypercolor on its own. If it has lights, OpenRGB is a free app that may reach them, and the two work together."
                                action="Set up OpenRGB"
                                disabled=dismissing
                                on_pick=Callback::new(move |()| leave.run(Some(DISCOVERY_SETTINGS)))
                            />
                        </Show>
                        <Show when=move || should_offer_hardware.get()>
                            <WelcomeOffer
                                title="Light up your motherboard and memory"
                                detail="Windows needs one more component before Hypercolor can reach them."
                                action="Set it up"
                                disabled=dismissing
                                on_pick=Callback::new(move |()| leave.run(Some(DISCOVERY_SETTINGS)))
                            />
                        </Show>

                        <div class="flex items-start justify-between gap-4 border-t border-edge-subtle pt-4">
                            <div class="min-w-0">
                                <div class="text-sm font-medium text-fg-primary">"Start at sign in"</div>
                                <p class="mt-0.5 text-xs leading-relaxed text-fg-secondary">
                                    "Your lights come on with your computer. You can change this in Settings."
                                </p>
                            </div>
                            <Switch
                                label="Start at sign in"
                                checked=autostart_enabled
                                disabled=dismissing
                                on_toggle=Callback::new(move |()| {
                                    set_autostart_enabled.update(|on| *on = !*on);
                                })
                            />
                        </div>
                    </div>

                    <div class="flex shrink-0 flex-wrap-reverse gap-2 border-t border-edge-subtle px-6 py-4 max-md:px-5">
                        <button
                            type="button"
                            class="flex-1 whitespace-nowrap rounded-lg px-4 py-2.5 text-sm font-medium text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg-primary glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]"
                            disabled=move || dismissing.get()
                            on:click=move |_| leave.run(None)
                        >
                            "Look around first"
                        </button>
                        <button
                            type="button"
                            class="flex-1 whitespace-nowrap rounded-lg border border-accent-muted bg-accent-subtle px-4 py-2.5 text-sm font-semibold text-accent transition-colors hover:bg-accent-muted glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]"
                            disabled=move || dismissing.get()
                            on:click=move |_| leave.run(Some("/effects"))
                        >
                            {move || if dismissing.get() { "Saving\u{2026}" } else { "Pick an effect" }}
                        </button>
                    </div>
                </div>
            </Modal>
        </Show>
    }
}

fn spawn_dismiss_task(
    dismissing: ReadSignal<bool>,
    set_dismissing: WriteSignal<bool>,
    set_dismissed: WriteSignal<bool>,
    want_autostart: bool,
    after: Option<Box<dyn FnOnce() + 'static>>,
) {
    if dismissing.get_untracked() {
        return;
    }
    set_dismissing.set(true);
    leptos::task::spawn_local(async move {
        // Apply the autostart preference first so the user's choice is
        // honored even if marking the wizard complete somehow fails.
        // Best-effort: we log but don't fail the dismissal on a plugin
        // hiccup — the user can still toggle it from Settings.
        if let Err(error) = tauri_bridge::set_autostart_enabled(want_autostart).await {
            leptos::logging::warn!("welcome autostart write failed: {error}");
        }

        let result = tauri_bridge::mark_first_run_complete().await;
        set_dismissing.set(false);
        if let Err(error) = result {
            leptos::logging::warn!("mark_first_run_complete failed: {error}");
        }
        // Hide regardless. A transient bridge failure shouldn't trap
        // the user behind the overlay; next launch reappears, which is
        // acceptable.
        set_dismissed.set(true);
        if let Some(after) = after {
            after();
        }
    });
}

/// What the first scan turned up, which is the first thing a new owner wants
/// to know.
#[must_use]
pub fn found_devices_line(names: &[String]) -> String {
    match names {
        [] => "No devices found yet. Plug one in, or turn on a network light.".to_owned(),
        [only] => format!("Found your {only}."),
        [first, rest @ ..] => {
            let devices = if rest.len() == 1 { "device" } else { "devices" };
            format!("Found your {first} and {} more {devices}.", rest.len())
        }
    }
}

#[component]
fn FoundDevices() -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    view! {
        <p class="mt-0.5 text-sm leading-snug text-fg-secondary" role="status">
            {move || match devices.get() {
                Some(Ok(devices)) => found_devices_line(
                    &devices.into_iter().map(|device| device.name).collect::<Vec<_>>(),
                ),
                Some(Err(_)) => "All your lights in one place.".to_owned(),
                None => "Looking for your devices\u{2026}".to_owned(),
            }}
        </p>
    }
}

#[component]
fn WelcomePoint(
    icon: icondata_core::Icon,
    label: &'static str,
    description: &'static str,
) -> impl IntoView {
    view! {
        <li class="flex items-start gap-3">
            <span class="mt-0.5 shrink-0 text-accent">
                <Icon icon=icon width="16px" height="16px" />
            </span>
            <div class="min-w-0">
                <div class="text-sm font-medium text-fg-primary">{label}</div>
                <p class="mt-0.5 text-xs leading-relaxed text-fg-secondary">{description}</p>
            </div>
        </li>
    }
}

/// Something this machine's hardware needs before it lights up.
#[component]
fn WelcomeOffer(
    title: &'static str,
    detail: &'static str,
    action: &'static str,
    disabled: ReadSignal<bool>,
    on_pick: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="rounded-lg border border-edge-default p-3.5">
            <div class="text-sm font-medium text-fg-primary">{title}</div>
            <p class="mt-0.5 text-xs leading-relaxed text-fg-secondary">{detail}</p>
            <button
                type="button"
                class=format!("mt-2.5 {SETTINGS_BUTTON}")
                disabled=move || disabled.get()
                on:click=move |_| on_pick.run(())
            >
                {action}
            </button>
        </div>
    }
}

/// Whether the wizard should surface the "set up RGB hardware" offer
/// for the given status. Public for unit testing.
#[must_use]
pub fn hardware_offer_visible(status: &PawnIoSupportStatus) -> bool {
    if !status.platform_supported || smbus_support_ready(status) {
        return false;
    }
    status
        .motherboard
        .as_ref()
        .is_some_and(hypercolor_types::motherboard::MotherboardInfo::is_likely_rgb_capable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tauri_bridge::{PawnIoModuleStatus, ServiceSupportStatus};

    fn windows_status() -> PawnIoSupportStatus {
        PawnIoSupportStatus {
            platform_supported: true,
            pawnio_home: None,
            pawnio_runtime_installed: false,
            pawnio_service: ServiceSupportStatus {
                installed: false,
                state: None,
            },
            smbus_service: ServiceSupportStatus {
                installed: false,
                state: None,
            },
            bundled_asset_root: None,
            helper_script: None,
            broker_executable: None,
            bundled_installer_available: true,
            bundled_modules: vec![PawnIoModuleStatus {
                name: "SmbusI801.bin".to_string(),
                bundled: true,
            }],
            install_available: true,
            motherboard: Some(hypercolor_types::motherboard::MotherboardInfo {
                manufacturer: "ASUSTeK COMPUTER INC.".to_string(),
                product: "ROG STRIX X670E-E".to_string(),
                version: None,
            }),
        }
    }

    #[test]
    fn the_first_line_names_what_was_found() {
        let names = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        assert_eq!(
            found_devices_line(&names(&["Huntsman V2"])),
            "Found your Huntsman V2."
        );
        assert_eq!(
            found_devices_line(&names(&["Huntsman V2", "Desk Strip"])),
            "Found your Huntsman V2 and 1 more device."
        );
        assert_eq!(
            found_devices_line(&names(&["Huntsman V2", "Desk Strip", "Fan Hub"])),
            "Found your Huntsman V2 and 2 more devices."
        );
        assert!(found_devices_line(&[]).starts_with("No devices found yet."));
    }

    #[test]
    fn offer_visible_on_windows_with_rgb_board_and_no_smbus() {
        assert!(hardware_offer_visible(&windows_status()));
    }

    #[test]
    fn offer_hidden_when_smbus_already_running() {
        let mut status = windows_status();
        status.pawnio_runtime_installed = true;
        status.smbus_service.installed = true;
        status.smbus_service.state = Some("RUNNING".to_string());
        assert!(!hardware_offer_visible(&status));
    }

    #[test]
    fn offer_hidden_when_motherboard_is_not_rgb_capable() {
        let mut status = windows_status();
        status.motherboard = Some(hypercolor_types::motherboard::MotherboardInfo {
            manufacturer: "Dell Inc.".to_string(),
            product: "OptiPlex 7090".to_string(),
            version: None,
        });
        assert!(!hardware_offer_visible(&status));
    }

    #[test]
    fn offer_hidden_when_motherboard_unknown() {
        let mut status = windows_status();
        status.motherboard = None;
        assert!(!hardware_offer_visible(&status));
    }

    #[test]
    fn offer_hidden_on_unsupported_platform() {
        let mut status = windows_status();
        status.platform_supported = false;
        assert!(!hardware_offer_visible(&status));
    }

    #[test]
    fn welcome_mark_asset_is_bundled_by_trunk() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let asset_path = WELCOME_MARK_SRC.trim_start_matches('/');

        assert!(
            manifest_dir.join(asset_path).is_file(),
            "welcome mark asset should exist under the UI assets directory"
        );
        assert!(
            include_str!("../../index.html").contains(r#"rel="copy-dir" href="assets""#),
            "Trunk should copy UI assets into dist for bundled app builds"
        );
    }
}
