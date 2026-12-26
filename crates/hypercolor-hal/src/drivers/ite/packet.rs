//! RGB Fusion 2 feature reports (Spec 97 §3).
//!
//! Byte 0 of every struct is the report ID, which the transport passes
//! through as it stands.

use hypercolor_types::device::DeviceColorFormat;
use zerocopy::{FromZeros, Immutable, IntoBytes, KnownLayout};

/// Report ID of every lighting report.
pub const REPORT_ID: u8 = 0xCC;

/// Length of every report, the report ID included.
pub const REPORT_LEN: usize = 64;

/// LEDs one pixel report carries.
pub const LEDS_PER_REPORT: usize = 19;

/// Show the effect reports staged for the zones in the mask.
pub const COMMAND_APPLY: u8 = 0x28;
/// Turn the sound-reactive mode on or off.
pub const COMMAND_BEAT: u8 = 0x31;
/// Hand headers to the host: a set bit stops that header's built-in effect.
pub const COMMAND_HOST_HEADERS: u8 = 0x32;
/// Set how many LEDs each header clocks out.
pub const COMMAND_HEADER_LENGTHS: u8 = 0x34;
/// Turn the HID `LampArray` interface on or off.
pub const COMMAND_LAMP_ARRAY: u8 = 0x48;
/// Prepare the controller's description of itself for the next read.
pub const COMMAND_IDENTIFY: u8 = 0x60;

/// First of the eight onboard zone registers.
pub const ZONE_REGISTER_BASE: u8 = 0x20;
/// Onboard zone registers, two of which belong to the addressable headers.
pub const ZONE_REGISTER_COUNT: u8 = 8;

/// Effect type that holds one color.
pub const EFFECT_STATIC: u8 = 1;

/// Product byte of an RGB Fusion 2 identity reply.
const IDENTITY_PRODUCT: u8 = 0x01;
/// `support` bit of firmware that also speaks HID `LampArray`.
const SUPPORT_LAMP_ARRAY: u8 = 0x02;

const _: () = assert!(size_of::<CommandReport>() == REPORT_LEN);
const _: () = assert!(size_of::<EffectReport>() == REPORT_LEN);
const _: () = assert!(size_of::<PixelReport>() == REPORT_LEN);
const _: () = assert!(std::mem::offset_of!(EffectReport, effect) == 11);
const _: () = assert!(std::mem::offset_of!(PixelReport, colors) == 5);

/// A command with up to two argument bytes.
#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
pub struct CommandReport {
    report_id: u8,
    command: u8,
    arguments: [u8; 2],
    padding: [u8; 60],
}

impl CommandReport {
    /// Build a zero-padded command.
    #[must_use]
    pub fn new(command: u8, arguments: [u8; 2]) -> Self {
        Self {
            report_id: REPORT_ID,
            command,
            arguments,
            ..Self::new_zeroed()
        }
    }
}

/// The effect one onboard zone plays, staged until [`COMMAND_APPLY`].
#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
pub struct EffectReport {
    report_id: u8,
    register: u8,
    zone_mask_le: [u8; 4],
    reserved: [u8; 5],
    effect: u8,
    max_brightness: u8,
    min_brightness: u8,
    color_bgr: [u8; 3],
    padding: [u8; 47],
}

impl EffectReport {
    /// Hold `zone` at one color, with no fade.
    #[must_use]
    pub fn hold(zone: u8, [red, green, blue]: [u8; 3]) -> Self {
        Self {
            report_id: REPORT_ID,
            register: ZONE_REGISTER_BASE + zone,
            zone_mask_le: (1_u32 << zone).to_le_bytes(),
            effect: EFFECT_STATIC,
            max_brightness: u8::MAX,
            color_bgr: [blue, green, red],
            ..Self::new_zeroed()
        }
    }
}

/// Up to [`LEDS_PER_REPORT`] pixels of one addressable header.
#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
pub struct PixelReport {
    report_id: u8,
    register: u8,
    byte_offset_le: [u8; 2],
    byte_count: u8,
    colors: [u8; LEDS_PER_REPORT * 3],
    padding: [u8; 2],
}

impl PixelReport {
    /// Write `colors` from LED `first_led` on. Colors past
    /// [`LEDS_PER_REPORT`] are left out.
    #[must_use]
    pub fn new(register: u8, first_led: usize, colors: &[[u8; 3]], order: ChannelOrder) -> Self {
        let mut report = Self::new_zeroed();
        report.report_id = REPORT_ID;
        report.register = register;
        report.byte_offset_le = u16::try_from(first_led * 3)
            .expect("a header holds far fewer than 21845 LEDs")
            .to_le_bytes();
        report.byte_count = u8::try_from(colors.len().min(LEDS_PER_REPORT) * 3)
            .expect("one report holds 57 color bytes");
        let (slots, _) = report.colors.as_chunks_mut::<3>();
        for (slot, color) in slots.iter_mut().zip(colors) {
            *slot = order.permute(*color);
        }
        report
    }
}

/// Where red, green and blue go in the three bytes of a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelOrder {
    red: u8,
    green: u8,
    blue: u8,
}

impl ChannelOrder {
    /// Green first, the order of WS2812 LEDs.
    pub const GRB: Self = Self {
        red: 1,
        green: 0,
        blue: 2,
    };

    /// Read an order as the controller stores it: the byte positions of blue,
    /// green and red, then a zero. `None` when they are not three different
    /// positions, which is what a header without a setting reports.
    #[must_use]
    pub fn from_calibration([blue, green, red, reserved]: [u8; 4]) -> Option<Self> {
        let distinct = red != green && green != blue && red != blue;
        let in_range = red < 3 && green < 3 && blue < 3;
        (reserved == 0 && distinct && in_range).then_some(Self { red, green, blue })
    }

    /// Put a color in wire order.
    #[must_use]
    pub fn permute(self, [red, green, blue]: [u8; 3]) -> [u8; 3] {
        let mut wire = [0; 3];
        wire[usize::from(self.red)] = red;
        wire[usize::from(self.green)] = green;
        wire[usize::from(self.blue)] = blue;
        wire
    }

    /// Closest segment color-format label. The protocol performs the
    /// permutation itself; orders the label vocabulary cannot name report RGB.
    #[must_use]
    pub const fn segment_format(self) -> DeviceColorFormat {
        match (self.red, self.green, self.blue) {
            (1, 0, 2) => DeviceColorFormat::Grb,
            (0, 2, 1) => DeviceColorFormat::Rbg,
            _ => DeviceColorFormat::Rgb,
        }
    }
}

/// What the controller says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// Position of this controller on a board that has two.
    pub device_number: u8,
    /// Firmware version, one part per byte in reply order.
    pub firmware: [u8; 4],
    /// Firmware product string.
    pub product: String,
    /// Whether Windows can drive the controller as a HID `LampArray`.
    pub lamp_array: bool,
    /// Channel order of each addressable header, where one is stored.
    pub header_orders: [Option<ChannelOrder>; 2],
}

impl Identity {
    /// Parse the reply to [`COMMAND_IDENTIFY`], or `None` when it is not one.
    ///
    /// Byte 0 is the report ID, which IT8297 firmware leaves at zero.
    #[must_use]
    pub fn parse(reply: &[u8]) -> Option<Self> {
        let reply: &[u8; REPORT_LEN] = reply.first_chunk()?;
        if !matches!(reply[0], REPORT_ID | 0) || reply[1] != IDENTITY_PRODUCT {
            return None;
        }
        let word = |at: usize| [reply[at], reply[at + 1], reply[at + 2], reply[at + 3]];
        let product = &reply[12..40];
        let product = product.split(|byte| *byte == 0).next().unwrap_or(product);
        Some(Self {
            device_number: reply[2],
            firmware: word(4),
            product: String::from_utf8_lossy(product).trim().to_owned(),
            lamp_array: reply[11] & SUPPORT_LAMP_ARRAY != 0,
            header_orders: [44, 48].map(|at| ChannelOrder::from_calibration(word(at))),
        })
    }
}
