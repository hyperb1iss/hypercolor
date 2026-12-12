//! TUI-side state types — lightweight projections of daemon data.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use hypercolor_types::api::effects::EffectSourceKind;
pub use hypercolor_types::api::scene::{SceneDocument, SceneFence, ZoneResource};
pub use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::EffectCategory;
use hypercolor_types::layer::{LayerSource, SceneLayer};
use hypercolor_types::library::PresetId;
use hypercolor_types::scene::{ZoneId, ZoneRole};
use serde::{Deserialize, Deserializer, Serialize};

use crate::screen::ScreenId;

// ── Connection ──────────────────────────────────────────────────────

/// Connection status with the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

// ── App State ───────────────────────────────────────────────────────

/// Top-level shared state accessible by all components.
#[derive(Debug, Clone, Default)]
pub struct AppState {
    pub show_donate: bool,
    pub daemon: Option<DaemonState>,
    pub effects: Vec<EffectSummary>,
    pub devices: Vec<DeviceSummary>,
    pub favorites: Vec<String>,
    pub scenes: Vec<SceneSummary>,
    pub active_scene: Option<Arc<SceneDocument>>,
    /// Zone targeted by apply/control edits. `None` = the primary zone.
    pub focused_zone: Option<String>,
    pub spectrum: Option<Arc<SpectrumSnapshot>>,
    pub active_screen: ScreenId,
    pub connection_status: ConnectionStatus,
    pub disconnect_reason: Option<String>,
}

impl AppState {
    /// The zone that apply/control edits currently target.
    ///
    /// Falls back to the primary zone when no explicit focus is set or the
    /// focused zone no longer exists in the active scene.
    #[must_use]
    pub fn target_zone(&self) -> Option<&ZoneResource> {
        let scene = self.active_scene.as_deref()?;
        self.focused_zone
            .as_deref()
            .and_then(|id| scene_zone(scene, id))
            .or_else(|| primary_zone(scene))
    }

    /// The zone the live preview shows, or `None` while it shows the scene
    /// canvas. See [`preview_zone`].
    #[must_use]
    pub fn preview_zone(&self) -> Option<&ZoneResource> {
        preview_zone(self.active_scene.as_deref()?, self.focused_zone.as_deref())
    }

    /// The stream the live preview follows: [`Self::preview_zone`]'s own
    /// frames, or the scene canvas when it names no zone.
    #[must_use]
    pub fn preview_target(&self) -> PreviewTarget {
        self.preview_zone()
            .map_or(PreviewTarget::SceneCanvas, |zone| {
                PreviewTarget::Zone(zone.id)
            })
    }

    /// Replace the live scene, dropping the zone focus when its zone left
    /// the scene so the target and the preview fall back to the primary
    /// zone. Returns whether the focus was dropped.
    pub fn set_active_scene(&mut self, scene: Arc<SceneDocument>) -> bool {
        let focus_stale = self
            .focused_zone
            .as_deref()
            .is_some_and(|id| scene_zone(&scene, id).is_none());
        self.active_scene = Some(scene);
        if focus_stale {
            self.focused_zone = None;
        }
        focus_stale
    }

    /// Whether zones have their own brightness: the live scene has two or
    /// more LED zones. The zone brightness keys show and act only then.
    #[must_use]
    pub fn has_zone_brightness(&self) -> bool {
        self.active_scene
            .as_deref()
            .is_some_and(scene_has_multiple_led_zones)
    }

    /// The zone the zone brightness keys step: the zone target, when the
    /// scene has two or more LED zones and the target is one of them. A
    /// rig with one LED zone has one dimmer, the whole rig's, and a
    /// screen's zone keeps the screen's own brightness.
    #[must_use]
    pub fn zone_brightness_target(&self) -> Option<&ZoneResource> {
        let scene = self.active_scene.as_deref()?;
        if !scene_has_multiple_led_zones(scene) {
            return None;
        }
        self.target_zone().filter(|zone| is_led_zone(zone))
    }

    /// Take the scene revision a zone write of this client committed, so
    /// the next fenced write does not trip over this client's own change.
    ///
    /// Adopted only when the write was the one commit since the revision
    /// this client holds: a larger jump means another writer moved the
    /// scene too, and only a refetch may claim to have seen that. Returns
    /// whether the revision moved.
    pub fn adopt_own_commit(&mut self, fence: &SceneFence) -> bool {
        let Some(scene) = self.active_scene.as_mut() else {
            return false;
        };
        let same_run = fence
            .run_epoch
            .as_deref()
            .is_none_or(|run_epoch| run_epoch == scene.run_epoch);
        if !same_run || scene.revision.checked_add(1) != Some(fence.revision) {
            return false;
        }
        Arc::make_mut(scene).revision = fence.revision;
        true
    }

    /// Move the zone focus to the next or previous zone of the active
    /// scene, wrapping at either end. Returns the newly focused zone's
    /// name, or `None` when the scene has fewer than two zones.
    pub fn cycle_zone_focus(&mut self, forward: bool) -> Option<String> {
        let (zone_id, zone_name) = {
            let scene = self.active_scene.as_deref()?;
            if scene.zones.len() < 2 {
                return None;
            }
            let current = self
                .target_zone()
                .and_then(|target| scene.zones.iter().position(|zone| zone.id == target.id))
                .unwrap_or(0);
            let count = scene.zones.len();
            let next = if forward {
                (current + 1) % count
            } else {
                (current + count - 1) % count
            };
            let zone = &scene.zones[next];
            (zone.id.to_string(), zone.name.clone())
        };
        self.focused_zone = Some(zone_id);
        Some(zone_name)
    }
}

// ── Preview Target ──────────────────────────────────────────────────

/// The stream the live preview follows.
///
/// A multi-zone scene's scene canvas projects every zone into its devices'
/// layout boxes (Spec 86 §5.1), which reads as a patchwork, so the preview
/// shows one zone at a time through `zone_preview`. A single-zone scene's
/// canvas already is its one zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewTarget {
    /// The `canvas` topic.
    #[default]
    SceneCanvas,
    /// One zone's own frames from the `zone_preview` topic.
    Zone(ZoneId),
}

impl PreviewTarget {
    /// Whether a `zone_preview` frame naming `zone_id` belongs to this
    /// target. A scene-canvas target owns no zone frames.
    #[must_use]
    pub fn follows_zone(&self, zone_id: &[u8; 16]) -> bool {
        match self {
            Self::SceneCanvas => false,
            Self::Zone(id) => id.0.as_bytes() == zone_id,
        }
    }
}

// ── Scenes & Zones ──────────────────────────────────────────────────

/// One saved scene, as listed by `GET /scenes` (shared wire contract).
pub use hypercolor_types::api::scenes::SceneSummary;

/// Whether the live scene contains more than one authored zone.
#[must_use]
pub fn scene_is_multi_zone(scene: &SceneDocument) -> bool {
    scene.zones.len() > 1
}

/// Whether a zone lights LEDs. Display zones drive LCD faces, which the
/// preview never follows.
#[must_use]
pub fn is_led_zone(zone: &ZoneResource) -> bool {
    zone.role != ZoneRole::Display
}

/// Whether the live scene has two or more LED zones, the point at which
/// each zone gets its own preview, power, and brightness. Display zones
/// never count: they are a screen each, not a zone a user picks.
#[must_use]
pub fn scene_has_multiple_led_zones(scene: &SceneDocument) -> bool {
    scene.zones.iter().filter(|zone| is_led_zone(zone)).count() > 1
}

/// How far one zone brightness key press moves a zone, in percent.
pub const ZONE_BRIGHTNESS_STEP_PERCENT: u8 = 5;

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

/// The brightness one zone brightness key press moves `current` to: the
/// next multiple of [`ZONE_BRIGHTNESS_STEP_PERCENT`] up or down, so a
/// value set elsewhere (73%) lands on the grid (75% or 70%) instead of
/// staying off it. Clamped to `0.0..=1.0`.
#[must_use]
pub fn step_zone_brightness(current: f32, up: bool) -> f32 {
    let percent = brightness_percent(current);
    let step = ZONE_BRIGHTNESS_STEP_PERCENT;
    let next = if up {
        (percent / step + 1).saturating_mul(step).min(100)
    } else {
        percent
            .div_ceil(step)
            .saturating_sub(1)
            .saturating_mul(step)
    };
    f32::from(next) / 100.0
}

/// The zone a preview of `scene` shows, or `None` for the scene canvas.
///
/// A scene with one LED zone keeps its scene canvas, which already is
/// that zone. With more, the preview follows the zone target, so the
/// preview and every apply or control edit land on the same zone. The
/// web UI's zone chips work the same way. A target that is missing or is
/// a display zone falls back to the primary LED zone, the scene's Default
/// zone.
#[must_use]
pub fn preview_zone<'a>(
    scene: &'a SceneDocument,
    focused_zone: Option<&str>,
) -> Option<&'a ZoneResource> {
    if !scene_has_multiple_led_zones(scene) {
        return None;
    }
    focused_zone
        .and_then(|id| scene_zone(scene, id))
        .filter(|zone| is_led_zone(zone))
        .or_else(|| {
            scene
                .zones
                .iter()
                .find(|zone| zone.role == ZoneRole::Primary)
                .or_else(|| scene.zones.iter().find(|zone| is_led_zone(zone)))
        })
}

/// Look up a zone by its canonical wire id.
#[must_use]
pub fn scene_zone<'a>(scene: &'a SceneDocument, id: &str) -> Option<&'a ZoneResource> {
    scene.zones.iter().find(|zone| zone.id.to_string() == id)
}

/// Select the primary zone, falling back to the first authored zone.
#[must_use]
pub fn primary_zone(scene: &SceneDocument) -> Option<&ZoneResource> {
    scene
        .zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Primary)
        // A scene with no primary zone falls back to its first lighting
        // zone, never to a screen's zone: a face there has no scope to
        // tell it from an effect.
        .or_else(|| {
            scene
                .zones
                .iter()
                .find(|zone| zone.role != ZoneRole::Display)
        })
}

/// Select a zone's effect layer from a canonical zone resource: its top
/// effect layer with no scope, never an overlay or a screen's face.
#[must_use]
pub fn zone_effect_layer(zone: &ZoneResource) -> Option<&SceneLayer> {
    hypercolor_types::layer::zone_effect_layer(&zone.layers)
}

/// Select a zone's effect id from a canonical zone resource.
#[must_use]
pub fn zone_effect_id(zone: &ZoneResource) -> Option<String> {
    let LayerSource::Effect { effect_id, .. } = &zone_effect_layer(zone)?.source else {
        return None;
    };
    Some(effect_id.to_string())
}

/// Materialize the selected effect layer's controls for TUI widgets.
#[must_use]
pub fn zone_effect_controls(zone: &ZoneResource) -> HashMap<String, ControlValue> {
    let Some(layer) = zone_effect_layer(zone) else {
        return HashMap::new();
    };
    let LayerSource::Effect { controls, .. } = &layer.source else {
        return HashMap::new();
    };
    controls
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Update one selected effect control in a canonical zone resource.
pub fn set_zone_effect_control(zone: &mut ZoneResource, id: &str, value: &ControlValue) {
    let Some(layer) = hypercolor_types::layer::zone_effect_layer_mut(&mut zone.layers) else {
        return;
    };
    let LayerSource::Effect { controls, .. } = &mut layer.source else {
        return;
    };
    controls.insert(id.to_owned(), value.clone());
}

// ── Daemon State ────────────────────────────────────────────────────

/// Snapshot of the daemon's overall state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonState {
    pub running: bool,
    pub brightness: u8,
    pub fps_target: f32,
    pub fps_actual: f32,
    pub device_count: u32,
    pub total_leds: u32,
}

// ── Effects ─────────────────────────────────────────────────────────

/// Summary of an available effect.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub category: EffectCategory,
    pub source: EffectSourceKind,
    #[serde(default)]
    pub audio_reactive: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub controls: Vec<ControlDefinition>,
    #[serde(default)]
    pub presets: Vec<PresetTemplate>,
}

/// Definition of a user-adjustable control parameter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlDefinition {
    pub id: String,
    pub name: String,
    pub control_type: String,
    pub default_value: ControlValue,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub step: Option<f32>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub group: Option<String>,
    pub tooltip: Option<String>,
}

/// An effect-defined preset snapshot.
#[derive(Debug, Clone, Serialize)]
pub struct PresetTemplate {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub controls: std::collections::HashMap<String, ControlValue>,
}

#[derive(Deserialize)]
struct PresetTemplateWire {
    id: Option<String>,
    name: String,
    description: Option<String>,
    #[serde(default)]
    controls: HashMap<String, ControlValue>,
}

impl<'de> Deserialize<'de> for PresetTemplate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = PresetTemplateWire::deserialize(deserializer)?;
        let id = wire
            .id
            .filter(|id| !PresetId::normalize_key(id).is_empty())
            .unwrap_or_else(|| PresetId::stable(&wire.name).to_string());

        Ok(Self {
            id,
            name: wire.name,
            description: wire.description,
            controls: wire.controls,
        })
    }
}

// ── Devices ─────────────────────────────────────────────────────────

/// Summary of a connected device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub family: String,
    pub led_count: u32,
    pub state: String,
    pub fps: Option<f32>,
}

/// A daemon-managed virtual display simulator.
pub use hypercolor_types::api::simulators::SimulatedDisplay;

/// Selected source for the TUI preview surface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreviewSource {
    #[default]
    Canvas,
    Simulator(String),
}

impl PreviewSource {
    /// Return the selected simulator id, when the preview is simulator-backed.
    #[must_use]
    pub fn simulator_id(&self) -> Option<&str> {
        match self {
            Self::Canvas => None,
            Self::Simulator(id) => Some(id.as_str()),
        }
    }
}

// ── Canvas & Audio ──────────────────────────────────────────────────

/// A decoded canvas frame from the WebSocket binary stream.
#[derive(Debug, Clone)]
pub struct CanvasFrame {
    pub frame_number: u32,
    pub timestamp_ms: u32,
    pub width: u32,
    pub height: u32,
    /// RGB pixel data, 3 bytes per pixel, row-major.
    pub pixels: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasPreviewState {
    pub frame_number: u32,
    pub timestamp_ms: u32,
    pub width: u32,
    pub height: u32,
}

impl From<&CanvasFrame> for CanvasPreviewState {
    fn from(frame: &CanvasFrame) -> Self {
        Self {
            frame_number: frame.frame_number,
            timestamp_ms: frame.timestamp_ms,
            width: frame.width,
            height: frame.height,
        }
    }
}

/// A decoded audio spectrum snapshot from the WebSocket binary stream.
#[derive(Debug, Clone)]
pub struct SpectrumSnapshot {
    pub timestamp_ms: u32,
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub beat: bool,
    pub beat_confidence: f32,
    pub bpm: Option<f32>,
    pub bins: Vec<f32>,
}

// ── Notifications ───────────────────────────────────────────────────

/// Notification severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// A transient notification message.
#[derive(Debug, Clone)]
pub struct Notification {
    pub message: String,
    pub level: NotificationLevel,
}

impl Notification {
    /// What putting the Default scene on did, given the scene that is live
    /// afterwards, or `None` when it could not be read: a scene of a higher
    /// priority stays on over it.
    #[must_use]
    pub fn returned_to_default(live: Option<&SceneDocument>) -> Self {
        match live {
            Some(scene) if !scene.is_default => Self {
                message: format!("Default scene is on beneath {}", scene.name),
                level: NotificationLevel::Warning,
            },
            Some(_) => Self {
                message: "Returned to Default scene".to_owned(),
                level: NotificationLevel::Success,
            },
            None => Self {
                message: "Default scene activated; could not check which scene is on".to_owned(),
                level: NotificationLevel::Warning,
            },
        }
    }
}
