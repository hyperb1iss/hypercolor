//! Event bus — the nervous system of Hypercolor.
//!
//! Three communication patterns coexist on the [`HypercolorBus`]:
//!
//! - **Broadcast events** — discrete state changes (device connected, effect changed).
//!   Every subscriber sees every event via `tokio::sync::broadcast`.
//! - **Frame data** — latest LED colors via `tokio::sync::watch`. Subscribers skip stale frames.
//! - **Spectrum data** — latest audio analysis via `tokio::sync::watch`. Same semantics.
//! - **Canvas previews** — latest render and screen-source canvases via `tokio::sync::watch`.
//! - **Authoritative scene canvases** — latest full-scene display surface for non-preview consumers.
//! - **Per-zone canvases** — latest render-zone canvases via per-zone `tokio::sync::watch`.
//! - **Output demand**: [`OutputDemandSignal`] wakes a producer that idles while
//!   nothing consumes its output, whenever a lane gains a receiver, a demand hold is
//!   taken, or an event is published.
//!
//! The bus is `Send + Sync` and cloneable. Channel operations are lock-free;
//! low-frequency status-event deduplication uses a short critical section.

mod demand;
mod filter;

pub use demand::{ArmedOutputDemand, OutputDemandHold, OutputDemandSignal};
pub use filter::{EventFilter, FilteredEventReceiver};

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use serde::{Serialize, Serializer};
use tokio::sync::{broadcast, watch};

use crate::input::{SourceFreshness, SourceKind, SourceState, SourceStatus};
use hypercolor_types::canvas::{Canvas, PublishedSurface};
use hypercolor_types::device::{DeviceId, DisplayFrameFormat};
use hypercolor_types::event::{FrameData, HypercolorEvent, SpectrumData};
use hypercolor_types::layer::BlendMode;
use hypercolor_types::scene::{DisplayFaceTarget, SceneId, ZoneId};
use hypercolor_types::spatial::{EdgeBehavior, NormalizedPosition};

// ── Constants ────────────────────────────────────────────────────────────

/// Broadcast channel capacity.
///
/// 256 events handles burst scenarios (e.g., 8 devices connecting
/// simultaneously during discovery) while keeping memory usage under
/// ~128 KB. At steady-state (~10-30 events/sec), this provides
/// ~8-25 seconds of runway for a stalled subscriber.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Extension-event source used for input health transitions.
pub const INPUT_STATUS_EVENT_SOURCE: &str = "input";

/// Extension-event kind used for input health transitions.
pub const INPUT_STATUS_EVENT_KIND: &str = "source_status_changed";

static NEXT_DISPLAY_YUV420_STORAGE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct InputSourceStatusEvent {
    source_id: String,
    kind: &'static str,
    backend: String,
    configured: bool,
    consented: bool,
    demanded: bool,
    active_consumer_count: usize,
    state: &'static str,
    freshness: &'static str,
    source_graph_generation: u64,
    session_generation: u64,
    resource_count: usize,
    denied_resource_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifecycle_issue_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    freshness_issue_code: Option<String>,
    retired: bool,
}

impl From<&SourceStatus> for InputSourceStatusEvent {
    fn from(status: &SourceStatus) -> Self {
        Self {
            source_id: status.source_id.to_string(),
            kind: source_kind_name(status.kind),
            backend: status.backend.to_string(),
            configured: status.configured,
            consented: status.consented,
            demanded: status.demanded,
            active_consumer_count: status.active_consumer_count,
            state: source_state_name(status.state),
            freshness: source_freshness_name(status.freshness),
            source_graph_generation: status.source_graph_generation,
            session_generation: status.session_generation,
            resource_count: status.resource_count,
            denied_resource_count: status.denied_resource_count,
            lifecycle_issue_code: status.issue.as_ref().map(|issue| issue.code.to_string()),
            freshness_issue_code: status
                .freshness_issue
                .as_ref()
                .map(|issue| issue.code.to_string()),
            retired: status.retired,
        }
    }
}

impl InputSourceStatusEvent {
    fn generation_regresses_from(&self, published: &Self) -> bool {
        self.source_graph_generation < published.source_graph_generation
            || (self.source_graph_generation == published.source_graph_generation
                && self.session_generation < published.session_generation)
    }
}

// ── TimestampedEvent ─────────────────────────────────────────────────────

/// An event wrapped with timing metadata.
///
/// The bus adds timestamps at publish time so event producers
/// don't need to worry about clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventTimestamp(u64);

impl EventTimestamp {
    #[must_use]
    pub fn now() -> Self {
        let duration = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();

        #[expect(clippy::cast_possible_truncation, clippy::as_conversions)]
        let epoch_millis = duration.as_millis() as u64;
        Self(epoch_millis)
    }

    #[must_use]
    pub const fn from_epoch_millis(epoch_millis: u64) -> Self {
        Self(epoch_millis)
    }

    #[must_use]
    pub const fn epoch_millis(self) -> u64 {
        self.0
    }
}

impl fmt::Display for EventTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total_secs = self.0 / 1_000;
        let millis = self.0 % 1_000;
        let (year, month, day, hour, minute, second) = epoch_to_utc(total_secs);

        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
        )
    }
}

impl Serialize for EventTimestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

// ── PublicationClock ─────────────────────────────────────────────────────

/// The clock every bus publication is stamped against.
///
/// Pairs the wall clock with one monotonic origin taken when the bus is
/// created and a random identity for that origin. Wall stamps follow the
/// host clock through steps and slews; monotonic stamps never move
/// backwards and do not jump when the wall clock is stepped, though the
/// platform clock (`CLOCK_MONOTONIC` on Linux) can follow NTP frequency
/// corrections. They are comparable only between readings that share an
/// epoch. A restarted daemon builds a new
/// bus, so it gets a new origin and a new epoch id.
#[derive(Clone, Copy, Debug)]
pub struct PublicationClock {
    origin: Instant,
    epoch: uuid::Uuid,
    wall: fn() -> EventTimestamp,
}

/// One reading of a [`PublicationClock`], both halves taken together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockStamp {
    /// Wall-clock time with millisecond precision.
    pub timestamp: EventTimestamp,
    /// Microseconds since the clock's monotonic origin.
    pub mono_us: u64,
}

impl PublicationClock {
    /// Start a clock with a fresh origin and epoch, reading the host wall clock.
    #[must_use]
    pub fn new() -> Self {
        Self::with_wall_clock(EventTimestamp::now)
    }

    /// Start a clock whose wall half comes from `wall` instead of the host.
    ///
    /// The monotonic half still reads the real monotonic clock, which is
    /// what lets a test step the wall clock and observe that `mono_us`
    /// does not follow it. Test-only: production clocks use [`Self::new`].
    #[doc(hidden)]
    #[must_use]
    pub fn with_wall_clock(wall: fn() -> EventTimestamp) -> Self {
        Self {
            origin: Instant::now(),
            epoch: uuid::Uuid::new_v4(),
            wall,
        }
    }

    /// Identity of this clock's monotonic origin.
    #[must_use]
    pub const fn epoch(&self) -> uuid::Uuid {
        self.epoch
    }

    /// Microseconds elapsed on the monotonic clock since the origin.
    #[must_use]
    pub fn mono_us(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// Read the wall and monotonic halves together.
    #[must_use]
    pub fn stamp(&self) -> ClockStamp {
        ClockStamp {
            timestamp: (self.wall)(),
            mono_us: self.mono_us(),
        }
    }
}

impl Default for PublicationClock {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TimestampedEvent {
    /// ISO 8601 wall-clock timestamp with millisecond precision.
    pub timestamp: EventTimestamp,
    /// Microseconds on the bus's [`PublicationClock`], taken at publish.
    pub mono_us: u64,
    /// The event payload.
    #[serde(flatten)]
    pub event: HypercolorEvent,
}

impl TimestampedEvent {
    /// The publication stamp the bus attached to this event.
    #[must_use]
    pub const fn stamp(&self) -> ClockStamp {
        ClockStamp {
            timestamp: self.timestamp,
            mono_us: self.mono_us,
        }
    }
}

/// Raw render canvas payload for WebSocket preview streaming.
///
/// Always stores RGBA bytes regardless of downstream transport format.
#[derive(Clone, Debug)]
pub struct CanvasFrame {
    /// Monotonically increasing frame counter.
    pub frame_number: u32,
    /// Millis since daemon start.
    pub timestamp_ms: u32,
    /// Canvas width in pixels.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
    surface: PublishedSurface,
    reduced_preview: bool,
}

impl CanvasFrame {
    /// Creates an empty frame payload.
    #[must_use]
    pub fn empty() -> Self {
        Self::from_surface(PublishedSurface::empty())
    }

    /// Snapshot a canvas for transport.
    #[must_use]
    pub fn from_canvas(canvas: &Canvas, frame_number: u32, timestamp_ms: u32) -> Self {
        Self::from_surface(PublishedSurface::from_canvas(
            canvas,
            frame_number,
            timestamp_ms,
        ))
    }

    /// Publish an existing immutable surface without rebuilding its RGBA storage.
    #[must_use]
    pub fn from_surface(surface: PublishedSurface) -> Self {
        Self {
            frame_number: surface.frame_number(),
            timestamp_ms: surface.timestamp_ms(),
            width: surface.width(),
            height: surface.height(),
            surface,
            reduced_preview: false,
        }
    }

    /// Record whether this preview was reduced from the render canvas.
    /// A readback can finish after a viewer requests a different size.
    #[must_use]
    pub fn with_canvas_extent(mut self, width: u32, height: u32) -> Self {
        self.reduced_preview =
            self.width > 0 && self.height > 0 && (self.width < width || self.height < height);
        self
    }

    /// Whether the preview contains fewer pixels than the render canvas.
    #[must_use]
    pub const fn is_reduced_preview(&self) -> bool {
        self.reduced_preview
    }

    /// Consume a canvas without cloning its RGBA backing buffer.
    #[must_use]
    pub fn from_owned_canvas(canvas: Canvas, frame_number: u32, timestamp_ms: u32) -> Self {
        Self::from_owned_canvas_with_copy_info(canvas, frame_number, timestamp_ms).0
    }

    /// Consume a canvas and report whether RGBA ownership required a copy.
    #[must_use]
    pub fn from_owned_canvas_with_copy_info(
        canvas: Canvas,
        frame_number: u32,
        timestamp_ms: u32,
    ) -> (Self, bool) {
        let (surface, copied) =
            PublishedSurface::from_owned_canvas_with_copy_info(canvas, frame_number, timestamp_ms);
        (Self::from_surface(surface), copied)
    }

    /// Immutable published surface backing this frame.
    #[must_use]
    pub const fn surface(&self) -> &PublishedSurface {
        &self.surface
    }

    /// RGBA canvas bytes in row-major order.
    #[must_use]
    pub fn rgba_bytes(&self) -> &[u8] {
        self.surface.rgba_bytes()
    }
}

#[derive(Clone, Debug)]
pub struct ZonePreviewFrame {
    pub scene_id: SceneId,
    pub zone_id: ZoneId,
    pub frame: CanvasFrame,
}

/// Latest ambilight zone grid extracted from screen capture.
///
/// Carries the smoothed, color-tuned per-sector colors exactly as
/// screen-reactive effects consume them — the truth signal for ambilight
/// previews and external observers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenZonesFrame {
    /// Monotonically increasing frame counter.
    pub frame_number: u32,
    /// Millis since daemon start.
    pub timestamp_ms: u32,
    /// Source capture width in pixels (pre-downscale).
    pub source_width: u32,
    /// Source capture height in pixels (pre-downscale).
    pub source_height: u32,
    /// Effective zone grid columns after letterbox cropping.
    pub grid_cols: u32,
    /// Effective zone grid rows after letterbox cropping.
    pub grid_rows: u32,
    /// Detected letterbox bars in grid units: top, bottom, left, right.
    pub letterbox: [u32; 4],
    /// Row-major RGB zone colors, `grid_cols * grid_rows` entries.
    pub colors: Arc<Vec<[u8; 3]>>,
}

impl ScreenZonesFrame {
    /// Whether this frame carries no zone data (capture idle or empty).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty()
    }

    /// Whether two frames carry identical zone content, ignoring frame
    /// metadata — used to skip redundant watch publications.
    #[must_use]
    pub fn same_content(&self, other: &Self) -> bool {
        self.grid_cols == other.grid_cols
            && self.grid_rows == other.grid_rows
            && self.source_width == other.source_width
            && self.source_height == other.source_height
            && self.letterbox == other.letterbox
            && self.colors == other.colors
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayYuv420StorageIdentity {
    pub id: u64,
}

#[derive(Clone, Debug)]
pub struct DisplayYuv420Frame {
    pub frame_number: u32,
    pub timestamp_ms: u32,
    pub width: u32,
    pub height: u32,
    pub y_stride: u32,
    pub uv_stride: u32,
    pub y_plane_len: usize,
    pub u_plane_len: usize,
    storage: DisplayYuv420StorageIdentity,
    data: Arc<Vec<u8>>,
}

impl DisplayYuv420Frame {
    #[must_use]
    pub fn from_vec(
        data: Vec<u8>,
        width: u32,
        height: u32,
        y_stride: u32,
        uv_stride: u32,
        y_plane_len: usize,
        u_plane_len: usize,
        frame_number: u32,
        timestamp_ms: u32,
    ) -> Self {
        Self {
            frame_number,
            timestamp_ms,
            width,
            height,
            y_stride,
            uv_stride,
            y_plane_len,
            u_plane_len,
            storage: DisplayYuv420StorageIdentity {
                id: NEXT_DISPLAY_YUV420_STORAGE_ID.fetch_add(1, Ordering::Relaxed),
            },
            data: Arc::new(data),
        }
    }

    #[must_use]
    pub fn y_plane(&self) -> &[u8] {
        &self.data[..self.y_plane_len]
    }

    #[must_use]
    pub fn u_plane(&self) -> &[u8] {
        let start = self.y_plane_len;
        let end = start.saturating_add(self.u_plane_len);
        &self.data[start..end]
    }

    #[must_use]
    pub fn v_plane(&self) -> &[u8] {
        let start = self.y_plane_len.saturating_add(self.u_plane_len);
        &self.data[start..]
    }

    #[must_use]
    pub const fn storage_identity(&self) -> DisplayYuv420StorageIdentity {
        self.storage
    }

    #[must_use]
    pub fn with_frame_metadata(&self, frame_number: u32, timestamp_ms: u32) -> Self {
        Self {
            frame_number,
            timestamp_ms,
            width: self.width,
            height: self.height,
            y_stride: self.y_stride,
            uv_stride: self.uv_stride,
            y_plane_len: self.y_plane_len,
            u_plane_len: self.u_plane_len,
            storage: self.storage,
            data: Arc::clone(&self.data),
        }
    }
}

/// A backdrop the display worker finishes for its screen: the canvas of the
/// zone that places the screen, with that zone's viewport for it.
///
/// The viewport travels with the pixels it applies to, so a worker never
/// crops one scene's canvas through another scene's placement.
#[derive(Clone, Debug)]
pub struct DisplayBackdropFrame {
    pub frame: CanvasFrame,
    pub viewport: DisplayZoneViewport,
    /// Whether `frame` is already the screen's crop: the picture the
    /// viewport would cut from the zone's canvas, made by the render thread
    /// while it mixes two of them through a scene transition. The worker
    /// fits it to the panel as it is, and the viewport still says how a
    /// face over it turns.
    pub cropped: bool,
}

#[derive(Clone, Debug)]
pub enum DisplayZoneFrame {
    Canvas(CanvasFrame),
    Yuv420(DisplayYuv420Frame),
    /// A zone canvas for the display worker to crop, where the render
    /// thread's compositor does not finalize display frames itself.
    Backdrop(DisplayBackdropFrame),
    /// The black picture of a screen that has nothing to show: output is
    /// off, or the zone that places the screen shows nothing. A screen with
    /// a backlight turns it off. An effect that draws black is a `Canvas`,
    /// and its screen stays lit.
    Dark(CanvasFrame),
}

impl DisplayZoneFrame {
    #[must_use]
    pub fn empty() -> Self {
        Self::Canvas(CanvasFrame::empty())
    }

    #[must_use]
    pub fn from_surface(surface: PublishedSurface) -> Self {
        Self::Canvas(CanvasFrame::from_surface(surface))
    }

    /// What every screen shows while output is off: `frame`, which is
    /// `color` all over. Black is no picture at all, so the screen goes
    /// dark; any other color was asked for and needs the screen lit.
    #[must_use]
    pub fn while_output_is_off(frame: CanvasFrame, color: [u8; 3]) -> Self {
        if color == [0, 0, 0] {
            Self::Dark(frame)
        } else {
            Self::Canvas(frame)
        }
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        match self {
            Self::Canvas(frame) | Self::Dark(frame) => frame.width,
            Self::Yuv420(frame) => frame.width,
            Self::Backdrop(backdrop) => backdrop.frame.width,
        }
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        match self {
            Self::Canvas(frame) | Self::Dark(frame) => frame.height,
            Self::Yuv420(frame) => frame.height,
            Self::Backdrop(backdrop) => backdrop.frame.height,
        }
    }

    #[must_use]
    pub fn rgba_bytes(&self) -> &[u8] {
        match self {
            Self::Canvas(frame) | Self::Dark(frame) => frame.rgba_bytes(),
            Self::Yuv420(_) => &[],
            Self::Backdrop(backdrop) => backdrop.frame.rgba_bytes(),
        }
    }

    #[must_use]
    pub fn with_frame_metadata(&self, frame_number: u32, timestamp_ms: u32) -> Self {
        match self {
            Self::Canvas(frame) => Self::Canvas(CanvasFrame::from_surface(
                frame
                    .surface()
                    .with_frame_metadata(frame_number, timestamp_ms),
            )),
            Self::Dark(frame) => Self::Dark(CanvasFrame::from_surface(
                frame
                    .surface()
                    .with_frame_metadata(frame_number, timestamp_ms),
            )),
            Self::Yuv420(frame) => {
                Self::Yuv420(frame.with_frame_metadata(frame_number, timestamp_ms))
            }
            Self::Backdrop(backdrop) => Self::Backdrop(DisplayBackdropFrame {
                frame: CanvasFrame::from_surface(
                    backdrop
                        .frame
                        .surface()
                        .with_frame_metadata(frame_number, timestamp_ms),
                ),
                viewport: backdrop.viewport,
                cropped: backdrop.cropped,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayZoneTarget {
    pub device_id: DeviceId,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub finalized: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayZoneOutputRoute {
    pub device_id: DeviceId,
    pub width: u32,
    pub height: u32,
    pub circular: bool,
    pub brightness: f32,
    pub frame_format: DisplayFrameFormat,
    pub viewport: DisplayZoneViewport,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayZoneViewport {
    pub position: NormalizedPosition,
    pub size: NormalizedPosition,
    pub rotation: f32,
    pub scale: f32,
    pub edge_behavior: EdgeBehavior,
}

impl From<DisplayFaceTarget> for DisplayZoneTarget {
    fn from(value: DisplayFaceTarget) -> Self {
        Self {
            device_id: value.device_id,
            blend_mode: value.blend_mode,
            opacity: value.opacity,
            finalized: false,
        }
    }
}

impl From<&DisplayFaceTarget> for DisplayZoneTarget {
    fn from(value: &DisplayFaceTarget) -> Self {
        Self {
            device_id: value.device_id,
            blend_mode: value.blend_mode,
            opacity: value.opacity,
            finalized: false,
        }
    }
}

/// One screen the display output thread drives, authored by that thread.
///
/// A screen's backdrop is the frame of the zone that places it, seen through
/// that zone's placement of the screen (Spec 95 §5.10). The render thread
/// finds that zone in the scene it is rendering, from the layout ids named
/// here, so the placement always belongs to the frame it is applied to.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenBackdropRoute {
    /// The layout device ids whose outputs belong to the screen's device.
    pub layout_device_ids: Vec<String>,
    /// Whether the device also drives LEDs.
    pub has_led_segments: bool,
    /// The screen's surface. Its viewport is the one a screen no zone
    /// places shows a face through: the whole canvas, turned the way the
    /// panel is mounted.
    pub output: DisplayZoneOutputRoute,
    /// Frame rate cap for the screen while it shows its backdrop alone.
    pub target_fps: u32,
}

/// The screens the render thread makes a display lane for, worked out from
/// one publication of the screen set.
///
/// Display output holds render demand for a previewed screen whose lane has
/// not arrived, and the render thread is the only one who knows whether one
/// will: a screen no zone places and no live face is shown on gets none.
/// This is its answer, so the hold can end when the answer is no.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenLanePlan {
    /// The revision of the screen set the render thread read.
    pub routes_revision: u64,
    /// The screens it makes a lane for.
    pub screens: Arc<HashSet<DeviceId>>,
}

/// The display lane id of a screen's backdrop.
///
/// A screen without a face has no display zone, so its backdrop travels the
/// per-zone display channels under an id derived from the screen's device.
/// The id is stable for the device and distinct from every scene zone's.
#[must_use]
pub fn screen_backdrop_lane_id(device_id: DeviceId) -> ZoneId {
    const NAMESPACE: uuid::Uuid = uuid::Uuid::from_u128(0x7363_7265_656e_2d62_6163_6b64_726f_7073);
    ZoneId(uuid::Uuid::new_v5(
        &NAMESPACE,
        device_id.as_uuid().as_bytes(),
    ))
}

#[derive(Debug, Default)]
struct DisplayZoneTargetRegistry {
    revision: u64,
    targets: HashMap<ZoneId, DisplayZoneTarget>,
}

#[derive(Debug, Default)]
struct DisplayZoneOutputRouteRegistry {
    revision: u64,
    routes: HashMap<ZoneId, DisplayZoneOutputRoute>,
}

#[derive(Debug, Default)]
struct ScreenBackdropRouteRegistry {
    revision: u64,
    routes: Arc<HashMap<DeviceId, ScreenBackdropRoute>>,
}

#[derive(Debug, Default)]
struct ScreenLanePlanRegistry {
    revision: u64,
    plan: Option<ScreenLanePlan>,
}

/// Immutable counters for one latest-value bus lane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchLaneStats {
    /// Number of active receivers derived from the watch sender.
    pub receivers: usize,
    /// Number of logical values published through the lane.
    pub published: u64,
    /// Number of successful watch value replacements.
    pub revision: u64,
}

/// A typed latest-value channel with authoritative publication telemetry.
#[derive(Debug)]
pub struct WatchLane<T> {
    sender: watch::Sender<T>,
    published: AtomicU64,
    revision: AtomicU64,
    demand: Arc<OutputDemandSignal>,
}

impl<T> WatchLane<T> {
    /// Create a lane with its initial latest value.
    #[must_use]
    pub fn new(initial: T) -> Self {
        Self::with_demand_signal(initial, Arc::default())
    }

    fn with_demand_signal(initial: T, demand: Arc<OutputDemandSignal>) -> Self {
        let (sender, _) = watch::channel(initial);
        Self {
            sender,
            published: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            demand,
        }
    }

    /// Subscribe to the latest value.
    ///
    /// A new receiver is new output demand, so subscribing notifies the
    /// lane's [`OutputDemandSignal`].
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<T> {
        let receiver = self.sender.subscribe();
        self.demand.notify();
        receiver
    }

    /// Number of live receivers.
    #[must_use]
    pub fn receiver_count(&self) -> usize {
        self.sender.receiver_count()
    }

    /// Borrow the latest published value.
    #[must_use]
    pub fn borrow(&self) -> watch::Ref<'_, T> {
        self.sender.borrow()
    }

    /// Publish a value when at least one receiver exists.
    pub fn send(&self, value: T) -> Result<(), watch::error::SendError<T>> {
        self.send_weighted(value, 1)
    }

    /// Publish a value and count an explicit number of logical payloads.
    pub fn send_weighted(
        &self,
        value: T,
        published: u64,
    ) -> Result<(), watch::error::SendError<T>> {
        self.sender.send(value)?;
        self.record_publication(published);
        Ok(())
    }

    /// Replace the latest value even when no receivers exist.
    pub fn send_replace(&self, value: T) -> T {
        self.send_replace_weighted(value, 1)
    }

    /// Replace the latest value and count an explicit number of payloads.
    pub fn send_replace_weighted(&self, value: T, published: u64) -> T {
        let previous = self.sender.send_replace(value);
        self.record_publication(published);
        previous
    }

    /// Mutate the latest value in place and notify receivers.
    pub fn send_modify(&self, modify: impl FnOnce(&mut T)) {
        self.sender.send_modify(modify);
        self.record_publication(1);
    }

    /// Mutate and publish only when the closure reports a value change.
    pub fn send_if_modified(&self, modify: impl FnOnce(&mut T) -> bool) -> bool {
        let modified = self.sender.send_if_modified(modify);
        if modified {
            self.record_publication(1);
        }
        modified
    }

    /// Snapshot receiver and publication telemetry.
    #[must_use]
    pub fn stats(&self) -> WatchLaneStats {
        let revision = self.revision.load(Ordering::Acquire);
        let published = self.published.load(Ordering::Relaxed);
        WatchLaneStats {
            receivers: self.sender.receiver_count(),
            published,
            revision,
        }
    }

    fn record_publication(&self, published: u64) {
        self.published.fetch_add(published, Ordering::Relaxed);
        self.revision.fetch_add(1, Ordering::Release);
    }
}

/// The homogeneous canvas-preview lanes owned by [`BusLanes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewKind {
    Canvas,
    SceneCanvas,
    ScreenCanvas,
    WebViewportCanvas,
}

/// Typed aggregate of all fixed latest-value channels on the bus.
#[derive(Debug)]
pub struct BusLanes {
    frame: WatchLane<FrameData>,
    spectrum: WatchLane<SpectrumData>,
    previews: [WatchLane<CanvasFrame>; 4],
    screen_zones: WatchLane<ScreenZonesFrame>,
    zone_preview: WatchLane<Arc<[ZonePreviewFrame]>>,
}

impl BusLanes {
    fn new(demand: &Arc<OutputDemandSignal>) -> Self {
        Self {
            frame: WatchLane::with_demand_signal(FrameData::empty(), Arc::clone(demand)),
            spectrum: WatchLane::with_demand_signal(SpectrumData::empty(), Arc::clone(demand)),
            previews: std::array::from_fn(|_| {
                WatchLane::with_demand_signal(CanvasFrame::empty(), Arc::clone(demand))
            }),
            screen_zones: WatchLane::with_demand_signal(
                ScreenZonesFrame::default(),
                Arc::clone(demand),
            ),
            zone_preview: WatchLane::with_demand_signal(Arc::from([]), Arc::clone(demand)),
        }
    }

    /// Live receivers across every fixed lane.
    #[must_use]
    pub fn receiver_count(&self) -> usize {
        self.frame
            .receiver_count()
            .saturating_add(self.spectrum.receiver_count())
            .saturating_add(
                self.previews
                    .iter()
                    .map(WatchLane::receiver_count)
                    .fold(0, usize::saturating_add),
            )
            .saturating_add(self.screen_zones.receiver_count())
            .saturating_add(self.zone_preview.receiver_count())
    }

    #[must_use]
    pub const fn frame(&self) -> &WatchLane<FrameData> {
        &self.frame
    }

    #[must_use]
    pub const fn spectrum(&self) -> &WatchLane<SpectrumData> {
        &self.spectrum
    }

    #[must_use]
    pub const fn preview(&self, kind: PreviewKind) -> &WatchLane<CanvasFrame> {
        &self.previews[preview_kind_index(kind)]
    }

    #[must_use]
    pub const fn screen_zones(&self) -> &WatchLane<ScreenZonesFrame> {
        &self.screen_zones
    }

    #[must_use]
    pub const fn zone_preview(&self) -> &WatchLane<Arc<[ZonePreviewFrame]>> {
        &self.zone_preview
    }
}

const fn preview_kind_index(kind: PreviewKind) -> usize {
    match kind {
        PreviewKind::Canvas => 0,
        PreviewKind::SceneCanvas => 1,
        PreviewKind::ScreenCanvas => 2,
        PreviewKind::WebViewportCanvas => 3,
    }
}

// ── HypercolorBus ────────────────────────────────────────────────────────

/// The central event bus. Owns all channels and provides typed
/// subscription methods.
///
/// All channel operations are lock-free. The bus is `Send + Sync` and
/// can be shared across arbitrary tokio tasks via `Arc<HypercolorBus>`
/// or direct clone.
#[derive(Clone, Debug)]
pub struct HypercolorBus {
    /// Discrete events -- every subscriber sees every event.
    events: broadcast::Sender<TimestampedEvent>,

    /// Last published input status per source, used to suppress duplicates.
    input_status_events: Arc<Mutex<HashMap<String, InputSourceStatusEvent>>>,

    /// Fixed typed latest-value channels and their authoritative telemetry.
    lanes: Arc<BusLanes>,

    /// Latest per-render-zone canvases for direct display consumption.
    zone_canvases: Arc<Mutex<HashMap<ZoneId, watch::Sender<DisplayZoneFrame>>>>,

    /// Render-thread-authored display-face routing metadata keyed by zone id.
    display_zone_targets: Arc<Mutex<DisplayZoneTargetRegistry>>,

    /// Display-output-authored final display surface metadata keyed by zone id.
    display_zone_output_routes: Arc<Mutex<DisplayZoneOutputRouteRegistry>>,

    /// Display-output-authored set of the screens it drives.
    screen_backdrop_routes: Arc<Mutex<ScreenBackdropRouteRegistry>>,

    /// Render-thread-authored answer to that set: the screens with a lane.
    screen_lane_plan: Arc<Mutex<ScreenLanePlanRegistry>>,

    /// Notified when output demand appears or observable state changes.
    output_demand: Arc<OutputDemandSignal>,

    /// Clock every event publication is stamped against.
    clock: PublicationClock,
}

impl HypercolorBus {
    /// Create a new bus with default channel capacities.
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(PublicationClock::new())
    }

    /// Create a bus that stamps publications against `clock`.
    ///
    /// Test-only: production buses use [`Self::new`], which starts a clock
    /// on the host wall clock.
    #[doc(hidden)]
    #[must_use]
    pub fn with_clock(clock: PublicationClock) -> Self {
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let output_demand = Arc::new(OutputDemandSignal::default());
        Self {
            events,
            input_status_events: Arc::new(Mutex::new(HashMap::new())),
            lanes: Arc::new(BusLanes::new(&output_demand)),
            zone_canvases: Arc::new(Mutex::new(HashMap::new())),
            display_zone_targets: Arc::new(Mutex::new(DisplayZoneTargetRegistry::default())),
            display_zone_output_routes: Arc::new(Mutex::new(
                DisplayZoneOutputRouteRegistry::default(),
            )),
            screen_backdrop_routes: Arc::new(Mutex::new(ScreenBackdropRouteRegistry::default())),
            screen_lane_plan: Arc::new(Mutex::new(ScreenLanePlanRegistry::default())),
            output_demand,
            clock,
        }
    }

    /// The clock this bus stamps publications against.
    ///
    /// Other daemon publishers that are not bus events (periodic
    /// snapshots, relay-synthesized notices) read it too, so every stamp
    /// a client sees shares one monotonic origin.
    #[must_use]
    pub const fn clock(&self) -> &PublicationClock {
        &self.clock
    }

    // ── Publishing ───────────────────────────────────────────────────

    /// Publish a discrete event. Timestamp is added automatically.
    ///
    /// Non-blocking -- if no subscribers exist, the event is silently dropped.
    pub fn publish(&self, event: HypercolorEvent) {
        let stamp = self.clock.stamp();
        let timestamped = TimestampedEvent {
            timestamp: stamp.timestamp,
            mono_us: stamp.mono_us,
            event,
        };
        // Ignore send errors -- they mean no subscribers exist.
        let _ = self.events.send(timestamped);
        // Discrete events mark state changes an idle producer may need to
        // render before anyone asks for a frame.
        self.output_demand.notify();
    }

    /// Publish a source-health transition when its operational state changed.
    ///
    /// The payload contains lifecycle metadata only. Captured samples and input
    /// events never cross this default-subscription channel.
    #[must_use]
    pub fn publish_input_source_status(&self, status: &SourceStatus) -> bool {
        let transition = InputSourceStatusEvent::from(status);
        let payload = serde_json::to_value(&transition)
            .expect("input source status transition contains only JSON-safe fields");
        let mut published = self
            .input_status_events
            .lock()
            .expect("input status event coalescer should not be poisoned");
        if published.get(&transition.source_id).is_some_and(|current| {
            current == &transition || transition.generation_regresses_from(current)
        }) {
            return false;
        }

        published.insert(transition.source_id.clone(), transition);
        self.publish(HypercolorEvent::ExtensionStateChanged {
            source: INPUT_STATUS_EVENT_SOURCE.to_owned(),
            kind: INPUT_STATUS_EVENT_KIND.to_owned(),
            payload,
        });
        true
    }

    // ── Subscribing ──────────────────────────────────────────────────

    /// Subscribe to all discrete events (unfiltered).
    #[must_use]
    pub fn subscribe_all(&self) -> broadcast::Receiver<TimestampedEvent> {
        self.events.subscribe()
    }

    /// Subscribe to discrete events matching a filter.
    ///
    /// Returns a [`FilteredEventReceiver`] that silently consumes
    /// non-matching events.
    #[must_use]
    pub fn subscribe_filtered(&self, filter: EventFilter) -> FilteredEventReceiver {
        FilteredEventReceiver::new(self.events.subscribe(), filter)
    }

    /// Access every fixed latest-value lane.
    #[must_use]
    pub fn lanes(&self) -> &BusLanes {
        &self.lanes
    }

    /// Access the frame data lane.
    #[must_use]
    pub fn frame_lane(&self) -> &WatchLane<FrameData> {
        self.lanes.frame()
    }

    /// Subscribe to frame data (latest-value semantics).
    #[must_use]
    pub fn frame_receiver(&self) -> watch::Receiver<FrameData> {
        self.lanes.frame().subscribe()
    }

    /// Number of active frame watch receivers.
    #[must_use]
    pub fn frame_receiver_count(&self) -> usize {
        self.lanes.frame().stats().receivers
    }

    /// Access the spectrum data lane.
    #[must_use]
    pub fn spectrum_lane(&self) -> &WatchLane<SpectrumData> {
        self.lanes.spectrum()
    }

    /// Subscribe to spectrum data (latest-value semantics).
    #[must_use]
    pub fn spectrum_receiver(&self) -> watch::Receiver<SpectrumData> {
        self.lanes.spectrum().subscribe()
    }

    /// Number of active spectrum watch receivers.
    #[must_use]
    pub fn spectrum_receiver_count(&self) -> usize {
        self.lanes.spectrum().stats().receivers
    }

    /// Access the composed-canvas preview lane.
    #[must_use]
    pub fn canvas_lane(&self) -> &WatchLane<CanvasFrame> {
        self.lanes.preview(PreviewKind::Canvas)
    }

    /// Subscribe to canvas updates (latest-value semantics).
    #[must_use]
    pub fn canvas_receiver(&self) -> watch::Receiver<CanvasFrame> {
        self.canvas_lane().subscribe()
    }

    /// Number of active canvas watch receivers.
    #[must_use]
    pub fn canvas_receiver_count(&self) -> usize {
        self.canvas_lane().stats().receivers
    }

    /// Access the authoritative scene-canvas lane.
    #[must_use]
    pub fn scene_canvas_lane(&self) -> &WatchLane<CanvasFrame> {
        self.lanes.preview(PreviewKind::SceneCanvas)
    }

    /// Subscribe to authoritative scene-canvas updates.
    #[must_use]
    pub fn scene_canvas_receiver(&self) -> watch::Receiver<CanvasFrame> {
        self.scene_canvas_lane().subscribe()
    }

    /// Number of active authoritative scene-canvas receivers.
    #[must_use]
    pub fn scene_canvas_receiver_count(&self) -> usize {
        self.scene_canvas_lane().stats().receivers
    }

    /// Access the screen-source canvas lane.
    #[must_use]
    pub fn screen_canvas_lane(&self) -> &WatchLane<CanvasFrame> {
        self.lanes.preview(PreviewKind::ScreenCanvas)
    }

    /// Subscribe to screen-canvas updates (latest-value semantics).
    #[must_use]
    pub fn screen_canvas_receiver(&self) -> watch::Receiver<CanvasFrame> {
        self.screen_canvas_lane().subscribe()
    }

    /// Number of active screen-canvas watch receivers.
    #[must_use]
    pub fn screen_canvas_receiver_count(&self) -> usize {
        self.screen_canvas_lane().stats().receivers
    }

    /// Access the ambilight screen-zones lane.
    #[must_use]
    pub fn screen_zones_lane(&self) -> &WatchLane<ScreenZonesFrame> {
        self.lanes.screen_zones()
    }

    /// Subscribe to ambilight screen-zone updates (latest-value semantics).
    #[must_use]
    pub fn screen_zones_receiver(&self) -> watch::Receiver<ScreenZonesFrame> {
        self.screen_zones_lane().subscribe()
    }

    /// Number of active screen-zones watch receivers.
    #[must_use]
    pub fn screen_zones_receiver_count(&self) -> usize {
        self.screen_zones_lane().stats().receivers
    }

    /// Access the web-viewport preview lane.
    #[must_use]
    pub fn web_viewport_canvas_lane(&self) -> &WatchLane<CanvasFrame> {
        self.lanes.preview(PreviewKind::WebViewportCanvas)
    }

    /// Subscribe to web-viewport preview updates.
    #[must_use]
    pub fn web_viewport_canvas_receiver(&self) -> watch::Receiver<CanvasFrame> {
        self.web_viewport_canvas_lane().subscribe()
    }

    /// Number of active web-viewport preview receivers.
    #[must_use]
    pub fn web_viewport_canvas_receiver_count(&self) -> usize {
        self.web_viewport_canvas_lane().stats().receivers
    }

    /// Access the zone-preview lane.
    #[must_use]
    pub fn zone_preview_lane(&self) -> &WatchLane<Arc<[ZonePreviewFrame]>> {
        self.lanes.zone_preview()
    }

    /// Subscribe to per-zone preview frame batches.
    #[must_use]
    pub fn zone_preview_receiver(&self) -> watch::Receiver<Arc<[ZonePreviewFrame]>> {
        self.zone_preview_lane().subscribe()
    }

    /// Number of active zone-preview receivers.
    #[must_use]
    pub fn zone_preview_receiver_count(&self) -> usize {
        self.zone_preview_lane().stats().receivers
    }

    /// Access or create the per-zone canvas sender for a zone.
    #[must_use]
    pub fn zone_canvas_sender(&self, id: ZoneId) -> watch::Sender<DisplayZoneFrame> {
        let mut zone_canvases = self
            .zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned");
        zone_canvases
            .entry(id)
            .or_insert_with(|| {
                let (sender, _) = watch::channel(DisplayZoneFrame::empty());
                sender
            })
            .clone()
    }

    /// Retain the active per-zone canvas streams and collect their senders in one lock pass.
    #[must_use]
    pub fn retain_zone_canvases_and_collect_senders(
        &self,
        active_ids: &[ZoneId],
    ) -> Vec<(ZoneId, watch::Sender<DisplayZoneFrame>)> {
        let mut zone_canvases = self
            .zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned");
        if active_ids.is_empty() {
            zone_canvases.clear();
            drop(zone_canvases);
            self.retain_display_zone_targets(active_ids);
            return Vec::new();
        }

        let active_set = active_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        zone_canvases.retain(|zone_id, _| active_set.contains(zone_id));

        let senders = active_ids
            .iter()
            .copied()
            .map(|zone_id| {
                let sender = zone_canvases
                    .entry(zone_id)
                    .or_insert_with(|| {
                        let (sender, _) = watch::channel(DisplayZoneFrame::empty());
                        sender
                    })
                    .clone();
                (zone_id, sender)
            })
            .collect();
        drop(zone_canvases);
        self.retain_display_zone_targets(active_ids);
        senders
    }

    /// Subscribe to a zone's canvas updates.
    #[must_use]
    pub fn zone_canvas_receiver(&self, id: ZoneId) -> watch::Receiver<DisplayZoneFrame> {
        let receiver = self.zone_canvas_sender(id).subscribe();
        self.output_demand.notify();
        receiver
    }

    /// Live receivers across every per-zone canvas stream.
    #[must_use]
    pub fn zone_canvas_receiver_count(&self) -> usize {
        self.zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned")
            .values()
            .map(watch::Sender::receiver_count)
            .fold(0, usize::saturating_add)
    }

    // ── Output demand ────────────────────────────────────────────────

    /// The signal notified by lane subscriptions, demand holds, and event
    /// publication.
    #[must_use]
    pub fn output_demand(&self) -> &OutputDemandSignal {
        &self.output_demand
    }

    /// Register output demand for a consumer that reads published frames
    /// without holding a lane receiver.
    pub fn hold_output_demand(&self) -> OutputDemandHold {
        self.output_demand.acquire_hold()
    }

    /// Live receivers on every latest-value output stream: the fixed lanes
    /// and the per-zone canvas streams.
    #[must_use]
    pub fn output_receiver_count(&self) -> usize {
        self.lanes
            .receiver_count()
            .saturating_add(self.zone_canvas_receiver_count())
    }

    /// Number of tracked per-zone canvas streams.
    #[must_use]
    pub fn zone_canvas_stream_count(&self) -> usize {
        self.zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned")
            .len()
    }

    /// Insert or update render-thread-authored display-face routing metadata.
    pub fn upsert_display_zone_target(&self, id: ZoneId, target: DisplayZoneTarget) {
        let mut display_zone_targets = self
            .display_zone_targets
            .lock()
            .expect("display zone target registry should not be poisoned");
        let changed = display_zone_targets.targets.get(&id) != Some(&target);
        if changed {
            display_zone_targets.targets.insert(id, target);
            display_zone_targets.revision = display_zone_targets.revision.saturating_add(1);
        }
    }

    /// Drop any render-thread-authored display-face routes not present in the active set.
    pub fn retain_display_zone_targets(&self, active_ids: &[ZoneId]) {
        let mut display_zone_targets = self
            .display_zone_targets
            .lock()
            .expect("display zone target registry should not be poisoned");
        let changed = if active_ids.is_empty() {
            let changed = !display_zone_targets.targets.is_empty();
            display_zone_targets.targets.clear();
            changed
        } else {
            let active_ids = active_ids
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>();
            let original_len = display_zone_targets.targets.len();
            display_zone_targets
                .targets
                .retain(|zone_id, _| active_ids.contains(zone_id));
            original_len != display_zone_targets.targets.len()
        };
        if changed {
            display_zone_targets.revision = display_zone_targets.revision.saturating_add(1);
        }
        drop(display_zone_targets);
        self.retain_display_zone_output_routes(active_ids);
    }

    /// Snapshot the active render-thread-authored display-face routes.
    #[must_use]
    pub fn display_zone_targets_snapshot(&self) -> (u64, HashMap<ZoneId, DisplayZoneTarget>) {
        let display_zone_targets = self
            .display_zone_targets
            .lock()
            .expect("display zone target registry should not be poisoned");
        (
            display_zone_targets.revision,
            display_zone_targets.targets.clone(),
        )
    }

    /// Number of tracked render-thread-authored display-face routes.
    #[must_use]
    pub fn display_zone_target_count(&self) -> usize {
        self.display_zone_targets
            .lock()
            .expect("display zone target registry should not be poisoned")
            .targets
            .len()
    }

    /// Insert or update display-output-authored final display surface metadata.
    pub fn upsert_display_zone_output_route(&self, id: ZoneId, route: DisplayZoneOutputRoute) {
        let mut routes = self
            .display_zone_output_routes
            .lock()
            .expect("display zone output route registry should not be poisoned");
        let changed = routes.routes.get(&id) != Some(&route);
        if changed {
            routes.routes.insert(id, route);
            routes.revision = routes.revision.saturating_add(1);
        }
    }

    /// Drop display-output-authored routes that no longer have active display zones.
    pub fn retain_display_zone_output_routes(&self, active_ids: &[ZoneId]) {
        let mut routes = self
            .display_zone_output_routes
            .lock()
            .expect("display zone output route registry should not be poisoned");
        let changed = if active_ids.is_empty() {
            let changed = !routes.routes.is_empty();
            routes.routes.clear();
            changed
        } else {
            let active_ids = active_ids
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>();
            let original_len = routes.routes.len();
            routes
                .routes
                .retain(|zone_id, _| active_ids.contains(zone_id));
            original_len != routes.routes.len()
        };
        if changed {
            routes.revision = routes.revision.saturating_add(1);
        }
    }

    /// Snapshot the active display-output-authored final display surface routes.
    #[must_use]
    pub fn display_zone_output_routes_snapshot(
        &self,
    ) -> (u64, HashMap<ZoneId, DisplayZoneOutputRoute>) {
        let routes = self
            .display_zone_output_routes
            .lock()
            .expect("display zone output route registry should not be poisoned");
        (routes.revision, routes.routes.clone())
    }

    /// Remove one display-output-authored final display surface route.
    pub fn remove_display_zone_output_route(&self, id: ZoneId) {
        let mut routes = self
            .display_zone_output_routes
            .lock()
            .expect("display zone output route registry should not be poisoned");
        if routes.routes.remove(&id).is_some() {
            routes.revision = routes.revision.saturating_add(1);
        }
    }

    /// Replace the set of screens the display output thread drives.
    ///
    /// The display output thread owns this set and publishes it whole, so a
    /// screen that goes away drops out with the next publication. An
    /// unchanged set keeps its revision.
    pub fn replace_screen_backdrop_routes(&self, routes: HashMap<DeviceId, ScreenBackdropRoute>) {
        let mut registry = self
            .screen_backdrop_routes
            .lock()
            .expect("screen backdrop route registry should not be poisoned");
        if *registry.routes != routes {
            registry.routes = Arc::new(routes);
            registry.revision = registry.revision.saturating_add(1);
        }
    }

    /// The revision of the screen set, without the set.
    #[must_use]
    pub fn screen_backdrop_routes_revision(&self) -> u64 {
        self.screen_backdrop_routes
            .lock()
            .expect("screen backdrop route registry should not be poisoned")
            .revision
    }

    /// Snapshot every screen the display output thread drives.
    #[must_use]
    pub fn screen_backdrop_routes_snapshot(
        &self,
    ) -> (u64, Arc<HashMap<DeviceId, ScreenBackdropRoute>>) {
        let registry = self
            .screen_backdrop_routes
            .lock()
            .expect("screen backdrop route registry should not be poisoned");
        (registry.revision, Arc::clone(&registry.routes))
    }

    /// Publish the screens the render thread makes a lane for, out of the
    /// screen set at `routes_revision`.
    ///
    /// The render thread gives this answer every time it places the
    /// screens. One that says what the last one said keeps its revision
    /// and allocates nothing.
    pub fn publish_screen_lane_plan(
        &self,
        routes_revision: u64,
        screens: impl Iterator<Item = DeviceId> + Clone,
    ) {
        let mut registry = self
            .screen_lane_plan
            .lock()
            .expect("screen lane plan registry should not be poisoned");
        let unchanged = registry.plan.as_ref().is_some_and(|plan| {
            plan.routes_revision == routes_revision
                && screens
                    .clone()
                    .all(|device_id| plan.screens.contains(&device_id))
                && plan
                    .screens
                    .iter()
                    .all(|planned| screens.clone().any(|device_id| device_id == *planned))
        });
        if !unchanged {
            registry.plan = Some(ScreenLanePlan {
                routes_revision,
                screens: Arc::new(screens.collect()),
            });
            registry.revision = registry.revision.saturating_add(1);
        }
    }

    /// The render thread's latest answer and the answer's own revision.
    /// `None` until the render thread has placed any set of screens.
    #[must_use]
    pub fn screen_lane_plan_snapshot(&self) -> (u64, Option<ScreenLanePlan>) {
        let registry = self
            .screen_lane_plan
            .lock()
            .expect("screen lane plan registry should not be poisoned");
        (registry.revision, registry.plan.clone())
    }

    /// Remove the render-thread-authored display-face route for a zone.
    pub fn remove_display_zone_target(&self, id: ZoneId) {
        let mut display_zone_targets = self
            .display_zone_targets
            .lock()
            .expect("display zone target registry should not be poisoned");
        if display_zone_targets.targets.remove(&id).is_some() {
            display_zone_targets.revision = display_zone_targets.revision.saturating_add(1);
        }
        drop(display_zone_targets);
        self.remove_display_zone_output_route(id);
    }

    /// Drop any per-zone canvas streams not present in the active set.
    pub fn retain_zone_canvases(&self, active_ids: &[ZoneId]) {
        let mut zone_canvases = self
            .zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned");
        if active_ids.is_empty() {
            zone_canvases.clear();
            drop(zone_canvases);
            self.retain_display_zone_targets(active_ids);
            return;
        }

        let active_set = active_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        zone_canvases.retain(|zone_id, _| active_set.contains(zone_id));
        drop(zone_canvases);
        self.retain_display_zone_targets(active_ids);
    }

    /// Remove the per-zone canvas stream for a zone.
    pub fn remove_zone_canvas(&self, id: ZoneId) {
        let mut zone_canvases = self
            .zone_canvases
            .lock()
            .expect("zone canvas registry should not be poisoned");
        zone_canvases.remove(&id);
        drop(zone_canvases);
        self.remove_display_zone_target(id);
    }

    /// Number of active broadcast subscribers.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.events.receiver_count()
    }
}

impl Default for HypercolorBus {
    fn default() -> Self {
        Self::new()
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────

/// Convert Unix epoch seconds to (year, month, day, hour, minute, second) in UTC.
///
/// Handles leap years correctly. Not designed for dates before 1970.
#[expect(clippy::cast_possible_truncation, clippy::as_conversions)]
fn epoch_to_utc(epoch_secs: u64) -> (u32, u32, u32, u32, u32, u32) {
    let secs_per_day: u64 = 86400;
    let days = epoch_secs / secs_per_day;
    let day_secs = epoch_secs % secs_per_day;

    let hour = (day_secs / 3600) as u32;
    let minute = ((day_secs % 3600) / 60) as u32;
    let second = (day_secs % 60) as u32;

    // Civil date from day count (algorithm from Howard Hinnant).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    (y as u32, m as u32, d as u32, hour, minute, second)
}

const fn source_kind_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Audio => "audio",
        SourceKind::Screen => "screen",
        SourceKind::Interaction => "interaction",
        SourceKind::Media => "media",
        SourceKind::Network => "network",
        SourceKind::Sensors => "sensors",
    }
}

const fn source_state_name(state: SourceState) -> &'static str {
    match state {
        SourceState::Stopped => "stopped",
        SourceState::Starting => "starting",
        SourceState::Live => "live",
        SourceState::Degraded => "degraded",
        SourceState::Unavailable => "unavailable",
        SourceState::Failed => "failed",
    }
}

const fn source_freshness_name(freshness: SourceFreshness) -> &'static str {
    match freshness {
        SourceFreshness::NotApplicable => "not_applicable",
        SourceFreshness::AwaitingSample => "awaiting_sample",
        SourceFreshness::Fresh => "fresh",
        SourceFreshness::Stale => "stale",
    }
}

// ── Re-exports for convenience ───────────────────────────────────────────
// All event types (EventCategory, EventPriority, FrameData, HypercolorEvent,
// SpectrumData) are imported above and used internally. Consumers should
// import directly from `hypercolor_types::event`.
