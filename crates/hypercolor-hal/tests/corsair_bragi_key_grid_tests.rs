//! Corsair Bragi keyboards that present their key grid: a frame in cell
//! order lands on the hardware LEDs the grid names.

use std::collections::BTreeSet;

use hypercolor_hal::ProtocolDatabase;
use hypercolor_hal::drivers::corsair::CORSAIR_VID;
use hypercolor_hal::drivers::corsair::peripheral::bragi::CorsairBragiProtocol;
use hypercolor_hal::drivers::corsair::peripheral::devices::{
    PID_K70_CORE_RGB, PID_K70_CORE_RGB_TKL, PID_K70_CORE_RGB_VARIANT_2, PID_K70_CORE_RGB_VARIANT_3,
};
use hypercolor_hal::drivers::corsair::peripheral::types::{
    BRAGI_NO_LED, BRAGI_PACKET_SIZE, BragiDeviceConfig, BragiKeyGrid, CorsairPeripheralClass,
    CorsairPeripheralTopology,
};
use hypercolor_hal::protocol::Protocol;
use hypercolor_types::device::{DeviceTopologyHint, KeyMatrix};

#[path = "support/bragi_wire.rs"]
mod bragi_wire;

use bragi_wire::{lit_leds, written_payload};

const K70_CORE_ROWS: usize = 6;
const K70_CORE_COLUMNS: usize = 21;
const K70_CORE_HARDWARE_LEDS: usize = 123;

/// LED 0 sits under the bottom-left cell, LED 1 under the bottom-right, LED
/// 2 under the top-left, and the top-right cell has none. LED 3 of a
/// four-LED resource sits under no cell.
static TWO_BY_TWO: BragiKeyGrid = BragiKeyGrid::new(&[[2, BRAGI_NO_LED], [0, 1]]);

fn two_by_two(config: fn(BragiDeviceConfig) -> BragiDeviceConfig) -> CorsairBragiProtocol {
    CorsairBragiProtocol::new(config(
        BragiDeviceConfig::new(
            "Test Bragi",
            CorsairPeripheralClass::Keyboard,
            BRAGI_PACKET_SIZE,
            4,
            CorsairPeripheralTopology::Strip,
        )
        .with_key_grid(&TWO_BY_TWO),
    ))
}

fn database_protocol(product_id: u16) -> Box<dyn Protocol> {
    let descriptor =
        ProtocolDatabase::lookup(CORSAIR_VID, product_id).expect("device is in the database");
    (descriptor.protocol.build)()
}

/// A K70 Core frame with `color` at each `(column, row)` cell.
fn k70_core_frame(cells: &[(usize, usize)], color: [u8; 3]) -> Vec<[u8; 3]> {
    let mut frame = vec![[0; 3]; K70_CORE_ROWS * K70_CORE_COLUMNS];
    for (column, row) in cells {
        frame[row * K70_CORE_COLUMNS + column] = color;
    }
    frame
}

#[test]
fn a_key_grid_frame_is_written_in_hardware_order_in_every_format() {
    let colors = [[1_u8, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12]];

    let planar = two_by_two(|config| config);
    assert_eq!(planar.total_leds(), 4);
    assert_eq!(
        written_payload(&planar.encode_frame(&colors)),
        [7, 10, 1, 0, 8, 11, 2, 0, 9, 12, 3, 0]
    );

    let monochrome = two_by_two(BragiDeviceConfig::monochrome);
    assert_eq!(
        written_payload(&monochrome.encode_frame(&colors)),
        [9, 12, 3, 0]
    );

    let alternate = two_by_two(BragiDeviceConfig::alternate_rgb);
    assert_eq!(
        written_payload(&alternate.encode_frame(&colors)),
        [0x12, 0x00, 7, 8, 9, 10, 11, 12, 1, 2, 3, 0, 0, 0]
    );
}

#[test]
fn a_key_grid_presents_its_matrix_and_declares_a_key_matrix() {
    let protocol = two_by_two(|config| config);
    let zones = protocol.zones();
    assert_eq!(zones.len(), 1);
    assert_eq!(zones[0].led_count, 4);
    assert_eq!(
        zones[0].topology,
        DeviceTopologyHint::Matrix { rows: 2, cols: 2 }
    );
    assert_eq!(
        protocol.capabilities().features.key_matrix,
        Some(KeyMatrix { leading_columns: 0 })
    );
}

#[test]
#[should_panic(expected = "a key grid names each LED under one cell")]
fn a_key_grid_refuses_an_led_under_two_cells() {
    let _ = BragiKeyGrid::new(&[[0, 1], [1, 2]]);
}

#[test]
#[should_panic(expected = "a key grid names only LEDs the lighting resource holds")]
fn a_key_grid_refuses_leds_past_the_lighting_resource() {
    let _ = BragiDeviceConfig::new(
        "Test Bragi",
        CorsairPeripheralClass::Keyboard,
        BRAGI_PACKET_SIZE,
        2,
        CorsairPeripheralTopology::Strip,
    )
    .with_key_grid(&TWO_BY_TWO);
}

#[test]
fn k70_core_presents_a_six_by_twenty_one_key_grid() {
    for product_id in [
        PID_K70_CORE_RGB,
        PID_K70_CORE_RGB_VARIANT_2,
        PID_K70_CORE_RGB_VARIANT_3,
    ] {
        let protocol = database_protocol(product_id);
        let cells = u32::try_from(K70_CORE_ROWS * K70_CORE_COLUMNS).expect("cells fit u32");
        assert_eq!(protocol.total_leds(), cells);

        let zones = protocol.zones();
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].name, "Keyboard");
        assert_eq!(zones[0].led_count, cells);
        assert_eq!(
            zones[0].topology,
            DeviceTopologyHint::Matrix { rows: 6, cols: 21 }
        );

        // The lighting resource still takes all 123 hardware LEDs.
        let payload = written_payload(&protocol.encode_frame(&k70_core_frame(&[], [0; 3])));
        assert_eq!(payload.len(), K70_CORE_HARDWARE_LEDS * 3);
    }
}

#[test]
fn a_lit_k70_core_key_cell_encodes_to_that_keys_hardware_led() {
    let protocol = database_protocol(PID_K70_CORE_RGB_VARIANT_2);
    // Each key's cell, and its LED in OpenRGB's K70 Core RGB keymap.
    for (key, column, row, led) in [
        ("Escape", 0, 0, 41),
        ("F9", 10, 0, 66),
        ("q", 1, 2, 20),
        ("a", 1, 3, 4),
        ("Enter", 13, 3, 40),
        ("ShiftLeft", 0, 4, 106),
        ("Space", 6, 5, 44),
        ("ControlRight", 13, 5, 109),
        ("PageDown", 16, 2, 78),
        ("ArrowLeft", 14, 5, 80),
        ("NumpadAdd", 20, 2, 87),
        ("NumpadDecimal", 19, 5, 99),
    ] {
        let commands = protocol.encode_frame(&k70_core_frame(&[(column, row)], [10, 20, 30]));
        assert_eq!(lit_leds(&commands), [(led, [10, 20, 30])], "{key}");
    }
}

#[test]
fn k70_core_leds_with_no_host_key_stay_addressable() {
    let protocol = database_protocol(PID_K70_CORE_RGB_VARIANT_2);
    // Pause, Fn in the right Windows key's cell, and the ISO keys beside
    // Enter and the left Shift.
    for (column, row, led) in [(16, 0, 72), (11, 5, 122), (12, 3, 50), (1, 4, 100)] {
        let commands = protocol.encode_frame(&k70_core_frame(&[(column, row)], [255, 0, 0]));
        assert_eq!(
            lit_leds(&commands),
            [(led, [255, 0, 0])],
            "cell ({column}, {row})"
        );
    }
}

#[test]
fn k70_core_cells_with_no_led_light_nothing() {
    let protocol = database_protocol(PID_K70_CORE_RGB_VARIANT_2);
    let empty = [
        (1, 0),
        (17, 0),
        (20, 0),
        (14, 3),
        (20, 3),
        (12, 4),
        (14, 4),
        (16, 4),
        (3, 5),
        (9, 5),
        (17, 5),
        (20, 5),
    ];
    let commands = protocol.encode_frame(&k70_core_frame(&empty, [255; 3]));
    assert!(lit_leds(&commands).is_empty());
}

#[test]
fn k70_core_leds_under_no_cell_stay_dark() {
    let protocol = database_protocol(PID_K70_CORE_RGB_VARIANT_2);
    let every_cell = vec![[255; 3]; K70_CORE_ROWS * K70_CORE_COLUMNS];
    let lit: BTreeSet<usize> = lit_leds(&protocol.encode_frame(&every_cell))
        .into_iter()
        .map(|(led, _)| led)
        .collect();

    assert_eq!(lit.len(), 106);
    let dark: Vec<usize> = (0..K70_CORE_HARDWARE_LEDS)
        .filter(|led| !lit.contains(led))
        .collect();
    let expected: Vec<usize> = [0, 1, 2, 3, 102, 103, 104]
        .into_iter()
        .chain(112..=121)
        .collect();
    assert_eq!(dark, expected);
}

#[test]
fn a_bragi_keyboard_with_no_keymap_keeps_hardware_order() {
    let protocol = database_protocol(PID_K70_CORE_RGB_TKL);
    assert_eq!(protocol.total_leds(), 102);
    assert_eq!(protocol.capabilities().features.key_matrix, None);

    let mut frame = vec![[0; 3]; 102];
    frame[4] = [9, 9, 9];
    assert_eq!(lit_leds(&protocol.encode_frame(&frame)), [(4, [9, 9, 9])]);
}
