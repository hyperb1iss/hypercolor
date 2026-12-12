//! Action enum — the sole mechanism for state mutation in the TUI.

use std::collections::HashMap;
use std::sync::Arc;

use crate::screen::ScreenId;
use crate::state::{
    CanvasFrame, ControlValue, DaemonState, DeviceSummary, EffectSummary, Notification,
    PreviewSource, SceneDocument, SceneFence, SceneSummary, SimulatedDisplay, SpectrumSnapshot,
};
use hypercolor_types::controls::{
    ApplyControlChangesResponse, ControlActionResult, ControlSurfaceDocument, ControlValueMap,
};

/// Every state change in the TUI flows through an Action.
#[derive(Debug, Clone)]
pub enum Action {
    // ── Lifecycle ────────────────────────────────────────────
    /// Quit the TUI (daemon keeps running).
    Quit,
    /// Periodic tick for data refresh and animation.
    Tick,
    /// Time to redraw the terminal.
    Render,
    /// Terminal was resized.
    Resize(u16, u16),

    // ── Navigation ──────────────────────────────────────────
    /// Switch to a different screen.
    SwitchScreen(ScreenId),
    /// Return to the previous screen.
    GoBack,

    // ── Daemon Connection ───────────────────────────────────
    /// Daemon connected, initial state received.
    DaemonConnected(Box<DaemonState>),
    /// Daemon connection lost.
    DaemonDisconnected(String),
    /// Attempting to reconnect.
    DaemonReconnecting,
    /// Daemon state updated (periodic refresh).
    DaemonStateUpdated(Box<DaemonState>),

    // ── Data Updates (from DataBridge) ──────────────────────
    /// Effect list refreshed.
    EffectsUpdated(Arc<Vec<EffectSummary>>),
    /// Device list refreshed.
    DevicesUpdated(Arc<Vec<DeviceSummary>>),
    /// Dynamic control surfaces refreshed for one device.
    DeviceControlSurfacesUpdated {
        device_id: String,
        surfaces: Arc<Vec<ControlSurfaceDocument>>,
    },
    /// Dynamic control-surface fetch failed for one device.
    DeviceControlSurfacesFailed { device_id: String, error: String },
    /// Virtual display simulator list refreshed.
    SimulatedDisplaysUpdated(Arc<Vec<SimulatedDisplay>>),
    /// Favorites list refreshed.
    FavoritesUpdated(Arc<Vec<String>>),
    /// New canvas frame received (binary WS).
    CanvasFrameReceived(Arc<CanvasFrame>),
    /// New simulator-backed preview frame received.
    SimulatorFrameUpdated {
        simulator_id: String,
        frame: Arc<CanvasFrame>,
    },
    /// Selected simulator has no preview frame available.
    SimulatorFrameCleared(String),
    /// New spectrum snapshot received (binary WS).
    SpectrumUpdated(Arc<SpectrumSnapshot>),
    /// Saved-scene list refreshed.
    ScenesUpdated(Arc<Vec<SceneSummary>>),
    /// Canonical live scene tree refreshed.
    ActiveSceneUpdated(Arc<SceneDocument>),

    // ── Scenes & Zones ──────────────────────────────────────
    /// Activate a saved scene by ID.
    ActivateScene(String),
    /// Return to the ephemeral default scene.
    ReturnToDefaultScene,
    /// Toggle the scene picker modal.
    ToggleScenePicker,
    /// Move the zone focus (apply/edit target) forward or backward.
    CycleZoneFocus { forward: bool },
    /// Zone focus changed (broadcast so views can retarget). `None` = primary.
    ZoneFocusChanged(Option<String>),
    /// Turn a zone of the active scene on or off.
    SetZoneEnabled { zone_id: String, enabled: bool },
    /// Step the target zone's brightness one notch down or up.
    StepZoneBrightness { up: bool },
    /// A zone brightness write came back: the scene fence it committed,
    /// when the daemon named one, or why it failed.
    ZoneBrightnessSettled {
        zone_id: String,
        result: Result<Option<SceneFence>, String>,
    },

    // ── Effect Browser ──────────────────────────────────────
    /// Apply an effect by ID.
    ApplyEffect(String),
    /// Toggle favorite status for an effect.
    ToggleFavorite(String),

    // ── Effect Control ──────────────────────────────────────
    /// Update a control value on the active effect.
    UpdateControl(String, ControlValue),
    /// Apply an effect with a bundled preset's control overrides.
    ApplyEffectPreset(String, HashMap<String, ControlValue>),
    /// Reset all controls to defaults.
    ResetControls,
    /// Fetch dynamic control surfaces for a device.
    LoadDeviceControls(String),
    /// Apply one typed dynamic control value for a device surface.
    ApplyDeviceControlChange {
        device_id: String,
        surface_id: String,
        field_id: String,
        value: ControlValue,
    },
    /// Dynamic control-surface mutation succeeded for one device.
    DeviceControlChangeApplied {
        device_id: String,
        response: Arc<ApplyControlChangesResponse>,
    },
    /// Dynamic control-surface mutation failed for one device.
    DeviceControlChangeFailed {
        device_id: String,
        surface_id: String,
        error: String,
    },
    /// Invoke one zero-input dynamic action for a device surface.
    InvokeDeviceControlAction {
        device_id: String,
        surface_id: String,
        action_id: String,
        input: ControlValueMap,
    },
    /// Dynamic control-surface action completed for one device.
    DeviceControlActionInvoked {
        device_id: String,
        result: Arc<ControlActionResult>,
    },
    /// One dynamic control surface was refreshed after a mutation or action.
    DeviceControlSurfaceRefreshed {
        device_id: String,
        surface: Arc<ControlSurfaceDocument>,
    },
    /// Dynamic control-surface action failed for one device.
    DeviceControlActionFailed {
        device_id: String,
        surface_id: String,
        action_id: String,
        error: String,
    },

    // ── UI State ────────────────────────────────────────────
    /// Toggle the help overlay.
    ToggleHelp,
    /// Toggle the live theme picker modal.
    ToggleThemePicker,
    /// Cycle motion sensitivity (Off → Subtle → Full).
    CycleMotionSensitivity,
    /// Toggle fullscreen canvas preview.
    ToggleFullscreenPreview,
    /// Switch the active preview source.
    SetPreviewSource(PreviewSource),
    /// Show a transient notification.
    Notify(Notification),
    /// Dismiss the current notification.
    DismissNotification,
    /// Open the GitHub Sponsors page in the user's browser.
    OpenDonate,
}
