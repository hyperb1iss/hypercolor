//! App — the central coordinator and main event loop.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::ExecutableCommand;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use hypercolor_types::api::scene::PatchControlsRequest;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::layout::Rect;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::action::Action;
use crate::chrome::Chrome;
use crate::client::rest::DaemonClient;
use crate::client::rest::ZONE_WRITE_TIMEOUT;
use crate::component::Component;
use crate::event::{Event, EventReader};
use crate::motion::{MotionSensitivity, MotionSystem};
use crate::preview::PreviewManager;
use crate::scene_picker::{ScenePicker, ScenePickerAction};
use crate::screen::ScreenId;
use crate::state::{
    AppState, CanvasFrame, ConnectionStatus, ControlValue, Notification, NotificationLevel,
    PreviewSource, PreviewTarget, SceneFence, SimulatedDisplay, is_led_zone,
    scene_has_multiple_led_zones, set_zone_effect_control, step_zone_brightness, zone_effect_layer,
};
use crate::theme;
use crate::theme_picker::ThemePicker;
use crate::zone_brightness::{Settled, ZONE_BRIGHTNESS_SEND_WINDOW, ZoneBrightnessQueue};
use opaline::widgets::ThemeSelectorAction;
use ratatui_image::picker::Picker;

const SIMULATOR_LIST_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const SIMULATOR_FRAME_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

/// Top-level application that owns all screens and drives the event loop.
pub struct App {
    /// The currently active screen.
    active_screen: ScreenId,
    /// The previously active screen (for `GoBack`).
    previous_screen: Option<ScreenId>,
    /// All registered screens, keyed by ID.
    screens: HashMap<ScreenId, Box<dyn Component>>,
    /// Stable screen order for chrome and help overlays.
    available_screens: Vec<ScreenId>,
    /// Persistent chrome (title bar, LED strip, nav, audio, status).
    chrome: Chrome,
    /// Shared state accessible by all components.
    state: AppState,
    /// Lifecycle flags for the event loop and idle effects.
    lifecycle: LifecycleState,
    /// UI flags for overlays, redraws, and fullscreen mode.
    view: ViewState,
    /// Cached preview routing state for simulator inspection.
    simulator_preview: SimulatorPreviewState,
    /// Latest live canvas frame from the daemon WebSocket.
    latest_canvas_frame: Option<Arc<CanvasFrame>>,
    /// Active live theme picker, when modal is open.
    theme_picker: Option<ThemePicker>,
    /// Active scene picker, when modal is open.
    scene_picker: Option<ScenePicker>,
    /// Motion effects engine (tachyonfx-backed).
    motion: MotionSystem,
    /// Live preview transport manager.
    preview: PreviewManager,
    /// Last rendered frame area, cached so action handlers can scope effects.
    last_frame_area: Rect,
    /// Last user input or significant state event, used to trigger the idle
    /// breathing effect after a period of inactivity.
    last_activity: Instant,
    /// Current notification (auto-dismisses).
    notification: Option<(Notification, Instant)>,
    /// Action sender (cloned to components and bridge).
    action_tx: mpsc::UnboundedSender<Action>,
    /// Action receiver (drained each frame).
    action_rx: mpsc::UnboundedReceiver<Action>,
    /// Zone brightness writes coalesced from key repeats.
    zone_brightness: ZoneBrightnessQueue,
    /// What the live preview follows, published to the data bridge so the
    /// WebSocket subscription tracks the scene and the zone target.
    preview_target_tx: watch::Sender<PreviewTarget>,
    /// REST client for sending commands to the daemon.
    client: DaemonClient,
    /// Cancellation token for the data bridge.
    data_cancel: CancellationToken,
    /// Daemon host.
    host: String,
    /// Daemon port.
    port: u16,
    /// API key for authenticated daemon connections.
    api_key: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct LifecycleState {
    running: bool,
    idle_active: bool,
}

#[derive(Debug, Clone, Copy)]
struct ViewState {
    help_visible: bool,
    fullscreen_preview: bool,
    render_dirty: bool,
}

#[derive(Debug, Clone, Default)]
struct SimulatorPreviewState {
    source: PreviewSource,
    simulators: Vec<SimulatedDisplay>,
    latest_frame: Option<Arc<CanvasFrame>>,
    latest_frame_id: Option<String>,
    list_requested_at: Option<Instant>,
    frame_requested_at: Option<(String, Instant)>,
}

impl App {
    /// Create a new app targeting the given daemon.
    pub fn new(host: String, port: u16, api_key: Option<String>) -> Self {
        let (action_tx, action_rx) = mpsc::unbounded_channel();
        let screen_defs = crate::views::create_screens();
        let available_screens = screen_defs.iter().map(|(id, _)| *id).collect();
        let screens = screen_defs.into_iter().collect();

        let client = DaemonClient::new(&host, port, api_key.as_deref());

        // Query the terminal for the best graphics protocol BEFORE entering
        // raw/alternate-screen mode. Falls back to halfblocks on any failure
        // (test environments, dumb terminals, missing capabilities).
        let picker = Picker::from_query_stdio().unwrap_or_else(|e| {
            tracing::info!("graphics protocol query failed, using halfblocks: {e}");
            Picker::halfblocks()
        });
        tracing::info!(
            "image protocol: {:?} font_size: {:?}",
            picker.protocol_type(),
            picker.font_size()
        );

        Self {
            active_screen: ScreenId::Dashboard,
            previous_screen: None,
            screens,
            available_screens,
            chrome: Chrome::new(),
            state: AppState {
                show_donate: crate::theme_picker::load_config().show_donate,
                ..AppState::default()
            },
            lifecycle: LifecycleState {
                running: true,
                idle_active: false,
            },
            view: ViewState {
                help_visible: false,
                fullscreen_preview: false,
                render_dirty: true,
            },
            simulator_preview: SimulatorPreviewState::default(),
            latest_canvas_frame: None,
            theme_picker: None,
            scene_picker: None,
            motion: MotionSystem::new(MotionSensitivity::resolve(MotionSensitivity::Full)),
            preview: PreviewManager::new(picker),
            last_frame_area: Rect::new(0, 0, 80, 24),
            last_activity: Instant::now(),
            notification: None,
            action_tx,
            action_rx,
            zone_brightness: ZoneBrightnessQueue::default(),
            preview_target_tx: watch::Sender::new(PreviewTarget::SceneCanvas),
            client,
            data_cancel: CancellationToken::new(),
            host,
            port,
            api_key,
        }
    }

    /// Run the main event loop.
    pub async fn run(&mut self) -> Result<()> {
        // Initialize terminal
        let mut terminal = ratatui::init();
        crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;

        // Initialize all screens
        for screen in self.screens.values_mut() {
            screen.init(self.action_tx.clone())?;
        }
        if let Some(screen) = self.screens.get_mut(&self.active_screen) {
            screen.set_focused(true);
        }

        // Install the persistent title bar shimmer effect. Brand area is
        // computed from the first row of the terminal — the title bar
        // always renders at y=0 and the brand always starts at column 1.
        let initial_size = terminal
            .size()
            .unwrap_or_else(|_| ratatui::layout::Size::new(80, 24));
        let title_area = Rect::new(0, 0, initial_size.width, 1);
        let brand_area = crate::chrome::TitleBar::brand_area(title_area);
        if brand_area.width > 0 {
            self.motion.trigger(
                crate::motion::MotionKey::TitleShimmer,
                crate::motion::catalog::title_shimmer(brand_area, self.motion.sensitivity()),
            );
        }

        // Spawn data bridge
        let bridge_tx = self.action_tx.clone();
        let bridge_cancel = self.data_cancel.clone();
        let bridge_host = self.host.clone();
        let bridge_port = self.port;
        let bridge_api_key = self.api_key.clone();
        let bridge_preview_target = self.preview_target_tx.subscribe();
        tokio::spawn(async move {
            crate::bridge::spawn_data_bridge(
                bridge_host,
                bridge_port,
                bridge_api_key,
                bridge_tx,
                bridge_preview_target,
                bridge_cancel,
            )
            .await;
        });

        // Event reader: 250ms tick, ~15 FPS render
        // 250ms data tick, 16ms (~60 FPS) render — smooth motion for tachyonfx
        let mut events = EventReader::new(Duration::from_millis(250), Duration::from_millis(16));

        tracing::info!("TUI event loop started");

        while self.lifecycle.running {
            let Some(event) = events.next().await else {
                break;
            };
            let mut render_requested = matches!(event, Event::Render);

            // Map event → action
            match event {
                Event::Key(key) => {
                    self.bump_activity();
                    if let Some(action) = self.handle_key_event(key) {
                        let _ = self.action_tx.send(action);
                    }
                }
                Event::Mouse(mouse) => {
                    self.bump_activity();
                    if let Some(action) = self.handle_mouse_event(mouse) {
                        let _ = self.action_tx.send(action);
                    }
                }
                Event::Resize(w, h) => {
                    self.bump_activity();
                    let _ = self.action_tx.send(Action::Resize(w, h));
                }
                Event::Tick => {
                    let _ = self.action_tx.send(Action::Tick);
                }
                Event::Render => {}
            }

            self.view.render_dirty |= self.preview.drain_resize_results();

            // Drain and process all queued actions
            let mut latest_canvas_frame = None;
            let mut latest_spectrum = None;
            while let Ok(action) = self.action_rx.try_recv() {
                if let Action::Render = action {
                    render_requested = true;
                    self.view.render_dirty = true;
                    continue;
                }

                if let Action::CanvasFrameReceived(frame) = action {
                    latest_canvas_frame = Some(frame);
                    continue;
                }

                if let Action::SpectrumUpdated(snapshot) = action {
                    latest_spectrum = Some(snapshot);
                    continue;
                }

                self.process_action(&action);
                self.view.render_dirty = true;
            }

            // Held brightness keys go out here, at most one write per zone
            // per send window, however fast the terminal repeats them.
            self.flush_zone_brightness();

            // A scene update or a zone cycle can move the preview. A frame
            // held back from this drain then belongs to the old target.
            if self.sync_preview_target() {
                latest_canvas_frame = None;
            }

            if let Some(snapshot) = latest_spectrum {
                self.process_action(&Action::SpectrumUpdated(snapshot));
                if !self.view.fullscreen_preview {
                    self.view.render_dirty = true;
                }
            }

            if let Some(frame) = latest_canvas_frame {
                self.process_action(&Action::CanvasFrameReceived(frame));
                if !self.view.fullscreen_preview {
                    self.view.render_dirty = true;
                }
            }

            if self.view.render_dirty
                || (render_requested && !self.view.fullscreen_preview && self.motion.is_active())
            {
                self.view.render_dirty |= self.preview.drain_resize_results();
                self.draw_terminal(&mut terminal)?;
                self.view.render_dirty = false;
            }
        }

        // Cleanup
        self.data_cancel.cancel();
        events.stop();
        self.preview.shutdown();
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
        ratatui::restore();
        tracing::info!("TUI event loop ended");
        Ok(())
    }

    fn draw_terminal(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let draw_started = Instant::now();
        let sync_started = match terminal
            .backend_mut()
            .execute(BeginSynchronizedUpdate)
            .map(|_| ())
        {
            Ok(()) => true,
            Err(error) => {
                tracing::debug!("sync update unavailable, drawing without it: {error}");
                false
            }
        };

        let draw_result = terminal.draw(|frame| self.render(frame)).map(|_| ());
        if !sync_started {
            self.preview.note_draw_duration(draw_started.elapsed());
            return draw_result.map_err(Into::into);
        }

        let result = match terminal
            .backend_mut()
            .execute(EndSynchronizedUpdate)
            .map(|_| ())
        {
            Ok(()) => draw_result.map_err(Into::into),
            Err(error) => match draw_result {
                Ok(()) => Err(error.into()),
                Err(draw_error) => {
                    tracing::debug!("failed to end sync update after draw error: {error}");
                    Err(draw_error.into())
                }
            },
        };
        self.preview.note_draw_duration(draw_started.elapsed());
        result
    }

    /// Reset the idle timer and cancel the breathing effect if it's running.
    fn bump_activity(&mut self) {
        self.last_activity = Instant::now();
        if self.lifecycle.idle_active {
            self.motion.cancel(crate::motion::MotionKey::IdleBreathing);
            self.lifecycle.idle_active = false;
        }
    }

    /// Check the idle threshold and start the breathing effect if exceeded.
    fn check_idle(&mut self) {
        // 10s idle → start breathing
        const IDLE_THRESHOLD: std::time::Duration = std::time::Duration::from_secs(10);
        if !self.lifecycle.idle_active && self.last_activity.elapsed() >= IDLE_THRESHOLD {
            self.motion.trigger(
                crate::motion::MotionKey::IdleBreathing,
                crate::motion::catalog::idle_breathing(
                    self.last_frame_area,
                    self.motion.sensitivity(),
                ),
            );
            self.lifecycle.idle_active = true;
        }
    }

    /// Handle a key event, returning an action to dispatch.
    fn handle_key_event(&mut self, key: KeyEvent) -> Option<Action> {
        // Terminals repeat only the last key pressed, so any other key
        // means a held brightness key was let go.
        if !matches!(key.code, KeyCode::Char('{' | '}')) {
            self.zone_brightness.release();
        }
        let zone_brightness = self.state.has_zone_brightness();

        // Theme picker captures all keys when open
        if let Some(picker) = self.theme_picker.as_mut() {
            match picker.handle_key(key) {
                ThemeSelectorAction::Select(name) => {
                    if let Err(e) = crate::theme_picker::save_theme(&name) {
                        tracing::warn!("failed to persist theme: {e}");
                    }
                    self.theme_picker = None;
                    return Some(Action::Notify(Notification {
                        message: format!("Theme: {name}"),
                        level: NotificationLevel::Success,
                    }));
                }
                ThemeSelectorAction::Cancel => {
                    self.theme_picker = None;
                    return None;
                }
                _ => return None,
            }
        }

        // Scene picker captures all keys when open
        if let Some(picker) = self.scene_picker.as_mut() {
            let result = picker.handle_key(key);
            return self.resolve_scene_picker(result);
        }

        if self.view.fullscreen_preview {
            return match key.code {
                KeyCode::Esc | KeyCode::Char('z' | 'Z') => Some(Action::ToggleFullscreenPreview),
                KeyCode::Char('q') => Some(Action::Quit),
                code => zone_key_action(code, zone_brightness),
            };
        }

        if self.view.help_visible {
            return match key.code {
                KeyCode::Esc | KeyCode::Char('?') => Some(Action::ToggleHelp),
                _ => None,
            };
        }

        // Text-entry mode: the active screen is consuming raw characters
        // (search, color picker). Global keybindings would eat letters —
        // 'q' would quit mid-word — so delegate everything to the screen.
        if self
            .screens
            .get(&self.active_screen)
            .is_some_and(|screen| screen.captures_input())
        {
            return self
                .screens
                .get_mut(&self.active_screen)
                .and_then(|screen| screen.handle_key_event(key).ok().flatten());
        }

        // Global keybindings (always active)
        match key.code {
            KeyCode::Char('q') => return Some(Action::Quit),
            KeyCode::Char('?') => return Some(Action::ToggleHelp),
            KeyCode::Char('$') => return Some(Action::OpenDonate),
            KeyCode::Char('T' | 't') => return Some(Action::ToggleThemePicker),
            KeyCode::Char('M' | 'm') => return Some(Action::CycleMotionSensitivity),
            KeyCode::Char('Z' | 'z') => return Some(Action::ToggleFullscreenPreview),
            KeyCode::Char('C' | 'c') => return Some(Action::ToggleScenePicker),
            KeyCode::Char('[' | ']' | '{' | '}') => {
                if let Some(action) = zone_key_action(key.code, zone_brightness) {
                    return Some(action);
                }
            }
            KeyCode::Char(c) if c.is_ascii_alphabetic() => {
                if let Some(screen) = ScreenId::from_key(c)
                    && self.screens.contains_key(&screen)
                    && screen != self.active_screen
                {
                    return Some(Action::SwitchScreen(screen));
                }
            }
            KeyCode::Esc => {
                if self.view.help_visible {
                    return Some(Action::ToggleHelp);
                }
                return Some(Action::GoBack);
            }
            _ => {}
        }

        // Delegate to active screen
        if let Some(screen) = self.screens.get_mut(&self.active_screen)
            && let Ok(Some(action)) = screen.handle_key_event(key)
        {
            return Some(action);
        }

        None
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Option<Action> {
        if self.view.fullscreen_preview {
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {
                    Some(Action::ToggleFullscreenPreview)
                }
                _ => None,
            };
        }

        if self.theme_picker.is_some() {
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Right) => Some(Action::ToggleThemePicker),
                _ => None,
            };
        }

        if let Some(picker) = self.scene_picker.as_mut() {
            let result = picker.handle_mouse(mouse);
            return self.resolve_scene_picker(result);
        }

        if self.view.help_visible {
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {
                    Some(Action::ToggleHelp)
                }
                _ => None,
            };
        }

        if let Some(action) = self.handle_chrome_mouse_event(mouse) {
            return Some(action);
        }

        self.screens
            .get_mut(&self.active_screen)
            .and_then(|screen| screen.handle_mouse_event(mouse).ok().flatten())
    }

    fn handle_chrome_mouse_event(&self, mouse: MouseEvent) -> Option<Action> {
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return None;
        }

        let hit = crate::chrome::StatusBar::hit_test(
            self.status_bar_area(),
            mouse.column,
            mouse.row,
            self.active_screen,
            self.available_screens(),
            self.state.show_donate,
        )?;

        match hit {
            crate::chrome::StatusBarHit::Screen(screen) => Some(Action::SwitchScreen(screen)),
            crate::chrome::StatusBarHit::Sponsor => Some(Action::OpenDonate),
            crate::chrome::StatusBarHit::Help => Some(Action::ToggleHelp),
        }
    }

    /// Translate a scene-picker result into an app action, closing the
    /// picker on anything other than internal navigation.
    fn resolve_scene_picker(&mut self, result: ScenePickerAction) -> Option<Action> {
        match result {
            ScenePickerAction::None => None,
            ScenePickerAction::Close => {
                self.scene_picker = None;
                None
            }
            ScenePickerAction::Activate(scene_id) => {
                self.scene_picker = None;
                Some(Action::ActivateScene(scene_id))
            }
            ScenePickerAction::ReturnToDefault => {
                self.scene_picker = None;
                Some(Action::ReturnToDefaultScene)
            }
        }
    }

    fn status_bar_area(&self) -> Rect {
        let area = self.last_frame_area;
        if area.height == 0 {
            return Rect::default();
        }
        Rect::new(
            area.x,
            area.y + area.height.saturating_sub(1),
            area.width,
            1,
        )
    }

    /// Process a single action, updating state and forwarding to components.
    #[allow(clippy::too_many_lines)]
    fn process_action(&mut self, action: &Action) {
        match action {
            Action::Quit => self.lifecycle.running = false,

            Action::SwitchScreen(screen_id) => {
                if !self.screens.contains_key(screen_id) {
                    self.notify(
                        format!("{screen_id} is not available in the TUI yet"),
                        NotificationLevel::Warning,
                    );
                    return;
                }

                if let Some(old) = self.screens.get_mut(&self.active_screen) {
                    old.set_focused(false);
                }
                self.previous_screen = Some(self.active_screen);
                self.active_screen = *screen_id;
                self.state.active_screen = *screen_id;
                if let Some(new) = self.screens.get_mut(&self.active_screen) {
                    new.set_focused(true);
                }

                // Motion: dissolve+coalesce the screen content area
                self.motion.trigger(
                    crate::motion::MotionKey::ScreenTransition,
                    crate::motion::catalog::screen_transition(
                        self.last_frame_area,
                        self.motion.sensitivity(),
                    ),
                );
                self.refresh_preview_surface();
            }

            Action::GoBack => {
                if let Some(prev) = self.previous_screen {
                    let _ = self.action_tx.send(Action::SwitchScreen(prev));
                }
            }

            Action::ToggleHelp => {
                self.view.help_visible = !self.view.help_visible;
            }
            Action::ToggleThemePicker => {
                self.theme_picker = if self.theme_picker.is_some() {
                    None
                } else {
                    Some(ThemePicker::open())
                };
            }
            Action::CycleMotionSensitivity => {
                self.motion.cycle_sensitivity();
                let label = self.motion.sensitivity().label();
                self.notify(format!("Motion: {label}"), NotificationLevel::Info);
            }
            Action::ToggleFullscreenPreview => {
                self.view.fullscreen_preview = !self.view.fullscreen_preview;
                self.preview.set_fullscreen(self.view.fullscreen_preview);
                self.refresh_preview_surface();
                self.view.render_dirty = true;
            }

            // ── Connection state ────────────────────────────
            Action::DaemonConnected(daemon_state) => {
                let was_disconnected = self.state.connection_status != ConnectionStatus::Connected;
                self.state.daemon = Some(daemon_state.as_ref().clone());
                self.state.connection_status = ConnectionStatus::Connected;
                self.state.disconnect_reason = None;
                self.sync_daemon_device_summary();
                if was_disconnected {
                    self.notify("Connected to daemon", NotificationLevel::Success);
                    // Cancel any persistent connection_lost effect, then green flash
                    self.motion.cancel(crate::motion::MotionKey::ConnectionLost);
                    self.motion.trigger(
                        crate::motion::MotionKey::ConnectionRestored,
                        crate::motion::catalog::connection_restored(
                            self.last_frame_area,
                            self.motion.sensitivity(),
                        ),
                    );
                }
            }
            Action::DaemonDisconnected(reason) => {
                let was_connected = self.state.connection_status == ConnectionStatus::Connected;
                self.state.connection_status = ConnectionStatus::Disconnected;
                self.state.disconnect_reason = Some(reason.clone());
                self.state.spectrum = None;
                self.latest_canvas_frame = None;
                self.simulator_preview.latest_frame = None;
                self.simulator_preview.latest_frame_id = None;
                self.motion.spectrum_channel().clear();
                self.motion.canvas_color_channel().clear();
                self.preview.clear();
                self.zone_brightness.clear();
                if was_connected {
                    self.notify(
                        format!("Connection lost: {reason}"),
                        NotificationLevel::Warning,
                    );
                    // Persistent red border tint until reconnect
                    self.motion.trigger(
                        crate::motion::MotionKey::ConnectionLost,
                        crate::motion::catalog::connection_lost(
                            self.last_frame_area,
                            self.motion.sensitivity(),
                        ),
                    );
                }
            }
            Action::DaemonReconnecting => {
                self.state.connection_status = ConnectionStatus::Reconnecting;
            }
            Action::DaemonStateUpdated(daemon_state) => {
                self.state.daemon = Some(daemon_state.as_ref().clone());
                self.sync_daemon_device_summary();
            }

            // ── Data updates ────────────────────────────────
            Action::EffectsUpdated(effects) => {
                self.state.effects.clone_from(effects.as_ref());
            }
            Action::DevicesUpdated(devices) => {
                self.state.devices.clone_from(devices.as_ref());
                self.sync_daemon_device_summary();
            }
            Action::DeviceControlSurfacesUpdated { .. }
            | Action::DeviceControlSurfacesFailed { .. }
            | Action::DeviceControlChangeApplied { .. }
            | Action::DeviceControlChangeFailed { .. }
            | Action::DeviceControlSurfaceRefreshed { .. } => {}
            Action::DeviceControlActionInvoked { result, .. } => {
                self.notify(
                    format!("Action completed: {}", result.action_id),
                    NotificationLevel::Success,
                );
            }
            Action::DeviceControlActionFailed {
                action_id, error, ..
            } => {
                self.notify(
                    format!("Action failed: {action_id}: {error}"),
                    NotificationLevel::Error,
                );
            }
            Action::SimulatedDisplaysUpdated(simulators) => {
                self.simulator_preview
                    .simulators
                    .clone_from(simulators.as_ref());
                self.simulator_preview.list_requested_at = Some(Instant::now());
                if let Some(simulator_id) = self.simulator_preview.source.simulator_id()
                    && !self.simulator_preview.simulators.iter().any(|simulator| {
                        simulator.enabled && simulator.id.to_string() == simulator_id
                    })
                {
                    let _ = self
                        .action_tx
                        .send(Action::SetPreviewSource(PreviewSource::Canvas));
                }
            }
            Action::FavoritesUpdated(favorites) => {
                self.state.favorites.clone_from(favorites.as_ref());
            }
            Action::ScenesUpdated(scenes) => {
                self.state.scenes.clone_from(scenes.as_ref());
                if let Some(picker) = self.scene_picker.as_mut() {
                    picker.sync(&self.state);
                }
            }
            Action::ActiveSceneUpdated(scene) => {
                // A refetch can race a held brightness key; the values this
                // client is still writing win until the daemon confirms them.
                let scene = self.zone_brightness.land(scene);
                if self.state.set_active_scene(Arc::clone(&scene)) {
                    let _ = self.action_tx.send(Action::ZoneFocusChanged(None));
                }
                if let Some(picker) = self.scene_picker.as_mut() {
                    picker.sync(&self.state);
                }
                self.forward_to_screens(&Action::ActiveSceneUpdated(scene), true);
                return;
            }
            Action::CanvasFrameReceived(frame) => {
                self.latest_canvas_frame = Some(frame.clone());
                // Sample border pixels for the canvas bleed reactive layer
                if let Some((r, g, b)) = crate::motion::sample_canvas_border(
                    frame.width,
                    frame.height,
                    frame.pixels.as_ref(),
                ) {
                    self.motion.canvas_color_channel().write(r, g, b);
                }
                if self.active_effect_browser_simulator_id().is_none() {
                    self.preview
                        .on_frame(frame.clone(), self.view.fullscreen_preview);
                }
            }
            Action::SimulatorFrameUpdated {
                simulator_id,
                frame,
            } => {
                self.simulator_preview.latest_frame = Some(frame.clone());
                self.simulator_preview.latest_frame_id = Some(simulator_id.clone());
                self.simulator_preview.frame_requested_at =
                    Some((simulator_id.clone(), Instant::now()));
                self.refresh_preview_surface();
            }
            Action::SimulatorFrameCleared(simulator_id) => {
                if self.simulator_preview.latest_frame_id.as_deref() == Some(simulator_id.as_str())
                {
                    self.simulator_preview.latest_frame = None;
                    self.simulator_preview.latest_frame_id = None;
                }
                self.simulator_preview.frame_requested_at =
                    Some((simulator_id.clone(), Instant::now()));
                self.refresh_preview_surface();
            }
            Action::SetPreviewSource(source) => {
                self.simulator_preview.source = source.clone();
                if let Some(simulator_id) = source.simulator_id()
                    && self.simulator_preview.latest_frame_id.as_deref() != Some(simulator_id)
                {
                    self.simulator_preview.latest_frame = None;
                    self.simulator_preview.latest_frame_id = None;
                }
                self.simulator_preview.frame_requested_at = None;
                self.refresh_preview_surface();
            }
            Action::SpectrumUpdated(spectrum) => {
                self.state.spectrum = Some(spectrum.clone());
                // Feed the reactive spectrum layer
                self.motion
                    .spectrum_channel()
                    .write(spectrum.bass, spectrum.level);
            }

            // ── Commands → daemon API ─────────────────────────
            Action::ApplyEffect(effect_id) if !self.is_connected() => {
                self.notify_not_connected();
                let _ = effect_id; // suppress unused warning
            }
            Action::ApplyEffectPreset(_, _)
            | Action::ToggleFavorite(_)
            | Action::UpdateControl(_, _)
            | Action::ResetControls
            | Action::LoadDeviceControls(_)
            | Action::ApplyDeviceControlChange { .. }
            | Action::InvokeDeviceControlAction { .. }
            | Action::ActivateScene(_)
            | Action::ReturnToDefaultScene
            | Action::SetZoneEnabled { .. }
            | Action::StepZoneBrightness { .. }
                if !self.is_connected() =>
            {
                self.notify_not_connected();
            }

            Action::ApplyEffect(effect_id) => {
                let target = self.non_primary_target();
                self.spawn_actions({
                    let client = self.client.clone();
                    let id = effect_id.clone();
                    async move {
                        let target_zone_id = target.as_ref().map(|(zone_id, _)| zone_id.as_str());
                        client.apply_effect(&id, None, target_zone_id).await?;
                        let paused = client.output_paused().await.unwrap_or(false);
                        let mut actions = refresh_status_and_scene(client).await?;
                        let message = match &target {
                            Some((_, zone_name)) => format!("Applied {id} \u{2192} {zone_name}"),
                            None => format!("Applied effect: {id}"),
                        };
                        actions.push(Action::Notify(applied_notification(message, paused)));
                        Ok(actions)
                    }
                });
            }
            Action::ApplyEffectPreset(effect_id, controls) => {
                let target = self.non_primary_target();
                self.spawn_actions({
                    let client = self.client.clone();
                    let id = effect_id.clone();
                    let ctrl = controls.clone();
                    async move {
                        let target_zone_id = target.as_ref().map(|(zone_id, _)| zone_id.as_str());
                        client
                            .apply_effect(&id, Some(&ctrl), target_zone_id)
                            .await?;
                        let paused = client.output_paused().await.unwrap_or(false);
                        let mut actions = refresh_status_and_scene(client).await?;
                        let message = match &target {
                            Some((_, zone_name)) => {
                                format!("Applied preset for {id} \u{2192} {zone_name}")
                            }
                            None => format!("Applied preset for: {id}"),
                        };
                        actions.push(Action::Notify(applied_notification(message, paused)));
                        Ok(actions)
                    }
                });
            }
            Action::ToggleFavorite(effect_id) => {
                let is_fav = self.state.favorites.contains(effect_id);
                self.spawn_actions({
                    let client = self.client.clone();
                    let id = effect_id.clone();
                    async move {
                        client.toggle_favorite(&id, is_fav).await?;
                        let mut actions = refresh_favorites(client).await?;
                        actions.push(Action::Notify(Notification {
                            message: if is_fav {
                                format!("Removed from favorites: {id}")
                            } else {
                                format!("Added to favorites: {id}")
                            },
                            level: NotificationLevel::Info,
                        }));
                        Ok(actions)
                    }
                });
            }
            Action::UpdateControl(control_id, value) => {
                if let Some((zone_id, layer_id)) = self.zone_patch_target() {
                    // Optimistic local update so re-renders show the new
                    // value immediately; zone_changed confirms.
                    self.update_local_zone_control(&zone_id, control_id, value.clone());
                    self.spawn_actions({
                        let client = self.client.clone();
                        let id = control_id.clone();
                        let value = value.clone();
                        async move {
                            let controls = BTreeMap::from([(id, value)]);
                            match client
                                .patch_zone_controls(&zone_id, &layer_id, &controls)
                                .await
                            {
                                Ok(()) => Ok(Vec::new()), // silent success
                                Err(error) => {
                                    let mut actions = vec![Action::Notify(Notification {
                                        message: format!("Zone control update failed: {error}"),
                                        level: NotificationLevel::Error,
                                    })];
                                    if let Ok(scene) = client.get_active_scene().await {
                                        actions.push(Action::ActiveSceneUpdated(Arc::new(scene)));
                                    }
                                    Ok(actions)
                                }
                            }
                        }
                    });
                } else {
                    self.spawn_command({
                        let client = self.client.clone();
                        let id = control_id.clone();
                        let value = value.clone();
                        async move {
                            client.update_control(&id, &value).await?;
                            Ok(Action::Tick) // silent success, no notification
                        }
                    });
                }
            }
            Action::ResetControls => {
                // The daemon's reset is zone-scoped via target_zone_id;
                // None resets the primary zone.
                let target = self.non_primary_target();
                self.spawn_actions({
                    let client = self.client.clone();
                    async move {
                        let target_zone_id = target.as_ref().map(|(zone_id, _)| zone_id.as_str());
                        client.reset_controls(target_zone_id).await?;
                        let mut actions = refresh_status_and_scene(client).await?;
                        let message = match &target {
                            Some((_, zone_name)) => format!("Controls reset \u{2192} {zone_name}"),
                            None => "Controls reset to defaults".to_string(),
                        };
                        actions.push(Action::Notify(Notification {
                            message,
                            level: NotificationLevel::Info,
                        }));
                        Ok(actions)
                    }
                });
            }
            Action::ActivateScene(scene_id) => {
                let name = self
                    .state
                    .scenes
                    .iter()
                    .find(|scene| scene.id == *scene_id)
                    .map_or_else(|| scene_id.clone(), |scene| scene.name.clone());
                self.spawn_actions({
                    let client = self.client.clone();
                    let id = scene_id.clone();
                    async move {
                        client.activate_scene(&id).await?;
                        let mut actions = refresh_status_and_scene(client).await?;
                        actions.push(Action::Notify(Notification {
                            message: format!("Scene: {name}"),
                            level: NotificationLevel::Success,
                        }));
                        Ok(actions)
                    }
                });
            }
            Action::ReturnToDefaultScene => {
                self.spawn_actions({
                    let client = self.client.clone();
                    async move {
                        client.return_to_default_scene().await?;
                        let mut actions = refresh_status_and_scene(client).await?;
                        let live = actions.iter().find_map(|action| match action {
                            Action::ActiveSceneUpdated(scene) => Some(scene.as_ref()),
                            _ => None,
                        });
                        let notice = Notification::returned_to_default(live);
                        actions.push(Action::Notify(notice));
                        Ok(actions)
                    }
                });
            }
            Action::ToggleScenePicker => {
                self.scene_picker = if self.scene_picker.is_some() {
                    None
                } else {
                    Some(ScenePicker::open(&self.state))
                };
            }
            Action::CycleZoneFocus { forward } => {
                if let Some(zone_name) = self.state.cycle_zone_focus(*forward) {
                    self.notify(format!("Zone target: {zone_name}"), NotificationLevel::Info);
                    let _ = self
                        .action_tx
                        .send(Action::ZoneFocusChanged(self.state.focused_zone.clone()));
                }
            }
            Action::SetZoneEnabled { zone_id, enabled } => {
                let Some(scene) = self.state.active_scene.as_deref() else {
                    return;
                };
                let revision = scene.revision;
                let zone_name = scene
                    .zones
                    .iter()
                    .find(|zone| zone.id.to_string() == *zone_id)
                    .map_or_else(|| "Zone".to_owned(), |zone| zone.name.clone());
                let enabled = *enabled;
                self.spawn_actions({
                    let client = self.client.clone();
                    let zone_id = zone_id.clone();
                    async move {
                        let result = client
                            .update_zone(&zone_id, revision, Some(enabled), None)
                            .await;
                        // Refetch either way: success confirms, failure
                        // (e.g. 412 stale revision) resyncs.
                        let scene = client.get_active_scene().await.ok();
                        let mut actions = Vec::new();
                        if let Some(scene) = scene {
                            actions.push(Action::ActiveSceneUpdated(Arc::new(scene)));
                        }
                        match result {
                            Ok(()) => actions.push(Action::Notify(Notification {
                                message: format!(
                                    "{zone_name} {}",
                                    if enabled { "on" } else { "off" }
                                ),
                                level: NotificationLevel::Info,
                            })),
                            Err(error) => actions.push(Action::Notify(Notification {
                                message: format!("Zone update failed: {error}"),
                                level: NotificationLevel::Error,
                            })),
                        }
                        Ok(actions)
                    }
                });
            }
            Action::StepZoneBrightness { up } => self.step_zone_brightness(*up),
            Action::ZoneBrightnessSettled { zone_id, result } => {
                self.settle_zone_brightness(zone_id, result.as_ref());
            }
            Action::LoadDeviceControls(device_id) => {
                self.spawn_command({
                    let client = self.client.clone();
                    let id = device_id.clone();
                    async move {
                        match client.get_device_control_surfaces(&id, true).await {
                            Ok(surfaces) => Ok(Action::DeviceControlSurfacesUpdated {
                                device_id: id,
                                surfaces: Arc::new(surfaces),
                            }),
                            Err(error) => Ok(Action::DeviceControlSurfacesFailed {
                                device_id: id,
                                error: error.to_string(),
                            }),
                        }
                    }
                });
            }
            Action::ApplyDeviceControlChange {
                device_id,
                surface_id,
                field_id,
                value,
            } => {
                self.spawn_command({
                    let client = self.client.clone();
                    let device_id = device_id.clone();
                    let surface_id = surface_id.clone();
                    let field_id = field_id.clone();
                    let value = value.clone();
                    async move {
                        if let Err(error) = value.validate() {
                            return Ok(Action::DeviceControlChangeFailed {
                                device_id,
                                surface_id,
                                error: error.to_string(),
                            });
                        }
                        let request = PatchControlsRequest {
                            values: BTreeMap::from([(field_id, value)]),
                            clear_bindings: Vec::new(),
                        };
                        match client.apply_control_changes(&surface_id, &request).await {
                            Ok(response) => Ok(Action::DeviceControlChangeApplied {
                                device_id,
                                response: Arc::new(response),
                            }),
                            Err(error) => Ok(Action::DeviceControlChangeFailed {
                                device_id,
                                surface_id,
                                error: error.to_string(),
                            }),
                        }
                    }
                });
            }
            Action::InvokeDeviceControlAction {
                device_id,
                surface_id,
                action_id,
                input,
            } => {
                self.spawn_actions({
                    let client = self.client.clone();
                    let device_id = device_id.clone();
                    let surface_id = surface_id.clone();
                    let action_id = action_id.clone();
                    let input = input.clone();
                    async move {
                        match client
                            .invoke_control_action(&surface_id, &action_id, input)
                            .await
                        {
                            Ok(result) => {
                                let refreshed_surface_id = result.surface_id.clone();
                                let mut actions = vec![Action::DeviceControlActionInvoked {
                                    device_id: device_id.clone(),
                                    result: Arc::new(result),
                                }];
                                match client.get_control_surface(&refreshed_surface_id).await {
                                    Ok(surface) => {
                                        actions.push(Action::DeviceControlSurfaceRefreshed {
                                            device_id,
                                            surface: Arc::new(surface),
                                        });
                                    }
                                    Err(error) => {
                                        tracing::debug!(
                                            %refreshed_surface_id,
                                            %error,
                                            "Failed to refresh dynamic control surface after action"
                                        );
                                    }
                                }
                                Ok(actions)
                            }
                            Err(error) => Ok(vec![Action::DeviceControlActionFailed {
                                device_id,
                                surface_id,
                                action_id,
                                error: error.to_string(),
                            }]),
                        }
                    }
                });
            }

            // ── Notifications ───────────────────────────────
            Action::Notify(notif) => {
                // Error notifications trigger a quick red flash over the
                // full content area in addition to the toast.
                if notif.level == NotificationLevel::Error {
                    self.motion.trigger(
                        crate::motion::MotionKey::ErrorFlash,
                        crate::motion::catalog::error_flash(
                            self.last_frame_area,
                            self.motion.sensitivity(),
                        ),
                    );
                }
                self.notification = Some((notif.clone(), Instant::now()));
            }
            Action::OpenDonate => {
                let _ = open::that("https://github.com/sponsors/hyperb1iss");
            }
            Action::DismissNotification => {
                self.notification = None;
            }

            // ── Tick: auto-dismiss notifications ──
            Action::Tick => {
                if let Some((_, created)) = &self.notification
                    && created.elapsed() > Duration::from_secs(5)
                {
                    self.notification = None;
                }
                self.check_idle();
                self.poll_simulated_displays();
                self.poll_selected_simulator_frame();
            }

            _ => {}
        }

        // Broadcast state-update actions to all screens so inactive views
        // stay current; forward other actions only to the active screen.
        let broadcast = matches!(
            action,
            Action::DaemonConnected(_)
                | Action::DaemonStateUpdated(_)
                | Action::DaemonDisconnected(_)
                | Action::DaemonReconnecting
                | Action::EffectsUpdated(_)
                | Action::DevicesUpdated(_)
                | Action::DeviceControlSurfacesUpdated { .. }
                | Action::DeviceControlSurfacesFailed { .. }
                | Action::DeviceControlChangeApplied { .. }
                | Action::DeviceControlChangeFailed { .. }
                | Action::DeviceControlActionInvoked { .. }
                | Action::DeviceControlSurfaceRefreshed { .. }
                | Action::DeviceControlActionFailed { .. }
                | Action::SimulatedDisplaysUpdated(_)
                | Action::FavoritesUpdated(_)
                | Action::ScenesUpdated(_)
                | Action::ActiveSceneUpdated(_)
                | Action::ZoneFocusChanged(_)
                | Action::CanvasFrameReceived(_)
                | Action::SimulatorFrameUpdated { .. }
                | Action::SimulatorFrameCleared(_)
                | Action::SpectrumUpdated(_)
        );
        self.forward_to_screens(action, broadcast);
    }

    /// Hand an action to every screen (`broadcast`) or to the active one,
    /// queueing whatever follow-up actions they answer with.
    fn forward_to_screens(&mut self, action: &Action, broadcast: bool) {
        if broadcast {
            for screen in self.screens.values_mut() {
                if let Ok(Some(follow_up)) = screen.update(action) {
                    let _ = self.action_tx.send(follow_up);
                }
            }
        } else if let Some(screen) = self.screens.get_mut(&self.active_screen)
            && let Ok(Some(follow_up)) = screen.update(action)
        {
            let _ = self.action_tx.send(follow_up);
        }
    }

    /// Move the target zone's brightness one notch, on screen at once and
    /// on the wire through the coalescing queue.
    fn step_zone_brightness(&mut self, up: bool) {
        let Some(zone) = self.state.zone_brightness_target() else {
            // Screens keep their own brightness; say so rather than
            // swallow the key. A rig with one LED zone has no zone dimmer.
            let screen_target = self.state.active_scene.as_deref().is_some_and(|scene| {
                scene_has_multiple_led_zones(scene)
                    && self
                        .state
                        .target_zone()
                        .is_some_and(|zone| !is_led_zone(zone))
            });
            if screen_target {
                self.notify(
                    "Screens keep their own brightness; [/] picks a zone",
                    NotificationLevel::Info,
                );
            }
            return;
        };
        let zone_id = zone.id.to_string();
        let current = zone.brightness;
        if !self.zone_brightness.press(&zone_id, up, Instant::now()) {
            return;
        }
        let next = step_zone_brightness(current, up);
        if (next - current).abs() < f32::EPSILON {
            return;
        }
        self.zone_brightness.request(&zone_id, current, next);
        self.show_zone_brightness(&zone_id, next);
    }

    /// Show `brightness` on one zone of the local scene, on every screen.
    fn show_zone_brightness(&mut self, zone_id: &str, brightness: f32) {
        if let Some(scene) = self.state.active_scene.as_mut() {
            let scene = Arc::make_mut(scene);
            if let Some(zone) = scene
                .zones
                .iter_mut()
                .find(|zone| zone.id.to_string() == zone_id)
            {
                zone.brightness = brightness;
            }
        }
        if let Some(scene) = self.state.active_scene.clone() {
            self.forward_to_screens(&Action::ActiveSceneUpdated(scene), true);
        }
    }

    /// Send every zone brightness write that is due.
    fn flush_zone_brightness(&mut self) {
        let due = self
            .zone_brightness
            .take_due(Instant::now(), ZONE_BRIGHTNESS_SEND_WINDOW);
        for (zone_id, brightness) in due {
            let client = self.client.clone();
            let tx = self.action_tx.clone();
            tokio::spawn(async move {
                let result = client
                    .set_zone_brightness(&zone_id, brightness, ZONE_WRITE_TIMEOUT)
                    .await
                    .map_err(|error| error.to_string());
                let _ = tx.send(Action::ZoneBrightnessSettled { zone_id, result });
            });
        }
    }

    /// A zone brightness write came back. Success keeps the fence fresh
    /// for the next guarded write. A refusal or timeout puts the zone back
    /// on its last confirmed value at once, says so once per held key, and
    /// resyncs the scene.
    fn settle_zone_brightness(
        &mut self,
        zone_id: &str,
        result: Result<&Option<SceneFence>, &String>,
    ) {
        let revision = self
            .state
            .active_scene
            .as_ref()
            .map_or(0, |scene| scene.revision);
        let settled = self
            .zone_brightness
            .settle(zone_id, result.is_ok(), revision);
        match (settled, result) {
            (Settled::Written, Ok(Some(fence))) => {
                self.state.adopt_own_commit(fence);
            }
            (Settled::Written, _) => {}
            (Settled::Refused { revert_to, report }, result) => {
                if let Some(brightness) = revert_to {
                    self.show_zone_brightness(zone_id, brightness);
                }
                if report && let Err(error) = result {
                    let _ = self.action_tx.send(Action::Notify(Notification {
                        message: format!("Zone brightness failed: {error}"),
                        level: NotificationLevel::Error,
                    }));
                }
                self.spawn_actions({
                    let client = self.client.clone();
                    async move {
                        let scene = client.get_active_scene().await?;
                        Ok(vec![Action::ActiveSceneUpdated(Arc::new(scene))])
                    }
                });
            }
        }
    }

    fn available_screens(&self) -> &[ScreenId] {
        &self.available_screens
    }

    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    fn sync_daemon_device_summary(&mut self) {
        let Some(daemon) = self.state.daemon.as_mut() else {
            return;
        };

        daemon.device_count = self.state.devices.len() as u32;
        daemon.total_leds = self
            .state
            .devices
            .iter()
            .map(|device| device.led_count)
            .sum();
    }

    /// Whether the daemon connection is active.
    fn is_connected(&self) -> bool {
        self.state.connection_status == ConnectionStatus::Connected
    }

    /// Show a transient notification.
    fn notify(&mut self, message: impl Into<String>, level: NotificationLevel) {
        self.notification = Some((
            Notification {
                message: message.into(),
                level,
            },
            Instant::now(),
        ));
    }

    /// The currently targeted non-primary zone as `(id, name)`.
    /// Primary targeting relies on the canonical apply route's default.
    fn non_primary_target(&self) -> Option<(String, String)> {
        let zone = self.state.target_zone()?;
        (zone.role != hypercolor_types::scene::ZoneRole::Primary)
            .then(|| (zone.id.to_string(), zone.name.clone()))
    }

    /// Zone and real effect-layer ids for control mutations.
    fn zone_patch_target(&self) -> Option<(String, String)> {
        let zone = self.state.target_zone()?;
        Some((zone.id.to_string(), zone_effect_layer(zone)?.id.to_string()))
    }

    /// Optimistically write a control value into the local copy of a zone.
    fn update_local_zone_control(&mut self, zone_id: &str, control_id: &str, value: ControlValue) {
        if let Some(scene) = self.state.active_scene.as_mut() {
            let scene = Arc::make_mut(scene);
            if let Some(zone) = scene
                .zones
                .iter_mut()
                .find(|zone| zone.id.to_string() == zone_id)
            {
                set_zone_effect_control(zone, control_id, &value);
            }
        }
    }

    /// Publish the preview target when the scene or the zone target moved
    /// it, returning whether it moved. The data bridge re-subscribes on the
    /// change. Runs once per drained batch of actions, so no handler that
    /// touches the scene or the focus has to remember it.
    fn sync_preview_target(&self) -> bool {
        let target = self.state.preview_target();
        self.preview_target_tx.send_if_modified(|current| {
            let changed = *current != target;
            *current = target;
            changed
        })
    }

    fn active_effect_browser_simulator_id(&self) -> Option<&str> {
        if self.active_screen == ScreenId::EffectBrowser {
            self.simulator_preview.source.simulator_id()
        } else {
            None
        }
    }

    fn refresh_preview_surface(&mut self) {
        if let Some(simulator_id) = self.active_effect_browser_simulator_id() {
            if self.simulator_preview.latest_frame_id.as_deref() == Some(simulator_id) {
                if let Some(frame) = self.simulator_preview.latest_frame.clone() {
                    self.preview.on_frame(frame, self.view.fullscreen_preview);
                } else {
                    self.preview.clear();
                }
            } else {
                self.preview.clear();
            }
            return;
        }

        if let Some(frame) = self.latest_canvas_frame.clone() {
            self.preview.on_frame(frame, self.view.fullscreen_preview);
        } else {
            self.preview.clear();
        }
    }

    fn poll_simulated_displays(&mut self) {
        if self.active_screen != ScreenId::EffectBrowser || !self.is_connected() {
            return;
        }

        let should_refresh = self
            .simulator_preview
            .list_requested_at
            .is_none_or(|requested_at| requested_at.elapsed() >= SIMULATOR_LIST_REFRESH_INTERVAL);
        if !should_refresh {
            return;
        }

        self.simulator_preview.list_requested_at = Some(Instant::now());
        let tx = self.action_tx.clone();
        let client = self.client.clone();
        tokio::spawn(async move {
            match client.get_simulated_displays().await {
                Ok(simulators) => {
                    let _ = tx.send(Action::SimulatedDisplaysUpdated(Arc::new(simulators)));
                }
                Err(error) => {
                    tracing::debug!(%error, "Failed to refresh simulated display list");
                }
            }
        });
    }

    fn poll_selected_simulator_frame(&mut self) {
        if !self.is_connected() {
            return;
        }

        let Some(simulator_id) = self.active_effect_browser_simulator_id() else {
            return;
        };

        let should_refresh = self
            .simulator_preview
            .frame_requested_at
            .as_ref()
            .is_none_or(|(requested_id, requested_at)| {
                requested_id != simulator_id
                    || requested_at.elapsed() >= SIMULATOR_FRAME_REFRESH_INTERVAL
            });
        if !should_refresh {
            return;
        }

        let simulator_id = simulator_id.to_owned();
        self.simulator_preview.frame_requested_at = Some((simulator_id.clone(), Instant::now()));
        let tx = self.action_tx.clone();
        let client = self.client.clone();
        tokio::spawn(async move {
            match client.get_simulated_display_frame(&simulator_id).await {
                Ok(Some(frame)) => {
                    let _ = tx.send(Action::SimulatorFrameUpdated {
                        simulator_id,
                        frame: Arc::new(frame),
                    });
                }
                Ok(None) => {
                    let _ = tx.send(Action::SimulatorFrameCleared(simulator_id));
                }
                Err(error) => {
                    tracing::debug!(
                        %error,
                        simulator_id = %simulator_id,
                        "Failed to refresh simulator frame"
                    );
                }
            }
        });
    }

    /// Show a "not connected" notification (debounced — won't replace an existing one).
    fn notify_not_connected(&mut self) {
        if self.notification.is_none() {
            self.notify("Not connected to daemon", NotificationLevel::Warning);
        }
    }

    /// Spawn async work that can emit multiple follow-up actions.
    fn spawn_actions<F>(&self, fut: F)
    where
        F: std::future::Future<Output = anyhow::Result<Vec<Action>>> + Send + 'static,
    {
        let tx = self.action_tx.clone();
        tokio::spawn(async move {
            match fut.await {
                Ok(actions) => {
                    for action in actions {
                        let _ = tx.send(action);
                    }
                }
                Err(e) => {
                    let _ = tx.send(Action::Notify(Notification {
                        message: format!("Command failed: {e}"),
                        level: NotificationLevel::Error,
                    }));
                }
            }
        });
    }

    /// Spawn an async command that sends a follow-up action on completion.
    fn spawn_command<F>(&self, fut: F)
    where
        F: std::future::Future<Output = anyhow::Result<Action>> + Send + 'static,
    {
        self.spawn_actions(async move { fut.await.map(|action| vec![action]) });
    }

    /// Render the full TUI frame.
    fn render(&mut self, frame: &mut Frame) {
        use ratatui::layout::Rect;
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        use ratatui::widgets::Paragraph;

        let area = frame.area();
        self.last_frame_area = area;

        // The theme owns the canvas: a light theme's text is unreadable on
        // whatever dark background the terminal happens to have.
        frame.buffer_mut().set_style(
            area,
            Style::default()
                .fg(theme::text_primary())
                .bg(theme::bg_base()),
        );

        // Fullscreen canvas preview — bypass all chrome
        if self.view.fullscreen_preview {
            self.render_fullscreen_preview(frame, area);
            return;
        }

        // Chrome renders the shell and returns the content area
        let content_area = self
            .chrome
            .render(frame, area, &self.state, self.available_screens());

        // Active screen fills the content area, then App overlays the live
        // canvas preview using ratatui-image (Kitty/Sixel/halfblocks). The
        // screen records its preview rect via Component::canvas_preview_area;
        // we drop the immutable borrow before reaching for canvas_protocol.
        let preview_area = if let Some(screen) = self.screens.get(&self.active_screen) {
            screen.render(frame, content_area);
            screen.canvas_preview_area()
        } else {
            None
        };

        self.preview.render(preview_area, frame.buffer_mut());

        // Render notification toast (centered, overlays content bottom)
        if let Some((notif, _)) = &self.notification {
            let color = match notif.level {
                NotificationLevel::Success => theme::success(),
                NotificationLevel::Error => theme::error(),
                NotificationLevel::Warning => theme::warning(),
                NotificationLevel::Info => theme::accent_primary(),
            };
            let icon = match notif.level {
                NotificationLevel::Success => "\u{2714} ",
                NotificationLevel::Error => "\u{2718} ",
                NotificationLevel::Warning => "\u{26A0} ",
                NotificationLevel::Info => "\u{2139} ",
            };
            let text = format!(" {icon}{} ", notif.message);
            #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
            let width = (text.len() as u16).min(area.width.saturating_sub(4));
            let x = area.x + (area.width.saturating_sub(width)) / 2;
            let y = area.y + area.height.saturating_sub(3);

            let toast = Paragraph::new(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(theme::bg_base())
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            )));
            frame.render_widget(toast, Rect::new(x, y, width, 1));
        }

        // Help overlay (modal)
        if self.view.help_visible {
            self.render_help(frame, area);
        }

        // Scene picker (modal)
        if let Some(picker) = self.scene_picker.as_mut() {
            picker.render(frame, area);
        }

        // Theme picker (modal — top of z-order)
        if let Some(picker) = self.theme_picker.as_mut() {
            picker.render(frame, area);
        }

        // Motion effects post-process the composed buffer
        self.motion.tick(frame.buffer_mut(), area);
    }

    /// Render a centered help overlay listing all keybindings.
    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    fn render_help(&self, frame: &mut Frame, area: Rect) {
        use ratatui::layout::Rect;
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        use ratatui::widgets::{Block, Borders, Clear, Paragraph};

        let bindings = help_bindings(
            self.state.show_donate,
            self.available_screens(),
            self.state.has_zone_brightness(),
        );

        let width = 40u16.min(area.width.saturating_sub(4));
        let height = (bindings.len() as u16 + 2).min(area.height.saturating_sub(4));
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let help_area = Rect::new(x, y, width, height);

        // Clear the area behind the overlay
        frame.render_widget(Clear, help_area);

        let lines: Vec<Line<'_>> = bindings
            .iter()
            .map(|(key, desc)| {
                if key.is_empty() {
                    Line::raw("")
                } else {
                    Line::from(vec![
                        Span::styled(
                            format!("  {key:<10}"),
                            Style::default()
                                .fg(theme::accent_secondary())
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(desc, Style::default().fg(theme::text_primary())),
                    ])
                }
            })
            .collect();

        let block = Block::default()
            .title(" Keybindings ")
            .title_style(
                Style::default()
                    .fg(theme::accent_primary())
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::accent_primary()))
            .style(Style::default().bg(theme::bg_elevated()));

        let help = Paragraph::new(lines).block(block);
        frame.render_widget(help, help_area);
    }

    /// Render fullscreen canvas preview with a subtle status line.
    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    fn render_fullscreen_preview(&mut self, frame: &mut Frame, area: Rect) {
        use ratatui::layout::Rect;
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        use ratatui::widgets::{Block, Paragraph};

        if area.height < 2 || area.width == 0 {
            return;
        }

        // Reserve bottom row for a minimal info bar
        let canvas_area = Rect::new(area.x, area.y, area.width, area.height - 1);
        let info_area = Rect::new(area.x, area.y + area.height - 1, area.width, 1);

        // Render canvas via the live ratatui-image protocol — Kitty graphics
        // on Ghostty/Kitty, Sixel on supporting terminals, halfblocks elsewhere.
        // Picker is auto-selected at startup so this branch always works once
        // a frame has arrived.
        self.preview.render(Some(canvas_area), frame.buffer_mut());

        if !self.preview.has_current_frame() {
            // No canvas — fill with the panel background
            let block = Block::default().style(Style::default().bg(theme::bg_panel()));
            frame.render_widget(block, canvas_area);

            // Centered "no signal" text
            let msg = if self.active_effect_browser_simulator_id().is_some() {
                "No simulator frame yet"
            } else {
                "No canvas data — apply an effect to preview"
            };
            let msg_width = (msg.len() as u16).min(canvas_area.width);
            let msg_x = canvas_area.x + (canvas_area.width.saturating_sub(msg_width)) / 2;
            let msg_y = canvas_area.y + canvas_area.height / 2;
            let text = Paragraph::new(Line::from(Span::styled(
                msg,
                Style::default().fg(theme::text_muted()),
            )));
            frame.render_widget(text, Rect::new(msg_x, msg_y, msg_width, 1));
        }

        // Info bar: what the preview shows + hint to exit. A scene with
        // several LED zones previews one at a time, so name that zone and
        // its scene, and offer the keys that move between zones.
        let preview_zone_label = self
            .state
            .active_scene
            .as_deref()
            .zip(self.state.preview_zone())
            .map(|(scene, zone)| format!("{} \u{00B7} {}", zone.name, scene.name));
        let effect_name = if let Some(simulator_id) = self.active_effect_browser_simulator_id() {
            self.simulator_preview
                .simulators
                .iter()
                .find(|simulator| simulator.id.to_string() == simulator_id)
                .map_or("Simulator", |simulator| simulator.name.as_str())
        } else {
            preview_zone_label.as_deref().unwrap_or("—")
        };

        let fps = self.state.daemon.as_ref().map_or(0.0, |d| d.fps_actual);

        let left_preview = " PREVIEW ";
        let left_name = format!(" {effect_name} ");
        let left_fps = format!("{fps:.0} fps");
        let right_hint = if preview_zone_label.is_some()
            && self.active_effect_browser_simulator_id().is_none()
        {
            if self.state.has_zone_brightness() {
                "[/] zone \u{00B7} {/} bright \u{00B7} Z/Esc to exit "
            } else {
                "[/] zone \u{00B7} Z/Esc to exit "
            }
        } else {
            "Z/Esc to exit "
        };
        let used: u16 = [
            left_preview,
            left_name.as_str(),
            left_fps.as_str(),
            right_hint,
        ]
        .iter()
        .map(|part| part.chars().count())
        .sum::<usize>()
        .try_into()
        .unwrap_or(0);
        let pad = area.width.saturating_sub(used);

        let muted = Style::default().fg(theme::text_muted());
        let info_line = Line::from(vec![
            Span::styled(
                left_preview,
                Style::default()
                    .fg(theme::bg_base())
                    .bg(theme::accent_primary())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                left_name,
                Style::default()
                    .fg(theme::accent_secondary())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(left_fps, muted),
            Span::styled(" ".repeat(pad.into()), muted),
            Span::styled(right_hint, muted),
        ]);

        let info = Paragraph::new(info_line).style(Style::default().bg(theme::bg_panel()));
        frame.render_widget(info, info_area);
    }
}

/// The zone keys, which work wherever a zone can be picked: `[`/`]` move
/// the zone target, and `{`/`}` step its brightness once the scene has
/// two or more LED zones (`zone_brightness`), the only time zones have
/// their own.
#[must_use]
pub fn zone_key_action(code: KeyCode, zone_brightness: bool) -> Option<Action> {
    match code {
        KeyCode::Char('[') => Some(Action::CycleZoneFocus { forward: false }),
        KeyCode::Char(']') => Some(Action::CycleZoneFocus { forward: true }),
        KeyCode::Char('{') if zone_brightness => Some(Action::StepZoneBrightness { up: false }),
        KeyCode::Char('}') if zone_brightness => Some(Action::StepZoneBrightness { up: true }),
        _ => None,
    }
}

/// Every line of the keybinding help overlay as `(keys, what they do)`;
/// an empty pair is a blank spacer line. The zone brightness keys show
/// only while they do something (`zone_brightness`); the whole rig's
/// brightness and pause live in the tray, the web UI, and
/// `hypercolor brightness`.
#[must_use]
pub fn help_bindings(
    show_donate: bool,
    screens: &[ScreenId],
    zone_brightness: bool,
) -> Vec<(String, String)> {
    let mut bindings: Vec<(String, String)> = vec![
        ("q".to_string(), "Quit".to_string()),
        ("?".to_string(), "Toggle help".to_string()),
        ("T".to_string(), "Theme picker".to_string()),
        ("M".to_string(), "Motion sensitivity".to_string()),
        ("Tab".to_string(), "Switch pane / control".to_string()),
        ("Z".to_string(), "Fullscreen preview".to_string()),
        ("C".to_string(), "Scene picker".to_string()),
        ("[/]".to_string(), "Cycle zone (view + edit)".to_string()),
    ];
    if zone_brightness {
        bindings.push(("{/}".to_string(), "Zone brightness -/+".to_string()));
    }
    bindings.push(("Esc".to_string(), "Go back".to_string()));
    if show_donate {
        bindings.push(("$".to_string(), "Sponsor project".to_string()));
    }
    bindings.extend(screens.iter().copied().map(|screen| {
        (
            screen.key_hint().to_ascii_lowercase().to_string(),
            screen.to_string(),
        )
    }));
    bindings.extend([
        (String::new(), String::new()),
        (
            "\u{2191}/\u{2193}".to_string(),
            "Navigate up/down".to_string(),
        ),
        ("\u{2190}/\u{2192}".to_string(), "Adjust value".to_string()),
        ("Enter".to_string(), "Apply / confirm".to_string()),
        ("x".to_string(), "Zone on/off (dashboard)".to_string()),
        ("f".to_string(), "Toggle favorite".to_string()),
        ("r".to_string(), "Reset controls".to_string()),
        ("/".to_string(), "Search".to_string()),
        ("g/G".to_string(), "Jump to top/bottom".to_string()),
    ]);
    bindings
}

async fn refresh_favorites(client: DaemonClient) -> anyhow::Result<Vec<Action>> {
    let favorites = client.get_favorites().await?;
    Ok(vec![Action::FavoritesUpdated(std::sync::Arc::new(
        favorites,
    ))])
}

/// Refresh daemon status + the active scene (zones included) after a
/// mutation. Deliberately does NOT refetch the effect list — that is a
/// per-effect N+1 (`get_effects` pulls `/effects/{id}` for every effect)
/// and nothing about the library changes on apply/reset.
/// Report an applied effect. Aimed at a zone, it leaves paused lights paused,
/// so a plain "Applied" would promise a change nobody can see.
fn applied_notification(message: String, paused: bool) -> Notification {
    if paused {
        Notification {
            message: format!(
                "{message}. All lights are paused: run `hypercolor effects resume` to see it"
            ),
            level: NotificationLevel::Warning,
        }
    } else {
        Notification {
            message,
            level: NotificationLevel::Success,
        }
    }
}

async fn refresh_status_and_scene(client: DaemonClient) -> anyhow::Result<Vec<Action>> {
    let (status, scene) = tokio::join!(client.get_status(), client.get_active_scene());
    let mut actions = vec![Action::DaemonStateUpdated(Box::new(status?))];
    if let Ok(scene) = scene {
        actions.push(Action::ActiveSceneUpdated(std::sync::Arc::new(scene)));
    }
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::{NotificationLevel, applied_notification};

    #[test]
    fn an_effect_applied_to_paused_lights_says_so() {
        let running = applied_notification("Applied effect: rain".to_owned(), false);
        assert_eq!(running.message, "Applied effect: rain");
        assert_eq!(running.level, NotificationLevel::Success);

        let paused = applied_notification("Applied effect: rain".to_owned(), true);
        assert!(paused.message.contains("All lights are paused"));
        assert_eq!(paused.level, NotificationLevel::Warning);
    }
}
