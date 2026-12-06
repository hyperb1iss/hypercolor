//! Self-contained Razer device registry entries.
//!
//! This registry imports shared-matrix Razer devices that map cleanly onto
//! Hypercolor's shared `RazerProtocol` transport model.
//! Specialty controller families that require different packet formats or
//! multi-interface coordination remain explicitly excluded until they are
//! ported as dedicated drivers.
//!
//! The descriptors themselves live in per-family modules ([`keyboards`],
//! [`mice`], [`peripherals`], [`laptops`], [`mousepads`]). This module owns
//! the shared protocol builders, descriptor helpers, and the single
//! [`static@RAZER_DESCRIPTORS`] that assembles the final registry.

mod keyboards;
mod laptops;
mod mice;
mod mousepads;
mod peripherals;

use std::sync::LazyLock;
use std::time::Duration;

use hypercolor_types::device::{DeviceFamily, DriverStability, SegmentLayoutHint};
use hypercolor_types::spatial::{NormalizedPosition, ZoneShape};

use crate::protocol::Protocol;
use crate::registry::{
    DeviceDescriptor, HidRawReportMode, ProtocolBinding, ProtocolFactory, TransportType,
};

use super::argb::{ARGB_REPORT_LEN, RazerArgbProtocol};
use super::crc::RAZER_REPORT_LEN;
use super::kraken::{KRAKEN_OUTPUT_REPORT_ID, KRAKEN_REPORT_LEN, KrakenModel, KrakenProtocol};
use super::protocol::RazerProtocol;
use super::seiren_v3::SeirenV3Protocol;
use super::types::{
    EFFECT_CUSTOM_FRAME, LED_ID_BACKLIGHT, LED_ID_ZERO, NOSTORE, RazerLightingCommandSet,
    RazerMatrixType, RazerProtocolVersion, VARSTORE,
};

/// Razer vendor ID.
pub const RAZER_VENDOR_ID: u16 = 0x1532;

const RAZER_CONSUMER_USAGE_PAGE: u16 = 0x000C;
const RAZER_CONSUMER_USAGE: u16 = 0x0001;
const RAZER_VENDOR_USAGE_PAGE: u16 = 0xFF53;
const RAZER_VENDOR_USAGE: u16 = 0x0004;
const RAZER_MOUSE_USAGE_PAGE: u16 = 0x0001;
const RAZER_MOUSE_USAGE: u16 = 0x0002;
const HID_REPORT_ID_DEFAULT: u8 = 0x00;
const HID_REPORT_ID_ALT_0X07: u8 = 0x07;

/// Razer Huntsman V2 (full-size).
pub const PID_HUNTSMAN_V2: u16 = 0x026C;

/// Razer Basilisk V3.
pub const PID_BASILISK_V3: u16 = 0x0099;

/// Razer Tartarus Chroma.
pub const PID_TARTARUS_CHROMA: u16 = 0x0208;

/// Razer Mamba Elite.
pub const PID_MAMBA_ELITE: u16 = 0x006C;

/// Razer Seiren Emote.
pub const PID_SEIREN_EMOTE: u16 = 0x0F1B;

/// Razer Seiren V3 Chroma.
pub const PID_SEIREN_V3_CHROMA: u16 = 0x056F;

/// Razer Kraken Ultimate.
pub const PID_KRAKEN_ULTIMATE: u16 = 0x0527;

/// HID interface carrying the Kraken memory-access reports.
const KRAKEN_HID_INTERFACE: u8 = 3;

/// HID interface carrying the Blade and Book lighting feature report.
///
/// Interface 2 on these laptops is a live HID input interface bound by
/// `usbhid` (class 3, mouse protocol, its own interrupt endpoint), next to
/// the two keyboard interfaces 0 and 1. The 90-byte report rides its mouse
/// collection, so it must be reached through the host HID stack and never
/// claimed.
const RAZER_LAPTOP_HID_INTERFACE: u8 = 2;

/// Razer Chroma Addressable RGB Controller.
pub const PID_CHROMA_ARGB_CONTROLLER: u16 = 0x0F1F;

/// HID interface carrying the ARGB controller's frame reports.
const CHROMA_ARGB_FRAME_INTERFACE: u8 = 1;

/// Razer Blade 14 (2021).
pub const PID_BLADE_14_2021: u16 = 0x0270;

/// Razer Blade Pro (2016).
pub const PID_BLADE_PRO_2016: u16 = 0x0210;

/// Razer Blade 15 (Late 2021 Advanced).
pub const PID_BLADE_15_LATE_2021_ADVANCED: u16 = 0x0276;

/// Razer Blade 15 (2022).
pub const PID_BLADE_15_2022: u16 = 0x028A;

/// Razer Blade 14 (2023).
pub const PID_BLADE_14_2023: u16 = 0x029D;

/// Build a Huntsman V2 protocol instance.
pub fn build_huntsman_v2_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Extended,
            RazerLightingCommandSet::Extended,
            RazerMatrixType::Extended,
            (6, 22),
            LED_ID_BACKLIGHT,
        )
        .with_init_custom_effect()
        .with_write_only_frame_uploads()
        .with_key_matrix(0),
    )
}

/// Build a Basilisk V3 protocol instance.
pub fn build_basilisk_v3_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Extended,
            RazerMatrixType::Extended,
            (1, 11),
            LED_ID_ZERO,
        )
        .without_device_mode_commands()
        .with_extended_custom_effect_activation(
            0x0C,
            [NOSTORE, LED_ID_ZERO, EFFECT_CUSTOM_FRAME, 0x00, 0x00],
            3,
        )
        .with_write_only_custom_effect_activation(Duration::ZERO)
        .with_scroll_features()
        .with_layout_hint(
            SegmentLayoutHint::custom_grid(
                7,
                8,
                &[
                    (3, 5),
                    (3, 1),
                    (1, 1),
                    (0, 2),
                    (0, 3),
                    (0, 4),
                    (2, 6),
                    (4, 6),
                    (5, 3),
                    (6, 2),
                    (6, 1),
                ],
            )
            .with_size(NormalizedPosition::new(0.16, 0.18))
            .with_shape(ZoneShape::Rectangle),
        )
        .with_write_only_frame_uploads(),
    )
}

/// Build a Basilisk V3 X `HyperSpeed` protocol instance.
pub fn build_basilisk_v3_x_hyperspeed_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Extended,
            RazerMatrixType::Extended,
            (1, 1),
            LED_ID_ZERO,
        )
        .without_device_mode_commands()
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO)
        .with_scroll_features(),
    )
}

/// Build a Mamba Elite protocol instance.
pub fn build_mamba_elite_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Extended,
            RazerMatrixType::Extended,
            (1, 20),
            LED_ID_ZERO,
        )
        .with_init_custom_effect()
        .with_write_only_frame_uploads(),
    )
}

/// Build a Tartarus Chroma protocol instance.
pub fn build_tartarus_chroma_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::None,
            (1, 1),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_init_custom_effect()
        .with_standard_led_effect_activation(NOSTORE, LED_ID_BACKLIGHT, 0x00)
        .with_write_only_custom_effect_activation(Duration::ZERO)
        .with_write_only_frame_uploads()
        .without_brightness(),
    )
}

/// Build a Seiren Emote protocol instance.
pub fn build_seiren_emote_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Extended,
            RazerLightingCommandSet::Extended,
            RazerMatrixType::Extended,
            (4, 16),
            LED_ID_ZERO,
        )
        .with_reported_matrix_size((8, 8))
        .with_init_custom_effect()
        .with_write_only_frame_uploads(),
    )
}

/// Build a Seiren V3 Chroma protocol instance.
pub fn build_seiren_v3_protocol() -> Box<dyn Protocol> {
    Box::new(SeirenV3Protocol)
}

/// Build a Kraken Ultimate protocol instance.
pub fn build_kraken_ultimate_protocol() -> Box<dyn Protocol> {
    Box::new(KrakenProtocol::new(KrakenModel::Ultimate))
}

fn build_kraken_v2_protocol() -> Box<dyn Protocol> {
    Box::new(KrakenProtocol::new(KrakenModel::V2))
}

fn build_kraken_tournament_edition_protocol() -> Box<dyn Protocol> {
    Box::new(KrakenProtocol::new(KrakenModel::TournamentEdition))
}

fn build_kraken_kitty_v2_protocol() -> Box<dyn Protocol> {
    Box::new(KrakenProtocol::new(KrakenModel::KittyV2))
}

fn build_kraken_chroma_protocol() -> Box<dyn Protocol> {
    Box::new(KrakenProtocol::new(KrakenModel::Chroma))
}

fn build_chroma_argb_protocol() -> Box<dyn Protocol> {
    Box::new(RazerArgbProtocol::new())
}

/// Build a Blade 15 (Late 2021 Advanced) protocol instance.
pub fn build_blade_15_late_2021_advanced_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::Standard,
            (6, 16),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_standard_storage(VARSTORE)
        .with_frame_transaction_id(0xFF)
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO),
    )
}

/// Build a Blade 14 (2021) protocol instance.
pub fn build_blade_14_2021_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Extended,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::Standard,
            (6, 16),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_standard_storage(VARSTORE)
        .with_frame_transaction_id(0xFF)
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO)
        .with_device_mode_keepalive(Duration::from_millis(2_500)),
    )
}

/// Build a Blade Pro (2016) protocol instance.
pub fn build_blade_pro_2016_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Legacy,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::Standard,
            (6, 25),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_standard_storage(VARSTORE)
        .with_frame_transaction_id(0x80)
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO),
    )
}

/// Build a Blade 15 (2022) protocol instance.
pub fn build_blade_15_2022_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::Standard,
            (6, 16),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_standard_storage(VARSTORE)
        .with_frame_transaction_id(0xFF)
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO),
    )
}

/// Build a Blade 14 (2023) protocol instance.
pub fn build_blade_14_2023_protocol() -> Box<dyn Protocol> {
    Box::new(
        RazerProtocol::new(
            RazerProtocolVersion::Modern,
            RazerLightingCommandSet::Standard,
            RazerMatrixType::Standard,
            (6, 16),
            LED_ID_BACKLIGHT,
        )
        .without_device_mode_commands()
        .with_standard_storage(VARSTORE)
        .with_frame_transaction_id(0xFF)
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO),
    )
}

macro_rules! razer_matrix_builder {
    (
        @protocol
        $version:expr,
        $command_set:expr,
        $matrix_type:expr,
        ($rows:expr, $cols:expr),
        $led_id:expr
    ) => {
        RazerProtocol::new(
            $version,
            $command_set,
            $matrix_type,
            ($rows, $cols),
            $led_id,
        )
        .without_device_mode_commands()
        .with_write_only_frame_uploads()
        .with_write_only_custom_effect_activation(Duration::ZERO)
    };
    (
        $name:ident,
        $version:expr,
        $command_set:expr,
        $matrix_type:expr,
        ($rows:expr, $cols:expr),
        $led_id:expr
        $(, .$modifier:ident ( $($args:expr),* ) )* $(,)?
    ) => {
        fn $name() -> Box<dyn Protocol> {
            let protocol = razer_matrix_builder!(
                @protocol $version, $command_set, $matrix_type, ($rows, $cols), $led_id
            );
            $(let protocol = protocol.$modifier($($args),*);)*
            Box::new(protocol)
        }
    };
}

/// A [`razer_matrix_builder`] shape for keyboards whose LED matrix follows
/// the key grid. Boards of one shape start their keys in different columns,
/// so the builder takes the count of columns left of the first key and each
/// device names its own: `$name::<1>`.
macro_rules! razer_key_matrix_builder {
    (
        $name:ident,
        $version:expr,
        $command_set:expr,
        $matrix_type:expr,
        ($rows:expr, $cols:expr),
        $led_id:expr $(,)?
    ) => {
        fn $name<const LEADING_COLUMNS: u8>() -> Box<dyn Protocol> {
            let protocol = razer_matrix_builder!(
                @protocol $version, $command_set, $matrix_type, ($rows, $cols), $led_id
            );
            Box::new(protocol.with_key_matrix(LEADING_COLUMNS))
        }
    };
}

macro_rules! razer_matrix_device_mode_builder {
    (
        $name:ident,
        $version:expr,
        $command_set:expr,
        $matrix_type:expr,
        ($rows:expr, $cols:expr),
        $led_id:expr
        $(, .$modifier:ident ( $($args:expr),* ) )* $(,)?
    ) => {
        fn $name() -> Box<dyn Protocol> {
            let protocol = RazerProtocol::new(
                $version,
                $command_set,
                $matrix_type,
                ($rows, $cols),
                $led_id,
            )
            .with_write_only_frame_uploads()
            .with_write_only_custom_effect_activation(Duration::ZERO);
            $(let protocol = protocol.$modifier($($args),*);)*
            Box::new(protocol)
        }
    };
}

macro_rules! razer_laptop_builder {
    (
        $name:ident,
        $version:expr,
        ($rows:expr, $cols:expr)
        $(, .$modifier:ident ( $($args:expr),* ) )* $(,)?
    ) => {
        fn $name() -> Box<dyn Protocol> {
            let protocol = RazerProtocol::new(
                $version,
                RazerLightingCommandSet::Standard,
                RazerMatrixType::Standard,
                ($rows, $cols),
                LED_ID_BACKLIGHT,
            )
            .without_device_mode_commands()
            .with_standard_storage(VARSTORE)
            .with_frame_transaction_id(0xFF)
            .with_write_only_frame_uploads()
            .with_write_only_custom_effect_activation(Duration::ZERO);
            $(let protocol = protocol.$modifier($($args),*);)*
            Box::new(protocol)
        }
    };
}

// Custom-frame apply packet that OpenRGB and OpenRazer both send to
// extended-matrix accessories: class 0x0F, id 0x02, a declared 12-byte
// payload, and arguments [NOSTORE, LED_ID_ZERO, EFFECT_CUSTOM_FRAME].
const REFERENCE_APPLY_DATA_SIZE: u8 = 0x0C;
const REFERENCE_APPLY_ARGS: [u8; 5] = [NOSTORE, LED_ID_ZERO, EFFECT_CUSTOM_FRAME, 0x00, 0x00];
const REFERENCE_APPLY_ARGS_LEN: u8 = 3;

razer_matrix_builder!(
    build_tomahawk_atx_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 20),
    LED_ID_ZERO,
    .with_extended_custom_effect_activation(
        REFERENCE_APPLY_DATA_SIZE,
        REFERENCE_APPLY_ARGS,
        REFERENCE_APPLY_ARGS_LEN
    )
);
razer_matrix_builder!(
    build_raptor_27_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 12),
    LED_ID_ZERO,
    .with_extended_custom_effect_activation(
        REFERENCE_APPLY_DATA_SIZE,
        REFERENCE_APPLY_ARGS,
        REFERENCE_APPLY_ARGS_LEN
    )
);
razer_matrix_builder!(
    build_core_x_chroma_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 16),
    LED_ID_ZERO,
    .with_extended_custom_effect_activation(
        REFERENCE_APPLY_DATA_SIZE,
        REFERENCE_APPLY_ARGS,
        REFERENCE_APPLY_ARGS_LEN
    )
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x1_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 1),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x1_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 1),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x2_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 2),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x3_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 3),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x3_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 3),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x4_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 4),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x8_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 8),
    LED_ID_ZERO
);
razer_matrix_device_mode_builder!(
    build_matrix_extended_modern_1x10_zero_device_mode_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 10),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x11_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 11),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x13_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 13),
    LED_ID_ZERO,
    .with_scroll_features()
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x14_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 14),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x15_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 15),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_1x17_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 17),
    LED_ID_ZERO
);
razer_key_matrix_builder!(
    build_key_matrix_extended_modern_5x15_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (5, 15),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_5x16_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (5, 16),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_2x9_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (2, 9),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_4x16_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (4, 16),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_4x6_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (4, 6),
    LED_ID_ZERO
);
razer_key_matrix_builder!(
    build_key_matrix_extended_modern_6x17_zero_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 17),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_modern_6x18_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 18),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_modern_6x22_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 22),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_modern_8x23_backlight_protocol,
    RazerProtocolVersion::Modern,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (8, 23),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x1_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 1),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x1_zero_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 1),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x2_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 2),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x2_zero_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 2),
    LED_ID_ZERO
);
razer_matrix_device_mode_builder!(
    build_matrix_extended_extended_1x14_zero_device_mode_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 14),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x15_zero_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 15),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x16_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 16),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x17_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 17),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x19_zero_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 19),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_extended_extended_2x8_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (2, 8),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_2x16_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (2, 16),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_2x24_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (2, 24),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_4x16_zero_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (4, 16),
    LED_ID_ZERO
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_5x15_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (5, 15),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_6x17_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 17),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_6x18_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 18),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_6x19_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 19),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_6x22_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 22),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_6x22_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 22),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_extended_extended_9x22_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (9, 22),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_linear_extended_1x15_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 15),
    LED_ID_BACKLIGHT
);
razer_matrix_device_mode_builder!(
    build_matrix_linear_extended_1x15_backlight_device_mode_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 15),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_linear_extended_1x16_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 16),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_linear_extended_1x21_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 21),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_linear_extended_1x12_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 12),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_linear_extended_1x3_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Linear,
    (1, 3),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_standard_extended_1x3_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Standard,
    (1, 3),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_standard_extended_1x9_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Standard,
    (1, 9),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_standard_extended_6x22_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Standard,
    (6, 22),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_standard_extended_6x22_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Standard,
    RazerMatrixType::Standard,
    (6, 22),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_extended_extended_1x12_backlight_protocol,
    RazerProtocolVersion::Extended,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 12),
    LED_ID_BACKLIGHT
);
razer_matrix_builder!(
    build_matrix_legacy_extended_1x9_zero_protocol,
    RazerProtocolVersion::Legacy,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (1, 9),
    LED_ID_ZERO
);
razer_matrix_builder!(
    build_matrix_wireless_5x16_backlight_protocol,
    RazerProtocolVersion::WirelessKb,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (5, 16),
    LED_ID_BACKLIGHT
);
razer_key_matrix_builder!(
    build_key_matrix_wireless_6x17_zero_protocol,
    RazerProtocolVersion::WirelessKb,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 17),
    LED_ID_ZERO
);
razer_key_matrix_builder!(
    build_key_matrix_wireless_6x22_zero_protocol,
    RazerProtocolVersion::WirelessKb,
    RazerLightingCommandSet::Extended,
    RazerMatrixType::Extended,
    (6, 22),
    LED_ID_ZERO
);
razer_laptop_builder!(
    build_matrix_standard_extended_1x1_laptop_protocol,
    RazerProtocolVersion::Extended,
    (1, 1)
);
razer_laptop_builder!(
    build_matrix_standard_extended_1x16_laptop_protocol,
    RazerProtocolVersion::Extended,
    (1, 16)
);
razer_laptop_builder!(
    build_matrix_standard_extended_6x16_laptop_protocol,
    RazerProtocolVersion::Extended,
    (6, 16)
);
razer_laptop_builder!(
    build_matrix_standard_extended_6x25_laptop_protocol,
    RazerProtocolVersion::Extended,
    (6, 25)
);
razer_laptop_builder!(
    build_matrix_standard_modern_1x16_laptop_protocol,
    RazerProtocolVersion::Modern,
    (1, 16)
);
razer_laptop_builder!(
    build_matrix_standard_modern_6x16_laptop_keepalive_protocol,
    RazerProtocolVersion::Modern,
    (6, 16),
    .with_device_mode_keepalive(Duration::from_millis(2_500))
);

#[expect(
    clippy::too_many_arguments,
    reason = "Descriptor helpers keep transport identity and protocol binding together for large static device catalogs"
)]
fn hidapi_descriptor(
    product_id: u16,
    name: &'static str,
    protocol_id: &'static str,
    interface: Option<u8>,
    report_id: u8,
    usage_page: Option<u16>,
    usage: Option<u16>,
    build: ProtocolFactory,
) -> DeviceDescriptor {
    DeviceDescriptor {
        vendor_id: RAZER_VENDOR_ID,
        product_id,
        name,
        family: DeviceFamily::new_static("razer", "Razer"),
        transport: TransportType::UsbHidApi {
            interface,
            report_id,
            report_mode: HidRawReportMode::FeatureReport,
            max_report_len: RAZER_REPORT_LEN + 1,
            usage_page,
            usage,
        },
        protocol: ProtocolBinding {
            id: protocol_id,
            build,
        },
        firmware_predicate: None,
        release_predicate: None,
        serial_quirk: None,
        stability: DriverStability::Stable,
    }
}

/// The Chroma Addressable RGB Controller takes color frames as a 320-byte
/// feature report on interface 1. That interface's report descriptor is one
/// consumer-control collection holding only the feature report, with no
/// input or output fields, so no input device hangs off it.
fn chroma_argb_descriptor() -> DeviceDescriptor {
    DeviceDescriptor {
        vendor_id: RAZER_VENDOR_ID,
        product_id: PID_CHROMA_ARGB_CONTROLLER,
        name: "Razer Chroma Addressable RGB Controller",
        family: DeviceFamily::new_static("razer", "Razer"),
        transport: TransportType::UsbHidApi {
            interface: Some(CHROMA_ARGB_FRAME_INTERFACE),
            report_id: HID_REPORT_ID_DEFAULT,
            report_mode: HidRawReportMode::FeatureReport,
            max_report_len: ARGB_REPORT_LEN + 1,
            usage_page: Some(RAZER_CONSUMER_USAGE_PAGE),
            usage: Some(RAZER_CONSUMER_USAGE),
        },
        protocol: ProtocolBinding {
            id: "razer/chroma-argb-controller",
            build: build_chroma_argb_protocol,
        },
        firmware_predicate: None,
        release_predicate: None,
        serial_quirk: None,
        stability: DriverStability::Experimental,
    }
}

/// Kraken headsets take their memory-access requests as HID output report
/// `0x04` on the consumer-control collection of interface 3, not as the
/// shared 90-byte feature report.
fn kraken_descriptor(
    product_id: u16,
    name: &'static str,
    protocol_id: &'static str,
    build: ProtocolFactory,
) -> DeviceDescriptor {
    DeviceDescriptor {
        vendor_id: RAZER_VENDOR_ID,
        product_id,
        name,
        family: DeviceFamily::new_static("razer", "Razer"),
        transport: TransportType::UsbHidApi {
            interface: Some(KRAKEN_HID_INTERFACE),
            report_id: KRAKEN_OUTPUT_REPORT_ID,
            report_mode: HidRawReportMode::OutputReport,
            max_report_len: KRAKEN_REPORT_LEN,
            usage_page: Some(RAZER_CONSUMER_USAGE_PAGE),
            usage: Some(RAZER_CONSUMER_USAGE),
        },
        protocol: ProtocolBinding {
            id: protocol_id,
            build,
        },
        firmware_predicate: None,
        release_predicate: None,
        serial_quirk: None,
        stability: DriverStability::Stable,
    }
}

/// Blade and Book laptops send the shared 90-byte feature report to the
/// mouse collection of interface 2 through the host HID stack, the same
/// path the `BlackWidow` keyboards use, so `usbhid` stays bound and the
/// keyboard and touchpad keep working.
fn laptop_descriptor(
    product_id: u16,
    name: &'static str,
    protocol_id: &'static str,
    build: ProtocolFactory,
) -> DeviceDescriptor {
    hidapi_descriptor(
        product_id,
        name,
        protocol_id,
        Some(RAZER_LAPTOP_HID_INTERFACE),
        HID_REPORT_ID_DEFAULT,
        Some(RAZER_MOUSE_USAGE_PAGE),
        Some(RAZER_MOUSE_USAGE),
        build,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Grouped HID registrations share the full transport tuple across many product IDs"
)]
fn push_hidapi_group(
    descriptors: &mut Vec<DeviceDescriptor>,
    protocol_id: &'static str,
    build: ProtocolFactory,
    interface: Option<u8>,
    report_id: u8,
    usage_page: Option<u16>,
    usage: Option<u16>,
    devices: &[(u16, &'static str)],
) {
    descriptors.extend(devices.iter().map(|&(product_id, name)| {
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

fn push_laptop_group(
    descriptors: &mut Vec<DeviceDescriptor>,
    protocol_id: &'static str,
    build: ProtocolFactory,
    devices: &[(u16, &'static str)],
) {
    descriptors.extend(
        devices
            .iter()
            .map(|&(product_id, name)| laptop_descriptor(product_id, name, protocol_id, build)),
    );
}

static RAZER_DESCRIPTORS: LazyLock<Vec<DeviceDescriptor>> = LazyLock::new(|| {
    let mut descriptors = Vec::with_capacity(128);
    keyboards::push_all(&mut descriptors);
    mice::push_all(&mut descriptors);
    peripherals::push_all(&mut descriptors);
    laptops::push_all(&mut descriptors);
    mousepads::push_all(&mut descriptors);

    // Excluded for now:
    // - Custom-matrix generic devices (DeathAdder Chroma, Naga Epic Chroma,
    //   Mamba 2012, Orbweaver Chroma) because they need
    //   device-specific LED/effect packet routing instead of shared matrix I/O.
    // - Hanbo Chroma (its own report layout), Kraken V3 and V4 headsets
    //   (13-byte and 64-byte reports), and the on/off-only Kraken 7.1
    //   Classic. Spec 17 section 6.3 records their wire facts. The
    //   memory-access Kraken headsets register through `kraken`, and the
    //   Chroma Addressable RGB Controller through `argb`.
    // - Kraken Kitty Black Edition (VID/PID 1532:0F21) because it collides
    //   with Thunderbolt 4 Dock Chroma and Hypercolor's descriptor selection is
    //   still VID/PID-first.

    descriptors
});

/// Static Razer descriptors for HAL registration.
#[must_use]
pub fn descriptors() -> &'static [DeviceDescriptor] {
    RAZER_DESCRIPTORS.as_slice()
}
