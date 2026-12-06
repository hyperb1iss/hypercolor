//! Which devices declare their LED matrix a keyboard's key grid, and whether
//! each declaration puts keys on the LEDs an independent keymap names.

use std::collections::BTreeSet;

use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_hal::protocol::Protocol;
use hypercolor_types::device::DeviceTopologyHint;
use hypercolor_types::key_layout::{KEY_CELLS, KeyCell, KeyGrid, key_cell};

#[path = "support/bragi_wire.rs"]
mod bragi_wire;

const RAZER: u16 = 0x1532;
const CORSAIR: u16 = 0x1B1C;

/// A key and the matrix column and row of its LED.
type KeyLed = (&'static str, u32, u32);

/// One keymap, and the keyboards `OpenRGB` gives it to.
struct Keymap {
    product_ids: &'static [u16],
    keys: [KeyLed; 4],
}

/// Where `OpenRGB`'s Razer keymaps (`RazerDevices.cpp`) put four keys of
/// each keyboard: the first key, one from the middle of the main block, the
/// last key of that block's home row, and the last key of the board.
///
/// These are that project's reading of each board, not ours, and none is
/// checked on hardware. A declaration that starts the keys in the wrong
/// column, or a key grid that puts a key in the wrong cell, disagrees with
/// at least one of them.
const RAZER_KEYMAPS: &[Keymap] = &[
    // Full size, column 0 dark: BlackWidow Chroma, Chroma V2, X Chroma,
    // Cynosa Chroma, Ornata Chroma, Huntsman, Huntsman Elite, Huntsman V2
    // Analog.
    Keymap {
        product_ids: &[
            0x0203, 0x0221, 0x0216, 0x022A, 0x021E, 0x0227, 0x0226, 0x0266,
        ],
        keys: [
            ("Escape", 1, 0),
            ("a", 2, 3),
            ("Enter", 14, 3),
            ("NumpadEnter", 21, 4),
        ],
    },
    // Tenkeyless, column 0 dark: BlackWidow Chroma Tournament Edition, X
    // Chroma Tournament Edition, V3 TKL, Huntsman Tournament Edition,
    // Huntsman V3 Pro TKL.
    Keymap {
        product_ids: &[0x0209, 0x021A, 0x0A24, 0x0243, 0x02A7],
        keys: [
            ("Escape", 1, 0),
            ("a", 2, 3),
            ("Enter", 14, 3),
            ("ArrowRight", 17, 5),
        ],
    },
    // Full size from column 0: BlackWidow V3 Pro wired and wireless,
    // DeathStalker V2 Pro wired and wireless, Huntsman V2.
    Keymap {
        product_ids: &[0x025A, 0x025C, 0x0292, 0x0290, 0x026C],
        keys: [
            ("Escape", 0, 0),
            ("a", 1, 3),
            ("Enter", 13, 3),
            ("NumpadEnter", 20, 4),
        ],
    },
    // Tenkeyless from column 0: DeathStalker V2 Pro TKL wired and
    // wireless, Huntsman V2 TKL.
    Keymap {
        product_ids: &[0x0298, 0x0296, 0x026B],
        keys: [
            ("Escape", 0, 0),
            ("a", 1, 3),
            ("Enter", 13, 3),
            ("ArrowRight", 16, 5),
        ],
    },
    // A dark column, then a macro column: BlackWidow V4 and V4 Pro.
    Keymap {
        product_ids: &[0x0287, 0x028D],
        keys: [
            ("Escape", 2, 0),
            ("a", 3, 3),
            ("Enter", 15, 3),
            ("NumpadEnter", 22, 4),
        ],
    },
    // Five rows, column 0 dark, Escape on the number row: Huntsman Mini
    // and Mini Analog.
    Keymap {
        product_ids: &[0x0257, 0x0282],
        keys: [
            ("Escape", 1, 0),
            ("a", 2, 2),
            ("Enter", 14, 2),
            ("ControlRight", 14, 4),
        ],
    },
];

/// One Corsair Bragi keymap, and the keyboards it is given to.
struct HardwareKeymap {
    product_ids: &'static [u16],
    /// A key and the hardware LED index under it.
    keys: &'static [(&'static str, usize)],
}

/// Where `OpenRGB`'s K70 Core RGB keymap (`corsair_k70_layout` in
/// `CorsairPeripheralV2Devices.cpp`) puts keys from every block of the
/// board. Its values are hardware LED indices, not matrix cells, so a key
/// is held to the LED that a frame lit at the key's cell reaches on the
/// wire.
///
/// That project registers the keymap at 0x1BFD only. ckb-next
/// (`IS_K70CORERGB` in its daemon's `usb.h`) gives one keymap to 0x2B0A,
/// 0x1BFF, and 0x1BFD, and 0x1BFF names itself a K70 Core RGB in its USB
/// product string. None is checked on hardware.
const K70_CORE_RGB: HardwareKeymap = HardwareKeymap {
    product_ids: &[0x2B0A, 0x1BFF, 0x1BFD],
    keys: &[
        ("Escape", 41),
        ("F5", 62),
        ("ScrollLock", 71),
        ("`", 53),
        ("Insert", 73),
        ("PageDown", 78),
        ("a", 4),
        ("Enter", 40),
        ("ArrowUp", 82),
        ("Space", 44),
        ("ControlRight", 109),
        ("NumLock", 83),
        ("Numpad5", 93),
        ("NumpadEnter", 88),
        ("Numpad0", 98),
    ],
};

const CORSAIR_KEYMAPS: &[HardwareKeymap] = &[K70_CORE_RGB];

/// Each key's usage on the USB HID Keyboard/Keypad page (0x07).
const HID_USAGES: &[(&str, usize)] = &[
    // Function row.
    ("Escape", 0x29),
    ("F1", 0x3A),
    ("F2", 0x3B),
    ("F3", 0x3C),
    ("F4", 0x3D),
    ("F5", 0x3E),
    ("F6", 0x3F),
    ("F7", 0x40),
    ("F8", 0x41),
    ("F9", 0x42),
    ("F10", 0x43),
    ("F11", 0x44),
    ("F12", 0x45),
    ("PrintScreen", 0x46),
    ("ScrollLock", 0x47),
    // Number row.
    ("`", 0x35),
    ("1", 0x1E),
    ("2", 0x1F),
    ("3", 0x20),
    ("4", 0x21),
    ("5", 0x22),
    ("6", 0x23),
    ("7", 0x24),
    ("8", 0x25),
    ("9", 0x26),
    ("0", 0x27),
    ("-", 0x2D),
    ("=", 0x2E),
    ("Backspace", 0x2A),
    ("Insert", 0x49),
    ("Home", 0x4A),
    ("PageUp", 0x4B),
    ("NumLock", 0x53),
    ("NumpadDivide", 0x54),
    ("NumpadMultiply", 0x55),
    ("NumpadSubtract", 0x56),
    // Tab row.
    ("Tab", 0x2B),
    ("q", 0x14),
    ("w", 0x1A),
    ("e", 0x08),
    ("r", 0x15),
    ("t", 0x17),
    ("y", 0x1C),
    ("u", 0x18),
    ("i", 0x0C),
    ("o", 0x12),
    ("p", 0x13),
    ("[", 0x2F),
    ("]", 0x30),
    ("\\", 0x31),
    ("Delete", 0x4C),
    ("End", 0x4D),
    ("PageDown", 0x4E),
    ("Numpad7", 0x5F),
    ("Numpad8", 0x60),
    ("Numpad9", 0x61),
    ("NumpadAdd", 0x57),
    // Caps Lock row.
    ("CapsLock", 0x39),
    ("a", 0x04),
    ("s", 0x16),
    ("d", 0x07),
    ("f", 0x09),
    ("g", 0x0A),
    ("h", 0x0B),
    ("j", 0x0D),
    ("k", 0x0E),
    ("l", 0x0F),
    (";", 0x33),
    ("'", 0x34),
    ("Enter", 0x28),
    ("Numpad4", 0x5C),
    ("Numpad5", 0x5D),
    ("Numpad6", 0x5E),
    // Shift row.
    ("ShiftLeft", 0xE1),
    ("z", 0x1D),
    ("x", 0x1B),
    ("c", 0x06),
    ("v", 0x19),
    ("b", 0x05),
    ("n", 0x11),
    ("m", 0x10),
    (",", 0x36),
    (".", 0x37),
    ("/", 0x38),
    ("ShiftRight", 0xE5),
    ("ArrowUp", 0x52),
    ("Numpad1", 0x59),
    ("Numpad2", 0x5A),
    ("Numpad3", 0x5B),
    ("NumpadEnter", 0x58),
    // Bottom row.
    ("ControlLeft", 0xE0),
    ("MetaLeft", 0xE3),
    ("AltLeft", 0xE2),
    ("Space", 0x2C),
    ("AltRight", 0xE6),
    ("MetaRight", 0xE7),
    ("ContextMenu", 0x65),
    ("ControlRight", 0xE4),
    ("ArrowLeft", 0x50),
    ("ArrowDown", 0x51),
    ("ArrowRight", 0x4F),
    ("Numpad0", 0x62),
    ("NumpadDecimal", 0x63),
];

/// The K70 Core RGB keys whose LED is not their HID usage. Every other
/// key's LED index is its usage.
///
/// The modifiers' usages, 0xE0 to 0xE6, sit past the board's 123 LEDs, so
/// they take LEDs 105 to 111 in usage order, as ckb-next's Bragi keymap
/// also has them. The board has Fn where a full-size board has the right
/// Windows key, so that key's cell lights Fn's LED, 122.
const K70_CORE_RGB_NON_USAGE_LEDS: &[(&str, usize)] = &[
    ("ControlLeft", 105),
    ("ShiftLeft", 106),
    ("AltLeft", 107),
    ("MetaLeft", 108),
    ("ControlRight", 109),
    ("ShiftRight", 110),
    ("AltRight", 111),
    ("MetaRight", 122),
];

fn hid_usage(key: &str) -> usize {
    HID_USAGES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, usage)| *usage)
        .unwrap_or_else(|| panic!("{key} has no HID usage in HID_USAGES"))
}

/// Every keyboard with a keymap, beside the keys of that keymap.
fn razer_keymap_rows() -> impl Iterator<Item = (u16, &'static [KeyLed; 4])> {
    RAZER_KEYMAPS.iter().flat_map(|keymap| {
        keymap
            .product_ids
            .iter()
            .map(move |product_id| (*product_id, &keymap.keys))
    })
}

fn protocol(vendor_id: u16, product_id: u16) -> Box<dyn Protocol> {
    let descriptor =
        ProtocolDatabase::lookup(vendor_id, product_id).expect("device is in the database");
    (descriptor.protocol.build)()
}

/// Rows and columns of a protocol's first matrix segment.
fn matrix(protocol: &dyn Protocol) -> Option<(u32, u32)> {
    protocol
        .zones()
        .iter()
        .find_map(|segment| match segment.topology {
            DeviceTopologyHint::Matrix { rows, cols } => Some((rows, cols)),
            _ => None,
        })
}

/// A frame of a `rows` by `columns` matrix lit only at the cell nearest
/// `(x, y)`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "LED matrix dimensions are far below f32's exact integer range"
)]
fn frame_lit_at(x: f32, y: f32, rows: u32, columns: u32) -> Vec<[u8; 3]> {
    let column = (x * (columns - 1) as f32).round() as usize;
    let row = (y * (rows - 1) as f32).round() as usize;
    let columns = columns as usize;
    let mut frame = vec![[0; 3]; rows as usize * columns];
    frame[row * columns + column] = [255; 3];
    frame
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "LED matrix dimensions are far below f32's exact integer range"
)]
fn led_position(column: u32, row: u32, columns: u32, rows: u32) -> (f32, f32) {
    (
        column as f32 / (columns - 1) as f32,
        row as f32 / (rows - 1) as f32,
    )
}

/// A Corsair keyboard with a key grid, fitted to its matrix.
struct CorsairKeyboard {
    product_id: u16,
    protocol: Box<dyn Protocol>,
    grid: KeyGrid,
    rows: u32,
    columns: u32,
}

impl CorsairKeyboard {
    fn new(product_id: u16) -> Self {
        let protocol = protocol(CORSAIR, product_id);
        let key_matrix = protocol
            .capabilities()
            .features
            .key_matrix
            .unwrap_or_else(|| panic!("{product_id:#06x} declares no key matrix"));
        let (rows, columns) = matrix(protocol.as_ref())
            .unwrap_or_else(|| panic!("{product_id:#06x} has no matrix segment"));
        let grid = KeyGrid::for_matrix(key_matrix, rows, columns)
            .unwrap_or_else(|| panic!("{product_id:#06x}: the key grid does not fit"));
        Self {
            product_id,
            protocol,
            grid,
            rows,
            columns,
        }
    }

    /// The hardware LEDs a frame lit at `cell`'s position reaches on the
    /// wire.
    fn leds_lit_by(&self, cell: &KeyCell) -> Vec<usize> {
        let (x, y) = self
            .grid
            .position(cell)
            .unwrap_or_else(|| panic!("{:#06x}: {} has no position", self.product_id, cell.name));
        let frame = frame_lit_at(x, y, self.rows, self.columns);
        bragi_wire::lit_leds(&self.protocol.encode_frame(&frame))
            .into_iter()
            .map(|(led, _)| led)
            .collect()
    }
}

#[test]
fn declared_razer_keyboards_put_keys_on_the_leds_their_keymaps_name() {
    for (product_id, keys) in razer_keymap_rows() {
        let protocol = protocol(RAZER, product_id);
        let key_matrix = protocol
            .capabilities()
            .features
            .key_matrix
            .unwrap_or_else(|| panic!("{product_id:#06x} declares no key matrix"));
        let (rows, columns) = matrix(protocol.as_ref())
            .unwrap_or_else(|| panic!("{product_id:#06x} has no matrix segment"));
        let grid = KeyGrid::for_matrix(key_matrix, rows, columns)
            .unwrap_or_else(|| panic!("{product_id:#06x}: the key grid does not fit"));

        for (key, column, row) in keys {
            let (_, cell) = key_cell(key).expect("key is in the layout table");
            let (x, y) = grid
                .position(cell)
                .unwrap_or_else(|| panic!("{product_id:#06x}: {key} has no position"));
            let (led_x, led_y) = led_position(*column, *row, columns, rows);
            assert!(
                (x - led_x).abs() < 1e-6 && (y - led_y).abs() < 1e-6,
                "{product_id:#06x}: {key} lands at ({x}, {y}), \
                 its LED is at column {column}, row {row}: ({led_x}, {led_y})"
            );
        }
    }
}

#[test]
fn declared_corsair_keyboards_put_keys_on_the_leds_their_keymaps_name() {
    for keymap in CORSAIR_KEYMAPS {
        for &product_id in keymap.product_ids {
            let keyboard = CorsairKeyboard::new(product_id);
            for (key, led) in keymap.keys {
                let (_, cell) = key_cell(key).expect("key is in the layout table");
                assert_eq!(
                    keyboard.leds_lit_by(cell),
                    [*led],
                    "{product_id:#06x}: {key}, its keymap names LED {led}"
                );
            }
        }
    }
}

#[test]
fn only_keyboards_with_a_keymap_to_check_against_declare_a_key_matrix() {
    let declared: BTreeSet<(u16, u16)> = ProtocolDatabase::all()
        .iter()
        .filter(|descriptor| {
            (descriptor.protocol.build)()
                .capabilities()
                .features
                .key_matrix
                .is_some()
        })
        .map(|descriptor| (descriptor.vendor_id, descriptor.product_id))
        .collect();
    let checked: BTreeSet<(u16, u16)> = razer_keymap_rows()
        .map(|(product_id, _)| (RAZER, product_id))
        .chain(
            CORSAIR_KEYMAPS
                .iter()
                .flat_map(|keymap| keymap.product_ids)
                .map(|product_id| (CORSAIR, *product_id)),
        )
        .collect();
    assert_eq!(checked.len(), 28);

    assert_eq!(
        declared, checked,
        "every declared key matrix needs keymap rows in RAZER_KEYMAPS or \
         CORSAIR_KEYMAPS, and every keyboard with rows there must declare one"
    );
}

#[test]
fn razer_keyboards_whose_keymap_does_not_fit_the_key_grid_declare_none() {
    // BlackWidow Chroma Overwatch (no keymap to check), BlackWidow V3,
    // Huntsman V3 Pro, DeathStalker V2, BlackWidow V3 Mini wired and
    // wireless, BlackWidow V4 Pro 75% wired and wireless, and the zoned
    // DeathStalker Chroma.
    for product_id in [
        0x0211, 0x024E, 0x02A6, 0x0295, 0x0258, 0x0271, 0x02B3, 0x02B4, 0x0204,
    ] {
        assert_eq!(
            protocol(RAZER, product_id)
                .capabilities()
                .features
                .key_matrix,
            None,
            "{product_id:#06x}"
        );
    }
}

#[test]
fn corsair_bragi_keyboards_without_a_key_grid_declare_no_key_matrix() {
    let mapped: BTreeSet<u16> = CORSAIR_KEYMAPS
        .iter()
        .flat_map(|keymap| keymap.product_ids)
        .copied()
        .collect();
    for descriptor in ProtocolDatabase::by_vendor(CORSAIR) {
        if mapped.contains(&descriptor.product_id) {
            continue;
        }
        assert_eq!(
            (descriptor.protocol.build)()
                .capabilities()
                .features
                .key_matrix,
            None,
            "{}",
            descriptor.name
        );
    }
}

/// Every key of the table on its LED: its HID usage, or its entry in
/// `K70_CORE_RGB_NON_USAGE_LEDS`. Two keys whose LEDs trade places in the
/// board's key grid fail here even when the sampled keymap skips both.
#[test]
fn every_k70_core_rgb_key_lands_on_its_own_led() {
    for &product_id in K70_CORE_RGB.product_ids {
        let keyboard = CorsairKeyboard::new(product_id);
        for key in KEY_CELLS {
            let led = K70_CORE_RGB_NON_USAGE_LEDS
                .iter()
                .find(|(name, _)| *name == key.name)
                .map_or_else(|| hid_usage(key.name), |(_, led)| *led);
            assert_eq!(
                keyboard.leds_lit_by(key),
                [led],
                "{product_id:#06x}: {} should light LED {led}",
                key.name
            );
        }
    }
}
