//! Native tray integration for the unified desktop app.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
};

use tauri::{
    AppHandle, Manager, Runtime,
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    daemon_client::DaemonClient,
    state::{AppState, DaemonMessage, TrayCommand},
    supervisor::{SupervisorFailure, SupervisorState},
    window,
};

pub mod actions;
pub mod icons;
pub mod menu;

const TRAY_ID: &str = "main";

/// Shared native tray state managed by Tauri.
#[derive(Clone, Default)]
pub struct TrayRuntime {
    command_tx: Arc<Mutex<Option<UnboundedSender<TrayCommand>>>>,
    last_state: Arc<Mutex<AppState>>,
}

impl TrayRuntime {
    fn remember_state(&self, state: &AppState) {
        state.clone_into(
            &mut self
                .last_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    fn last_state(&self) -> AppState {
        self.last_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Attach the daemon command sender used by native menu events.
    pub fn set_command_sender(&self, command_tx: UnboundedSender<TrayCommand>) {
        *self.command_guard() = Some(command_tx);
    }

    /// Dispatch a daemon command from a native menu event.
    ///
    /// # Errors
    ///
    /// Returns an error if the daemon client has not started or its command
    /// channel has closed.
    pub fn dispatch_command(&self, command: TrayCommand) -> anyhow::Result<()> {
        let Some(command_tx) = self.command_guard().as_ref().cloned() else {
            anyhow::bail!("daemon client command channel is not ready");
        };
        command_tx
            .send(command)
            .map_err(|_| anyhow::anyhow!("daemon client command channel is closed"))
    }

    fn command_guard(&self) -> MutexGuard<'_, Option<UnboundedSender<TrayCommand>>> {
        self.command_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Register the native tray icon and its event handlers.
///
/// # Errors
///
/// Returns a Tauri error if native tray or menu construction fails.
pub fn register<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<TrayIcon<R>> {
    let state = AppState::disconnected();
    let failure = supervisor_failure(app);
    let tray_menu = menu::build_menu(app, &state, failure.is_some())?;
    let icon = icons::icon_state_for_with_supervisor(&state, failure.is_some());

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip_text(&state, failure.as_ref()))
        .icon(icons::build_icon(icon))
        .icon_as_template(icons::is_template(icon))
        .menu(&tray_menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(handle_menu_event)
        .on_tray_icon_event(handle_tray_event)
        .build(app)?;

    if let Some(supervisor) = app.try_state::<SupervisorState>() {
        let refresh_app = app.clone();
        supervisor
            .inner()
            .install_status_listener(move || schedule_refresh(&refresh_app));
    }
    start_daemon_client(app);

    Ok(tray)
}

fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, event: tauri::menu::MenuEvent) {
    let id = event.id().as_ref();

    let Some(action) = menu::action_for_menu_id(id) else {
        return;
    };

    if let Err(error) = run_menu_action(app, action) {
        tracing::warn!(%error, id, "failed to handle tray menu action");
    }
}

fn handle_tray_event<R: Runtime>(tray: &TrayIcon<R>, event: TrayIconEvent) {
    if should_toggle_window(&event)
        && let Err(error) = window::toggle_main(tray.app_handle())
    {
        tracing::warn!(%error, "failed to toggle main window from tray");
    }
}

fn run_menu_action<R: Runtime>(app: &AppHandle<R>, action: menu::MenuAction) -> anyhow::Result<()> {
    match actions::target_for_action(&action) {
        actions::ActionTarget::ShowWindow => window::show_main(app)?,
        actions::ActionTarget::OpenWebUi(url) => {
            open::that_detached(url)?;
        }
        actions::ActionTarget::OpenDirectory(path) => {
            open_or_create_dir(&path)?;
        }
        actions::ActionTarget::ExportDiagnostics => match crate::diagnostics::export_to_desktop() {
            Ok(zip_path) => {
                tracing::info!(path = %zip_path.display(), "diagnostics bundle exported");
                let _ = open::that_detached(zip_path.parent().unwrap_or(&zip_path));
            }
            Err(error) => {
                tracing::warn!(%error, "diagnostics export failed");
            }
        },
        actions::ActionTarget::ShowSettings => window::show_settings(app)?,
        actions::ActionTarget::RetryDaemon => {
            if !crate::supervisor::retry(app)? {
                tracing::info!("daemon retry requested with no supervisor failure to clear");
            }
        }
        actions::ActionTarget::Quit => app.exit(0),
        actions::ActionTarget::DaemonCommand(command) => {
            app.state::<TrayRuntime>()
                .inner()
                .dispatch_command(command)?;
        }
    }
    Ok(())
}

fn start_daemon_client<R: Runtime>(app: &AppHandle<R>) {
    let (message_tx, message_rx) = mpsc::channel::<DaemonMessage>();
    let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel::<TrayCommand>();

    app.state::<TrayRuntime>()
        .inner()
        .set_command_sender(command_tx);

    tauri::async_runtime::spawn(async move {
        match DaemonClient::new(message_tx) {
            Ok(mut client) => client.run(command_rx).await,
            Err(error) => tracing::error!(%error, "Cannot start the tray client"),
        }
    });

    start_message_pump(app.clone(), message_rx);
}

fn start_message_pump<R: Runtime>(app: AppHandle<R>, message_rx: mpsc::Receiver<DaemonMessage>) {
    let spawn_result = thread::Builder::new()
        .name("hypercolor-app-tray-state".to_owned())
        .spawn(move || {
            let mut state = AppState::disconnected();
            for message in message_rx {
                state.apply_daemon_message(message);
                app.state::<TrayRuntime>().inner().remember_state(&state);
                let snapshot = state.clone();
                let app_handle = app.clone();
                if let Err(error) = app.run_on_main_thread(move || {
                    if let Err(error) = refresh_tray(&app_handle, &snapshot) {
                        tracing::warn!(%error, "failed to refresh tray state");
                    }
                }) {
                    tracing::warn!(%error, "failed to schedule tray refresh");
                }
            }
        });

    if let Err(error) = spawn_result {
        tracing::warn!(%error, "failed to start tray state thread");
    }
}

fn refresh_tray<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };

    let failure = supervisor_failure(app);
    let tray_menu = menu::build_menu(app, state, failure.is_some())?;
    let icon = icons::icon_state_for_with_supervisor(state, failure.is_some());
    tray.set_menu(Some(tray_menu))?;
    tray.set_icon_with_as_template(Some(icons::build_icon(icon)), icons::is_template(icon))?;
    tray.set_tooltip(Some(tooltip_text(state, failure.as_ref())))?;
    Ok(())
}

/// Refresh the tray from the last daemon state when the supervisor's
/// failure latch changes, instead of waiting for the next daemon message.
fn schedule_refresh<R: Runtime>(app: &AppHandle<R>) {
    let refresh_app = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        let state = refresh_app.state::<TrayRuntime>().inner().last_state();
        if let Err(error) = refresh_tray(&refresh_app, &state) {
            tracing::warn!(%error, "failed to refresh tray after supervisor change");
        }
    }) {
        tracing::warn!(%error, "failed to schedule tray refresh after supervisor change");
    }
}

/// Read why the supervisor gave up through the Tauri-managed
/// `SupervisorState`. Returns `None` while it is still supervising, or if
/// the state isn't yet registered (early startup before `setup` finishes).
fn supervisor_failure<R: Runtime>(app: &AppHandle<R>) -> Option<SupervisorFailure> {
    app.try_state::<SupervisorState>()
        .and_then(|state| state.inner().supervisor_failure())
}

/// Tray tooltip for the current daemon state and supervisor failure.
///
/// A supervisor failure wins, and names the startup phase the daemon was
/// last in so a bug report points at the slow step.
#[must_use]
pub fn tooltip_text(state: &AppState, failure: Option<&SupervisorFailure>) -> String {
    match failure {
        Some(SupervisorFailure {
            startup_phase: Some(phase),
            ..
        }) => format!(
            "Hypercolor couldn't start (stopped at: {}). Choose Restart Hypercolor to try again.",
            phase.as_str().replace('_', " ")
        ),
        Some(_) => "Hypercolor stopped. Choose Restart Hypercolor to try again.".to_owned(),
        None => tooltip_for(state),
    }
}

fn open_or_create_dir(path: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(path)?;
    open::that_detached(path)?;
    Ok(())
}

fn should_toggle_window(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

fn tooltip_for(state: &AppState) -> String {
    if state.connected {
        let effect_label = state
            .active_effect
            .as_ref()
            .map_or("No effect", |effect| effect.name.as_str());
        match &state.active_scene_name {
            Some(scene) if state.scene_snapshot_locked => {
                format!("Hypercolor - {effect_label} [{scene} snap]")
            }
            Some(scene) => format!("Hypercolor - {effect_label} [{scene}]"),
            None => format!("Hypercolor - {effect_label}"),
        }
    } else {
        "Hypercolor - Disconnected".to_owned()
    }
}
