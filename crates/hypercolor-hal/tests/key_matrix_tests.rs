//! Which devices declare their LED matrix a keyboard's key grid, and whether
//! each declaration puts keys on the LEDs an independent keymap names.

use std::collections::BTreeSet;

use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_hal::protocol::Protocol;
use hypercolor_types::device::DeviceTopologyHint;
use hypercolor_types::key_layout::{KeyGrid, key_cell};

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
/// That project registers the keymap at 0x1BFD. 0x1BFF is absent from its
/// list, and names itself a K70 Core RGB in its USB product string. None
/// is checked on hardware.
const CORSAIR_KEYMAPS: &[HardwareKeymap] = &[HardwareKeymap {
    product_ids: &[0x1BFF, 0x1BFD],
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
}];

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

            for (key, led) in keymap.keys {
                let (_, cell) = key_cell(key).expect("key is in the layout table");
                let (x, y) = grid
                    .position(cell)
                    .unwrap_or_else(|| panic!("{product_id:#06x}: {key} has no position"));
                let frame = frame_lit_at(x, y, rows, columns);
                let lit: Vec<usize> = bragi_wire::lit_leds(&protocol.encode_frame(&frame))
                    .into_iter()
                    .map(|(lit, _)| lit)
                    .collect();
                assert_eq!(
                    lit,
                    [*led],
                    "{product_id:#06x}: {key} lands at ({x}, {y}), \
                     its keymap names LED {led}"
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
    assert_eq!(checked.len(), 27);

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
    // The other K70 Core RGB reports the same 6 by 21 matrix, but no keymap
    // names its PID, so it stays the LED count laid out in hardware order.
    let unmapped = protocol(CORSAIR, 0x2B0A);
    assert_eq!(matrix(unmapped.as_ref()), Some((6, 21)));
    assert_eq!(unmapped.capabilities().features.key_matrix, None);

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
