//! Device identity, capabilities, and state types.
//!
//! These types form the shared vocabulary for device management across the
//! Hypercolor engine. They live in `hypercolor-types` so every crate can
//! reference them without pulling in I/O, async, or backend-specific logic.

use std::borrow::Cow;
use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use hypercolor_color::DevicePixelLayout;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::scene::DisplayRotation;
use crate::spatial::{LedTopology, NormalizedPosition, ZoneShape};

mod placement;

// ── DeviceId ──────────────────────────────────────────────────────────────

crate::identity::uuid_id!(
    /// Opaque, globally unique device identifier.
    ///
    /// Wraps a `UUIDv7` so identifiers are time-ordered and safe to use as
    /// database keys, map keys, and log correlation IDs.
    DeviceId
);

impl Default for DeviceId {
    fn default() -> Self {
        Self::new()
    }
}

// ── DeviceInfo ────────────────────────────────────────────────────────────

/// Complete description of a device's identity, capabilities, and topology.
///
/// Populated during discovery and enriched during connection. Serialized to
/// TOML for the device registry and transmitted to frontends via the event
/// bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Stable unique identifier.
    pub id: DeviceId,

    /// User-facing display name (e.g., "Main Case RGB").
    pub name: String,

    /// Hardware manufacturer or brand.
    pub vendor: String,

    /// Device family classification.
    pub family: DeviceFamily,

    /// Optional device model identifier for compatibility matching.
    #[serde(default)]
    pub model: Option<String>,

    /// Transport / connection type.
    pub connection_type: ConnectionType,

    /// Driver ownership and output routing metadata.
    pub origin: DeviceOrigin,

    /// Segments within this device, each with its own LED topology.
    pub segments: Vec<SegmentInfo>,

    /// Firmware version string, if known.
    pub firmware_version: Option<String>,

    /// Aggregate device capabilities.
    pub capabilities: DeviceCapabilities,
}

impl DeviceInfo {
    /// Total LED count across all segments.
    #[must_use]
    pub fn total_led_count(&self) -> u32 {
        self.segments.iter().map(|segment| segment.led_count).sum()
    }

    /// Driver module that owns this device's semantics.
    #[must_use]
    pub fn driver_id(&self) -> &str {
        &self.origin.driver_id
    }

    /// Output backend responsible for writing frames to this device.
    #[must_use]
    pub fn output_backend_id(&self) -> &str {
        &self.origin.backend_id
    }
}

// ── DeviceCapabilities ────────────────────────────────────────────────────

/// Aggregate capability flags for a device.
///
/// These describe what the hardware can do, not what software supports.
/// Backends populate this during discovery / connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFeatures {
    /// Supports tactile/free-spin scroll wheel toggle.
    pub scroll_mode: bool,

    /// Supports Smart Reel auto-switching.
    pub scroll_smart_reel: bool,

    /// Supports scroll acceleration toggle.
    pub scroll_acceleration: bool,

    /// Largest encoded display frame the device's wire format can carry,
    /// in bytes. The host's encoder steps quality down to fit it and drops
    /// a frame it cannot fit rather than truncating it.
    #[serde(default)]
    pub max_display_frame_len: Option<usize>,

    /// The device's screen has a backlight the host can set, off included.
    /// Its brightness then goes to the backlight and its pictures are sent
    /// at full range; every other screen is dimmed in the pixels.
    #[serde(default)]
    pub display_backlight: bool,

    /// Set on a keyboard whose LED matrix has one LED under each key, in the
    /// keys' own row and column order. A host key press then has a place on
    /// the device's surface; see [`key_layout`](crate::key_layout).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_matrix: Option<KeyMatrix>,
}

/// How a keyboard's keys sit on its LED matrix.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMatrix {
    /// Matrix columns to the left of the column under the board's first
    /// key, such as a macro-key column the model leaves unpopulated.
    #[serde(default)]
    pub leading_columns: u8,
}

/// Generic scroll wheel operating mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMode {
    /// Ratcheted tactile scrolling.
    Tactile = 0x00,

    /// Free-spin scrolling.
    FreeSpin = 0x01,
}

impl From<ScrollMode> for u8 {
    fn from(value: ScrollMode) -> Self {
        match value {
            ScrollMode::Tactile => 0x00,
            ScrollMode::FreeSpin => 0x01,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCapabilities {
    /// Total addressable LEDs (may differ from zone sum if hardware
    /// reserves slots).
    pub led_count: u32,

    /// Whether the device supports direct per-LED color writes.
    pub supports_direct: bool,

    /// Whether brightness can be controlled independently of color.
    pub supports_brightness: bool,

    /// Whether the device exposes a pixel display surface.
    ///
    /// A summary of the device's `Display` segment, rewritten by the host at
    /// adoption through [`DeviceInfo::sync_display_capabilities`]; the
    /// segment is authoritative.
    pub has_display: bool,

    /// Display resolution in pixels, when applicable. Derived like
    /// `has_display`.
    pub display_resolution: Option<(u32, u32)>,

    /// Maximum sustainable frame rate (0 = unknown / unlimited).
    pub max_fps: u32,

    /// Native color model expected by the device/backend.
    pub color_space: DeviceColorSpace,

    /// Optional non-lighting device features.
    pub features: DeviceFeatures,
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self {
            led_count: 0,
            supports_direct: true,
            supports_brightness: false,
            has_display: false,
            display_resolution: None,
            max_fps: 60,
            color_space: DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        }
    }
}

// ── DeviceUserSettings ────────────────────────────────────────────────────

/// User-controlled device settings that should survive discovery refreshes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceUserSettings {
    /// Optional user-facing name override.
    pub name: Option<String>,

    /// Whether the device should participate in rendering.
    pub enabled: bool,

    /// User-selected device brightness scalar.
    pub brightness: f32,

    /// How a display-capable device's panel is mounted. Everything drawn
    /// on the panel turns to match, so a screen installed upside down or
    /// on its side reads upright. Ignored for devices without a display.
    #[serde(default, skip_serializing_if = "DisplayRotation::is_upright")]
    pub display_rotation: DisplayRotation,
}

impl Default for DeviceUserSettings {
    fn default() -> Self {
        Self {
            name: None,
            enabled: true,
            brightness: 1.0,
            display_rotation: DisplayRotation::default(),
        }
    }
}

// ── SegmentInfo ───────────────────────────────────────────────────────────

/// A single hardware segment within a device.
///
/// Each segment maps to a contiguous range of LEDs with a specific topology.
/// The spatial layout engine positions segments on the canvas independently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentInfo {
    /// Segment name (e.g., "Channel 1", "ATX Strimer", "Keyboard Backlight").
    pub name: String,

    /// Number of LEDs in this segment.
    pub led_count: u32,

    /// Physical arrangement of LEDs.
    pub topology: DeviceTopologyHint,

    /// Wire-level color format for this segment.
    pub color_format: DeviceColorFormat,

    /// Optional device-declared spatial presentation hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_hint: Option<SegmentLayoutHint>,
}

/// Device-declared spatial hint used when auto-generating or repairing layouts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SegmentLayoutHint {
    /// Physical placement in a common device-local plane shared by sibling
    /// segments. Consumers fit the assembly uniformly into canvas space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<SegmentPlacement>,

    /// Rich topology to use instead of deriving one from [`DeviceTopologyHint`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<LedTopology>,

    /// Preferred segment size in normalized canvas coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<NormalizedPosition>,

    /// Preferred editor shape for this segment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ZoneShape>,

    /// Place this segment at the same center as sibling segments.
    #[serde(default)]
    pub co_located: bool,
}

/// A segment's bounding box in the device's physical coordinate system.
///
/// Coordinates use one isotropic unit across every sibling, with x pointing
/// right and y pointing down. The position is the box center, not necessarily
/// the lighting centroid; custom topology carries the actual sample position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SegmentPlacement {
    pub position: NormalizedPosition,
    pub size: NormalizedPosition,
    /// Rotation in radians about the bounding-box center, matching [`crate::spatial::Output`].
    pub rotation: f32,
}

impl SegmentLayoutHint {
    /// Build a custom topology from integer grid coordinates.
    #[must_use]
    pub fn custom_grid(width: u32, height: u32, coordinates: &[(u32, u32)]) -> Self {
        Self {
            topology: Some(LedTopology::Custom {
                positions: normalized_grid_positions(width, height, coordinates),
            }),
            ..Self::default()
        }
    }

    /// Set the preferred normalized zone size.
    #[must_use]
    pub const fn with_size(mut self, size: NormalizedPosition) -> Self {
        self.size = Some(size);
        self
    }

    /// Set the preferred editor shape.
    #[must_use]
    pub fn with_shape(mut self, shape: ZoneShape) -> Self {
        self.shape = Some(shape);
        self
    }

    /// Place this zone at the same center as sibling zones.
    #[must_use]
    pub const fn co_located(mut self) -> Self {
        self.co_located = true;
        self
    }
}

fn normalized_grid_positions(
    width: u32,
    height: u32,
    coordinates: &[(u32, u32)],
) -> Vec<NormalizedPosition> {
    #[allow(clippy::cast_precision_loss)]
    let x_divisor = width.saturating_sub(1).max(1) as f32;
    #[allow(clippy::cast_precision_loss)]
    let y_divisor = height.saturating_sub(1).max(1) as f32;

    coordinates
        .iter()
        .map(|&(x, y)| {
            #[allow(clippy::cast_precision_loss)]
            let normalized_x = x as f32 / x_divisor;
            #[allow(clippy::cast_precision_loss)]
            let normalized_y = y as f32 / y_divisor;
            NormalizedPosition::new(normalized_x, normalized_y)
        })
        .collect()
}

// ── DeviceTopologyHint ────────────────────────────────────────────────────

/// Hardware-level hint about the physical LED arrangement within a zone.
///
/// This is a simplified topology used during device discovery and registration.
/// For the richer spatial layout topology (with directional params, serpentine
/// wiring, concentric rings, etc.), see
/// [`spatial::LedTopology`](crate::spatial::LedTopology).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceTopologyHint {
    /// Linear strip of LEDs.
    Strip,

    /// 2D matrix (e.g., Strimer cable, LED panel).
    Matrix {
        /// Number of rows.
        rows: u32,
        /// Number of columns.
        cols: u32,
    },

    /// Circular ring (e.g., fan, Hue Iris).
    Ring {
        /// Number of LEDs around the ring.
        count: u32,
    },

    /// Single-LED point source (e.g., Hue bulb).
    Point,

    /// Pixel display (LCD, OLED, etc.).
    Display {
        /// Display width in pixels.
        width: u32,
        /// Display height in pixels.
        height: u32,
        /// Whether the panel is circular.
        circular: bool,
        /// Payload format the device takes for a frame.
        #[serde(default)]
        format: DisplayFrameFormat,
    },

    /// Arbitrary positions defined in the spatial layout.
    Custom,
}

// ── ConnectionType ────────────────────────────────────────────────────────

/// How the device connects to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectionType {
    /// USB HID (`PrismRGB`, Nollie).
    Usb,

    /// Local I2C/SMBus device node (`/dev/i2c-*`).
    SmBus,

    /// Network protocols (WLED DDP, E1.31, Hue HTTP).
    Network,

    /// Bluetooth Low Energy.
    Bluetooth,

    /// Out-of-process bridge (gRPC, Unix socket).
    Bridge,
}

// ── Driver Metadata ──────────────────────────────────────────────────────

/// High-level module category used for driver registry introspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DriverModuleKind {
    /// Driver owns network discovery, pairing, and output.
    Network,

    /// Driver contributes hardware protocol descriptors to a shared transport.
    Hal,

    /// Driver communicates through an out-of-process bridge service.
    Bridge,

    /// Driver is provided by the host process.
    Host,

    /// Driver exposes virtual or synthetic devices.
    Virtual,
}

/// Release label of a driver module or of one protocol it contributes.
///
/// A label, not a gate: experimental drivers are enabled and claim devices
/// exactly like stable ones. It records that nobody has run the code on
/// real hardware yet. A protocol with a known safety hazard is not
/// registered at all until it is safe. See Spec 89.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DriverStability {
    /// Run on real hardware by a maintainer or reported working by a user.
    #[default]
    Stable,

    /// Built from a spec, captures, or reference code, but not yet run on
    /// real hardware.
    Experimental,
}

impl DriverStability {
    /// Whether this is the experimental label.
    #[must_use]
    pub const fn is_experimental(self) -> bool {
        matches!(self, Self::Experimental)
    }
}

/// Serde skip predicate: the stable default is omitted on the wire, so a
/// payload from a daemon that predates the label round-trips unchanged.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes the field by reference"
)]
fn is_stable(stability: &DriverStability) -> bool {
    !stability.is_experimental()
}

/// Current schema version for value-shaped driver module descriptors.
pub const DRIVER_MODULE_API_SCHEMA_VERSION: u32 = 3;

/// API-facing transport category for a driver module.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DriverTransportKind {
    /// IP network transport.
    Network,

    /// USB HID, bulk, serial-over-USB, or vendor USB transport.
    Usb,

    /// Local I2C/SMBus transport.
    Smbus,

    /// MIDI transport.
    Midi,

    /// Host serial transport.
    Serial,

    /// In-process or synthetic transport.
    Virtual,

    /// Out-of-process bridge transport.
    Bridge,

    /// Driver-defined transport category.
    Custom(String),
}

/// Shared host output backend route for USB-family drivers.
pub const USB_OUTPUT_BACKEND_ID: &str = "usb";

/// Shared host output backend route for SMBus/I2C drivers.
pub const SMBUS_OUTPUT_BACKEND_ID: &str = "smbus";

/// Shared host output backend route for ROLI Blocks bridge devices.
pub const BLOCKS_OUTPUT_BACKEND_ID: &str = "blocks";

impl DriverTransportKind {
    /// Stable API identifier for this transport category.
    #[must_use]
    pub fn as_id(&self) -> &str {
        match self {
            Self::Network => "network",
            Self::Usb => "usb",
            Self::Smbus => "smbus",
            Self::Midi => "midi",
            Self::Serial => "serial",
            Self::Bridge => "bridge",
            Self::Virtual => "virtual",
            Self::Custom(value) => value,
        }
    }

    /// Host module category implied by this transport.
    #[must_use]
    pub const fn module_kind(&self) -> DriverModuleKind {
        match self {
            Self::Network => DriverModuleKind::Network,
            Self::Usb | Self::Smbus | Self::Midi | Self::Serial => DriverModuleKind::Hal,
            Self::Bridge => DriverModuleKind::Bridge,
            Self::Virtual | Self::Custom(_) => DriverModuleKind::Virtual,
        }
    }
}

impl From<ConnectionType> for DriverTransportKind {
    fn from(value: ConnectionType) -> Self {
        match value {
            ConnectionType::Usb => Self::Usb,
            ConnectionType::SmBus => Self::Smbus,
            ConnectionType::Network => Self::Network,
            ConnectionType::Bluetooth => Self::Custom("bluetooth".to_owned()),
            ConnectionType::Bridge => Self::Bridge,
        }
    }
}

/// Whether a driver transport can run on the current platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DriverTransportAvailability {
    /// A runtime backend exists on the current platform.
    Available,

    /// No runtime backend exists on the current platform.
    UnsupportedPlatform {
        /// Human-readable operating-system name.
        platform: String,
    },
}

/// One transport category advertised by a driver module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DriverTransportDescriptor {
    /// Transport category used for routing and presentation.
    pub kind: DriverTransportKind,

    /// Runtime availability on the current platform.
    pub availability: DriverTransportAvailability,
}

impl DriverTransportDescriptor {
    /// Describe a transport with a runtime backend on the current platform.
    #[must_use]
    pub const fn available(kind: DriverTransportKind) -> Self {
        Self {
            kind,
            availability: DriverTransportAvailability::Available,
        }
    }

    /// Describe a transport without a runtime backend on the current platform.
    #[must_use]
    pub fn unsupported_platform(kind: DriverTransportKind, platform: impl Into<String>) -> Self {
        Self {
            kind,
            availability: DriverTransportAvailability::UnsupportedPlatform {
                platform: platform.into(),
            },
        }
    }

    /// Whether a runtime backend exists on the current platform.
    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self.availability, DriverTransportAvailability::Available)
    }
}

/// Capability flags exposed by a driver module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DriverCapabilitySet {
    /// Exposes driver-scoped configuration.
    pub config: bool,

    /// Discovers devices.
    pub discovery: bool,

    /// Supports pairing or authorization flows.
    pub pairing: bool,

    /// Builds an output backend.
    pub output_backend: bool,

    /// Contributes protocols to a shared backend.
    pub protocol_catalog: bool,

    /// Keeps runtime cache state.
    pub runtime_cache: bool,

    /// Stores credentials or authorization material.
    pub credentials: bool,

    /// Provides presentation metadata.
    pub presentation: bool,

    /// Exposes typed dynamic control surfaces.
    pub controls: bool,
}

impl DriverCapabilitySet {
    /// Return an empty capability set.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            config: false,
            discovery: false,
            pairing: false,
            output_backend: false,
            protocol_catalog: false,
            runtime_cache: false,
            credentials: false,
            presentation: false,
            controls: false,
        }
    }
}

/// Presentation hint for devices owned by a driver module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeviceClassHint {
    /// Keyboard-like device.
    Keyboard,

    /// Mouse-like device.
    Mouse,

    /// Hub or bridge device.
    Hub,

    /// LED controller.
    Controller,

    /// Light or luminaire.
    Light,

    /// Pixel display surface.
    Display,

    /// Audio-reactive or audio-adjacent device.
    Audio,

    /// Unclassified device.
    Other,
}

/// API and UI presentation metadata for a driver module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DriverPresentation {
    /// Human-readable driver label.
    pub label: String,

    /// Compact label for dense UI surfaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_label: Option<String>,

    /// Primary RGB accent color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_rgb: Option<[u8; 3]>,

    /// Secondary RGB accent color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_rgb: Option<[u8; 3]>,

    /// Stable icon identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,

    /// Default device class for devices produced by this driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_device_class: Option<DeviceClassHint>,
}

/// Stable module descriptor for native and future Wasm driver registries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DriverModuleDescriptor {
    /// Stable driver identifier.
    pub id: String,

    /// Human-readable driver name.
    pub display_name: String,

    /// Optional vendor or organization name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,

    /// High-level module category.
    pub module_kind: DriverModuleKind,

    /// Transport categories used by this driver and their platform support.
    pub transports: Vec<DriverTransportDescriptor>,

    /// Driver capabilities.
    pub capabilities: DriverCapabilitySet,

    /// Version of the driver-facing API schema.
    pub api_schema_version: u32,

    /// Version of this driver's config schema.
    pub config_version: u32,

    /// Whether this driver should be enabled by default.
    pub default_enabled: bool,

    /// Release label of the module as a whole (Spec 89). Omitted when
    /// stable.
    #[serde(default, skip_serializing_if = "is_stable")]
    pub stability: DriverStability,
}

/// Protocol descriptor contributed by a driver module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DriverProtocolDescriptor {
    /// Driver module that owns this protocol.
    pub driver_id: String,

    /// Stable protocol implementation identifier.
    pub protocol_id: String,

    /// Human-readable protocol or device label.
    pub display_name: String,

    /// USB vendor ID when the protocol maps to a concrete USB device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,

    /// USB product ID when the protocol maps to a concrete USB device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,

    /// Stable device family identifier.
    pub family_id: String,

    /// Optional model identifier exposed by a driver-specific catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,

    /// Transport category used by this protocol.
    pub transport: DriverTransportKind,

    /// Output backend ID that should route devices using this protocol.
    pub route_backend_id: String,

    /// Optional presentation override for devices using this protocol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation: Option<DriverPresentation>,

    /// Release label of this protocol (Spec 89). A stable module can carry
    /// experimental protocols. Omitted when stable.
    #[serde(default, skip_serializing_if = "is_stable")]
    pub stability: DriverStability,
}

/// Origin metadata that separates device ownership from output routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DeviceOrigin {
    /// Driver module that owns discovery, semantics, and presentation.
    pub driver_id: String,

    /// Output backend responsible for writing frames.
    pub backend_id: String,

    /// Transport category used by this device.
    pub transport: DriverTransportKind,

    /// Optional protocol implementation selected by the driver/backend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_id: Option<String>,
}

impl DeviceOrigin {
    /// Create origin metadata from a high-level connection type.
    #[must_use]
    pub fn native(
        driver_id: impl Into<String>,
        backend_id: impl Into<String>,
        connection_type: ConnectionType,
    ) -> Self {
        Self::new(
            driver_id,
            backend_id,
            DriverTransportKind::from(connection_type),
        )
    }

    /// Create origin metadata without a protocol selection.
    #[must_use]
    pub fn new(
        driver_id: impl Into<String>,
        backend_id: impl Into<String>,
        transport: DriverTransportKind,
    ) -> Self {
        Self {
            driver_id: driver_id.into(),
            backend_id: backend_id.into(),
            transport,
            protocol_id: None,
        }
    }

    /// Attach a protocol identifier to this origin.
    #[must_use]
    pub fn with_protocol_id(mut self, protocol_id: impl Into<String>) -> Self {
        self.protocol_id = Some(protocol_id.into());
        self
    }
}

// ── DeviceFamily ──────────────────────────────────────────────────────────

/// Device family classification for presentation metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceFamily {
    id: Cow<'static, str>,
    name: Cow<'static, str>,
}

impl DeviceFamily {
    /// Build a compile-time family descriptor for built-in driver catalogs.
    #[must_use]
    pub const fn new_static(id: &'static str, name: &'static str) -> Self {
        Self {
            id: Cow::Borrowed(id),
            name: Cow::Borrowed(name),
        }
    }

    /// Build a driver-defined family descriptor.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: Cow::Owned(sanitize_family_id(id.into().as_str())),
            name: Cow::Owned(name.into()),
        }
    }

    /// Build a descriptor from only a display name.
    #[must_use]
    pub fn named(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id: Cow::Owned(sanitize_family_id(&name)),
            name: Cow::Owned(name),
        }
    }

    /// Human-readable family or vendor name for display purposes.
    #[must_use]
    pub fn vendor_name(&self) -> &str {
        self.name.as_ref()
    }

    /// Stable machine-readable identifier (lowercase, ASCII-safe).
    #[must_use]
    pub fn id(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.id.as_ref())
    }
}

impl fmt::Display for DeviceFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.vendor_name())
    }
}

fn sanitize_family_id(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase()
}

// ── DeviceState ───────────────────────────────────────────────────────────

/// Device lifecycle state.
///
/// Transitions are enforced by `DeviceStateMachine` in `hypercolor-core`.
/// This enum is the serializable snapshot used by frontends and persistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum DeviceState {
    /// Discovered but not yet connected.
    Known,

    /// Connection established, awaiting first successful frame push.
    Connected,

    /// Actively receiving and rendering frames.
    Active,

    /// Connection lost, attempting to reconnect.
    Reconnecting,

    /// Intentionally disabled by the user.
    Disabled,
}

impl DeviceState {
    /// Variant name for logging and error messages.
    #[must_use]
    pub fn variant_name(&self) -> &'static str {
        match self {
            Self::Known => "Known",
            Self::Connected => "Connected",
            Self::Active => "Active",
            Self::Reconnecting => "Reconnecting",
            Self::Disabled => "Disabled",
        }
    }

    /// Whether the device is in a state where frames can be pushed.
    #[must_use]
    pub fn is_renderable(&self) -> bool {
        matches!(self, Self::Connected | Self::Active)
    }
}

impl fmt::Display for DeviceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.variant_name())
    }
}

// ── DeviceColorFormat ─────────────────────────────────────────────────────

/// Wire-level color format used by a device segment.
///
/// Backends apply the conversion in `push_frame` before writing bytes to
/// the transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceColorFormat {
    /// Standard RGB byte order (WLED, Prism S, Prism Mini).
    Rgb,

    /// RGB + White channel (SK6812 RGBW strips via WLED).
    Rgbw,

    /// Green-Red-Blue channel order.
    Grb,

    /// Red-Blue-Green channel order.
    Rbg,
}

impl DeviceColorFormat {
    /// The channel layout a device of this format consumes.
    ///
    /// `None` for [`Self::Jpeg`], which carries compressed frames rather
    /// than per-pixel channel bytes and so has no layout to encode into.
    #[must_use]
    pub const fn pixel_layout(self) -> Option<DevicePixelLayout> {
        match self {
            Self::Rgb => Some(DevicePixelLayout::Rgb),
            Self::Rgbw => Some(DevicePixelLayout::RgbwZeroWhite),
            Self::Grb => Some(DevicePixelLayout::Grb),
            Self::Rbg => Some(DevicePixelLayout::Rbg),
        }
    }
}

impl fmt::Display for DeviceColorFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rgb => write!(f, "RGB"),
            Self::Rgbw => write!(f, "RGBW"),
            Self::Grb => write!(f, "GRB"),
            Self::Rbg => write!(f, "RBG"),
        }
    }
}

/// Pixel payload format for display-capable devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayFrameFormat {
    /// JPEG-compressed image bytes.
    #[default]
    Jpeg,

    /// Raw RGB byte triplets, row-major.
    Rgb,
}

/// The pixel surface a display segment declares: the one place a device's
/// display geometry and payload format live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplaySurface {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Whether the panel is circular.
    pub circular: bool,
    /// Payload format the device takes for a frame.
    pub format: DisplayFrameFormat,
}

impl DeviceTopologyHint {
    /// The display surface this hint declares, if it is a display.
    #[must_use]
    pub const fn display_surface(&self) -> Option<DisplaySurface> {
        match *self {
            Self::Display {
                width,
                height,
                circular,
                format,
            } => Some(DisplaySurface {
                width,
                height,
                circular,
                format,
            }),
            _ => None,
        }
    }
}

impl DeviceInfo {
    /// The device's display surface, from its first `Display` segment.
    ///
    /// The segment is the single source of truth for display geometry and
    /// format; [`DeviceCapabilities::has_display`] and
    /// [`DeviceCapabilities::display_resolution`] are summaries derived from
    /// it by [`DeviceInfo::sync_display_capabilities`].
    #[must_use]
    pub fn display_surface(&self) -> Option<DisplaySurface> {
        self.segments
            .iter()
            .find_map(|segment| segment.topology.display_surface())
    }

    /// Rewrite the display capability summary from the display segment, so a
    /// driver that declared one without the other cannot leave the two
    /// disagreeing.
    pub fn sync_display_capabilities(&mut self) {
        let surface = self.display_surface();
        self.capabilities.has_display = surface.is_some();
        self.capabilities.display_resolution =
            surface.map(|surface| (surface.width, surface.height));
    }
}

impl fmt::Display for DisplayFrameFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Jpeg => write!(f, "JPEG"),
            Self::Rgb => write!(f, "RGB"),
        }
    }
}

/// Borrowed display frame payload.
#[derive(Debug, Clone, Copy)]
pub struct DisplayFramePayload<'a> {
    /// Pixel payload format.
    pub format: DisplayFrameFormat,
    /// Display width in pixels.
    pub width: u32,
    /// Display height in pixels.
    pub height: u32,
    /// Pixel or compressed image bytes.
    pub data: &'a [u8],
}

impl<'a> DisplayFramePayload<'a> {
    /// A JPEG payload. The image carries its own dimensions, so the
    /// geometry fields are zero.
    #[must_use]
    pub const fn jpeg(data: &'a [u8]) -> Self {
        Self {
            format: DisplayFrameFormat::Jpeg,
            width: 0,
            height: 0,
            data,
        }
    }
}

/// Owned display frame payload.
#[derive(Debug, Clone)]
pub struct OwnedDisplayFramePayload {
    /// Pixel payload format.
    pub format: DisplayFrameFormat,
    /// Display width in pixels.
    pub width: u32,
    /// Display height in pixels.
    pub height: u32,
    /// Pixel or compressed image bytes.
    pub data: Arc<Vec<u8>>,
    /// Backlight level that goes with this picture, in percent, where 0 is
    /// off. `None` leaves the backlight as it is. Only a screen that
    /// reports [`DeviceFeatures::display_backlight`] is given one.
    pub backlight: Option<u8>,
}

impl OwnedDisplayFramePayload {
    /// Create an owned JPEG display payload.
    #[must_use]
    pub fn jpeg(width: u32, height: u32, data: Arc<Vec<u8>>) -> Self {
        Self {
            format: DisplayFrameFormat::Jpeg,
            width,
            height,
            data,
            backlight: None,
        }
    }

    /// Return a borrowed view of the payload.
    #[must_use]
    pub fn as_borrowed(&self) -> DisplayFramePayload<'_> {
        DisplayFramePayload {
            format: self.format,
            width: self.width,
            height: self.height,
            data: self.data.as_slice(),
        }
    }
}

/// Native device/backend color model, which decides how the output stage
/// encodes each frame for the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceColorSpace {
    /// Linear-light RGB bytes: each byte drives an LED's PWM duty directly.
    /// Addressable strips and most USB lighting controllers.
    #[default]
    Rgb,

    /// sRGB-encoded RGB bytes: the device runs its own gamma curve, so a
    /// linear-light byte would be darkened twice and crush shadows to black.
    Srgb,

    /// CIE 1931 xy chromaticity with separate brightness.
    CieXy,
}

// ── DeviceError ───────────────────────────────────────────────────────────

/// Recovery action recommended by a typed driver-boundary error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorRecoverability {
    /// Retry the same operation without rebuilding the connection.
    Retry,
    /// Reconnect or rebuild the device session before retrying.
    Reconnect,
    /// Do not retry without a configuration or capability change.
    Permanent,
}

/// Errors from the device backend layer.
///
/// All variants are `Send + Sync` for use across async boundaries.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DeviceError {
    /// Connection attempt failed.
    #[error("connection to {device} failed: {reason}")]
    ConnectionFailed {
        /// Device display name or identifier.
        device: String,
        /// Human-readable failure reason.
        reason: String,
    },

    /// Write / push operation failed.
    #[error("write error on {device}: {detail}")]
    WriteError {
        /// Device display name or identifier.
        device: String,
        /// Error detail.
        detail: String,
    },

    /// Operation timed out.
    #[error("device operation timed out after {after:?}")]
    Timeout {
        /// Elapsed deadline.
        after: Duration,
    },

    /// The backend has not adopted this discovered device.
    #[error("device has not been adopted by an output backend: {device_id}")]
    NotAdopted {
        /// Device missing from backend-owned inventory.
        device_id: DeviceId,
    },

    /// Device not found during connection attempt.
    #[error("device not found: {device}")]
    NotFound {
        /// Device display name or identifier.
        device: String,
    },

    /// Protocol-level error (DDP, E1.31, Hue, etc.).
    #[error("protocol error for {device}: {detail}")]
    ProtocolError {
        /// Device display name or identifier.
        device: String,
        /// Protocol-specific detail.
        detail: String,
    },

    /// Device disconnected unexpectedly.
    #[error("device disconnected: {device}")]
    Disconnected {
        /// Device display name or identifier.
        device: String,
    },

    /// The host denied access to the device transport.
    #[error("permission denied for {device}: {detail}")]
    PermissionDenied {
        /// Device display name or identifier.
        device: String,
        /// Operating system policy or access failure detail.
        detail: String,
    },

    /// Connection handle is stale or unknown.
    #[error("invalid handle {handle_id} for backend {backend}")]
    InvalidHandle {
        /// Monotonic handle ID.
        handle_id: u64,
        /// Backend identifier that reported the invalid handle.
        backend: String,
    },

    /// Invalid lifecycle transition attempted by the state machine.
    #[error("invalid device transition for {device}: {from} -> {to}")]
    InvalidTransition {
        /// Device display name or identifier.
        device: String,
        /// Current state name.
        from: String,
        /// Requested next state name.
        to: String,
    },

    /// The backend does not implement the requested operation.
    #[error("backend {backend} does not support {operation}")]
    Unsupported {
        /// Stable backend identifier.
        backend: String,
        /// Human-readable operation name.
        operation: &'static str,
    },
}

impl DeviceError {
    /// Build a typed connection failure from a concrete transport error.
    pub fn connection(device: impl ToString, error: impl std::fmt::Display) -> Self {
        Self::ConnectionFailed {
            device: device.to_string(),
            reason: error.to_string(),
        }
    }

    /// Build a typed write failure from a concrete transport error.
    pub fn write(device: impl ToString, error: impl std::fmt::Display) -> Self {
        Self::WriteError {
            device: device.to_string(),
            detail: error.to_string(),
        }
    }

    /// Build a typed protocol failure from a concrete protocol error.
    pub fn protocol(device: impl ToString, error: impl std::fmt::Display) -> Self {
        Self::ProtocolError {
            device: device.to_string(),
            detail: error.to_string(),
        }
    }

    /// Classify the recovery action for this failure.
    #[must_use]
    pub const fn recoverability(&self) -> ErrorRecoverability {
        match self {
            Self::Timeout { .. } => ErrorRecoverability::Retry,
            Self::ConnectionFailed { .. }
            | Self::WriteError { .. }
            | Self::ProtocolError { .. }
            | Self::Disconnected { .. } => ErrorRecoverability::Reconnect,
            Self::NotAdopted { .. }
            | Self::NotFound { .. }
            | Self::PermissionDenied { .. }
            | Self::InvalidHandle { .. }
            | Self::InvalidTransition { .. }
            | Self::Unsupported { .. } => ErrorRecoverability::Permanent,
        }
    }
}

// ── DeviceIdentifier ──────────────────────────────────────────────────────

/// Transport-specific stable identity for a physical device.
///
/// Used as the deduplication key during discovery and as the primary key
/// in the persistent device registry. Two values are equal if they refer
/// to the same physical hardware.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceIdentifier {
    /// USB HID device identified by vendor/product IDs.
    UsbHid {
        /// USB Vendor ID.
        vendor_id: u16,
        /// USB Product ID.
        product_id: u16,
        /// USB serial number, if available.
        serial: Option<String>,
        /// USB topology path (fallback identity).
        usb_path: Option<String>,
    },

    /// Local `SMBus` slave on one host I2C bus.
    SmBus {
        /// Linux device path for the parent bus (for example, `/dev/i2c-9`).
        bus_path: String,
        /// 7-bit `SMBus` address.
        address: u16,
    },

    /// Network device identified by MAC address.
    Network {
        /// MAC address (colon-separated hex).
        mac_address: String,
        /// Last known IP address.
        #[serde(skip_serializing_if = "Option::is_none")]
        last_ip: Option<IpAddr>,
        /// mDNS hostname.
        #[serde(skip_serializing_if = "Option::is_none")]
        mdns_hostname: Option<String>,
    },

    /// Device managed by an external bridge service.
    Bridge {
        /// Bridge service identifier (for example, `openlinkhub`).
        service: String,
        /// Device ID inside the bridge service.
        device_serial: String,
    },
}

impl DeviceIdentifier {
    /// Short human-readable string for logging and display.
    #[must_use]
    pub fn display_short(&self) -> String {
        match self {
            Self::UsbHid {
                vendor_id,
                product_id,
                serial,
                ..
            } => match serial {
                Some(s) => format!("USB {vendor_id:04X}:{product_id:04X} [{s}]"),
                None => format!("USB {vendor_id:04X}:{product_id:04X}"),
            },
            Self::SmBus { bus_path, address } => {
                format!("SMBus {bus_path} [0x{address:02X}]")
            }
            Self::Network {
                mac_address,
                mdns_hostname,
                ..
            } => match mdns_hostname {
                Some(h) => format!("{h} ({mac_address})"),
                None => mac_address.clone(),
            },
            Self::Bridge {
                service,
                device_serial,
            } => format!("{service}:{device_serial}"),
        }
    }

    /// Compute a stable fingerprint for deduplication.
    #[must_use]
    pub fn fingerprint(&self, driver: &str) -> DeviceFingerprint {
        match self {
            Self::UsbHid {
                vendor_id,
                product_id,
                serial,
                usb_path,
            } => {
                let key = serial
                    .as_deref()
                    .or(usb_path.as_deref())
                    .unwrap_or("unknown");
                DeviceFingerprint::mint(
                    FingerprintNamespace::Usb,
                    driver,
                    &format!("{vendor_id:04x}:{product_id:04x}:{key}"),
                )
            }
            Self::SmBus { bus_path, address } => DeviceFingerprint::mint(
                FingerprintNamespace::SmBus,
                driver,
                &format!("{bus_path}:{address:02x}"),
            ),
            Self::Network { mac_address, .. } => DeviceFingerprint::mint(
                FingerprintNamespace::Net,
                driver,
                &mac_address.to_lowercase(),
            ),
            Self::Bridge {
                service,
                device_serial,
                ..
            } => DeviceFingerprint::mint(
                FingerprintNamespace::Bridge,
                driver,
                &format!("{service}:{device_serial}"),
            ),
        }
    }
}

impl fmt::Display for DeviceIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.display_short())
    }
}

// ── DeviceHandle ───────────────────────────────────────────────────────────

/// Opaque handle to a connected device.
///
/// Handles are monotonically increasing within a daemon session and prevent
/// stale connection reuse after reconnects.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHandle {
    id: u64,
    device_id: DeviceIdentifier,
    backend_id: String,
}

/// Global handle ID counter for `DeviceHandle::new`.
static NEXT_DEVICE_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

impl DeviceHandle {
    /// Create a fresh handle for a connected device.
    #[must_use]
    pub fn new(device_id: DeviceIdentifier, backend_id: impl Into<String>) -> Self {
        Self {
            id: NEXT_DEVICE_HANDLE_ID.fetch_add(1, Ordering::Relaxed),
            device_id,
            backend_id: backend_id.into(),
        }
    }

    /// Monotonic connection ID.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Device identifier associated with this connection.
    #[must_use]
    pub fn device_id(&self) -> &DeviceIdentifier {
        &self.device_id
    }

    /// Backend identifier that issued the handle.
    #[must_use]
    pub fn backend_id(&self) -> &str {
        &self.backend_id
    }
}

impl fmt::Display for DeviceHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.backend_id, self.id)
    }
}

/// Stable hash key for device deduplication.
///
/// Two devices with the same fingerprint are considered the same physical
/// hardware.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum FingerprintNamespace {
    /// USB and USB-HID attachment identity.
    Usb,
    /// SMBus or I2C bus attachment identity.
    SmBus,
    /// Local or routable network identity.
    Net,
    /// Vendor cloud inventory identity.
    Cloud,
    /// Out-of-process bridge identity.
    Bridge,
}

impl FingerprintNamespace {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Usb => "usb",
            Self::SmBus => "smbus",
            Self::Net => "net",
            Self::Cloud => "cloud",
            Self::Bridge => "bridge",
        }
    }
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceFingerprint(String);

impl DeviceFingerprint {
    /// Mint a canonical driver-qualified device fingerprint.
    #[must_use]
    pub fn mint(namespace: FingerprintNamespace, driver: &str, key: &str) -> Self {
        let driver = driver.trim().to_ascii_lowercase();
        assert!(
            !driver.is_empty() && !driver.contains(':'),
            "fingerprint driver must be a non-empty colon-free identifier"
        );
        assert!(!key.is_empty(), "fingerprint key must not be empty");
        Self(format!("{}:{driver}:{key}", namespace.as_str()))
    }

    /// Rehydrate an already-persisted fingerprint without changing its bytes.
    #[must_use]
    pub fn from_persisted(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow the encoded fingerprint.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume this fingerprint and return its encoded form.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }

    /// Derive a deterministic [`DeviceId`] from this fingerprint.
    ///
    /// This keeps scanner and backend-side discovery aligned on a stable ID
    /// without requiring shared runtime state.
    #[must_use]
    pub fn stable_device_id(&self) -> DeviceId {
        // Deterministic 128-bit hash encoded as UUIDv8 (custom payload).
        const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;
        const FNV_OFFSET_A: u64 = 0xCBF2_9CE4_8422_2325;
        const FNV_OFFSET_B: u64 = 0x8422_2325_CBF2_9CE4;

        let mut hash_a = FNV_OFFSET_A;
        let mut hash_b = FNV_OFFSET_B;
        for byte in self.0.as_bytes() {
            let value = u64::from(*byte);

            hash_a ^= value;
            hash_a = hash_a.wrapping_mul(FNV_PRIME);

            hash_b ^= value.rotate_left(1);
            hash_b = hash_b.wrapping_mul(FNV_PRIME);
        }

        let mut bytes = [0_u8; 16];
        bytes[..8].copy_from_slice(&hash_a.to_be_bytes());
        bytes[8..].copy_from_slice(&hash_b.to_be_bytes());

        // RFC 9562: set UUIDv8 marker and RFC4122 variant bits.
        bytes[6] = (bytes[6] & 0x0F) | 0x80;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;

        DeviceId::from_uuid(Uuid::from_bytes(bytes))
    }
}

impl fmt::Display for DeviceFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
