//! Protocol abstraction for pure byte-level driver logic.

use std::time::Duration;

use hypercolor_types::device::{DeviceCapabilities, DisplayFramePayload, ScrollMode, SegmentInfo};

use crate::display::DisplayEncodeError;

/// What encoding one frame produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBatch {
    /// The commands carry this frame. Write them.
    Write {
        /// Bytes of the frame the commands cover, three per LED, or `None`
        /// when they cover all of it.
        pixel_bytes: Option<usize>,
        /// Hand this to [`Protocol::frame_write_finished`] once the write
        /// ends, when the protocol wants to hear.
        completion: Option<FrameToken>,
    },
    /// The device already shows this frame, so there is nothing to write.
    Unchanged,
    /// The frame waits behind output the device has not confirmed, and the
    /// protocol sends the newest one itself when it can. Any commands are the
    /// protocol's own upkeep, such as a probe for that confirmation: they
    /// still go out, and they are not this frame.
    Held,
}

impl FrameBatch {
    /// All of the frame, with no report wanted.
    pub const WHOLE: Self = Self::Write {
        pixel_bytes: None,
        completion: None,
    };

    /// The frame `commands` encodes, for a protocol with no other state: all
    /// of it, or nothing to write when it took no commands.
    #[must_use]
    pub const fn from_commands(commands: &[ProtocolCommand]) -> Self {
        if commands.is_empty() {
            Self::Unchanged
        } else {
            Self::WHOLE
        }
    }
}

/// Names one encoded frame in [`Protocol::frame_write_finished`], so a report
/// can only ever land on the frame it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameToken(u64);

impl FrameToken {
    /// A token for a protocol's own frame counter.
    #[must_use]
    pub const fn new(frame: u64) -> Self {
        Self(frame)
    }
}

/// Pure byte-level protocol encoder/decoder.
///
/// Implementations keep wire-format logic isolated from transport I/O.
pub trait Protocol: Send + Sync {
    /// Human-readable protocol name.
    fn name(&self) -> &'static str;

    /// Commands to run when a device is first connected.
    fn init_sequence(&self) -> Vec<ProtocolCommand>;

    /// How long connecting may take, when [`Protocol::init_sequence`] needs
    /// more than the lifecycle's default connect budget.
    ///
    /// `None`, the default, keeps that budget. An init sequence that waits
    /// on the device (a listen before the first write, a reply from a panel
    /// that is still booting) returns the time it can take, so the connect
    /// is not cancelled partway through it.
    fn connect_timeout(&self) -> Option<Duration> {
        None
    }

    /// Commands to run before a device disconnects.
    fn shutdown_sequence(&self) -> Vec<ProtocolCommand>;

    /// Whether to send a final black frame before the shutdown sequence.
    /// Protocols with lazy setup can skip this when a clear would activate
    /// an idle device.
    fn clear_on_shutdown(&self) -> bool {
        true
    }

    /// Encode a device frame into one or more wire-level commands.
    fn encode_frame(&self, colors: &[[u8; 3]]) -> Vec<ProtocolCommand>;

    /// Encode a device frame into a reusable command buffer, and say what
    /// became of it.
    fn encode_frame_into(
        &self,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> FrameBatch {
        commands.clear();
        commands.extend(self.encode_frame(colors));
        FrameBatch::from_commands(commands)
    }

    /// Encode a hardware brightness change, if the protocol supports it.
    #[must_use]
    fn encode_brightness(&self, _brightness: u8) -> Option<Vec<ProtocolCommand>> {
        None
    }

    /// Encode a screen backlight change, in percent, where 0 turns the
    /// backlight off.
    ///
    /// The backlight belongs to the screen alone: a device with LEDs keeps
    /// them as they are. A protocol that answers here also reports
    /// `DeviceFeatures::display_backlight`, and the host then sends it
    /// pictures at full range instead of dimming them. The device must take
    /// the level without storing it, because it changes with every pause.
    #[must_use]
    fn encode_display_backlight(&self, _percent: u8) -> Option<Vec<ProtocolCommand>> {
        None
    }

    /// Encode a hardware scroll wheel mode change, if supported.
    #[must_use]
    fn encode_scroll_mode(&self, _mode: ScrollMode) -> Option<Vec<ProtocolCommand>> {
        None
    }

    /// Encode a Smart Reel toggle, if supported.
    #[must_use]
    fn encode_scroll_smart_reel(&self, _enabled: bool) -> Option<Vec<ProtocolCommand>> {
        None
    }

    /// Encode a scroll acceleration toggle, if supported.
    #[must_use]
    fn encode_scroll_acceleration(&self, _enabled: bool) -> Option<Vec<ProtocolCommand>> {
        None
    }

    /// Optional one-shot commands used to verify a newly connected device.
    ///
    /// This is primarily useful for devices whose normal init/frame traffic is
    /// entirely write-only, where a successful transport send does not confirm
    /// that the device accepted or applied the command stream.
    fn connection_diagnostics(&self) -> Vec<ProtocolCommand> {
        Vec::new()
    }

    /// Background keepalive traffic required to keep the device in direct mode.
    ///
    /// Most devices do not need this. Protocols that do can return a command
    /// sequence and polling interval for the backend to run while connected.
    fn keepalive(&self) -> Option<ProtocolKeepalive> {
        None
    }

    /// Resolve the command sequence to send for a keepalive tick.
    ///
    /// By default this reuses the static command list from [`keepalive`].
    /// Protocols with stateful keepalives can override this to generate
    /// commands from their latest internal state.
    fn keepalive_commands(&self) -> Vec<ProtocolCommand> {
        self.keepalive()
            .map_or_else(Vec::new, |keepalive| keepalive.commands)
    }

    /// How often the frame lane should be pumped between frames.
    ///
    /// A protocol that holds frames back for flow control (sending only once
    /// the device has confirmed the last one) returns a cadence here, and
    /// the backend calls [`Protocol::pump_frame_into`] on it, so confirmation
    /// reads and released frames go out without waiting for the next frame.
    /// Pumped commands are frame traffic: the backend handles their write
    /// errors as it does a frame's, so a transient one does not end the
    /// session the way a failed keepalive does.
    fn frame_pump_interval(&self) -> Option<Duration> {
        None
    }

    /// The frame lane's due work: confirmation reads, a frame released by a
    /// confirmation, a resend. `commands` is rewritten from the start and
    /// is left empty when nothing is due.
    fn pump_frame_into(&self, commands: &mut Vec<ProtocolCommand>) {
        commands.clear();
    }

    /// Why the protocol wants its session ended and the device connected
    /// afresh, if it does.
    ///
    /// `None`, the default, means carry on. A protocol that decides the
    /// device needs its whole connect sequence again, on fresh transport
    /// handles, returns the reason; the backend checks after every pump
    /// and keepalive tick, writes nothing more, and ends the session as a
    /// disconnect, so the device lifecycle reconnects it.
    fn session_restart(&self) -> Option<String> {
        None
    }

    /// Report how the write of a frame went, for a [`FrameBatch::Write`] that
    /// asked with a token.
    ///
    /// A protocol that writes only what changed since the last frame the
    /// device accepted uses this to keep that baseline: success adopts the
    /// frame, failure forgets the baseline so the next frame is written in
    /// full. A protocol must not depend on a report arriving, and should
    /// treat a frame it never hears about as failed.
    fn frame_write_finished(&self, token: FrameToken, succeeded: bool) {
        let _ = (token, succeeded);
    }

    /// Parse a raw device response payload.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError`] when the response is malformed or invalid.
    fn parse_response(&self, data: &[u8]) -> Result<ProtocolResponse, ProtocolError>;

    /// Response timeout budget for commands that expect a reply.
    fn response_timeout(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Encode a display payload into a reusable command buffer.
    ///
    /// The one display seam. `commands` is rewritten from the start and
    /// holds exactly this frame's wire commands on success; on failure its
    /// contents are unspecified and the caller must not send them.
    ///
    /// # Errors
    ///
    /// Returns [`DisplayEncodeError::Unsupported`] when the protocol drives no
    /// display or none that takes `payload.format`, and the engine's own
    /// errors when the frame cannot be expressed on the wire.
    fn encode_display_payload_into(
        &self,
        payload: DisplayFramePayload<'_>,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<(), DisplayEncodeError> {
        let _ = commands;
        Err(DisplayEncodeError::Unsupported {
            format: payload.format,
        })
    }

    /// Zone descriptors for this device.
    fn zones(&self) -> Vec<SegmentInfo>;

    /// Aggregate capabilities for this device.
    fn capabilities(&self) -> DeviceCapabilities;

    /// Total number of addressable LEDs.
    fn total_leds(&self) -> u32;

    /// Minimum interval between frames.
    fn frame_interval(&self) -> Duration;
}

/// Transport path hint for a protocol command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransferType {
    /// Use the transport's default data path.
    #[default]
    Primary,

    /// Use a bulk endpoint path.
    Bulk,

    /// Use HID feature reports over control transfers.
    HidReport,

    /// Use the descriptor's companion device, on that device's default path.
    ///
    /// Only a transport built from two USB functions (see
    /// `transport::companion`) accepts this; every other transport refuses
    /// it as unsupported.
    Companion,
}

/// One transport-ready command produced by a protocol encoder.
#[derive(Debug, Clone)]
pub struct ProtocolCommand {
    /// Raw command bytes. A command that expects a response and carries no
    /// bytes only reads; see [`ProtocolCommand::listen`].
    pub data: Vec<u8>,

    /// Whether the caller should read a response after sending.
    pub expects_response: bool,

    /// Minimum delay between sending the command and reading the response.
    pub response_delay: Duration,

    /// Minimum delay after sending this command.
    pub post_delay: Duration,

    /// Transport path hint for this command.
    pub transfer_type: TransferType,

    /// How the reply is read when `expects_response` is true.
    pub response: ResponsePlan,
}

impl Default for ProtocolCommand {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            expects_response: false,
            response_delay: Duration::ZERO,
            post_delay: Duration::ZERO,
            transfer_type: TransferType::Primary,
            response: ResponsePlan::default(),
        }
    }
}

impl ProtocolCommand {
    /// A command that sends nothing: wait `settle`, then read one report for
    /// up to `timeout`. A device that stays quiet completes it.
    ///
    /// A report goes to [`Protocol::parse_response`]. The actor may retry
    /// `Busy` and `Timeout`, including errors with those statuses. Silence on
    /// a retry lets the next command run. Every other parse error ends the
    /// batch before any subsequent command is written.
    #[must_use]
    pub fn listen(settle: Duration, timeout: Duration) -> Self {
        Self {
            expects_response: true,
            response_delay: settle,
            response: ResponsePlan {
                timeout: Some(timeout),
                tolerance: ResponseTolerance::Optional,
                ..ResponsePlan::default()
            },
            ..Self::default()
        }
    }

    /// Whether this command reads without writing: it expects a response
    /// and has no bytes to send.
    #[must_use]
    pub fn is_listen(&self) -> bool {
        self.expects_response && self.data.is_empty()
    }

    /// Read `count` response reports instead of one.
    #[must_use]
    pub const fn with_response_count(mut self, count: u8) -> Self {
        self.response.count = count;
        self
    }

    /// Wait `timeout` for this command's response instead of the
    /// protocol-wide budget.
    #[must_use]
    pub const fn with_response_timeout(mut self, timeout: Duration) -> Self {
        self.response.timeout = Some(timeout);
        self
    }

    /// Accumulate up to `capacity` response bytes across transport packets.
    #[must_use]
    pub const fn with_response_capacity(mut self, capacity: usize) -> Self {
        self.response.capacity = Some(capacity);
        self
    }

    /// Treat a reply that never arrives as a normal outcome.
    #[must_use]
    pub const fn with_optional_response(mut self) -> Self {
        self.response.tolerance = ResponseTolerance::Optional;
        self
    }
}

/// How the backend reads the reply to a responding command.
///
/// Every field is a per-command override; the default plan reads one report
/// at the protocol-wide timeout and treats its absence as an error, which is
/// what every command did before plans existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResponsePlan {
    /// Reports to read for this command, each handed to `parse_response` in
    /// arrival order. Parsing is ordinal-sensitive: a parser that treats every
    /// report alike lets a later report overwrite state from an earlier one.
    pub count: u8,

    /// Timeout for each read, overriding [`Protocol::response_timeout`].
    /// Init reads and steady-state reads on one device routinely want
    /// different budgets.
    pub timeout: Option<Duration>,

    /// Receive capacity in bytes: an upper bound, not an expected length.
    /// `None` reads once at the transport default; set this when one logical
    /// reply spans more packets than a single transport read returns.
    pub capacity: Option<usize>,

    /// Whether a report that never arrives fails the command.
    pub tolerance: ResponseTolerance,
}

impl Default for ResponsePlan {
    fn default() -> Self {
        Self {
            count: 1,
            timeout: None,
            capacity: None,
            tolerance: ResponseTolerance::Required,
        }
    }
}

/// What a missing report means for the command that expected it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseTolerance {
    /// The reply is part of the contract; a timeout fails the command.
    #[default]
    Required,

    /// The device may or may not answer. A timeout completes the command with
    /// whatever reports arrived, logged at debug. This is the shape of a
    /// status packet a firmware sends most of the time, and of a trailing
    /// report some units skip.
    Optional,
}

/// Helper for filling reusable protocol command buffers in place.
pub struct CommandBuffer<'a> {
    commands: &'a mut Vec<ProtocolCommand>,
    used: usize,
}

impl<'a> CommandBuffer<'a> {
    #[must_use]
    pub fn new(commands: &'a mut Vec<ProtocolCommand>) -> Self {
        Self { commands, used: 0 }
    }

    /// Fill the next slot and hand it back, so a caller can adjust its
    /// response plan after the bytes are in place.
    pub fn push_fill<F>(
        &mut self,
        expects_response: bool,
        response_delay: Duration,
        post_delay: Duration,
        transfer_type: TransferType,
        fill: F,
    ) -> &mut ProtocolCommand
    where
        F: FnOnce(&mut Vec<u8>),
    {
        if self.used == self.commands.len() {
            self.commands.push(ProtocolCommand::default());
        }

        let command = &mut self.commands[self.used];
        self.used += 1;
        command.expects_response = expects_response;
        command.response_delay = response_delay;
        command.post_delay = post_delay;
        command.transfer_type = transfer_type;
        // Slots are reused across frames, so every field of a recycled
        // command must be rewritten or the previous frame's response plan
        // leaks into this one.
        command.response = ResponsePlan::default();
        command.data.clear();
        fill(&mut command.data);
        command
    }

    pub fn push_slice(
        &mut self,
        data: &[u8],
        expects_response: bool,
        response_delay: Duration,
        post_delay: Duration,
        transfer_type: TransferType,
    ) -> &mut ProtocolCommand {
        self.push_fill(
            expects_response,
            response_delay,
            post_delay,
            transfer_type,
            |buffer| buffer.extend_from_slice(data),
        )
    }

    /// Write a zerocopy-compatible struct directly into the reusable command
    /// buffer, avoiding intermediate allocations.
    pub fn push_struct<T: zerocopy::IntoBytes + zerocopy::Immutable>(
        &mut self,
        value: &T,
        expects_response: bool,
        response_delay: Duration,
        post_delay: Duration,
        transfer_type: TransferType,
    ) -> &mut ProtocolCommand {
        self.push_fill(
            expects_response,
            response_delay,
            post_delay,
            transfer_type,
            |buffer| buffer.extend_from_slice(value.as_bytes()),
        )
    }

    pub fn finish(self) {
        self.commands.truncate(self.used);
    }
}

/// A low-frequency protocol command sequence that should be run periodically
/// while a device remains connected.
#[derive(Debug, Clone)]
pub struct ProtocolKeepalive {
    /// Wire-level commands to execute for each keepalive tick.
    pub commands: Vec<ProtocolCommand>,

    /// Delay between keepalive ticks.
    pub interval: Duration,
}

/// Parsed response from a device.
#[derive(Debug, Clone)]
pub struct ProtocolResponse {
    /// Protocol-family-agnostic status.
    pub status: ResponseStatus,

    /// Parsed payload data.
    pub data: Vec<u8>,
}

/// Protocol-family-agnostic response status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseStatus {
    /// Command succeeded.
    Ok,

    /// Device is busy and caller should retry.
    Busy,

    /// Device rejected the command.
    Failed,

    /// Device timed out processing command.
    Timeout,

    /// Device does not support this command.
    Unsupported,

    /// The report is not a reply to the command in flight: an asynchronous
    /// status packet the device sends on its own schedule, say.
    ///
    /// The USB backend reads the next report in its place without resending
    /// the command and without counting it toward the command's
    /// [`ResponsePlan::count`]. A bounded number of unsolicited reports is
    /// tolerated per command; past that the command fails, so a reply that
    /// never arrives is an error rather than a silent success. Unlike
    /// [`Self::Busy`], nothing is resent, so the reply already queued behind
    /// the unsolicited reports is the one that gets read.
    Unsolicited,
}

/// Protocol-level parse/encode errors.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    /// CRC mismatch in a response packet.
    #[error("CRC mismatch: expected {expected:#04X}, got {actual:#04X}")]
    CrcMismatch {
        /// Computed checksum from packet content.
        expected: u8,
        /// Checksum byte from the response packet.
        actual: u8,
    },

    /// Response shape or length is invalid.
    #[error("malformed response: {detail}")]
    MalformedResponse {
        /// Human-readable detail.
        detail: String,
    },

    /// Device reported an error status code.
    #[error("device error: {status:?}")]
    DeviceError {
        /// Device status.
        status: ResponseStatus,
    },

    /// The device identified a model that can stop working on a second
    /// open. The USB backend must remember its fingerprint across scans.
    #[error("{model} cannot be safely reopened")]
    UnsafeToReopen {
        /// Model identified by the device's reply.
        model: &'static str,
    },

    /// Input frame cannot be encoded under protocol limits.
    #[error("encoding error: {detail}")]
    EncodingError {
        /// Human-readable detail.
        detail: String,
    },
}
