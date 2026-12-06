//! Razer keyboard descriptors.
//!
//! Huntsman, `BlackWidow`, Cynosa, Ornata, `DeathStalker` keyboard family, and
//! tenkeyless / analog variants. Keypad hybrids like Tartarus live in
//! [`super::peripherals`].
//!
//! # Key matrices
//!
//! A keyboard whose LED matrix follows the key grid of
//! [`hypercolor_types::key_layout`] declares it per device, by naming the
//! number of matrix columns left of its first key: a `build_key_matrix_*`
//! builder taken at `::<N>`. The count is a fact about the board, not the
//! matrix shape. Boards of one shape differ: some leave column 0 dark for
//! macro keys they do not have, the `BlackWidow` V4 has a macro column
//! after it, and others start at column 0.
//!
//! The counts come from the keymaps in `OpenRGB`'s `RazerDevices.cpp`, and
//! none has been checked on hardware. A keyboard is declared only when
//! every key `OpenRGB` maps for it sits at its key-grid cell plus one count.
//! One that does not fit keeps its plain `build_matrix_*` builder and
//! takes no key touches:
//!
//! - `BlackWidow` Chroma Overwatch: `OpenRGB` has no keymap for it.
//! - `BlackWidow` V3: the space bar and right Alt sit one column left.
//! - Huntsman V3 Pro: numpad 0 and decimal sit one column left.
//! - `DeathStalker` V2: Backspace and the keys right of it on the number
//!   row sit one column right.
//! - `BlackWidow` V3 Mini and V4 Pro 75%: compact layouts that pack the
//!   navigation keys, and on the 75% the function row, into other cells.

use crate::registry::{DeviceDescriptor, ProtocolFactory};

use super::{
    HID_REPORT_ID_DEFAULT, PID_HUNTSMAN_V2, RAZER_CONSUMER_USAGE, RAZER_CONSUMER_USAGE_PAGE,
    build_huntsman_v2_protocol, build_key_matrix_extended_extended_5x15_backlight_protocol,
    build_key_matrix_extended_extended_6x17_backlight_protocol,
    build_key_matrix_extended_extended_6x18_backlight_protocol,
    build_key_matrix_extended_extended_6x19_backlight_protocol,
    build_key_matrix_extended_extended_6x22_backlight_protocol,
    build_key_matrix_extended_extended_9x22_backlight_protocol,
    build_key_matrix_extended_modern_5x15_backlight_protocol,
    build_key_matrix_extended_modern_6x17_zero_protocol,
    build_key_matrix_extended_modern_8x23_backlight_protocol,
    build_key_matrix_standard_extended_6x22_backlight_protocol,
    build_key_matrix_wireless_6x17_zero_protocol, build_key_matrix_wireless_6x22_zero_protocol,
    build_matrix_extended_extended_6x22_backlight_protocol,
    build_matrix_extended_modern_5x16_backlight_protocol,
    build_matrix_extended_modern_6x18_backlight_protocol,
    build_matrix_extended_modern_6x22_backlight_protocol,
    build_matrix_linear_extended_1x12_backlight_protocol,
    build_matrix_standard_extended_6x22_backlight_protocol,
    build_matrix_wireless_5x16_backlight_protocol, hidapi_descriptor, push_hidapi_group,
};

/// Push keyboards that share a transport binding and a matrix shape.
///
/// Each keyboard brings its own protocol factory, because that is where a
/// board says which matrix column its keys start in.
fn push_keyboard_group(
    descriptors: &mut Vec<DeviceDescriptor>,
    protocol_id: &'static str,
    interface: Option<u8>,
    report_id: u8,
    usage_page: Option<u16>,
    usage: Option<u16>,
    keyboards: &[(u16, &'static str, ProtocolFactory)],
) {
    descriptors.extend(keyboards.iter().map(|&(product_id, name, build)| {
        hidapi_descriptor(
            product_id,
            name,
            protocol_id,
            interface,
            report_id,
            usage_page,
            usage,
            build,
        )
    }));
}

#[expect(
    clippy::too_many_lines,
    reason = "Device registry tables stay in one place per family for auditability against shared matrix builders"
)]
pub(super) fn push_all(descriptors: &mut Vec<DeviceDescriptor>) {
    descriptors.push(hidapi_descriptor(
        PID_HUNTSMAN_V2,
        "Razer Huntsman V2",
        "razer/huntsman-v2",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        build_huntsman_v2_protocol,
    ));

    push_keyboard_group(
        descriptors,
        "razer/matrix-standard-3f-6x22",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[
            (
                0x0203,
                "Razer BlackWidow Chroma",
                build_key_matrix_standard_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x0211,
                "Razer Blackwidow Chroma Overwatch",
                build_matrix_standard_extended_6x22_backlight_protocol,
            ),
            (
                0x0209,
                "Razer BlackWidow Chroma Tournament Edition",
                build_key_matrix_standard_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x0221,
                "Razer BlackWidow Chroma V2",
                build_key_matrix_standard_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x0216,
                "Razer BlackWidow X Chroma",
                build_key_matrix_standard_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x021A,
                "Razer BlackWidow X Chroma Tournament Edition",
                build_key_matrix_standard_extended_6x22_backlight_protocol::<1>,
            ),
        ],
    );

    push_hidapi_group(
        descriptors,
        "razer/matrix-linear-3f-1x12",
        build_matrix_linear_extended_1x12_backlight_protocol,
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(0x0204, "Razer DeathStalker Chroma")],
    );

    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-5x15-backlight",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(
            0x0257,
            "Razer Huntsman Mini",
            build_key_matrix_extended_extended_5x15_backlight_protocol::<1>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-6x18-backlight",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[
            (
                0x0A24,
                "Razer BlackWidow V3 TKL",
                build_key_matrix_extended_extended_6x18_backlight_protocol::<1>,
            ),
            (
                0x0243,
                "Razer Huntsman Tournament Edition",
                build_key_matrix_extended_extended_6x18_backlight_protocol::<1>,
            ),
        ],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-6x22-backlight",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[
            (
                0x025A,
                "Razer BlackWidow V3 Pro (Wired)",
                build_key_matrix_extended_extended_6x22_backlight_protocol::<0>,
            ),
            (
                0x022A,
                "Razer Cynosa Chroma",
                build_key_matrix_extended_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x021E,
                "Razer Ornata Chroma",
                build_key_matrix_extended_extended_6x22_backlight_protocol::<1>,
            ),
            (
                0x0227,
                "Razer Huntsman",
                build_key_matrix_extended_extended_6x22_backlight_protocol::<1>,
            ),
        ],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-9x22-backlight",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(
            0x0226,
            "Razer Huntsman Elite",
            build_key_matrix_extended_extended_9x22_backlight_protocol::<1>,
        )],
    );

    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-6x17-zero",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0298,
            "Razer DeathStalker V2 Pro TKL (Wired)",
            build_key_matrix_extended_modern_6x17_zero_protocol::<0>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-6x18-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x02B3,
            "Razer Blackwidow V4 Pro 75% (Wired)",
            build_matrix_extended_modern_6x18_backlight_protocol,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-6x18-backlight",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(
            0x02B4,
            "Razer Blackwidow V4 Pro 75% (Wireless)",
            build_matrix_extended_modern_6x18_backlight_protocol,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-6x22-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0295,
            "Razer Deathstalker V2",
            build_matrix_extended_modern_6x22_backlight_protocol,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-8x23-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0000),
        &[
            (
                0x0287,
                "Razer Blackwidow V4",
                build_key_matrix_extended_modern_8x23_backlight_protocol::<2>,
            ),
            (
                0x028D,
                "Razer Blackwidow V4 Pro",
                build_key_matrix_extended_modern_8x23_backlight_protocol::<2>,
            ),
        ],
    );

    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-6x17-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x026B,
            "Razer Huntsman V2 TKL",
            build_key_matrix_extended_extended_6x17_backlight_protocol::<0>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-6x19-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x02A7,
            "Razer Huntsman V3 Pro TKL White",
            build_key_matrix_extended_extended_6x19_backlight_protocol::<1>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-6x22-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[
            (
                0x024E,
                "Razer Blackwidow V3",
                build_matrix_extended_extended_6x22_backlight_protocol,
            ),
            (
                0x025C,
                "Razer BlackWidow V3 Pro (Wireless)",
                build_key_matrix_extended_extended_6x22_backlight_protocol::<0>,
            ),
            (
                0x02A6,
                "Razer Huntsman V3 Pro",
                build_matrix_extended_extended_6x22_backlight_protocol,
            ),
        ],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-3f-9x22-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0266,
            "Razer Huntsman V2 Analog",
            build_key_matrix_extended_extended_9x22_backlight_protocol::<1>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-5x15-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0282,
            "Razer Huntsman Mini Analog",
            build_key_matrix_extended_modern_5x15_backlight_protocol::<1>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-extended-1f-5x16-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0258,
            "Razer BlackWidow V3 Mini (Wired)",
            build_matrix_extended_modern_5x16_backlight_protocol,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-wireless-5x16-backlight",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0271,
            "Razer BlackWidow V3 Mini (Wireless)",
            build_matrix_wireless_5x16_backlight_protocol,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-wireless-6x17-zero",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(
            0x0296,
            "Razer DeathStalker V2 Pro TKL (Wireless)",
            build_key_matrix_wireless_6x17_zero_protocol::<0>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-wireless-6x22-zero",
        Some(2),
        HID_REPORT_ID_DEFAULT,
        Some(0x0001),
        Some(0x0002),
        &[(
            0x0290,
            "Razer DeathStalker V2 Pro (Wireless)",
            build_key_matrix_wireless_6x22_zero_protocol::<0>,
        )],
    );
    push_keyboard_group(
        descriptors,
        "razer/matrix-wireless-6x22-zero",
        Some(3),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_CONSUMER_USAGE_PAGE),
        Some(RAZER_CONSUMER_USAGE),
        &[(
            0x0292,
            "Razer DeathStalker V2 Pro (Wired)",
            build_key_matrix_wireless_6x22_zero_protocol::<0>,
        )],
    );
}
