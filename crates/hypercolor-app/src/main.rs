//! Hypercolor App — unified native desktop front door.
//!
//! Owns the Tauri window, tray, daemon supervision, single-instance guard,
//! autostart registration, and bundle resource wiring.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::{Manager, WebviewUrl, webview::WebviewWindowBuilder};

fn maybe_open_devtools<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    #[cfg(debug_assertions)]
    window.open_devtools();

    #[cfg(not(debug_assertions))]
    let _ = window;
}

fn autostart_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    let builder = tauri_plugin_autostart::Builder::new()
        .app_name(hypercolor_macos_owner::MACOS_APP_PRODUCT_NAME)
        .arg("--minimized");
    #[cfg(target_os = "macos")]
    let builder = builder.macos_launcher(tauri_plugin_autostart::MacosLauncher::LaunchAgent);
    builder.build()
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    hypercolor_app::linux_webkit::reexec_with_webkit_env_if_needed()?;

    let _log_guard = hypercolor_app::logging::init()?;

    let cli = hypercolor_app::cli::AppArgs::parse_env();
    if cli.quit {
        tracing::info!("quit requested with no running app instance");
        return Ok(());
    }

    let daemon_url = hypercolor_app::daemon_base_url();

    tracing::info!("launching Hypercolor app shell");

    let builder = tauri::Builder::default()
        .manage(hypercolor_app::supervisor::SupervisorState::default())
        .manage(hypercolor_app::supervisor::openrgb::OpenRgbSupervisor::default())
        .manage(hypercolor_app::tray::TrayRuntime::default())
        .manage(hypercolor_app::window::WindowBackground::default())
        .invoke_handler(tauri::generate_handler![
            hypercolor_app::first_run::is_first_run_pending,
            hypercolor_app::first_run::mark_first_run_complete,
            hypercolor_app::first_run::reset_first_run,
            hypercolor_app::ownership::choose_daemon_owner,
            hypercolor_app::ownership::execute_macos_daemon_owner_offline_remedy,
            hypercolor_app::ownership::macos_daemon_owner_offline_status,
            hypercolor_app::macos_update::macos_app_startup_hold,
            hypercolor_app::ownership::restart_macos_capture_owner,
            hypercolor_app::support::detect_pawnio_support,
            hypercolor_app::support::detect_daemon_launcher,
            hypercolor_app::supervisor::openrgb::detect_openrgb,
            hypercolor_app::supervisor::openrgb::start_openrgb,
            hypercolor_app::supervisor::openrgb::stop_openrgb,
            hypercolor_app::supervisor::openrgb::openrgb_install_hints,
            hypercolor_app::support::launch_pawnio_helper,
            hypercolor_app::support::repair_smbus_service,
            hypercolor_app::window::open_external_url,
            hypercolor_app::window::open_macos_system_settings,
            hypercolor_app::supervisor::get_verified_daemon_connection
        ])
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let forwarded = hypercolor_app::cli::AppArgs::parse(args);
            if forwarded.quit {
                tracing::info!("quit requested by forwarded app invocation");
                app.exit(0);
            } else if let Err(error) = hypercolor_app::window::show_main(app) {
                tracing::warn!(%error, "failed to show main window from forwarded invocation");
            }
        }));
    // Autostart records this executable's path, which a translocated copy
    // loses when it exits, so that copy never gets the plugin that writes it.
    let builder = if hypercolor_app::macos_update::launched_translocated() {
        tracing::warn!("macOS translocated this copy of the app; autostart stays off");
        builder
    } else {
        builder.plugin(autostart_plugin())
    };

    builder
        .setup(move |app| {
            hypercolor_app::autostart::keep_on_the_launcher();
            let adoption = hypercolor_app::macos_update::prepare_adoption();
            hypercolor_app::macos_update::serve_app_control(app.handle());
            hypercolor_app::windows_update::follow_update_service(app.handle());
            let control_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) =
                    hypercolor_app::supervisor::openrgb_control::serve(control_app).await
                {
                    tracing::warn!(%error, "OpenRGB CLI control unavailable");
                }
            });
            let url: url::Url = daemon_url
                .parse()
                .expect("HYPERCOLOR_URL must be a valid URL");

            tracing::info!("creating bundled webview window");

            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("Hypercolor")
                    .inner_size(1200.0, 800.0)
                    .min_inner_size(800.0, 500.0)
                    // Left to itself, Windows steps each new window further
                    // down until its lower edge sits behind the taskbar.
                    .prevent_overflow()
                    .center()
                    .initialization_script(hypercolor_app::window::visibility_state_script(
                        !cli.start_minimized,
                    ))
                    .on_new_window(hypercolor_app::window::open_new_window_in_system_browser)
                    .on_page_load(|window, payload| {
                        hypercolor_app::window::sync_loaded_page(&window, &payload);
                    })
                    .on_navigation(|url| {
                        let trusted = hypercolor_app::window::navigation_is_trusted(url);
                        if !trusted {
                            tracing::warn!(%url, "blocked untrusted navigation in the app webview");
                        }
                        trusted
                    })
                    .visible(!cli.start_minimized)
                    .build()?;

            maybe_open_devtools(&window);
            // A window that starts hidden (the autostart launch) is already
            // in the background, and WebView2 should trim for it like any
            // hidden window.
            if cli.start_minimized {
                hypercolor_app::window::set_backgrounded(&window, true);
            }

            tracing::info!("window created");

            hypercolor_app::tray::register(app.handle())?;
            tracing::info!("tray icon registered");

            hypercolor_app::macos_update::start_supervision(app.handle(), url.clone(), adoption)?;
            tracing::info!("daemon supervisor started");

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(false) = event
                && let Some(webview_window) = window.app_handle().get_webview_window(window.label())
                && let Err(error) =
                    hypercolor_app::window::release_webview_secure_input(&webview_window)
            {
                tracing::warn!(
                    %error,
                    label = %window.label(),
                    "failed to release webview secure input"
                );
            }
            if let tauri::WindowEvent::Resized(_) = event
                && let Err(error) = hypercolor_app::window::follow_minimized(window)
            {
                tracing::warn!(%error, label = %window.label(), "failed to follow minimize state");
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                tracing::info!(label = %window.label(), "hiding window instead of closing");
                if let Err(error) = hypercolor_app::window::hide(window) {
                    tracing::warn!(%error, label = %window.label(), "failed to hide window");
                }
                api.prevent_close();
            }
        })
        .build(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("tauri build error: {e}"))?
        .run(|app_handle, event| {
            // Closing the window only hides it, and macOS leaves bringing it
            // back to the app: a click on the Dock icon, or opening the app
            // again from Finder or Spotlight, arrives here.
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Reopen { .. })
                && let Err(error) = hypercolor_app::window::show_main(app_handle)
            {
                tracing::warn!(%error, "failed to show main window when the app was reopened");
            }
            // app.exit() terminates without unwinding, so the managed
            // daemon must be reaped here, while the process still lives.
            if matches!(event, tauri::RunEvent::Exit) {
                app_handle
                    .state::<hypercolor_app::supervisor::SupervisorState>()
                    .terminate_managed_daemon_for_exit();
                app_handle
                    .state::<hypercolor_app::supervisor::openrgb::OpenRgbSupervisor>()
                    .terminate_managed_for_exit();
            }
        });

    Ok(())
}
