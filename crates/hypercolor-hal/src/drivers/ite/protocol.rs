//! RGB Fusion 2 session and frame encoding (Spec 97 §4 to §6).

use std::borrow::Cow;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hypercolor_types::device::{
    DeviceCapabilities, DeviceColorFormat, DeviceColorSpace, DeviceFeatures, DeviceTopologyHint,
    SegmentInfo,
};
use tracing::{debug, warn};

use crate::protocol::{
    CommandBuffer, FrameBatch, FrameToken, Protocol, ProtocolCommand, ProtocolError,
    ProtocolResponse, ResponseStatus, TransferType,
};

use super::packet::{
    COMMAND_APPLY, COMMAND_BEAT, COMMAND_HEADER_LENGTHS, COMMAND_HOST_HEADERS, COMMAND_IDENTIFY,
    COMMAND_LAMP_ARRAY, ChannelOrder, CommandReport, EffectReport, Identity, LEDS_PER_REPORT,
    PixelReport, REPORT_LEN, ZONE_REGISTER_BASE, ZONE_REGISTER_COUNT,
};

/// LEDs exposed per addressable header, the same default the ASUS driver
/// uses. The controller cannot report how many are plugged in.
pub const HEADER_LEDS: usize = 120;

/// Pixel registers of the two addressable headers.
const HEADER_REGISTERS: [u8; 2] = [0x58, 0x59];
/// Bits of [`COMMAND_HOST_HEADERS`] for the two headers.
const HEADER_MASK: u8 = 0b11;
/// Length code for 65 to 256 LEDs, one nibble per header. The code below it
/// stops at 64, short of [`HEADER_LEDS`].
const HEADER_LENGTH_CODES: u8 = 0x22;

/// Onboard zones on the board's first controller. Registers 5 and 6 are the
/// addressable headers' built-in effects, so no zone is offered for them.
const MAIN_ZONES: &[u8] = &[0, 1, 2, 3, 4, 7];
/// Onboard zones on a second controller, which has no headers.
const SECOND_ZONES: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7];

/// Settle after a header changes hands.
const HEADER_SETTLE: Duration = Duration::from_millis(50);
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

/// Frames between full writes, about two seconds of a moving picture. The
/// host sends no frame that repeats the last one. A controller that lost its
/// state without failing a write gets it back then.
const FULL_WRITE_INTERVAL: u32 = 60;

#[derive(Debug, Default)]
struct Session {
    identity: Option<Identity>,
    /// Colors the controller last accepted, `None` when unknown.
    shown: Option<Vec<[u8; 3]>>,
    /// The frame most recently encoded, until its write is reported.
    staged: Option<(FrameToken, Vec<[u8; 3]>)>,
    frames_encoded: u64,
    frames_since_full_write: u32,
}

impl Session {
    fn has_headers(&self) -> bool {
        self.identity
            .as_ref()
            .is_none_or(|identity| identity.device_number == 0)
    }

    fn zones(&self) -> &'static [u8] {
        if self.has_headers() {
            MAIN_ZONES
        } else {
            SECOND_ZONES
        }
    }

    fn header_leds(&self) -> usize {
        if self.has_headers() {
            HEADER_REGISTERS.len() * HEADER_LEDS
        } else {
            0
        }
    }

    /// The stored channel order of a header, or GRB where none is.
    fn header_order(&self, header: usize) -> ChannelOrder {
        self.identity
            .as_ref()
            .and_then(|identity| identity.header_orders[header])
            .unwrap_or(ChannelOrder::GRB)
    }

    fn led_count(&self) -> usize {
        self.header_leds() + self.zones().len()
    }

    /// Start a frame. One staged earlier that nobody reported on may have
    /// arrived in part, so what the controller shows becomes unknown.
    fn begin_frame(&mut self) {
        self.frames_since_full_write += 1;
        if self.staged.take().is_some() || self.frames_since_full_write >= FULL_WRITE_INTERVAL {
            self.shown = None;
        }
        if self.shown.is_none() {
            self.frames_since_full_write = 0;
        }
    }

    fn stage(&mut self, colors: &[[u8; 3]]) -> FrameToken {
        self.frames_encoded = self.frames_encoded.wrapping_add(1);
        let token = FrameToken::new(self.frames_encoded);
        self.staged = Some((token, colors.to_vec()));
        token
    }

    /// Whether LEDs `first..first + colors.len()` have to be written.
    fn differs(&self, first: usize, colors: &[[u8; 3]]) -> bool {
        self.shown
            .as_ref()
            .and_then(|shown| shown.get(first..first + colors.len()))
            != Some(colors)
    }
}

/// Encoder for the IT8297 and IT5702 lighting controllers.
#[derive(Debug, Default)]
pub struct RgbFusion2Protocol {
    session: Mutex<Session>,
}

impl RgbFusion2Protocol {
    /// Create a protocol for a controller that has not identified itself yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What the controller said about itself, once it has.
    #[must_use]
    pub fn identity(&self) -> Option<Identity> {
        self.session().identity.clone()
    }

    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn push_command(
    buffer: &mut CommandBuffer<'_>,
    command: u8,
    arguments: [u8; 2],
    post_delay: Duration,
) {
    buffer.push_struct(
        &CommandReport::new(command, arguments),
        false,
        Duration::ZERO,
        post_delay,
        TransferType::Primary,
    );
}

fn normalize(colors: &[[u8; 3]], expected: usize) -> Cow<'_, [[u8; 3]]> {
    if colors.len() == expected {
        return Cow::Borrowed(colors);
    }
    warn!(
        actual = colors.len(),
        expected, "RGB Fusion 2 frame length mismatch"
    );
    let mut normalized = colors.to_vec();
    normalized.resize(expected, [0; 3]);
    Cow::Owned(normalized)
}

impl Protocol for RgbFusion2Protocol {
    fn name(&self) -> &'static str {
        "Gigabyte RGB Fusion 2"
    }

    fn init_sequence(&self) -> Vec<ProtocolCommand> {
        *self.session() = Session::default();

        let mut commands = Vec::new();
        let mut buffer = CommandBuffer::new(&mut commands);
        // Nothing else goes out until the reply proves what this is.
        buffer.push_struct(
            &CommandReport::new(COMMAND_IDENTIFY, [0; 2]),
            true,
            Duration::ZERO,
            Duration::ZERO,
            TransferType::Primary,
        );
        for zone in 0..ZONE_REGISTER_COUNT {
            push_command(
                &mut buffer,
                ZONE_REGISTER_BASE + zone,
                [0; 2],
                Duration::ZERO,
            );
        }
        push_command(&mut buffer, COMMAND_APPLY, [0xFF, 0], Duration::ZERO);
        push_command(&mut buffer, COMMAND_BEAT, [0; 2], Duration::ZERO);
        push_command(
            &mut buffer,
            COMMAND_HEADER_LENGTHS,
            [HEADER_LENGTH_CODES, 0],
            Duration::ZERO,
        );
        push_command(
            &mut buffer,
            COMMAND_HOST_HEADERS,
            [HEADER_MASK, 0],
            HEADER_SETTLE,
        );
        buffer.finish();
        commands
    }

    fn shutdown_sequence(&self) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        let session = self.session();
        // A controller that never identified itself was never taken over.
        if session.identity.is_none() || !session.has_headers() {
            return commands;
        }
        let mut buffer = CommandBuffer::new(&mut commands);
        push_command(&mut buffer, COMMAND_HOST_HEADERS, [0; 2], Duration::ZERO);
        buffer.finish();
        commands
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
        let mut session = self.session();
        session.begin_frame();
        let colors = normalize(colors, session.led_count());
        let (header_colors, zone_colors) = colors.split_at(session.header_leds());
        let mut buffer = CommandBuffer::new(commands);
        let mut written_leds = 0;

        if session.shown.is_none() {
            let identity = session.identity.as_ref();
            if identity.is_some_and(|identity| identity.lamp_array) {
                push_command(&mut buffer, COMMAND_LAMP_ARRAY, [0; 2], Duration::ZERO);
            }
            if session.has_headers() {
                push_command(
                    &mut buffer,
                    COMMAND_HOST_HEADERS,
                    [HEADER_MASK, 0],
                    Duration::ZERO,
                );
            }
        }

        for (header, leds) in header_colors.chunks(HEADER_LEDS).enumerate() {
            let order = session.header_order(header);
            for (report, run) in leds.chunks(LEDS_PER_REPORT).enumerate() {
                let first_led = report * LEDS_PER_REPORT;
                if !session.differs(header * HEADER_LEDS + first_led, run) {
                    continue;
                }
                buffer.push_struct(
                    &PixelReport::new(HEADER_REGISTERS[header], first_led, run, order),
                    false,
                    Duration::ZERO,
                    Duration::ZERO,
                    TransferType::Primary,
                );
                written_leds += run.len();
            }
        }

        let mut staged_zones = 0;
        for (index, (zone, color)) in session.zones().iter().zip(zone_colors).enumerate() {
            if !session.differs(header_colors.len() + index, &[*color]) {
                continue;
            }
            buffer.push_struct(
                &EffectReport::hold(*zone, *color),
                false,
                Duration::ZERO,
                Duration::ZERO,
                TransferType::Primary,
            );
            staged_zones |= 1 << zone;
            written_leds += 1;
        }
        if staged_zones != 0 {
            push_command(
                &mut buffer,
                COMMAND_APPLY,
                [staged_zones, 0],
                Duration::ZERO,
            );
        }
        buffer.finish();

        if written_leds == 0 {
            return FrameBatch::Unchanged;
        }
        FrameBatch::Write {
            pixel_bytes: Some(written_leds * 3),
            completion: Some(session.stage(&colors)),
        }
    }

    fn frame_write_finished(&self, token: FrameToken, succeeded: bool) {
        let mut session = self.session();
        // A report for an older frame finds a newer one staged and says
        // nothing about it.
        if let Some((_, colors)) = session.staged.take_if(|(staged, _)| *staged == token) {
            session.shown = succeeded.then_some(colors);
        }
    }

    fn parse_response(&self, data: &[u8]) -> Result<ProtocolResponse, ProtocolError> {
        if data.len() < REPORT_LEN {
            return Err(ProtocolError::MalformedResponse {
                detail: format!(
                    "RGB Fusion 2 identity is {} bytes, not {REPORT_LEN}",
                    data.len()
                ),
            });
        }
        let Some(identity) = Identity::parse(data) else {
            return Err(ProtocolError::DeviceError {
                status: ResponseStatus::Unsupported,
            });
        };
        debug!(?identity, "RGB Fusion 2 controller identified");
        self.session().identity = Some(identity);
        Ok(ProtocolResponse {
            status: ResponseStatus::Ok,
            data: data.to_vec(),
        })
    }

    fn zones(&self) -> Vec<SegmentInfo> {
        let session = self.session();
        let header_count = session.header_leds() / HEADER_LEDS;
        let headers = (0..header_count).map(|header| SegmentInfo {
            name: format!("D_LED{}", header + 1),
            led_count: u32::try_from(HEADER_LEDS).unwrap_or(u32::MAX),
            topology: DeviceTopologyHint::Strip,
            color_format: session.header_order(header).segment_format(),
            layout_hint: None,
        });
        let onboard = session.zones().iter().map(|zone| SegmentInfo {
            name: format!("LED {}", zone + 1),
            led_count: 1,
            topology: DeviceTopologyHint::Point,
            // Blue, green, red on the wire, which has no label of its own.
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        });
        headers.chain(onboard).collect()
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            led_count: self.total_leds(),
            supports_direct: true,
            supports_brightness: false,
            has_display: false,
            display_resolution: None,
            max_fps: 30,
            color_space: DeviceColorSpace::Rgb,
            features: DeviceFeatures::default(),
        }
    }

    fn total_leds(&self) -> u32 {
        u32::try_from(self.session().led_count()).unwrap_or(u32::MAX)
    }

    fn frame_interval(&self) -> Duration {
        FRAME_INTERVAL
    }
}
