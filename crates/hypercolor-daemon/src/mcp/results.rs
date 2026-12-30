use hypercolor_types::api::effects::{EffectNetworkAccess, EffectSummary};
use hypercolor_types::api::scene::{
    SideEffectOutcome, TransitionType, ZoneLayoutResource, ZoneMember, ZoneResource, ZoneSceneRef,
};
use hypercolor_types::api::scenes::{ActivatedSceneRef, SceneSummary};
use hypercolor_types::api::system::InputSourceStatus;
use hypercolor_types::device::{DeviceOrigin, DeviceState, DriverPresentation};

use hypercolor_types::scene::SceneMutationMode;
use hypercolor_types::sensor::{SensorReading, SystemSnapshot};
use serde::Serialize;
use utoipa::ToSchema;

use hypercolor_types::api::displays::{DisplayFaceRendering, DisplayFaceScope};

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EffectCatalogResult {
    pub(crate) effects: Vec<EffectCatalogItem>,
    pub(crate) total: usize,
    pub(crate) has_more: bool,
    pub(crate) limit: u64,
    pub(crate) offset: u64,
}

/// One catalog row, rendered exactly as `GET /api/v1/effects` renders it
/// with the same `include`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EffectCatalogItem {
    #[serde(flatten)]
    pub(crate) summary: EffectSummary,
}

/// Result of `install_effect`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct InstalledEffectResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cleanup_token: Option<String>,
    pub(crate) id: String,
    pub(crate) name: String,
    /// Where the page was installed.
    pub(crate) path: String,
    /// Controls the page declares.
    pub(crate) controls: usize,
    /// Presets the page bundles.
    pub(crate) presets: usize,
    /// Whether an effect with this file name was replaced in place.
    pub(crate) replaced_existing: bool,
    /// Console cursor taken just before the install; pass it to
    /// `get_effect_console` as `after` to read only the new page's output.
    pub(crate) console_after: u64,
    /// The sites the page asks to use, when it asks for any. Until `allowed`
    /// is true it runs without a connection, and only the owner can allow it,
    /// in the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) network: Option<EffectNetworkAccess>,
}

/// Metadata for the images `capture_canvas` returns, in the same order.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CanvasCaptureResult {
    pub(crate) frames: Vec<CanvasCaptureFrameResult>,
    /// Canvas width the frames were rendered at.
    pub(crate) source_width: u32,
    /// Canvas height the frames were rendered at.
    pub(crate) source_height: u32,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CanvasCaptureFrameResult {
    pub(crate) frame_number: u32,
    pub(crate) timestamp_ms: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// False when the render thread published nothing new during the capture.
    pub(crate) fresh: bool,
    pub(crate) mime_type: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct OutputPowerResult {
    /// Global output power, or the named zone's power: `running` when it
    /// is on, `paused` when it is off.
    pub(crate) state: hypercolor_types::api::output::OutputPowerMode,
    /// The zone that was switched. Absent when the call changed global
    /// output power.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) zone: Option<ZoneRef>,
    /// Global output power when the call switched a zone: a zone that is
    /// on stays dark while this is `paused`. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) global_state: Option<hypercolor_types::api::output::OutputPowerMode>,
}

/// The zone a tool acted on.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ZoneRef {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// One lighting zone of the live scene, as `get_status` and
/// `hypercolor://zones` list it. Display zones are left out: each
/// screen has its own, and they are driven through the display tools.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ZoneStatusResult {
    pub(crate) id: String,
    pub(crate) name: String,
    /// `primary` for the zone content goes to when a tool names none,
    /// `custom` for every other lighting zone.
    #[schema(value_type = String, pattern = "^(primary|custom)$")]
    pub(crate) role: hypercolor_types::scene::ZoneRole,
    /// Whether the zone is switched on.
    pub(crate) enabled: bool,
    /// The zone's own brightness, 0-100, applied beneath global brightness.
    pub(crate) brightness: u8,
    /// The effect the zone runs, when it runs one the catalog knows.
    pub(crate) effect: Option<EffectRef>,
    /// How many device outputs the zone holds.
    pub(crate) member_count: usize,
    /// The scene the zone shows. While its mode is `snapshot`, layer and
    /// control edits in the zone are refused; power, brightness, and a new
    /// effect or color always land.
    pub(crate) scene: Option<hypercolor_types::api::scene::ZoneSceneRef>,
}

/// The `hypercolor://zones` resource.
#[derive(Debug, Serialize)]
pub(crate) struct ZoneListResult {
    pub(crate) zones: Vec<ZoneStatusResult>,
    pub(crate) total: usize,
}

/// A lighting zone after an edit. Rig geometry and member identities
/// are opt-in because neither changes during a layer edit.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EditedZone {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) audio: hypercolor_types::scene::ZoneAudio,
    pub(crate) color: Option<String>,
    #[schema(value_type = Option<Object>)]
    pub(crate) display_target: Option<hypercolor_types::scene::DisplayFaceTarget>,
    #[schema(value_type = String)]
    pub(crate) role: hypercolor_types::scene::ZoneRole,
    pub(crate) enabled: bool,
    pub(crate) brightness: f32,
    pub(crate) scene: Option<ZoneSceneRef>,
    pub(crate) layers: Vec<hypercolor_types::layer::SceneLayer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) members: Option<Vec<ZoneMember>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) layout: Option<ZoneLayoutResource>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AddLayerResult {
    #[serde(flatten)]
    pub(crate) zone: EditedZone,
    pub(crate) run_epoch: String,
    pub(crate) revision: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AdjustControlsResult {
    pub(crate) zone: EditedZone,
    pub(crate) run_epoch: String,
    pub(crate) revision: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DeviceInventoryResult {
    pub(crate) devices: Vec<DeviceInventoryItem>,
    pub(crate) summary: DeviceInventorySummary,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DeviceInventoryItem {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) vendor: String,
    pub(crate) family: String,
    pub(crate) origin: DeviceOrigin,
    pub(crate) presentation: DriverPresentation,
    pub(crate) transport: String,
    pub(crate) state: DeviceState,
    pub(crate) led_count: u32,
    pub(crate) segments: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DeviceInventorySummary {
    pub(crate) total: usize,
    pub(crate) connected: usize,
    pub(crate) total_leds: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct BrightnessResult {
    pub(crate) brightness: u8,
    pub(crate) scope: BrightnessScope,
    pub(crate) previous_brightness: u8,
    /// The zone whose brightness changed, when `scope` is `zone`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) zone: Option<ZoneRef>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrightnessScope {
    Global,
    Zone,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StatusResult {
    pub(crate) running: bool,
    pub(crate) paused: bool,
    pub(crate) brightness: u8,
    pub(crate) fps: FpsResult,
    pub(crate) effect: Option<EffectRef>,
    pub(crate) effect_count: usize,
    pub(crate) scene_count: usize,
    pub(crate) devices: DeviceStatusSummary,
    pub(crate) inputs: InputStatusResult,
    /// The live scene's lighting zones, in scene order.
    pub(crate) zones: Vec<ZoneStatusResult>,
    pub(crate) uptime_seconds: u64,
    pub(crate) version: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct FpsResult {
    pub(crate) target: u32,
    pub(crate) capacity: f32,
    pub(crate) delivered: f64,
    pub(crate) actual: f32,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EffectRef {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DeviceStatusSummary {
    pub(crate) connected: usize,
    pub(crate) total: usize,
    pub(crate) total_leds: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct InputStatusResult {
    pub(crate) audio: InputAvailability,
    pub(crate) screen: InputAvailability,
    pub(crate) input: InteractionAvailability,
    pub(crate) input_devices_opened: usize,
    pub(crate) input_devices_denied: usize,
    pub(crate) input_degraded: Option<String>,
    pub(crate) source_graph_generation: u64,
    pub(crate) sources: Vec<InputSourceStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InputAvailability {
    Enabled,
    Disabled,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InteractionAvailability {
    Enabled,
    Disabled,
    BlockedPermissions,
    NoInteractiveSession,
    Unavailable,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ActivateSceneResult {
    pub(crate) activated: bool,
    pub(crate) scene: ActivatedSceneRef,
    pub(crate) transition_ms: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SceneListResult {
    pub(crate) scenes: Vec<SceneListItem>,
    pub(crate) total: usize,
}

/// One scene row, the REST summary plus whether it is the active scene.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SceneListItem {
    #[serde(flatten)]
    pub(crate) summary: SceneSummary,
    pub(crate) active: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CreateSceneResult {
    pub(crate) cleanup_token: String,
    pub(crate) scene_id: String,
    pub(crate) name: String,
    pub(crate) enabled: bool,
    #[schema(value_type = String, pattern = "^(live|snapshot)$")]
    pub(crate) mutation_mode: SceneMutationMode,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AudioStateResult {
    pub(crate) enabled: bool,
    pub(crate) levels: AudioLevelsResult,
    pub(crate) beat: BeatResult,
    pub(crate) spectrum_bins: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AudioLevelsResult {
    pub(crate) overall: f32,
    pub(crate) bass: f32,
    pub(crate) mid: f32,
    pub(crate) treble: f32,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct BeatResult {
    pub(crate) detected: bool,
    pub(crate) confidence: f32,
    pub(crate) bpm_estimate: Option<f32>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SensorDataResult {
    pub(crate) snapshot: SystemSnapshot,
    pub(crate) reading: Option<SensorReading>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct LayoutResult {
    pub(crate) layout: LayoutSummaryResult,
    pub(crate) zones: Vec<LayoutZoneResult>,
    pub(crate) total_devices: usize,
    pub(crate) total_leds: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct LayoutSummaryResult {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) canvas_width: u32,
    pub(crate) canvas_height: u32,
    pub(crate) zone_count: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct LayoutZoneResult {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) device_id: String,
    pub(crate) led_count: u32,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DisplayFaceResult {
    pub(crate) device: DisplayDeviceResult,
    pub(crate) scope: DisplayFaceScope,
    pub(crate) live_scope: Option<DisplayFaceScope>,
    pub(crate) cleared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scene_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) effect: Option<EffectSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) zone: Option<ZoneResource>,
    /// What is on the panel over its backdrop: the scene's layers, the
    /// kept default face, or neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rendering: Option<DisplayFaceRendering>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DisplayDeviceResult {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) vendor: String,
    pub(crate) family: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) circular: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ApplyEffectResult {
    pub(crate) zone: EditedZone,
    pub(crate) run_epoch: String,
    pub(crate) revision: u64,
    pub(crate) transition: TransitionType,
    pub(crate) output: SideEffectOutcome,
    /// Global power observed after a zone-scoped change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) global_state: Option<hypercolor_types::api::output::OutputPowerMode>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ZoneControlResult {
    pub(crate) zone: ZoneRef,
    pub(crate) owner: String,
    pub(crate) changed_devices: Vec<String>,
    pub(crate) released_devices: Vec<String>,
    pub(crate) global_output: hypercolor_types::api::output::OutputResource,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct InspectZoneResult {
    /// Session releases made by this zone or affecting its current members.
    pub(crate) released_devices: Vec<String>,
    /// Admission is blocked while these controllers await driver cleanup.
    pub(crate) pending_devices: Vec<String>,
    pub(crate) run_epoch: String,
    pub(crate) revision: u64,
    pub(crate) zone: ZoneResource,
    pub(crate) global_output: hypercolor_types::api::output::OutputResource,
    /// Member IDs an add_layer call would target with these output selectors.
    pub(crate) selected_outputs: Vec<String>,
    /// Time of the device sample, independent of the scene revision.
    pub(crate) sampled_at_ms: Option<i64>,
    pub(crate) delivery: Vec<ZoneDelivery>,
    /// Selected members with no matching device queue in the sample.
    pub(crate) unobserved_outputs: Vec<String>,
}

/// Device-wide counters. A queue can serve several zones. Completion measures
/// transport activity and cannot confirm a particular lamp's physical state.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ZoneDelivery {
    pub(crate) device_id: String,
    pub(crate) backend_id: String,
    pub(crate) outputs: Vec<String>,
    pub(crate) queue_generation: u64,
    pub(crate) worker_finished: bool,
    pub(crate) transport_completed: u64,
    pub(crate) transport_failed: u64,
    pub(crate) transport_declined: u64,
    pub(crate) last_sent_ago_ms: Option<u64>,
    pub(crate) last_error: Option<String>,
}
