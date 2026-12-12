//! Pure Nollie protocol encoder/decoder.

use hypercolor_types::device::SegmentInfo;

use std::borrow::Cow;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hypercolor_color::{DevicePixelLayout, Rgb};
use hypercolor_types::device::{
    DeviceCapabilities, DeviceColorFormat, DeviceFeatures, DeviceTopologyHint,
};
use tracing::warn;

use crate::protocol::{
    FrameBatch, FrameToken, Protocol, ProtocolCommand, ProtocolError, ProtocolKeepalive,
    ProtocolResponse, ResponseStatus,
};

pub(super) const GEN1_LEDS_PER_PACKET: usize = 21;
pub(super) const LEGACY_LEDS_PER_PACKET: usize = 20;
pub(super) const STREAM65_LEDS_PER_PACKET: usize = 20;
pub const GEN1_HID_REPORT_SIZE: usize = 65;
pub const CDC_SERIAL_REPORT_SIZE: usize = 64;
pub const GEN2_COLOR_REPORT_SIZE: usize = 1024;
pub const GEN2_SETTINGS_REPORT_SIZE: usize = 513;

pub(super) const CHANNELS_NOLLIE_1: usize = 1;
pub(super) const CHANNELS_NOLLIE_8: usize = 8;
pub(super) const CHANNELS_NOLLIE_28_12: usize = 12;
pub(super) const CHANNELS_NOLLIE_16_V3: usize = 16;
pub(super) const CHANNELS_NOLLIE_32_MAIN: usize = 20;
pub(super) const CHANNELS_NOLLIE_2: usize = 2;
pub(super) const CHANNELS_NOLLIE_4: usize = 4;
pub(super) const GEN2_PHYSICAL_CHANNELS: usize = 32;

pub(super) const LEDS_NOLLIE_1: usize = 630;
pub(super) const LEDS_NOLLIE_8: usize = 126;
pub(super) const LEDS_NOLLIE_28_12: usize = 42;
pub(super) const LEDS_NOLLIE_MATRIX: usize = 256;
pub(super) const LEDS_NOLLIE_LEGACY_8: usize = 100;
pub(super) const LEDS_NOLLIE_LEGACY_2: usize = 512;
pub(super) const LEDS_NOLLIE_LEGACY_28_12: usize = 30;
pub(super) const LEDS_NOLLIE_V12_HIGH: usize = 525;
pub(super) const LEDS_NOLLIE_4: usize = 636;
pub(super) const LEDS_NOLLIE_8_YOUTH: usize = 300;
pub(super) const LEDS_GEN2_CHANNEL: usize = 256;
pub(super) const LEDS_ATX_STRIMER: usize = 120;
pub(super) const LEDS_GPU_DUAL_STRIMER: usize = 108;
pub(super) const LEDS_GPU_TRIPLE_STRIMER: usize = 162;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NollieModel {
    Nollie1,
    Nollie8,
    Nollie28_12,
    Prism8,
    Nollie16v3,
    Nollie32 { protocol_version: ProtocolVersion },
    Nollie1Cdc,
    Nollie8Cdc,
    Nollie16v3Nos2,
    Nollie32Nos2,
    NollieMatrix,
    NollieLegacy8,
    NollieLegacy2,
    NollieLegacyTt,
    NollieLegacy16_1,
    NollieLegacy16_2,
    NollieLegacy28_12,
    NollieLegacy28L1,
    NollieLegacy28L2,
    Nollie8V12,
    Nollie16_1V12,
    Nollie16_2V12,
    NollieL1V12,
    NollieL2V12,
    Nollie4,
    Nollie8Youth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NollieProtocolKind {
    ModernGen1,
    DenseGen1,
    LegacyHeader,
    SerialCdc,
    Gen2Grouped,
    Nos2Hid,
    Stream65,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuCableType {
    None,
    Dual8Pin,
    Triple8Pin,
}

impl GpuCableType {
    #[must_use]
    pub const fn led_count(self) -> usize {
        match self {
            Self::None => 0,
            Self::Dual8Pin => LEDS_GPU_DUAL_STRIMER,
            Self::Triple8Pin => LEDS_GPU_TRIPLE_STRIMER,
        }
    }

    #[must_use]
    pub const fn rows(self) -> usize {
        match self {
            Self::None => 0,
            Self::Dual8Pin => 4,
            Self::Triple8Pin => 6,
        }
    }

    #[must_use]
    pub const fn mos_byte(self) -> u8 {
        match self {
            Self::Dual8Pin => 0x01,
            Self::None | Self::Triple8Pin => 0x00,
        }
    }

    #[must_use]
    const fn topology(self) -> Option<DeviceTopologyHint> {
        match self {
            Self::None => None,
            Self::Dual8Pin => Some(DeviceTopologyHint::Matrix { rows: 4, cols: 27 }),
            Self::Triple8Pin => Some(DeviceTopologyHint::Matrix { rows: 6, cols: 27 }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nollie32Config {
    pub atx_cable_present: bool,
    pub gpu_cable_type: GpuCableType,
}

impl Nollie32Config {
    pub const OFFICIAL_DEFAULT: Self = Self {
        atx_cable_present: true,
        gpu_cable_type: GpuCableType::Triple8Pin,
    };

    #[must_use]
    pub const fn cable_leds(self) -> usize {
        (if self.atx_cable_present {
            LEDS_ATX_STRIMER
        } else {
            0
        }) + self.gpu_cable_type.led_count()
    }
}

impl Default for Nollie32Config {
    fn default() -> Self {
        Self {
            atx_cable_present: false,
            gpu_cable_type: GpuCableType::None,
        }
    }
}

#[derive(Debug)]
struct StagedGen1Frame {
    token: FrameToken,
    next_nonzero: [bool; 64],
    packet0_colors: [u8; 63],
    emitted_packet0: bool,
}

#[derive(Debug)]
struct Gen1PacketCache {
    /// Whether each Gen-1 packet ID (`0..64`) may hold non-zero LEDs on the
    /// controller (`true` initially and after any failed or unconfirmed write).
    known_nonzero: [bool; 64],
    /// Confirmed encoded color bytes for packet 0, replayed on idle keepalive
    /// ticks so Nollie OS2 direct-drive firmware does not fall back to onboard
    /// hardware effects when frame deduplication suppresses static frames.
    confirmed_packet0: Option<[u8; 63]>,
    /// Timestamp when packet 0 was last confirmed on the wire (either via a
    /// frame write or a keepalive tick).
    last_packet0_sent_at: Option<Instant>,
    /// Packet state staged by the most recent `encode_frame_into`,
    /// awaiting confirmation via [`Protocol::frame_write_finished`].
    staged: Option<StagedGen1Frame>,
    /// Monotonic counter used to name each encoded frame.
    frames_encoded: u64,
}

impl Gen1PacketCache {
    const fn new() -> Self {
        Self {
            known_nonzero: [true; 64],
            confirmed_packet0: None,
            last_packet0_sent_at: None,
            staged: None,
            frames_encoded: 0,
        }
    }

    fn reset(&mut self) {
        self.known_nonzero = [true; 64];
        self.confirmed_packet0 = None;
        self.last_packet0_sent_at = None;
        self.staged = None;
    }

    /// Begin encoding a frame. If a previously staged frame was never reported
    /// via `frame_write_finished`, treat all packets as potentially lit.
    fn begin_frame(&mut self) -> [bool; 64] {
        if self.staged.take().is_some() {
            self.known_nonzero = [true; 64];
        }
        self.known_nonzero
    }

    fn stage(
        &mut self,
        next_nonzero: [bool; 64],
        packet0_colors: [u8; 63],
        emitted_packet0: bool,
    ) -> FrameToken {
        self.frames_encoded = self.frames_encoded.wrapping_add(1);
        let token = FrameToken::new(self.frames_encoded);
        self.staged = Some(StagedGen1Frame {
            token,
            next_nonzero,
            packet0_colors,
            emitted_packet0,
        });
        token
    }

    fn finish(&mut self, token: FrameToken, succeeded: bool, now: Instant) {
        let staged = self.staged.take_if(|staged| staged.token == token);
        match (succeeded, staged) {
            (true, Some(frame)) => {
                self.known_nonzero = frame.next_nonzero;
                self.confirmed_packet0 = Some(frame.packet0_colors);
                if frame.emitted_packet0 {
                    self.last_packet0_sent_at = Some(now);
                }
            }
            (true, None) => {}
            (false, _) => self.known_nonzero = [true; 64],
        }
    }

    fn due_keepalive_packet0(
        &mut self,
        now: Instant,
        idle_threshold: Duration,
    ) -> Option<[u8; 63]> {
        let packet0 = self.confirmed_packet0?;
        if self
            .last_packet0_sent_at
            .is_some_and(|last| now.saturating_duration_since(last) < idle_threshold)
        {
            return None;
        }
        self.last_packet0_sent_at = Some(now);
        Some(packet0)
    }
}

#[derive(Debug)]
pub struct NollieProtocol {
    model: NollieModel,
    nollie32_config: Nollie32Config,
    last_gen2_counts: Mutex<[u16; GEN2_PHYSICAL_CHANNELS]>,
    last_stream65_counts: Mutex<[u16; CHANNELS_NOLLIE_8]>,
    gen1_packet_cache: Mutex<Gen1PacketCache>,
}

impl NollieProtocol {
    #[must_use]
    pub const fn new(model: NollieModel) -> Self {
        Self {
            model,
            nollie32_config: Nollie32Config {
                atx_cable_present: false,
                gpu_cable_type: GpuCableType::None,
            },
            last_gen2_counts: Mutex::new([0; GEN2_PHYSICAL_CHANNELS]),
            last_stream65_counts: Mutex::new([0; CHANNELS_NOLLIE_8]),
            gen1_packet_cache: Mutex::new(Gen1PacketCache::new()),
        }
    }

    #[must_use]
    pub const fn with_nollie32_config(mut self, config: Nollie32Config) -> Self {
        self.nollie32_config = config;
        self
    }

    #[must_use]
    pub const fn model(&self) -> NollieModel {
        self.model
    }

    #[must_use]
    pub const fn nollie32_config(&self) -> Nollie32Config {
        self.nollie32_config
    }

    pub(super) fn normalize_colors<'a>(&self, colors: &'a [[u8; 3]]) -> Cow<'a, [[u8; 3]]> {
        let expected = self.expected_leds();
        if expected == 0 {
            return Cow::Borrowed(&[]);
        }

        if colors.len() == expected {
            return Cow::Borrowed(colors);
        }

        warn!(
            expected,
            actual = colors.len(),
            model = self.model.name(),
            "nollie frame length mismatch; applying truncate/pad"
        );

        if colors.len() > expected {
            return Cow::Borrowed(&colors[..expected]);
        }

        let mut normalized = vec![[0_u8; 3]; expected];
        normalized[..colors.len()].copy_from_slice(colors);

        Cow::Owned(normalized)
    }

    pub(super) fn gen2_counts_changed(&self, counts: [u16; GEN2_PHYSICAL_CHANNELS]) -> bool {
        let mut last_counts = self
            .last_gen2_counts
            .lock()
            .expect("gen2 count cache lock should not be poisoned");
        if *last_counts != counts {
            *last_counts = counts;
            return true;
        }

        false
    }

    pub(super) fn begin_gen1_frame(&self) -> [bool; 64] {
        self.gen1_packet_cache
            .lock()
            .expect("gen1 packet cache lock should not be poisoned")
            .begin_frame()
    }

    pub(super) fn stage_gen1_frame(
        &self,
        next_nonzero: [bool; 64],
        packet0_colors: [u8; 63],
        emitted_packet0: bool,
    ) -> FrameToken {
        self.gen1_packet_cache
            .lock()
            .expect("gen1 packet cache lock should not be poisoned")
            .stage(next_nonzero, packet0_colors, emitted_packet0)
    }

    pub(super) fn due_gen1_keepalive_packet0(
        &self,
        now: Instant,
        idle_threshold: Duration,
    ) -> Option<[u8; 63]> {
        self.gen1_packet_cache
            .lock()
            .expect("gen1 packet cache lock should not be poisoned")
            .due_keepalive_packet0(now, idle_threshold)
    }

    pub(super) fn reset_gen1_packet_cache(&self) {
        self.gen1_packet_cache
            .lock()
            .expect("gen1 packet cache lock should not be poisoned")
            .reset();
    }

    pub(super) fn stream65_counts_changed(&self, counts: [u16; CHANNELS_NOLLIE_8]) -> bool {
        let mut last_counts = self
            .last_stream65_counts
            .lock()
            .expect("stream65 count cache lock should not be poisoned");
        if *last_counts != counts {
            *last_counts = counts;
            return true;
        }

        false
    }

    #[must_use]
    fn expected_leds(&self) -> usize {
        self.model.expected_leds(self.nollie32_config)
    }
}

impl NollieModel {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nollie1 => "Nollie 1",
            Self::Nollie8 => "Nollie 8 v2",
            Self::Nollie28_12 => "Nollie 28/12",
            Self::Prism8 => "PrismRGB Prism 8",
            Self::Nollie16v3 => "Nollie 16 v3",
            Self::Nollie32 { .. } => "Nollie 32",
            Self::Nollie1Cdc => "Nollie 1 CDC",
            Self::Nollie8Cdc => "Nollie 8 CDC",
            Self::Nollie16v3Nos2 => "Nollie 16 v3 NOS2",
            Self::Nollie32Nos2 => "Nollie 32 NOS2",
            Self::NollieMatrix => "Nollie Matrix",
            Self::NollieLegacy8 => "Nollie 8",
            Self::NollieLegacy2 => "Nollie 2",
            Self::NollieLegacyTt => "Nollie TT",
            Self::NollieLegacy16_1 => "Nollie 16 #1",
            Self::NollieLegacy16_2 => "Nollie 16 #2",
            Self::NollieLegacy28_12 => "Nollie 28/12 legacy",
            Self::NollieLegacy28L1 => "Nollie 28 L1",
            Self::NollieLegacy28L2 => "Nollie 28 L2",
            Self::Nollie8V12 => "Nollie 8 v1.2",
            Self::Nollie16_1V12 => "Nollie 16 #1 v1.2",
            Self::Nollie16_2V12 => "Nollie 16 #2 v1.2",
            Self::NollieL1V12 => "Nollie L1 v1.2",
            Self::NollieL2V12 => "Nollie L2 v1.2",
            Self::Nollie4 => "Nollie 4",
            Self::Nollie8Youth => "Nollie 8 Youth",
        }
    }

    #[must_use]
    pub(super) const fn protocol_kind(self) -> NollieProtocolKind {
        match self {
            Self::Nollie1 | Self::Nollie8 | Self::Prism8 => NollieProtocolKind::ModernGen1,
            Self::Nollie28_12
            | Self::NollieMatrix
            | Self::Nollie8V12
            | Self::Nollie16_1V12
            | Self::Nollie16_2V12
            | Self::NollieL1V12
            | Self::NollieL2V12 => NollieProtocolKind::DenseGen1,
            Self::NollieLegacy8
            | Self::NollieLegacy2
            | Self::NollieLegacyTt
            | Self::NollieLegacy16_1
            | Self::NollieLegacy16_2
            | Self::NollieLegacy28_12
            | Self::NollieLegacy28L1
            | Self::NollieLegacy28L2 => NollieProtocolKind::LegacyHeader,
            Self::Nollie1Cdc | Self::Nollie8Cdc => NollieProtocolKind::SerialCdc,
            Self::Nollie16v3 | Self::Nollie32 { .. } => NollieProtocolKind::Gen2Grouped,
            Self::Nollie16v3Nos2 | Self::Nollie32Nos2 => NollieProtocolKind::Nos2Hid,
            Self::Nollie4 | Self::Nollie8Youth => NollieProtocolKind::Stream65,
        }
    }

    #[must_use]
    pub(super) const fn color_format(self) -> DeviceColorFormat {
        match self {
            Self::Nollie28_12
            | Self::NollieMatrix
            | Self::NollieLegacy8
            | Self::NollieLegacy2
            | Self::NollieLegacyTt
            | Self::NollieLegacy16_1
            | Self::NollieLegacy16_2
            | Self::NollieLegacy28_12
            | Self::NollieLegacy28L1
            | Self::NollieLegacy28L2
            | Self::Nollie8V12
            | Self::Nollie16_1V12
            | Self::Nollie16_2V12
            | Self::NollieL1V12
            | Self::NollieL2V12 => DeviceColorFormat::Rgb,
            Self::Nollie1
            | Self::Nollie8
            | Self::Prism8
            | Self::Nollie16v3
            | Self::Nollie32 { .. }
            | Self::Nollie1Cdc
            | Self::Nollie8Cdc
            | Self::Nollie16v3Nos2
            | Self::Nollie32Nos2
            | Self::Nollie4
            | Self::Nollie8Youth => DeviceColorFormat::Grb,
        }
    }

    #[must_use]
    pub(super) const fn brightness_scale(self) -> f32 {
        match self {
            Self::Prism8 => 0.75,
            Self::Nollie1
            | Self::Nollie8
            | Self::Nollie28_12
            | Self::Nollie16v3
            | Self::Nollie32 { .. }
            | Self::Nollie1Cdc
            | Self::Nollie8Cdc
            | Self::Nollie16v3Nos2
            | Self::Nollie32Nos2
            | Self::NollieMatrix
            | Self::NollieLegacy8
            | Self::NollieLegacy2
            | Self::NollieLegacyTt
            | Self::NollieLegacy16_1
            | Self::NollieLegacy16_2
            | Self::NollieLegacy28_12
            | Self::NollieLegacy28L1
            | Self::NollieLegacy28L2
            | Self::Nollie8V12
            | Self::Nollie16_1V12
            | Self::Nollie16_2V12
            | Self::NollieL1V12
            | Self::NollieL2V12
            | Self::Nollie4
            | Self::Nollie8Youth => 1.0,
        }
    }

    #[must_use]
    pub(super) const fn max_fps(self) -> u32 {
        match self {
            Self::Nollie1
            | Self::Nollie8
            | Self::Nollie28_12
            | Self::Prism8
            | Self::Nollie16v3
            | Self::Nollie32 { .. }
            | Self::Nollie1Cdc
            | Self::Nollie8Cdc
            | Self::Nollie16v3Nos2
            | Self::Nollie32Nos2
            | Self::NollieMatrix
            | Self::NollieLegacy8
            | Self::NollieLegacy2
            | Self::NollieLegacyTt
            | Self::NollieLegacy16_1
            | Self::NollieLegacy16_2
            | Self::NollieLegacy28_12
            | Self::NollieLegacy28L1
            | Self::NollieLegacy28L2
            | Self::Nollie8V12
            | Self::Nollie16_1V12
            | Self::Nollie16_2V12
            | Self::NollieL1V12
            | Self::NollieL2V12
            | Self::Nollie4
            | Self::Nollie8Youth => 60,
        }
    }

    #[must_use]
    pub(super) const fn expected_leds(self, config: Nollie32Config) -> usize {
        match self {
            Self::Nollie1 | Self::Nollie1Cdc => CHANNELS_NOLLIE_1 * LEDS_NOLLIE_1,
            Self::Nollie8 | Self::Prism8 | Self::Nollie8Cdc => CHANNELS_NOLLIE_8 * LEDS_NOLLIE_8,
            Self::Nollie28_12 => CHANNELS_NOLLIE_28_12 * LEDS_NOLLIE_28_12,
            Self::Nollie16v3 | Self::Nollie16v3Nos2 => CHANNELS_NOLLIE_16_V3 * LEDS_GEN2_CHANNEL,
            Self::Nollie32 { .. } | Self::Nollie32Nos2 => {
                CHANNELS_NOLLIE_32_MAIN * LEDS_GEN2_CHANNEL + config.cable_leds()
            }
            Self::NollieMatrix => CHANNELS_NOLLIE_1 * LEDS_NOLLIE_MATRIX,
            Self::NollieLegacy8
            | Self::NollieLegacy16_1
            | Self::NollieLegacy16_2
            | Self::NollieLegacy28L1
            | Self::NollieLegacy28L2 => CHANNELS_NOLLIE_8 * LEDS_NOLLIE_LEGACY_8,
            Self::NollieLegacy2 | Self::NollieLegacyTt => CHANNELS_NOLLIE_2 * LEDS_NOLLIE_LEGACY_2,
            Self::NollieLegacy28_12 => CHANNELS_NOLLIE_28_12 * LEDS_NOLLIE_LEGACY_28_12,
            Self::Nollie8V12
            | Self::Nollie16_1V12
            | Self::Nollie16_2V12
            | Self::NollieL1V12
            | Self::NollieL2V12 => CHANNELS_NOLLIE_8 * LEDS_NOLLIE_V12_HIGH,
            Self::Nollie4 => CHANNELS_NOLLIE_4 * LEDS_NOLLIE_4,
            Self::Nollie8Youth => CHANNELS_NOLLIE_8 * LEDS_NOLLIE_8_YOUTH,
        }
    }
}

impl Protocol for NollieProtocol {
    fn name(&self) -> &'static str {
        self.model.name()
    }

    fn init_sequence(&self) -> Vec<ProtocolCommand> {
        match self.model.protocol_kind() {
            NollieProtocolKind::ModernGen1 => {
                self.reset_gen1_packet_cache();
                super::gen1::init_sequence()
            }
            NollieProtocolKind::DenseGen1 | NollieProtocolKind::LegacyHeader => {
                super::legacy::init_sequence(self.model)
            }
            NollieProtocolKind::SerialCdc | NollieProtocolKind::Nos2Hid => Vec::new(),
            NollieProtocolKind::Gen2Grouped => {
                super::gen2::init_sequence(self.model, self.nollie32_config)
            }
            NollieProtocolKind::Stream65 => Vec::new(),
        }
    }

    fn shutdown_sequence(&self) -> Vec<ProtocolCommand> {
        match self.model.protocol_kind() {
            NollieProtocolKind::ModernGen1 => super::gen1::shutdown_sequence(self.model),
            NollieProtocolKind::DenseGen1 | NollieProtocolKind::LegacyHeader => {
                super::legacy::shutdown_sequence(self.model)
            }
            NollieProtocolKind::SerialCdc => super::serial::shutdown_sequence(self.model),
            NollieProtocolKind::Gen2Grouped => super::gen2::shutdown_sequence(self.nollie32_config),
            NollieProtocolKind::Nos2Hid | NollieProtocolKind::Stream65 => Vec::new(),
        }
    }

    fn encode_frame(&self, colors: &[[u8; 3]]) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        self.encode_frame_into(colors, &mut commands);
        commands
    }

    fn encode_frame_into(
        &self,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> FrameBatch {
        match self.model.protocol_kind() {
            NollieProtocolKind::ModernGen1 => {
                return super::gen1::encode_frame_into(self, colors, commands);
            }
            NollieProtocolKind::DenseGen1 | NollieProtocolKind::LegacyHeader => {
                super::legacy::encode_frame_into(self, colors, commands);
            }
            NollieProtocolKind::SerialCdc => {
                super::serial::encode_frame_into(self, colors, commands);
            }
            NollieProtocolKind::Gen2Grouped => {
                super::gen2::encode_frame_into(self, colors, commands);
            }
            NollieProtocolKind::Nos2Hid => {
                super::nos2::encode_frame_into(self, colors, commands);
            }
            NollieProtocolKind::Stream65 => {
                super::stream65::encode_frame_into(self, colors, commands);
            }
        }
        FrameBatch::from_commands(commands)
    }

    fn keepalive(&self) -> Option<ProtocolKeepalive> {
        matches!(self.model.protocol_kind(), NollieProtocolKind::ModernGen1).then_some(
            ProtocolKeepalive {
                commands: Vec::new(),
                interval: super::gen1::KEEPALIVE_INTERVAL,
            },
        )
    }

    fn keepalive_commands(&self) -> Vec<ProtocolCommand> {
        if matches!(self.model.protocol_kind(), NollieProtocolKind::ModernGen1) {
            super::gen1::keepalive_commands_at(self, Instant::now())
        } else {
            Vec::new()
        }
    }

    fn frame_write_finished(&self, token: FrameToken, succeeded: bool) {
        if matches!(self.model.protocol_kind(), NollieProtocolKind::ModernGen1) {
            self.gen1_packet_cache
                .lock()
                .expect("gen1 packet cache lock should not be poisoned")
                .finish(token, succeeded, Instant::now());
        }
    }

    fn parse_response(&self, data: &[u8]) -> Result<ProtocolResponse, ProtocolError> {
        if data.is_empty() {
            return Err(ProtocolError::MalformedResponse {
                detail: format!(
                    "{} response too short: expected at least 1 byte",
                    self.name()
                ),
            });
        }

        Ok(ProtocolResponse {
            status: ResponseStatus::Ok,
            data: data.to_vec(),
        })
    }

    fn zones(&self) -> Vec<SegmentInfo> {
        match self.model {
            NollieModel::Nollie1 => gen1_zones(CHANNELS_NOLLIE_1, LEDS_NOLLIE_1, self.model),
            NollieModel::Nollie8 | NollieModel::Prism8 => {
                gen1_zones(CHANNELS_NOLLIE_8, LEDS_NOLLIE_8, self.model)
            }
            NollieModel::Nollie28_12 => {
                gen1_zones(CHANNELS_NOLLIE_28_12, LEDS_NOLLIE_28_12, self.model)
            }
            NollieModel::Nollie16v3 | NollieModel::Nollie16v3Nos2 => gen1_zones(
                CHANNELS_NOLLIE_16_V3,
                LEDS_GEN2_CHANNEL,
                NollieModel::Nollie16v3,
            ),
            NollieModel::Nollie32 { .. } | NollieModel::Nollie32Nos2 => {
                nollie32_zones(self.nollie32_config)
            }
            NollieModel::Nollie1Cdc => gen1_zones(CHANNELS_NOLLIE_1, LEDS_NOLLIE_1, self.model),
            NollieModel::Nollie8Cdc => gen1_zones(CHANNELS_NOLLIE_8, LEDS_NOLLIE_8, self.model),
            NollieModel::NollieMatrix => {
                gen1_zones(CHANNELS_NOLLIE_1, LEDS_NOLLIE_MATRIX, self.model)
            }
            NollieModel::NollieLegacy8
            | NollieModel::NollieLegacy16_1
            | NollieModel::NollieLegacy16_2 => {
                gen1_zones(CHANNELS_NOLLIE_8, LEDS_NOLLIE_LEGACY_8, self.model)
            }
            NollieModel::NollieLegacy28L1 | NollieModel::NollieLegacy28L2 => {
                legacy_l_channels(self.model)
            }
            NollieModel::NollieLegacy2 | NollieModel::NollieLegacyTt => {
                gen1_zones(CHANNELS_NOLLIE_2, LEDS_NOLLIE_LEGACY_2, self.model)
            }
            NollieModel::NollieLegacy28_12 => {
                gen1_zones(CHANNELS_NOLLIE_28_12, LEDS_NOLLIE_LEGACY_28_12, self.model)
            }
            NollieModel::Nollie8V12 | NollieModel::NollieL1V12 | NollieModel::NollieL2V12 => {
                gen1_zones(CHANNELS_NOLLIE_8, LEDS_NOLLIE_V12_HIGH, self.model)
            }
            NollieModel::Nollie16_1V12 => {
                numbered_zones(1, CHANNELS_NOLLIE_8, LEDS_NOLLIE_V12_HIGH, self.model)
            }
            NollieModel::Nollie16_2V12 => {
                numbered_zones(9, CHANNELS_NOLLIE_8, LEDS_NOLLIE_V12_HIGH, self.model)
            }
            NollieModel::Nollie4 => gen1_zones(CHANNELS_NOLLIE_4, LEDS_NOLLIE_4, self.model),
            NollieModel::Nollie8Youth => {
                gen1_zones(CHANNELS_NOLLIE_8, LEDS_NOLLIE_8_YOUTH, self.model)
            }
        }
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            led_count: self.total_leds(),
            supports_direct: true,
            supports_brightness: false,
            has_display: false,
            display_resolution: None,
            max_fps: self.model.max_fps(),
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        }
    }

    fn total_leds(&self) -> u32 {
        u32::try_from(self.expected_leds()).unwrap_or(u32::MAX)
    }

    fn frame_interval(&self) -> Duration {
        if self.model.max_fps() <= 30 {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(16)
        }
    }
}

fn gen1_zones(channels: usize, leds_per_channel: usize, model: NollieModel) -> Vec<SegmentInfo> {
    numbered_zones(1, channels, leds_per_channel, model)
}

fn numbered_zones(
    first_channel: usize,
    channels: usize,
    leds_per_channel: usize,
    model: NollieModel,
) -> Vec<SegmentInfo> {
    (0..channels)
        .map(|index| SegmentInfo {
            name: format!("Channel {}", index + first_channel),
            led_count: u32::try_from(leds_per_channel).unwrap_or(u32::MAX),
            topology: DeviceTopologyHint::Strip,
            color_format: model.color_format(),
            layout_hint: None,
        })
        .collect()
}

fn legacy_l_channels(model: NollieModel) -> Vec<SegmentInfo> {
    const LABELS: [&str; 8] = [
        "Channel 6",
        "Channel 5",
        "Channel 4",
        "Channel 3",
        "Channel 2",
        "Channel 1",
        "Channel 7",
        "Channel 8",
    ];

    LABELS
        .iter()
        .map(|label| SegmentInfo {
            name: (*label).to_owned(),
            led_count: u32::try_from(LEDS_NOLLIE_LEGACY_8).unwrap_or(u32::MAX),
            topology: DeviceTopologyHint::Strip,
            color_format: model.color_format(),
            layout_hint: None,
        })
        .collect()
}

fn nollie32_zones(config: Nollie32Config) -> Vec<SegmentInfo> {
    let mut zones = gen1_zones(
        CHANNELS_NOLLIE_32_MAIN,
        LEDS_GEN2_CHANNEL,
        NollieModel::Nollie32 {
            protocol_version: ProtocolVersion::V2,
        },
    );

    if config.atx_cable_present {
        zones.push(SegmentInfo {
            name: "ATX Strimer".to_owned(),
            led_count: u32::try_from(LEDS_ATX_STRIMER).unwrap_or(u32::MAX),
            topology: DeviceTopologyHint::Matrix { rows: 6, cols: 20 },
            color_format: DeviceColorFormat::Grb,
            layout_hint: None,
        });
    }

    if let Some(topology) = config.gpu_cable_type.topology() {
        zones.push(SegmentInfo {
            name: "GPU Strimer".to_owned(),
            led_count: u32::try_from(config.gpu_cable_type.led_count()).unwrap_or(u32::MAX),
            topology,
            color_format: DeviceColorFormat::Grb,
            layout_hint: None,
        });
    }

    zones
}

#[must_use]
pub(super) fn encode_color(color: [u8; 3], scale: f32, format: DeviceColorFormat) -> [u8; 3] {
    // Every Nollie packet carries fixed three-byte pixels, so the RGBW
    // format's four-channel layout and JPEG's absent one both fall back to
    // RGB order, which is what this driver has always written for them.
    let layout = format
        .pixel_layout()
        .filter(|layout| layout.channel_count() == 3)
        .unwrap_or(DevicePixelLayout::Rgb);
    let [red, green, blue, _] = Rgb::new(color[0], color[1], color[2])
        .scale(scale)
        .encode(layout)
        .bytes;

    [red, green, blue]
}

#[must_use]
pub(super) fn command_from_packet(
    data: Vec<u8>,
    expects_response: bool,
    response_delay: Duration,
    post_delay: Duration,
) -> ProtocolCommand {
    ProtocolCommand {
        data,
        expects_response,
        response_delay,
        post_delay,
        transfer_type: crate::protocol::TransferType::Primary,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Gen1PacketCache, Instant};
    use crate::drivers::nollie::gen1::KEEPALIVE_IDLE_THRESHOLD;

    #[test]
    fn gen1_keepalive_is_due_exactly_at_the_idle_threshold() {
        let mut cache = Gen1PacketCache::new();
        let packet = [0x42; 63];
        let token = cache.stage([true; 64], packet, true);
        let completed = Instant::now();
        cache.finish(token, true, completed);

        let before = completed + Duration::from_millis(99);
        let due = completed + Duration::from_millis(100);
        assert_eq!(
            cache.due_keepalive_packet0(before, KEEPALIVE_IDLE_THRESHOLD),
            None
        );
        assert_eq!(
            cache.due_keepalive_packet0(due, KEEPALIVE_IDLE_THRESHOLD),
            Some(packet)
        );
    }
}
