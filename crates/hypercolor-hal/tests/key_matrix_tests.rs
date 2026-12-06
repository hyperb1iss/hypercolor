//! Which devices declare their LED matrix a keyboard's key grid.

use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_types::device::{DeviceTopologyHint, KeyMatrix};

const RAZER: u16 = 0x1532;
const CORSAIR: u16 = 0x1B1C;

/// The declared key matrix and the first matrix segment of a known device.
fn key_matrix(vendor_id: u16, product_id: u16) -> (Option<KeyMatrix>, Option<(u32, u32)>) {
    let descriptor =
        ProtocolDatabase::lookup(vendor_id, product_id).expect("device is in the database");
    let protocol = (descriptor.protocol.build)();
    let matrix = protocol
        .zones()
        .iter()
        .find_map(|segment| match segment.topology {
            DeviceTopologyHint::Matrix { rows, cols } => Some((rows, cols)),
            _ => None,
        });
    (protocol.capabilities().features.key_matrix, matrix)
}

#[test]
fn razer_full_size_keyboards_start_their_keys_one_column_in() {
    // Huntsman V2, BlackWidow Chroma, Huntsman Elite.
    for product_id in [0x026C, 0x0203, 0x0226] {
        let (declared, matrix) = key_matrix(RAZER, product_id);
        assert_eq!(
            declared,
            Some(KeyMatrix { leading_columns: 1 }),
            "{product_id:#06x}"
        );
        assert_eq!(matrix.map(|(_, cols)| cols), Some(22), "{product_id:#06x}");
    }
}

#[test]
fn razer_seventeen_column_tenkeyless_boards_start_at_the_first_column() {
    // Huntsman V2 TKL: 14 main columns and 3 navigation columns fill it.
    assert_eq!(
        key_matrix(RAZER, 0x026B),
        (Some(KeyMatrix { leading_columns: 0 }), Some((6, 17)))
    );
}

#[test]
fn corsair_per_key_keyboards_declare_a_key_matrix() {
    // K70 Core RGB and its tenkeyless sibling.
    assert_eq!(
        key_matrix(CORSAIR, 0x1BFF),
        (Some(KeyMatrix { leading_columns: 0 }), Some((6, 21)))
    );
    assert_eq!(
        key_matrix(CORSAIR, 0x2B01),
        (Some(KeyMatrix { leading_columns: 0 }), Some((6, 17)))
    );
}

#[test]
fn devices_that_are_not_per_key_keyboards_declare_none() {
    // Razer Basilisk V3 (a mouse with an LED strip) and DeathStalker
    // Chroma (a keyboard lit in twelve zones, not per key).
    assert_eq!(key_matrix(RAZER, 0x0099).0, None);
    assert_eq!(key_matrix(RAZER, 0x0204).0, None);
}
