//! Shared Corsair peripheral descriptor types.

use std::time::Duration;

use hypercolor_types::device::DeviceTopologyHint;

pub const BRAGI_MAGIC: u8 = 0x08;
pub const BRAGI_PACKET_SIZE: usize = 64;
pub const BRAGI_LARGE_PACKET_SIZE: usize = 128;
pub const BRAGI_JUMBO_PACKET_SIZE: usize = 1_024;
pub const BRAGI_RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
pub const BRAGI_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(50);
pub const BRAGI_KEYBOARD_FRAME_INTERVAL: Duration = Duration::from_millis(33);
pub const BRAGI_POINTER_FRAME_INTERVAL: Duration = Duration::from_millis(22);
pub const NXP_PACKET_SIZE: usize = 64;
/// Payload bytes after the four-byte NXP command header.
pub const NXP_PAYLOAD_LEN: usize = NXP_PACKET_SIZE - 4;
/// Hardware LED index space shared by NXP per-key keyboards.
///
/// The packed 512-color frame carries 216 bytes (three planes of 72 bytes,
/// two LEDs per byte), so every NXP keyboard addresses 144 LED slots.
pub const NXP_KEYBOARD_LED_SLOTS: usize = 144;
/// Bytes in one full-range color plane: the declared bulk chunk lengths
/// (60 + 60 + 48). Slots past [`NXP_KEYBOARD_LED_SLOTS`] carry extras such
/// as the K95 Platinum light bar.
pub const NXP_FULL_RANGE_PLANE_LEN: usize = 168;
/// Software zone IDs the NXP mouse color packet can address (one-based).
pub const NXP_MOUSE_ZONE_SLOTS: usize = 6;
/// RGB slots in the NXP mousepad and headset-stand color packet.
pub const NXP_MOUSEPAD_ZONE_SLOTS: usize = 15;
pub const NXP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
pub const NXP_KEYBOARD_FRAME_INTERVAL: Duration = Duration::from_millis(33);
pub const NXP_POINTER_FRAME_INTERVAL: Duration = Duration::from_millis(22);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorsairPeripheralClass {
    Keyboard,
    Mouse,
    Mousepad,
    HeadsetStand,
    Dongle,
}

impl CorsairPeripheralClass {
    #[must_use]
    pub const fn zone_name(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Mousepad => "Mousepad",
            Self::HeadsetStand => "Headset Stand",
            Self::Dongle => "Receiver",
        }
    }

    #[must_use]
    pub const fn default_max_fps(self) -> u32 {
        match self {
            Self::Mouse | Self::Mousepad => 45,
            _ => 30,
        }
    }

    #[must_use]
    pub const fn default_frame_interval(self) -> Duration {
        match self {
            Self::Mouse | Self::Mousepad => BRAGI_POINTER_FRAME_INTERVAL,
            _ => BRAGI_KEYBOARD_FRAME_INTERVAL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiLightingFormat {
    RgbPlanar,
    Monochrome,
    AlternateRgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiCommand {
    Set = 0x01,
    Get = 0x02,
    CloseHandle = 0x05,
    WriteData = 0x06,
    ContinueWrite = 0x07,
    ReadData = 0x08,
    ProbeHandle = 0x09,
    OpenHandle = 0x0D,
    Poll = 0x12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiProperty {
    Brightness = 0x02,
    Mode = 0x03,
    /// Vendor ID of the device a request is routed to (receiver children).
    VendorId = 0x11,
    /// Product ID of the device a request is routed to (receiver children).
    ProductId = 0x12,
    AppVersion = 0x13,
    BootloaderVersion = 0x14,
    /// Receiver bitmap of paired child slots that are present.
    SubdeviceBitfield = 0x36,
    BrightnessCoarse = 0x44,
}

/// One paired-device slot behind a Bragi wireless receiver.
///
/// Slots are numbered 1 through 7. A request reaches the child in a slot
/// when the slot number is ORed into the Bragi magic byte, so slot 1 is
/// addressed with `0x09` and slot 7 with `0x0F`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BragiChildSlot(u8);

impl BragiChildSlot {
    /// Highest slot a receiver bitmap can report.
    pub const MAX: u8 = 7;

    /// Wrap a slot number, refusing 0 (the receiver itself) and anything
    /// above [`Self::MAX`].
    #[must_use]
    pub const fn new(slot: u8) -> Option<Self> {
        if slot >= 1 && slot <= Self::MAX {
            Some(Self(slot))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Magic byte that routes a request through the receiver to this slot.
    #[must_use]
    pub const fn magic(self) -> u8 {
        BRAGI_MAGIC | self.0
    }

    /// Slots a receiver reports present in its `SubdeviceBitfield` value.
    ///
    /// Only bits 1 through 7 name slots; bit 0 and every higher bit are
    /// ignored.
    pub fn present_in(bitfield: u32) -> impl Iterator<Item = Self> {
        (1..=Self::MAX)
            .filter(move |slot| bitfield & (1_u32 << slot) != 0)
            .map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiLightingMode {
    Hardware = 0x01,
    Software = 0x02,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiResource {
    Lighting = 0x0001,
    LightingMonochrome = 0x0010,
    AlternateLighting = 0x0022,
    LightingExtra = 0x002E,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BragiHandle {
    Lighting = 0x00,
    Generic = 0x01,
    SecondLighting = 0x02,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorsairPeripheralTopology {
    None,
    KeyboardMatrix {
        rows: u32,
        cols: u32,
    },
    Strip,
    Point,
    /// LEDs in hardware index order with no rectangular geometry; the
    /// spatial layout places them.
    Custom,
}

impl CorsairPeripheralTopology {
    #[must_use]
    pub const fn hint(self) -> DeviceTopologyHint {
        match self {
            Self::None | Self::Strip => DeviceTopologyHint::Strip,
            Self::KeyboardMatrix { rows, cols } => DeviceTopologyHint::Matrix { rows, cols },
            Self::Point => DeviceTopologyHint::Point,
            Self::Custom => DeviceTopologyHint::Custom,
        }
    }
}

/// Marks a key-grid cell with no LED under it.
pub const BRAGI_NO_LED: u8 = u8::MAX;

/// Marks a hardware LED that sits under no key-grid cell.
const NO_CELL: u8 = u8::MAX;

/// Hardware LED indices a key grid can name: every byte but
/// [`BRAGI_NO_LED`].
const KEY_GRID_LED_SLOTS: usize = BRAGI_NO_LED as usize;

/// Where a per-key Bragi keyboard's LEDs sit on its key grid.
///
/// A Bragi keyboard numbers its LEDs in its own hardware order, and a
/// matrix filled in that order puts each LED far from its key. A key grid
/// names the hardware LED under each cell of the board's key matrix, row by
/// row, in the columns and rows of
/// [`key_layout`](hypercolor_types::key_layout). A config that carries one
/// shows the engine that matrix in place of the hardware order: a frame
/// holds one color per cell, a cell with no LED drops its color, and an LED
/// under no cell stays dark.
#[derive(PartialEq, Eq)]
pub struct BragiKeyGrid {
    rows: u32,
    cols: u32,
    /// One past the highest hardware LED index the grid names.
    led_span: usize,
    /// The row-major cell over each hardware LED, or [`NO_CELL`].
    led_cells: [u8; KEY_GRID_LED_SLOTS],
}

impl BragiKeyGrid {
    /// A key grid from the hardware LED under each cell, or
    /// [`BRAGI_NO_LED`] where a cell has none.
    ///
    /// # Panics
    ///
    /// Panics (at compile time for a `static` grid) when the grid holds 255
    /// cells or more, or names one LED under two cells.
    #[must_use]
    pub const fn new<const ROWS: usize, const COLS: usize>(cells: &[[u8; COLS]; ROWS]) -> Self {
        assert!(
            ROWS * COLS < NO_CELL as usize,
            "key grid cells must be numbered in a byte"
        );
        let mut led_cells = [NO_CELL; KEY_GRID_LED_SLOTS];
        let mut led_span = 0;
        let mut row = 0;
        while row < ROWS {
            let mut col = 0;
            while col < COLS {
                let led = cells[row][col];
                if led != BRAGI_NO_LED {
                    let led = led as usize;
                    assert!(
                        led_cells[led] == NO_CELL,
                        "a key grid names each LED under one cell"
                    );
                    led_cells[led] = (row * COLS + col) as u8;
                    if led >= led_span {
                        led_span = led + 1;
                    }
                }
                col += 1;
            }
            row += 1;
        }
        Self {
            rows: ROWS as u32,
            cols: COLS as u32,
            led_span,
            led_cells,
        }
    }

    #[must_use]
    pub const fn rows(&self) -> u32 {
        self.rows
    }

    #[must_use]
    pub const fn cols(&self) -> u32 {
        self.cols
    }

    /// Colors in one frame: one per cell.
    #[must_use]
    pub const fn cell_count(&self) -> usize {
        self.rows as usize * self.cols as usize
    }

    /// The row-major cell over hardware LED `led`, or `None` when the LED
    /// sits under no cell.
    #[must_use]
    pub fn cell_of(&self, led: usize) -> Option<usize> {
        self.led_cells
            .get(led)
            .filter(|cell| **cell != NO_CELL)
            .map(|cell| usize::from(*cell))
    }
}

impl std::fmt::Debug for BragiKeyGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BragiKeyGrid")
            .field("rows", &self.rows)
            .field("cols", &self.cols)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BragiDeviceConfig {
    pub name: &'static str,
    pub class: CorsairPeripheralClass,
    pub packet_size: usize,
    /// Hardware LED slots the lighting resource takes in one write.
    pub led_count: usize,
    pub topology: CorsairPeripheralTopology,
    pub lighting_format: BragiLightingFormat,
    pub max_fps: u32,
    /// Receiver slot every request is routed to, or `None` for a device
    /// addressed directly.
    pub child_slot: Option<BragiChildSlot>,
    /// Where the keyboard's LEDs sit on its key grid, when that is known.
    pub key_grid: Option<&'static BragiKeyGrid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxpCommand {
    Set = 0x07,
    Get = 0x0E,
    WriteBulk = 0x7F,
    ReadBulk = 0xFF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxpField {
    Ident = 0x01,
    Reset = 0x02,
    Special = 0x04,
    Lighting = 0x05,
    PollRate = 0x0A,
    FirmwareStart = 0x0C,
    FirmwareData = 0x0D,
    Mouse = 0x13,
    KeyboardHardwareColor = 0x14,
    MouseProfileId = 0x15,
    MouseProfileName = 0x16,
    KeyboardHardwareAnimation = 0x17,
    MouseColor = 0x22,
    KeyboardZoneColor = 0x25,
    KeyboardPackedColor = 0x27,
    KeyboardColor = 0x28,
    KeyInput = 0x40,
    Battery = 0x50,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxpLightingMode {
    Hardware = 0x01,
    Software = 0x02,
    Sidelight = 0x08,
    WinLock = 0x09,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxpColorSelector {
    Red = 0x01,
    Green = 0x02,
    Blue = 0x03,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NxpLightingKind {
    FullRangeKeyboard,
    Packed512Keyboard,
    ZonedKeyboard,
    MonochromeKeyboard,
    Mouse,
    Mousepad,
    NoLights,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NxpDeviceConfig {
    pub name: &'static str,
    pub class: CorsairPeripheralClass,
    pub lighting_kind: NxpLightingKind,
    pub led_count: usize,
    pub topology: CorsairPeripheralTopology,
    pub max_fps: u32,
    pub requires_unclean_exit: bool,
    /// Hardware slots of a light bar, in left-to-right order. Bar LEDs follow
    /// the key slots in frame order and get their own zone.
    pub light_bar: &'static [u8],
}

impl NxpDeviceConfig {
    #[must_use]
    pub const fn new(
        name: &'static str,
        class: CorsairPeripheralClass,
        lighting_kind: NxpLightingKind,
        led_count: usize,
        topology: CorsairPeripheralTopology,
    ) -> Self {
        Self {
            name,
            class,
            lighting_kind,
            led_count,
            topology,
            max_fps: class.default_max_fps(),
            requires_unclean_exit: false,
            light_bar: &[],
        }
    }

    #[must_use]
    pub const fn with_max_fps(mut self, max_fps: u32) -> Self {
        self.max_fps = max_fps;
        self
    }

    /// Add a light bar addressed through the full-range plane slots past the
    /// key slots. `hardware_slots` lists each bar LED's plane slot from left
    /// to right.
    ///
    /// # Panics
    ///
    /// Panics (at compile time for a `const` config) unless the config is a
    /// full-range or monochrome keyboard, every slot lies past the key slots
    /// and inside the full-range plane, and no slot repeats.
    #[must_use]
    pub const fn with_light_bar(mut self, hardware_slots: &'static [u8]) -> Self {
        assert!(
            matches!(
                self.lighting_kind,
                NxpLightingKind::FullRangeKeyboard | NxpLightingKind::MonochromeKeyboard
            ),
            "only full-range planes have room for a light bar"
        );
        let mut index = 0;
        while index < hardware_slots.len() {
            let slot = hardware_slots[index] as usize;
            assert!(
                slot >= self.led_count && slot < NXP_FULL_RANGE_PLANE_LEN,
                "light bar slots must follow the key slots inside the plane"
            );
            let mut other = index + 1;
            while other < hardware_slots.len() {
                assert!(
                    hardware_slots[other] != hardware_slots[index],
                    "light bar slots must be distinct"
                );
                other += 1;
            }
            index += 1;
        }
        self.led_count += hardware_slots.len();
        self.light_bar = hardware_slots;
        self
    }

    /// Frame positions before the light bar: the key slots, in hardware
    /// order.
    #[must_use]
    pub const fn key_slots(self) -> usize {
        self.led_count - self.light_bar.len()
    }

    #[must_use]
    pub const fn with_unclean_exit(mut self) -> Self {
        self.requires_unclean_exit = true;
        self
    }

    #[must_use]
    pub const fn supports_direct(self) -> bool {
        !matches!(self.lighting_kind, NxpLightingKind::NoLights) && self.led_count > 0
    }

    #[must_use]
    pub const fn frame_interval(self) -> Duration {
        match self.class {
            CorsairPeripheralClass::Mouse => NXP_POINTER_FRAME_INTERVAL,
            _ => NXP_KEYBOARD_FRAME_INTERVAL,
        }
    }
}

impl BragiDeviceConfig {
    #[must_use]
    pub const fn new(
        name: &'static str,
        class: CorsairPeripheralClass,
        packet_size: usize,
        led_count: usize,
        topology: CorsairPeripheralTopology,
    ) -> Self {
        Self {
            name,
            class,
            packet_size,
            led_count,
            topology,
            lighting_format: BragiLightingFormat::RgbPlanar,
            max_fps: class.default_max_fps(),
            child_slot: None,
            key_grid: None,
        }
    }

    /// Show the engine the keyboard's key grid in place of its hardware LED
    /// order. The topology becomes the grid's matrix, and a frame holds one
    /// color per cell.
    ///
    /// # Panics
    ///
    /// Panics (at compile time for a `const` config) when the grid names an
    /// LED past the config's hardware LED slots.
    #[must_use]
    pub const fn with_key_grid(mut self, grid: &'static BragiKeyGrid) -> Self {
        assert!(
            grid.led_span <= self.led_count,
            "a key grid names only LEDs the lighting resource holds"
        );
        self.topology = CorsairPeripheralTopology::KeyboardMatrix {
            rows: grid.rows,
            cols: grid.cols,
        };
        self.key_grid = Some(grid);
        self
    }

    /// Colors in one frame: one per key-grid cell, or one per hardware LED
    /// for a config without a key grid.
    #[must_use]
    pub const fn frame_len(self) -> usize {
        match self.key_grid {
            Some(grid) => grid.cell_count(),
            None => self.led_count,
        }
    }

    /// Route every request through a wireless receiver to one child slot.
    #[must_use]
    pub const fn routed_to(mut self, slot: BragiChildSlot) -> Self {
        self.child_slot = Some(slot);
        self
    }

    /// Magic byte that opens every request this config emits.
    #[must_use]
    pub const fn magic(self) -> u8 {
        match self.child_slot {
            Some(slot) => slot.magic(),
            None => BRAGI_MAGIC,
        }
    }

    #[must_use]
    pub const fn monochrome(mut self) -> Self {
        self.lighting_format = BragiLightingFormat::Monochrome;
        self
    }

    #[must_use]
    pub const fn alternate_rgb(mut self) -> Self {
        self.lighting_format = BragiLightingFormat::AlternateRgb;
        self
    }

    #[must_use]
    pub const fn with_max_fps(mut self, max_fps: u32) -> Self {
        self.max_fps = max_fps;
        self
    }

    #[must_use]
    pub const fn resource(self) -> BragiResource {
        match self.lighting_format {
            BragiLightingFormat::RgbPlanar => BragiResource::Lighting,
            BragiLightingFormat::Monochrome => BragiResource::LightingMonochrome,
            BragiLightingFormat::AlternateRgb => BragiResource::AlternateLighting,
        }
    }
}
