//! Ableton Push 2 MIDI + display protocol.

use hypercolor_types::device::SegmentInfo;

mod diagnostics;
mod display;
mod flow;
mod input;
mod led_palette;

pub use input::{Push2InputDecode, Push2InputDecoder};

use std::borrow::Cow;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use hypercolor_types::device::{
    DeviceCapabilities, DeviceColorFormat, DeviceFeatures, DeviceTopologyHint, DisplayFrameFormat,
    DisplayFramePayload,
};
use tracing::warn;

use crate::display::DisplayEncodeError;
use crate::protocol::{
    CommandBuffer, FrameBatch, Protocol, ProtocolCommand, ProtocolError, ProtocolKeepalive,
    ProtocolResponse, ResponseStatus, TransferType,
};

const PUSH2_RGB_LED_COUNT: usize = 92;
const PUSH2_WHITE_BUTTON_COUNT: usize = 37;
const PUSH2_MIDI_LED_COUNT: usize = PUSH2_RGB_LED_COUNT + PUSH2_WHITE_BUTTON_COUNT;
const PUSH2_TOTAL_LEDS: usize = PUSH2_MIDI_LED_COUNT + PUSH2_TOUCH_STRIP_LED_COUNT;
pub(super) const PUSH2_PAD_COUNT: usize = 64;
const PUSH2_TOUCH_STRIP_LED_COUNT: usize = 31;
const PUSH2_RGB_BUTTON_COUNT: usize = 28;
const PUSH2_PALETTE_SIZE: usize = 128;
// Bounds SET_PALETTE_ENTRY sysex per acknowledged batch; fast-churn effects
// approximate via nearest existing entries and converge over later batches.
const PUSH2_PALETTE_WRITES_PER_BATCH: usize = 16;
const PUSH2_RGB_SLOT_LIMIT: usize = 97;
const PUSH2_WHITE_SLOT_START: u8 = 97;
const PUSH2_WHITE_SLOT_COUNT: u8 = 31;
const PUSH2_DISPLAY_WIDTH: usize = 960;
const PUSH2_DISPLAY_HEIGHT: usize = 160;
const PUSH2_DISPLAY_PACKET_SIZE: usize = 512;
const PUSH2_DISPLAY_TRANSFER_CHUNK: usize = 16 * 1024;
const PUSH2_DISPLAY_LINE_PIXELS: usize = PUSH2_DISPLAY_WIDTH * 2;
const PUSH2_DISPLAY_LINE_PADDING: usize = 128;
const PUSH2_DISPLAY_LINE_SIZE: usize = PUSH2_DISPLAY_LINE_PIXELS + PUSH2_DISPLAY_LINE_PADDING;
const PUSH2_DEFAULT_FRAME_INTERVAL: Duration = Duration::from_millis(16);
const PUSH2_IDENTITY_REQUEST: [u8; 6] = [0xF0, 0x7E, 0x01, 0x06, 0x01, 0xF7];
const PUSH2_MANUFACTURER_PREFIX: [u8; 6] = [0xF0, 0x00, 0x21, 0x1D, 0x01, 0x01];
const PUSH2_DISPLAY_XOR_MASK: [u8; 4] = [0xE7, 0xF3, 0xE7, 0xFF];
const PUSH2_REAPPLY_PALETTE_MESSAGE: [u8; 8] = [
    0xF0,
    0x00,
    0x21,
    0x1D,
    0x01,
    0x01,
    PUSH2_CMD_REAPPLY_PALETTE,
    0xF7,
];
const PUSH2_CMD_SET_PALETTE_ENTRY: u8 = 0x03;
const PUSH2_SET_PALETTE_ENTRY_LEN: usize = 17;
const PUSH2_CMD_GET_PALETTE_ENTRY: u8 = 0x04;
const PUSH2_CMD_REAPPLY_PALETTE: u8 = 0x05;
const PUSH2_CMD_SET_LED_BRIGHTNESS: u8 = 0x06;
const PUSH2_CMD_SET_DISPLAY_BRIGHTNESS: u8 = 0x08;
const PUSH2_CMD_SET_MIDI_MODE: u8 = 0x0A;
const PUSH2_CMD_SET_TOUCH_STRIP_CONFIG: u8 = 0x17;
const PUSH2_CMD_SET_TOUCH_STRIP_LEDS: u8 = 0x19;
const PUSH2_CMD_REQUEST_STATS: u8 = 0x1A;
const PUSH2_MIDI_MODE_LIVE: u8 = 0x00;
const PUSH2_MIDI_MODE_USER: u8 = 0x01;
const PUSH2_TOUCH_STRIP_HOST_CONFIG: u8 = 0x6B;
const PUSH2_TOUCH_STRIP_DEFAULT_CONFIG: u8 = 0x68;

/// Segment name of the 8x8 pad matrix, as layouts bind it.
pub const PUSH2_PADS_SEGMENT: &str = "Pads";
/// Segment name of the touch strip, as layouts bind it.
pub const PUSH2_TOUCH_STRIP_SEGMENT: &str = "Touch Strip";

const PAD_NOTE_MAP: [u8; PUSH2_PAD_COUNT] = [
    36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59,
    60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83,
    84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99,
];

const RGB_BUTTON_CC_MAP: [u8; PUSH2_RGB_BUTTON_COUNT] = [
    102, 103, 104, 105, 106, 107, 108, 109, 20, 21, 22, 23, 24, 25, 26, 27, 43, 42, 41, 40, 39, 38,
    37, 36, 85, 86, 3, 9,
];

const WHITE_BUTTON_CC_MAP: [u8; PUSH2_WHITE_BUTTON_COUNT] = [
    28, 29, 30, 31, 35, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 59, 61, 62, 63, 87, 88, 89,
    90, 110, 111, 112, 113, 116, 117, 118, 119, 56, 57, 58, 60,
];

const _: () = assert!(
    PUSH2_DISPLAY_TRANSFER_CHUNK.is_multiple_of(PUSH2_DISPLAY_PACKET_SIZE),
    "Push2 display transfer chunk size must align to the USB packet size"
);

/// Time source for resync and stall scheduling.
pub type Push2Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Host-side mirror of the device, as it will stand once every message sent
/// so far has been processed.
#[derive(Debug)]
struct Push2State {
    palette: [[u8; 4]; PUSH2_PALETTE_SIZE],
    factory_palette: [[u8; 4]; PUSH2_PALETTE_SIZE],
    factory_palette_valid: [bool; PUSH2_PALETTE_SIZE],
    prev_led_indices: [u8; PUSH2_MIDI_LED_COUNT],
    prev_touch_strip: [u8; PUSH2_TOUCH_STRIP_LED_COUNT],
    /// LEDs to re-send even when their believed index already matches.
    force_leds: [bool; PUSH2_MIDI_LED_COUNT],
    force_touch_strip: bool,
    /// Palette slots whose device contents are not trusted until rewritten.
    force_palette: [bool; PUSH2_PALETTE_SIZE],
    /// Palette reads answer the init sequence's factory capture until the
    /// first frame; after that they are acknowledgement readbacks.
    capturing_factory: bool,
    link: flow::Push2Link,
}

impl Default for Push2State {
    fn default() -> Self {
        Self {
            palette: [[0; 4]; PUSH2_PALETTE_SIZE],
            factory_palette: [[0; 4]; PUSH2_PALETTE_SIZE],
            factory_palette_valid: [false; PUSH2_PALETTE_SIZE],
            prev_led_indices: [0; PUSH2_MIDI_LED_COUNT],
            prev_touch_strip: [0; PUSH2_TOUCH_STRIP_LED_COUNT],
            force_leds: [false; PUSH2_MIDI_LED_COUNT],
            force_touch_strip: false,
            force_palette: [false; PUSH2_PALETTE_SIZE],
            capturing_factory: true,
            link: flow::Push2Link::default(),
        }
    }
}

/// Palette-indexed Push 2 protocol implementation.
pub struct Push2Protocol {
    state: RwLock<Push2State>,
    display_encoder: Mutex<display::Push2DisplayEncoder>,
    clock: Push2Clock,
}

impl Push2Protocol {
    /// Create a new Push 2 protocol instance.
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Instant::now))
    }

    /// Create a Push 2 protocol instance that schedules resyncs and stall
    /// probes against `clock` instead of the system clock.
    #[must_use]
    pub fn with_clock(clock: Push2Clock) -> Self {
        Self {
            state: RwLock::new(Push2State::default()),
            display_encoder: Mutex::new(display::Push2DisplayEncoder::default()),
            clock,
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "method is called via self in Protocol trait impl"
    )]
    fn normalize_colors<'a>(&self, colors: &'a [[u8; 3]]) -> Cow<'a, [[u8; 3]]> {
        if colors.len() == PUSH2_TOTAL_LEDS {
            return Cow::Borrowed(colors);
        }

        let mut normalized = vec![[0_u8; 3]; PUSH2_TOTAL_LEDS];
        let copy_len = colors.len().min(PUSH2_TOTAL_LEDS);
        normalized[..copy_len].copy_from_slice(&colors[..copy_len]);

        warn!(
            expected = PUSH2_TOTAL_LEDS,
            actual = colors.len(),
            "push2 frame length mismatch; applying truncate/pad"
        );

        Cow::Owned(normalized)
    }
}

impl Default for Push2Protocol {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for Push2Protocol {
    fn name(&self) -> &'static str {
        "Ableton Push 2"
    }

    fn init_sequence(&self) -> Vec<ProtocolCommand> {
        let mut state = self
            .state
            .write()
            .expect("Push 2 state lock should not be poisoned");
        state.prev_led_indices = [0; PUSH2_MIDI_LED_COUNT];
        state.prev_touch_strip = [0; PUSH2_TOUCH_STRIP_LED_COUNT];
        state.force_leds = [false; PUSH2_MIDI_LED_COUNT];
        state.force_touch_strip = false;
        state.force_palette = [false; PUSH2_PALETTE_SIZE];
        state.capturing_factory = true;
        flow::reset(&mut state);
        drop(state);

        let mut commands = Vec::with_capacity(3 + PUSH2_PALETTE_SIZE + PUSH2_MIDI_LED_COUNT + 2);
        commands.push(ProtocolCommand {
            data: PUSH2_IDENTITY_REQUEST.to_vec(),
            expects_response: true,
            response_delay: Duration::ZERO,
            post_delay: Duration::ZERO,
            transfer_type: TransferType::Primary,
            ..Default::default()
        });
        commands.push(primary_command(
            push2_sysex(PUSH2_CMD_SET_MIDI_MODE, &[PUSH2_MIDI_MODE_USER]),
            true,
        ));
        commands.push(primary_command(
            push2_sysex(
                PUSH2_CMD_SET_TOUCH_STRIP_CONFIG,
                &[PUSH2_TOUCH_STRIP_HOST_CONFIG],
            ),
            false,
        ));
        for index in 0..PUSH2_PALETTE_SIZE {
            commands.push(primary_command(
                push2_sysex(
                    PUSH2_CMD_GET_PALETTE_ENTRY,
                    &[u8::try_from(index).unwrap_or(u8::MAX)],
                ),
                true,
            ));
        }
        // The clear goes out in acknowledged chunks, and the first frame
        // starts with nothing unconfirmed.
        commands.extend(flow::chunk_with_ack_reads(
            led_palette::all_leds_off_commands(),
            0,
        ));
        commands
    }

    fn shutdown_sequence(&self) -> Vec<ProtocolCommand> {
        let mut commands = led_palette::all_leds_off_commands();
        let mut state = self
            .state
            .write()
            .expect("Push 2 state lock should not be poisoned");
        let unconfirmed = flow::unconfirmed_wire_bytes(&state);
        commands.extend(led_palette::restore_factory_palette_commands(&mut state));
        state.prev_led_indices = [0; PUSH2_MIDI_LED_COUNT];
        state.prev_touch_strip = [0; PUSH2_TOUCH_STRIP_LED_COUNT];
        drop(state);

        // Live draws on this screen next, and it must be lit for that.
        let (lsb, msb) = encode_sysex_byte(u8::MAX);
        commands.push(primary_command(
            push2_sysex(PUSH2_CMD_SET_DISPLAY_BRIGHTNESS, &[lsb, msb]),
            false,
        ));
        commands.push(primary_command(
            push2_sysex(PUSH2_CMD_SET_MIDI_MODE, &[PUSH2_MIDI_MODE_LIVE]),
            true,
        ));
        commands.push(primary_command(
            push2_sysex(
                PUSH2_CMD_SET_TOUCH_STRIP_CONFIG,
                &[PUSH2_TOUCH_STRIP_DEFAULT_CONFIG],
            ),
            false,
        ));
        // Restoring a busy palette is up to 128 palette writes; unpaced by
        // replies, that is the same unconfirmed flood the LED lane avoids.
        // The first chunk waits out whatever the LED lane left unconfirmed.
        flow::chunk_with_ack_reads(commands, unconfirmed)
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
        let normalized = self.normalize_colors(colors);
        let normalized = normalized.as_ref();
        let now = (self.clock)();
        let mut state = self
            .state
            .write()
            .expect("Push 2 state lock should not be poisoned");
        state.capturing_factory = false;

        let mut buffer = CommandBuffer::new(commands);
        let held = match flow::begin_batch(&mut state, now, &mut buffer) {
            flow::BatchStart::Proceed(mut budget) => {
                let deferred =
                    led_palette::encode_led_batch(&mut state, normalized, &mut buffer, &mut budget);
                flow::finish_batch(&mut state, &budget, deferred, &mut buffer);
                false
            }
            // At most a probe for the acknowledgement went in; no LED did.
            flow::BatchStart::Hold => true,
        };
        buffer.finish();
        if held {
            FrameBatch::Held
        } else {
            FrameBatch::from_commands(commands)
        }
    }

    #[expect(clippy::similar_names, reason = "lsb/msb are standard acronyms")]
    fn encode_brightness(&self, brightness: u8) -> Option<Vec<ProtocolCommand>> {
        let led_brightness = brightness / 2;
        let (display_lsb, display_msb) = encode_sysex_byte(brightness);
        let commands = vec![
            primary_command(
                push2_sysex(PUSH2_CMD_SET_LED_BRIGHTNESS, &[led_brightness]),
                false,
            ),
            primary_command(
                push2_sysex(
                    PUSH2_CMD_SET_DISPLAY_BRIGHTNESS,
                    &[display_lsb, display_msb],
                ),
                false,
            ),
        ];
        let wire_bytes = commands
            .iter()
            .map(|command| flow::usb_midi_wire_bytes(command.data.len()))
            .sum();
        let mut state = self
            .state
            .write()
            .expect("Push 2 state lock should not be poisoned");
        flow::note_unbatched_traffic(&mut state, wire_bytes);
        Some(commands)
    }

    #[expect(clippy::similar_names, reason = "lsb/msb are standard acronyms")]
    fn encode_display_backlight(&self, percent: u8) -> Option<Vec<ProtocolCommand>> {
        let level = u16::from(percent.min(100)) * 255 / 100;
        let (lsb, msb) = encode_sysex_byte(u8::try_from(level).unwrap_or(u8::MAX));
        let command = primary_command(
            push2_sysex(PUSH2_CMD_SET_DISPLAY_BRIGHTNESS, &[lsb, msb]),
            false,
        );
        let mut state = self
            .state
            .write()
            .expect("Push 2 state lock should not be poisoned");
        flow::note_unbatched_traffic(&mut state, flow::usb_midi_wire_bytes(command.data.len()));
        Some(vec![command])
    }

    fn connection_diagnostics(&self) -> Vec<ProtocolCommand> {
        vec![primary_command(
            push2_sysex(PUSH2_CMD_REQUEST_STATS, &[]),
            true,
        )]
    }

    // User mode and touch-strip host control are re-asserted inside the
    // acknowledged LED stream (see `flow`), not on a separate keepalive
    // timer: a keepalive write that times out tears the device down, and it
    // would bypass the flow control the LED lane depends on.
    fn keepalive(&self) -> Option<ProtocolKeepalive> {
        None
    }

    fn parse_response(&self, data: &[u8]) -> Result<ProtocolResponse, ProtocolError> {
        if data.len() < 2 || data.first() != Some(&0xF0) || data.last() != Some(&0xF7) {
            return Err(ProtocolError::MalformedResponse {
                detail: "response must be framed as SysEx".to_owned(),
            });
        }

        if data.len() >= 5 && data[1..5] == [0x7E, 0x01, 0x06, 0x02] {
            diagnostics::log_identity(data);
            return Ok(ProtocolResponse {
                status: ResponseStatus::Ok,
                data: data[1..data.len() - 1].to_vec(),
            });
        }

        if data.len() < 8 || data[1..6] != [0x00, 0x21, 0x1D, 0x01, 0x01] {
            return Err(ProtocolError::MalformedResponse {
                detail: "response did not include the Push 2 manufacturer header".to_owned(),
            });
        }

        let command = data[6];
        let args = &data[7..data.len() - 1];
        if command == PUSH2_CMD_REQUEST_STATS {
            diagnostics::log_statistics(args);
        }
        if command == PUSH2_CMD_GET_PALETTE_ENTRY {
            let mut state = self
                .state
                .write()
                .expect("Push 2 state lock should not be poisoned");
            let (index, entry) = match led_palette::parse_palette_entry_response(args) {
                Ok(parsed) => parsed,
                Err(error) if state.capturing_factory => return Err(error),
                // A garbled acknowledgement reply acknowledges nothing: the
                // lane keeps holding and its next probe asks again. Failing
                // the parse would end the USB actor over one bad packet.
                Err(error) => {
                    warn!(%error, "ignoring malformed Push 2 palette reply");
                    return Ok(ProtocolResponse {
                        status: ResponseStatus::Failed,
                        data: data[6..data.len() - 1].to_vec(),
                    });
                }
            };
            if state.capturing_factory {
                let slot = usize::from(index);
                state.palette[slot] = entry;
                state.factory_palette[slot] = entry;
                state.factory_palette_valid[slot] = true;
            } else {
                // A reply for a request that already timed out is stale and
                // proves nothing about the current batch, so only the reply
                // to the outstanding request is taken.
                let now = (self.clock)();
                flow::acknowledge(&mut state, index, entry, now);
            }
        }

        Ok(ProtocolResponse {
            status: ResponseStatus::Ok,
            data: data[6..data.len() - 1].to_vec(),
        })
    }

    fn encode_display_payload_into(
        &self,
        payload: DisplayFramePayload<'_>,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<(), DisplayEncodeError> {
        let mut encoder = self
            .display_encoder
            .lock()
            .expect("Push 2 display encoder lock should not be poisoned");
        match payload.format {
            DisplayFrameFormat::Jpeg => {
                encoder.encode_display_frame_from_jpeg(payload.data, commands)
            }
            DisplayFrameFormat::Rgb => encoder.encode_display_frame_from_rgb(
                payload.width,
                payload.height,
                payload.data,
                commands,
            ),
        }
    }

    fn zones(&self) -> Vec<SegmentInfo> {
        vec![
            SegmentInfo {
                name: PUSH2_PADS_SEGMENT.to_owned(),
                led_count: 64,
                topology: DeviceTopologyHint::Matrix { rows: 8, cols: 8 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Buttons Above".to_owned(),
                led_count: 8,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Buttons Below".to_owned(),
                led_count: 8,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Scene Launch".to_owned(),
                led_count: 8,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Transport".to_owned(),
                led_count: 4,
                topology: DeviceTopologyHint::Custom,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "White Buttons".to_owned(),
                led_count: u32::try_from(PUSH2_WHITE_BUTTON_COUNT).unwrap_or(u32::MAX),
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: PUSH2_TOUCH_STRIP_SEGMENT.to_owned(),
                led_count: 31,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Display".to_owned(),
                led_count: 0,
                topology: DeviceTopologyHint::Display {
                    width: 960,
                    height: 160,
                    circular: false,
                    format: DisplayFrameFormat::Rgb,
                },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
        ]
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            led_count: 160,
            supports_direct: true,
            supports_brightness: true,
            has_display: true,
            display_resolution: Some((960, 160)),
            max_fps: 60,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures {
                display_backlight: true,
                ..DeviceFeatures::default()
            },
        }
    }

    fn total_leds(&self) -> u32 {
        160
    }

    fn frame_interval(&self) -> Duration {
        PUSH2_DEFAULT_FRAME_INTERVAL
    }
}

fn primary_command(data: Vec<u8>, expects_response: bool) -> ProtocolCommand {
    ProtocolCommand {
        data,
        expects_response,
        response_delay: Duration::ZERO,
        post_delay: Duration::ZERO,
        transfer_type: TransferType::Primary,
        ..Default::default()
    }
}

fn primary_command_slice(data: &[u8], expects_response: bool) -> ProtocolCommand {
    ProtocolCommand {
        data: data.to_vec(),
        expects_response,
        response_delay: Duration::ZERO,
        post_delay: Duration::ZERO,
        transfer_type: TransferType::Primary,
        ..Default::default()
    }
}

fn push2_sysex(command: u8, args: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(PUSH2_MANUFACTURER_PREFIX.len() + args.len() + 2);
    message.extend_from_slice(&PUSH2_MANUFACTURER_PREFIX);
    message.push(command);
    message.extend_from_slice(args);
    message.push(0xF7);
    message
}

fn encode_sysex_byte(value: u8) -> (u8, u8) {
    (value & 0x7F, (value >> 7) & 0x01)
}

fn decode_sysex_byte(lsb: u8, msb: u8) -> Result<u8, ProtocolError> {
    if lsb > 0x7F || msb > 0x01 {
        return Err(ProtocolError::MalformedResponse {
            detail: format!("invalid 7-bit encoded byte: lsb={lsb:#04X} msb={msb:#04X}"),
        });
    }

    Ok((msb << 7) | lsb)
}

fn set_palette_entry_message(index: u8, entry: [u8; 4]) -> [u8; PUSH2_SET_PALETTE_ENTRY_LEN] {
    let mut message = [0_u8; PUSH2_SET_PALETTE_ENTRY_LEN];
    message[..7].copy_from_slice(&[
        0xF0,
        0x00,
        0x21,
        0x1D,
        0x01,
        0x01,
        PUSH2_CMD_SET_PALETTE_ENTRY,
    ]);
    message[7] = index;
    for (channel_index, value) in entry.iter().copied().enumerate() {
        let (lsb, msb) = encode_sysex_byte(value);
        let arg_offset = 8 + channel_index * 2;
        message[arg_offset] = lsb;
        message[arg_offset + 1] = msb;
    }
    message[16] = 0xF7;
    message
}

/// Decode a Device Inquiry reply as `(major, minor, build, serial, board)`.
#[doc(hidden)]
#[must_use]
pub fn push2_identity_for_testing(message: &[u8]) -> Option<(u8, u8, u16, u32, u8)> {
    diagnostics::decode_identity(message).map(|identity| {
        (
            identity.firmware_major,
            identity.firmware_minor,
            identity.build,
            identity.serial,
            identity.board_revision,
        )
    })
}

/// Decode Request Statistics reply arguments as `(external power, run ID,
/// uptime seconds)`.
#[doc(hidden)]
#[must_use]
pub fn push2_statistics_for_testing(args: &[u8]) -> Option<(bool, u8, u32)> {
    diagnostics::decode_statistics(args).map(|statistics| {
        (
            statistics.external_power,
            statistics.run_id,
            statistics.uptime_s,
        )
    })
}
