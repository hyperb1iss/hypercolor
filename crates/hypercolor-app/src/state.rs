//! Application state management for the unified desktop app.
//!
//! Defines the shared state synchronized from the daemon via WebSocket,
//! along with message types for cross-thread communication between the
//! async daemon client and native app UI surfaces.

use hypercolor_types::api::scene::ZoneSummary;
use hypercolor_types::scene::ZoneRole;
use hypercolor_types::server::{DiscoveredServer, ServerIdentity};
use serde::Deserialize;

/// Applet state synchronized from the daemon via WebSocket.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct AppState {
    /// Whether the tray is connected to the daemon.
    pub connected: bool,
    /// Whether the daemon is running.
    pub running: bool,
    /// Whether rendering is paused.
    pub paused: bool,
    /// Global brightness percentage (0-100).
    pub brightness: u8,
    /// The effect the primary zone runs, if any.
    pub active_effect: Option<EffectInfo>,
    /// The live scene's LED zones in scene order. Screens' display zones
    /// are not zones to a user and never appear here.
    pub zones: Vec<ZoneInfo>,
    /// Currently active scene name, if known.
    pub active_scene_name: Option<String>,
    /// Whether the active scene blocks live mutation.
    pub scene_snapshot_locked: bool,
    /// Number of connected devices.
    pub device_count: usize,
    /// All available effects from the daemon registry.
    pub effects: Vec<EffectInfo>,
    /// All available reusable scenes.
    pub scenes: Vec<SceneInfo>,
    /// Connected server identity, when known.
    pub server_identity: Option<ServerIdentity>,
    /// Discovered Hypercolor servers on the local network.
    pub servers: Vec<ServerEntry>,
    /// Selected server index within `servers`.
    pub active_server: Option<usize>,
}

impl AppState {
    /// Create a new disconnected state with all fields zeroed/empty.
    #[must_use]
    pub fn disconnected() -> Self {
        Self {
            connected: false,
            running: false,
            paused: false,
            brightness: 0,
            active_effect: None,
            zones: Vec::new(),
            active_scene_name: None,
            scene_snapshot_locked: false,
            device_count: 0,
            effects: Vec::new(),
            scenes: Vec::new(),
            server_identity: None,
            servers: Vec::new(),
            active_server: None,
        }
    }

    /// Apply a daemon client message to this state snapshot.
    pub fn apply_daemon_message(&mut self, message: DaemonMessage) {
        match message {
            DaemonMessage::Connected(next_state) => *self = *next_state,
            DaemonMessage::Disconnected => {
                self.connected = false;
                self.running = false;
                self.paused = false;
                self.active_effect = None;
                self.zones.clear();
                self.active_scene_name = None;
                self.scene_snapshot_locked = false;
                self.device_count = 0;
                self.server_identity = None;
                self.active_server = None;
            }
            DaemonMessage::ServersUpdated { servers, active } => {
                self.active_server = active;
                self.servers = servers;
            }
            DaemonMessage::StateUpdate(update) => self.apply_state_update(update),
        }
    }

    fn apply_state_update(&mut self, update: StateUpdate) {
        match update {
            StateUpdate::EffectChanged { id, name } => {
                self.header_effect_changed(Some(EffectInfo { id, name }));
            }
            StateUpdate::EffectStopped => self.header_effect_changed(None),
            StateUpdate::ZonesChanged(zones) => {
                if let Some(zone) = header_zone(&zones) {
                    self.active_effect.clone_from(&zone.effect);
                }
                self.zones = zones;
            }
            StateUpdate::SceneChanged {
                name,
                snapshot_locked,
            } => {
                self.active_scene_name = name;
                self.scene_snapshot_locked = snapshot_locked;
            }
            StateUpdate::BrightnessChanged(brightness) => {
                self.brightness = brightness;
            }
            StateUpdate::Paused => {
                self.paused = true;
            }
            StateUpdate::Resumed => {
                self.paused = false;
            }
            StateUpdate::DeviceCountChanged(device_count) => {
                self.device_count = device_count;
            }
            StateUpdate::EffectsRefreshed(effects) => {
                self.effects = effects;
            }
            StateUpdate::Snapshot {
                running,
                paused,
                brightness,
                device_count,
            } => {
                // The handshake says nothing about content: the live
                // tree is multi-zone, so what is rendering arrives from
                // the effect lifecycle events instead (Spec 78 §7.1).
                self.running = running;
                self.paused = paused;
                self.brightness = brightness;
                self.device_count = device_count;
            }
        }
    }

    /// Whether the live scene has two or more LED zones, the point at which
    /// the tray offers each zone its own power and brightness.
    #[must_use]
    pub fn has_multiple_zones(&self) -> bool {
        self.zones.len() > 1
    }

    /// Record the header zone's new effect: the one the menu header and
    /// tooltip name. A change there clears a stale pause the way it always
    /// has.
    fn header_effect_changed(&mut self, effect: Option<EffectInfo>) {
        if let Some(index) = header_zone_index(&self.zones) {
            self.zones[index].effect.clone_from(&effect);
        }
        self.active_effect = effect;
        self.paused = false;
    }
}

/// Where in `zones` the zone the menu header follows sits: the primary
/// zone, else the first.
#[must_use]
pub fn header_zone_index(zones: &[ZoneInfo]) -> Option<usize> {
    zones
        .iter()
        .position(|zone| zone.primary)
        .or_else(|| (!zones.is_empty()).then_some(0))
}

/// The zone the menu header follows: the primary zone, else the first.
fn header_zone(zones: &[ZoneInfo]) -> Option<&ZoneInfo> {
    header_zone_index(zones).map(|index| &zones[index])
}

impl Default for AppState {
    fn default() -> Self {
        Self::disconnected()
    }
}

/// Lightweight effect information for display in the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectInfo {
    pub id: String,
    pub name: String,
}

/// One LED zone of the live scene, as the tray shows and drives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneInfo {
    pub id: String,
    pub name: String,
    /// Whether this is the scene's primary zone.
    pub primary: bool,
    /// Whether the zone is on.
    pub enabled: bool,
    /// The zone's own brightness percentage (0-100), on top of the global
    /// brightness.
    pub brightness: u8,
    /// The zone's effect, if it runs one. The tray reads only the header
    /// zone's; the others are as of the last zone list.
    pub effect: Option<EffectInfo>,
}

/// The tray's zones from `GET /api/v1/scene/zones`: the LED zones, in scene
/// order, each screen's display zone left out.
#[must_use]
pub fn led_zones(summaries: Vec<ZoneSummary>) -> Vec<ZoneInfo> {
    summaries
        .into_iter()
        .filter(|zone| zone.role != ZoneRole::Display)
        .map(|zone| ZoneInfo {
            id: zone.id.to_string(),
            name: zone.name,
            primary: zone.role == ZoneRole::Primary,
            enabled: zone.enabled,
            brightness: brightness_percent(zone.brightness),
            effect: zone.effect.map(|effect| EffectInfo {
                id: effect.id.to_string(),
                name: effect.name,
            }),
        })
        .collect()
}

/// A unit brightness as a whole percent, clamped to `0..=100`.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the value is clamped to 0..=100 before narrowing"
)]
pub fn brightness_percent(brightness: f32) -> u8 {
    (brightness.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Lightweight scene information for display in the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneInfo {
    pub id: String,
    pub name: String,
}

/// A discovered server plus local credential availability.
#[derive(Debug, Clone)]
pub struct ServerEntry {
    pub server: DiscoveredServer,
    pub has_api_key: bool,
}

/// Messages from the async daemon client to the tray UI thread.
#[derive(Debug, Clone)]
pub enum DaemonMessage {
    /// Initial connection established; full state snapshot, boxed so the
    /// small incremental messages do not each carry its size.
    Connected(Box<AppState>),
    /// Connection to the daemon was lost.
    Disconnected,
    /// The set of discoverable servers changed.
    ServersUpdated {
        servers: Vec<ServerEntry>,
        active: Option<usize>,
    },
    /// Incremental state update from a WebSocket event.
    StateUpdate(StateUpdate),
}

/// Incremental state updates parsed from daemon WebSocket events.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum StateUpdate {
    /// The header zone (the primary zone) started a new effect.
    EffectChanged { id: String, name: String },
    /// The header zone's effect was stopped.
    EffectStopped,
    /// The live scene's LED zones, refetched after a zone was added,
    /// removed, renamed, turned on or off, or dimmed, or the scene changed.
    ZonesChanged(Vec<ZoneInfo>),
    /// The active scene changed.
    SceneChanged {
        name: Option<String>,
        snapshot_locked: bool,
    },
    /// Global brightness changed.
    BrightnessChanged(u8),
    /// Rendering was paused.
    Paused,
    /// Rendering was resumed.
    Resumed,
    /// Device count changed (connected or disconnected).
    DeviceCountChanged(usize),
    /// Effect list was updated (rescan).
    EffectsRefreshed(Vec<EffectInfo>),
    /// Authoritative state snapshot from the WebSocket hello message.
    Snapshot {
        running: bool,
        paused: bool,
        brightness: u8,
        device_count: usize,
    },
}

/// Commands from the tray UI thread to the async daemon client.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TrayCommand {
    /// Apply the given effect by ID.
    ApplyEffect(String),
    /// Activate the given scene by ID.
    ActivateScene(String),
    /// Stop the currently active effect.
    StopEffect,
    /// Set global brightness (0-100).
    SetBrightness(u8),
    /// Set the reversible global output pause state.
    SetPaused(bool),
    /// Turn one zone on or off.
    SetZoneEnabled { zone_id: String, enabled: bool },
    /// Set one zone's own brightness (0-100).
    SetZoneBrightness { zone_id: String, percent: u8 },
    /// Open the web UI in the default browser.
    OpenWebUi,
    /// Switch the active daemon connection.
    SwitchServer(usize),
    /// Return to the server configured for this app.
    UseDefaultServer,
    /// Refresh the list of discoverable daemons.
    RefreshServers,
    /// Quit the desktop app.
    Quit,
}

// ── WebSocket response types (deserialization only) ────────────────────

/// WebSocket hello message from the daemon.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct WsHello {
    #[serde(rename = "type")]
    pub msg_type: String,
    #[serde(default)]
    pub server: Option<ServerIdentity>,
    pub state: Option<WsHelloState>,
}

/// State snapshot included in the WebSocket hello message.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct WsHelloState {
    pub running: bool,
    pub paused: bool,
    pub brightness: u8,
    pub device_count: usize,
}

/// A generic WebSocket event message from the daemon.
#[derive(Debug, Deserialize)]
pub struct WsEventMessage {
    #[serde(rename = "type")]
    pub msg_type: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub data: serde_json::Value,
}

impl WsEventMessage {
    #[must_use]
    pub fn requires_full_resync(&self) -> bool {
        self.msg_type == "event" && self.event == "resync_required"
    }

    #[must_use]
    pub fn is_destructive_effect_stop(&self) -> bool {
        self.msg_type == "event"
            && self.event == "effect_stopped"
            && self.data.get("reason").and_then(serde_json::Value::as_str) == Some("stopped")
    }

    /// The zone an event names, as its wire id.
    #[must_use]
    pub fn zone_id(&self) -> Option<&str> {
        self.data.get("zone_id").and_then(serde_json::Value::as_str)
    }

    /// An effect lifecycle event: the zone it names, and the header update
    /// it makes if that zone is the one the header follows. Which zone that
    /// is, and whether the tray needs to hear it at all, is the
    /// [`ZoneTracker`](crate::zone_tracker::ZoneTracker)'s call.
    #[must_use]
    pub fn effect_lifecycle(&self) -> Option<(&str, StateUpdate)> {
        if self.msg_type != "event" {
            return None;
        }
        let zone_id = self.zone_id()?;
        let update = match self.event.as_str() {
            "effect_started" => {
                let effect = &self.data["effect"];
                let id = effect["id"].as_str().unwrap_or_default().to_owned();
                let name = effect["name"].as_str().unwrap_or_default().to_owned();
                (!id.is_empty() || !name.is_empty())
                    .then_some(StateUpdate::EffectChanged { id, name })?
            }
            "effect_stopped" if self.is_destructive_effect_stop() => StateUpdate::EffectStopped,
            _ => return None,
        };
        Some((zone_id, update))
    }

    /// Whether this event can change what the tray's zone list shows: an
    /// LED zone added, removed, renamed, turned on or off, or dimmed, or a
    /// different scene with different zones. Control patches and screens'
    /// display zones change nothing the tray shows.
    #[must_use]
    pub fn changes_zone_list(&self) -> bool {
        if self.msg_type != "event" {
            return false;
        }
        match self.event.as_str() {
            "zone_changed" => {
                let role = self.data.get("role").and_then(serde_json::Value::as_str);
                let kind = self.data.get("kind").and_then(serde_json::Value::as_str);
                role != Some("display") && kind != Some("controls_patched")
            }
            "active_scene_changed" => true,
            _ => false,
        }
    }
}
