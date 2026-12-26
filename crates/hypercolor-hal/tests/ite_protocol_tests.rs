//! RGB Fusion 2 wire format, session and registration tests (Spec 97).

use std::time::Duration;

use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_hal::drivers::ite::packet::{ChannelOrder, Identity};
use hypercolor_hal::drivers::ite::{ITE_VENDOR_ID, PID_IT5702, PID_IT8297, RgbFusion2Protocol};
use hypercolor_hal::protocol::{
    FrameBatch, FrameToken, Protocol, ProtocolCommand, ProtocolError, ResponseStatus, TransferType,
};
use hypercolor_hal::registry::{HidRawReportMode, TransportType};
use hypercolor_hal::transport::hidapi::encode_hidapi_packet_for_testing;
use hypercolor_types::device::{DeviceColorFormat, DeviceTopologyHint};

const HEADER_LEDS: usize = 120;
const MAIN_LEDS: usize = 2 * HEADER_LEDS + 6;

/// The commands this driver may send. Everything else is left out on
/// purpose: 0x33 writes the channel calibration, 0x47 the power-on lighting,
/// and 0x5E stores the current state in flash.
const ALLOWED: &[u8] = &[
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x31, 0x32, 0x34, 0x48, 0x58, 0x59, 0x60,
];

fn identity_reply() -> [u8; 64] {
    let mut reply = [0; 64];
    reply[0] = 0xCC;
    reply[1] = 0x01;
    reply[4..8].copy_from_slice(&[1, 0, 14, 0]);
    reply[12..22].copy_from_slice(b"IT5702-GIG");
    // D_LED1 is GRB, D_LED2 is RGB.
    reply[44..48].copy_from_slice(&[2, 0, 1, 0]);
    reply[48..52].copy_from_slice(&[2, 1, 0, 0]);
    reply
}

fn connected(reply: &[u8]) -> RgbFusion2Protocol {
    let protocol = RgbFusion2Protocol::new();
    let _ = protocol.init_sequence();
    protocol
        .parse_response(reply)
        .expect("identity is accepted");
    protocol
}

fn token(batch: &FrameBatch) -> FrameToken {
    let FrameBatch::Write {
        completion: Some(token),
        ..
    } = batch
    else {
        panic!("expected a frame that waits for its write");
    };
    *token
}

/// Encode a frame and report it written.
fn show(protocol: &RgbFusion2Protocol, colors: &[[u8; 3]]) -> Vec<ProtocolCommand> {
    let mut commands = Vec::new();
    let batch = protocol.encode_frame_into(colors, &mut commands);
    protocol.frame_write_finished(token(&batch), true);
    commands
}

fn starts(commands: &[ProtocolCommand]) -> Vec<[u8; 4]> {
    commands
        .iter()
        .map(|command| *command.data.first_chunk().expect("four bytes"))
        .collect()
}

#[test]
fn both_controllers_open_the_lighting_collection_by_usage() {
    for product_id in [PID_IT5702, PID_IT8297] {
        let descriptor =
            ProtocolDatabase::lookup(ITE_VENDOR_ID, product_id).expect("controller is registered");
        assert_eq!(descriptor.driver_id(), "ite");
        assert_eq!(descriptor.protocol.id, "ite/rgb-fusion2");
        assert!(descriptor.stability.is_experimental());
        assert_eq!(
            descriptor.transport,
            TransportType::UsbHidApi {
                interface: None,
                report_id: 0xCC,
                report_mode: HidRawReportMode::FeatureReportWithReportId,
                max_report_len: 64,
                usage_page: Some(0xFF89),
                usage: Some(0xCC),
            }
        );
    }
    // The second generation speaks another protocol.
    assert!(ProtocolDatabase::lookup(ITE_VENDOR_ID, 0x5711).is_none());
}

#[test]
fn init_asks_who_it_is_before_it_changes_anything() {
    let commands = RgbFusion2Protocol::new().init_sequence();
    assert_eq!(
        starts(&commands),
        [
            [0xCC, 0x60, 0, 0],
            [0xCC, 0x20, 0, 0],
            [0xCC, 0x21, 0, 0],
            [0xCC, 0x22, 0, 0],
            [0xCC, 0x23, 0, 0],
            [0xCC, 0x24, 0, 0],
            [0xCC, 0x25, 0, 0],
            [0xCC, 0x26, 0, 0],
            [0xCC, 0x27, 0, 0],
            [0xCC, 0x28, 0xFF, 0],
            [0xCC, 0x31, 0, 0],
            [0xCC, 0x34, 0x22, 0],
            [0xCC, 0x32, 0x03, 0],
        ]
    );
    let replies: Vec<_> = commands.iter().map(|c| c.expects_response).collect();
    assert!(replies[0] && !replies[1..].contains(&true));
    let last = commands.last().expect("commands");
    assert_eq!(last.post_delay, Duration::from_millis(50));
    for command in &commands {
        assert!(command.data[4..].iter().all(|byte| *byte == 0));
    }
}

#[test]
fn an_unknown_controller_is_refused() {
    let protocol = RgbFusion2Protocol::new();
    let mut other = identity_reply();
    other[1] = 0x02;
    for reply in [other, [0; 64]] {
        assert!(matches!(
            protocol.parse_response(&reply),
            Err(ProtocolError::DeviceError {
                status: ResponseStatus::Unsupported
            })
        ));
    }
    assert!(matches!(
        protocol.parse_response(&[0xCC, 0x01]),
        Err(ProtocolError::MalformedResponse { .. })
    ));
    assert!(protocol.identity().is_none());
    assert!(protocol.shutdown_sequence().is_empty());
}

#[test]
fn identity_reads_name_firmware_and_channel_orders() {
    let identity = Identity::parse(&identity_reply()).expect("identity");
    assert_eq!(identity.product, "IT5702-GIG");
    assert_eq!(identity.firmware, [1, 0, 14, 0]);
    assert_eq!(identity.device_number, 0);
    assert!(!identity.lamp_array);
    let [first, second] = identity.header_orders.map(|order| order.expect("order"));
    assert_eq!(first, ChannelOrder::GRB);
    assert_eq!(second.permute([1, 2, 3]), [1, 2, 3]);

    // IT8297 firmware leaves the report ID out of its reply.
    let mut without_report_id = identity_reply();
    without_report_id[0] = 0;
    assert_eq!(Identity::parse(&without_report_id), Some(identity));
}

#[test]
fn the_reply_of_a_real_it5702_is_accepted() {
    // Read from a B760 GAMING X DDR4 (Spec 97 §2.2).
    let mut reply = [0; 64];
    reply[..9].copy_from_slice(&[0xCC, 1, 0, 7, 3, 5, 7, 0, 0x11]);
    reply[12..36].copy_from_slice(b"IT5701-GIGABYTE V3.5.7.0");
    reply[40..60].copy_from_slice(&[
        0, 1, 2, 0, 2, 0, 1, 0, 2, 0, 1, 0, 0, 1, 2, 0, 0, 1, 1, 0x57,
    ]);
    let identity = connected(&reply).identity().expect("identity");
    assert_eq!(identity.product, "IT5701-GIGABYTE V3.5.7.0");
    assert_eq!(identity.firmware, [3, 5, 7, 0]);
    assert_eq!(identity.device_number, 0);
    assert!(!identity.lamp_array);
    assert_eq!(identity.header_orders, [Some(ChannelOrder::GRB); 2]);
}

#[test]
fn a_channel_order_has_to_name_three_positions() {
    assert_eq!(
        ChannelOrder::from_calibration([2, 0, 1, 0]).map(|order| order.permute([1, 2, 3])),
        Some([2, 1, 3])
    );
    assert_eq!(
        ChannelOrder::from_calibration([0, 1, 2, 0]).map(|order| order.permute([1, 2, 3])),
        Some([3, 2, 1])
    );
    for unset in [[0; 4], [0xFF; 4], [2, 2, 1, 0], [3, 1, 0, 0], [2, 1, 0, 1]] {
        assert_eq!(ChannelOrder::from_calibration(unset), None);
    }
}

#[test]
fn a_frame_writes_each_header_in_its_own_channel_order() {
    let protocol = connected(&identity_reply());
    assert_eq!(protocol.total_leds(), 246);
    let commands = show(&protocol, &vec![[10, 20, 30]; MAIN_LEDS]);

    // Host control, 7 reports per header, 6 zones, apply.
    assert_eq!(commands.len(), 1 + 7 + 7 + 6 + 1);
    assert_eq!(commands[0].data[..4], [0xCC, 0x32, 0x03, 0]);

    let first = &commands[1].data;
    assert_eq!(first[..5], [0xCC, 0x58, 0, 0, 57]);
    assert_eq!(first[5..11], [20, 10, 30, 20, 10, 30]);
    assert_eq!(first[59..], [20, 10, 30, 0, 0]);
    assert_eq!(commands[2].data[..5], [0xCC, 0x58, 57, 0, 57]);

    // LEDs 114 to 119 close the header: offset 342 is 0x0156.
    let tail = &commands[7].data;
    assert_eq!(tail[..5], [0xCC, 0x58, 0x56, 0x01, 18]);
    assert!(tail[5 + 18..].iter().all(|byte| *byte == 0));

    let second = &commands[8].data;
    assert_eq!(second[..8], [0xCC, 0x59, 0, 0, 57, 10, 20, 30]);
}

#[test]
fn an_onboard_zone_holds_its_color_in_blue_green_red() {
    let protocol = connected(&identity_reply());
    let mut colors = vec![[0; 3]; MAIN_LEDS];
    colors[MAIN_LEDS - 1] = [10, 20, 30];
    let commands = show(&protocol, &colors);

    let zone = &commands[commands.len() - 2].data;
    let mut expected = [0; 64];
    expected[..2].copy_from_slice(&[0xCC, 0x27]);
    expected[2] = 0x80;
    expected[11] = 1;
    expected[12] = 255;
    expected[14..17].copy_from_slice(&[30, 20, 10]);
    assert_eq!(zone.as_slice(), expected);

    // Zones 5 and 6 belong to the headers and are never staged.
    let apply = &commands[commands.len() - 1].data;
    assert_eq!(apply[..4], [0xCC, 0x28, 0b1001_1111, 0]);
}

#[test]
fn a_missing_channel_order_falls_back_to_grb() {
    let mut reply = identity_reply();
    reply[44..52].fill(0);
    let commands = show(&connected(&reply), &vec![[10, 20, 30]; MAIN_LEDS]);
    assert_eq!(commands[1].data[5..8], [20, 10, 30]);
    assert_eq!(commands[8].data[5..8], [20, 10, 30]);
}

#[test]
fn only_what_changed_is_written_again() {
    let protocol = connected(&identity_reply());
    let mut colors = vec![[1, 2, 3]; MAIN_LEDS];
    let _ = show(&protocol, &colors);

    let mut commands = Vec::new();
    assert!(matches!(
        protocol.encode_frame_into(&colors, &mut commands),
        FrameBatch::Unchanged
    ));
    assert!(commands.is_empty());

    colors[HEADER_LEDS + 20] = [9, 9, 9];
    colors[2 * HEADER_LEDS + 1] = [8, 8, 8];
    assert_eq!(
        starts(&show(&protocol, &colors)),
        [[0xCC, 0x59, 57, 0], [0xCC, 0x21, 2, 0], [0xCC, 0x28, 2, 0]]
    );
}

#[test]
fn a_failed_or_unreported_frame_is_written_again_in_full() {
    let protocol = connected(&identity_reply());
    let colors = vec![[1, 2, 3]; MAIN_LEDS];
    let full = show(&protocol, &colors).len();
    let mut changed = colors.clone();
    changed[0] = [4, 5, 6];

    let mut commands = Vec::new();
    let batch = protocol.encode_frame_into(&changed, &mut commands);
    assert_eq!(commands.len(), 1);
    protocol.frame_write_finished(token(&batch), false);
    assert_eq!(protocol.encode_frame(&changed).len(), full);
    // That one was never reported.
    assert_eq!(protocol.encode_frame(&changed).len(), full);
}

#[test]
fn a_still_picture_is_written_in_full_every_60_frames() {
    let protocol = connected(&identity_reply());
    let colors = vec![[1, 2, 3]; MAIN_LEDS];
    let full = show(&protocol, &colors).len();
    let mut commands = Vec::new();
    for _ in 0..59 {
        assert!(matches!(
            protocol.encode_frame_into(&colors, &mut commands),
            FrameBatch::Unchanged
        ));
    }
    let _ = protocol.encode_frame_into(&colors, &mut commands);
    assert_eq!(commands.len(), full);
}

#[test]
fn lamp_array_firmware_is_told_to_let_go_first() {
    let mut reply = identity_reply();
    reply[11] = 0x02;
    let commands = show(&connected(&reply), &vec![[0; 3]; MAIN_LEDS]);
    assert_eq!(
        starts(&commands)[..2],
        [[0xCC, 0x48, 0, 0], [0xCC, 0x32, 3, 0]]
    );
}

#[test]
fn a_second_controller_has_eight_zones_and_no_headers() {
    let mut reply = identity_reply();
    reply[2] = 1;
    let protocol = connected(&reply);
    assert_eq!(protocol.total_leds(), 8);
    let commands = show(&protocol, &[[1, 2, 3]; 8]);
    assert_eq!(commands.len(), 9);
    assert_eq!(commands[8].data[..4], [0xCC, 0x28, 0xFF, 0]);
    assert!(protocol.shutdown_sequence().is_empty());
}

#[test]
fn zones_cover_every_led() {
    let zones = connected(&identity_reply()).zones();
    let named: Vec<_> = zones
        .iter()
        .map(|zone| (zone.name.as_str(), zone.led_count))
        .collect();
    assert_eq!(
        named,
        [
            ("D_LED1", 120),
            ("D_LED2", 120),
            ("LED 1", 1),
            ("LED 2", 1),
            ("LED 3", 1),
            ("LED 4", 1),
            ("LED 5", 1),
            ("LED 8", 1),
        ]
    );
    assert!(matches!(zones[0].topology, DeviceTopologyHint::Strip));
    assert!(matches!(zones[2].topology, DeviceTopologyHint::Point));
}

#[test]
fn a_frame_of_the_wrong_length_is_padded_or_cut() {
    const COLOR: [u8; 3] = [10, 20, 30];
    let encode = |colors: &[[u8; 3]]| -> Vec<Vec<u8>> {
        connected(&identity_reply())
            .encode_frame(colors)
            .into_iter()
            .map(|command| command.data)
            .collect()
    };

    // The LEDs a short frame leaves out are black.
    let mut padded = vec![[0; 3]; MAIN_LEDS];
    padded[..20].fill(COLOR);
    assert_eq!(encode(&[COLOR; 20]), encode(&padded));
    assert_eq!(encode(&[]), encode(&[[0; 3]; MAIN_LEDS]));

    // LED 20 is the first of the second report, and black follows it.
    let short = encode(&[COLOR; 20]);
    assert_eq!(short[2][5..8], [20, 10, 30]);
    assert!(short[2][8..].iter().all(|byte| *byte == 0));

    // Colors past the last LED are dropped.
    let mut long = vec![COLOR; MAIN_LEDS];
    long.resize(500, [40, 50, 60]);
    assert_eq!(encode(&long), encode(&[COLOR; MAIN_LEDS]));
}

#[test]
fn a_segment_names_the_channel_order_it_is_sent_in() {
    let formats = |reply: &[u8]| -> Vec<_> {
        let zones = connected(reply).zones();
        zones.iter().map(|zone| zone.color_format).collect()
    };
    let mut reply = identity_reply();
    let stored = formats(&reply);
    assert_eq!(
        stored[..2],
        [DeviceColorFormat::Grb, DeviceColorFormat::Rgb]
    );
    // The onboard zones take BGR, which has no label of its own.
    assert!(
        stored[2..]
            .iter()
            .all(|format| *format == DeviceColorFormat::Rgb)
    );

    // Without a stored order a header is sent GRB. RBG has a label, too.
    reply[44..48].fill(0);
    reply[48..52].copy_from_slice(&[1, 2, 0, 0]);
    assert_eq!(
        formats(&reply)[..2],
        [DeviceColorFormat::Grb, DeviceColorFormat::Rbg]
    );
}

#[test]
fn shutdown_gives_the_headers_back() {
    let protocol = connected(&identity_reply());
    assert_eq!(starts(&protocol.shutdown_sequence()), [[0xCC, 0x32, 0, 0]]);
}

#[test]
fn every_report_is_64_bytes_and_none_writes_flash() {
    let mut reply = identity_reply();
    reply[11] = 0x02;
    let protocol = connected(&reply);
    let mut commands = RgbFusion2Protocol::new().init_sequence();
    commands.extend(protocol.encode_frame(&vec![[0xFF; 3]; MAIN_LEDS]));
    commands.extend(protocol.shutdown_sequence());
    for command in commands {
        assert_eq!(command.transfer_type, TransferType::Primary);
        assert!(
            ALLOWED.contains(&command.data[1]),
            "0x{:02X}",
            command.data[1]
        );
        let wire = encode_hidapi_packet_for_testing(
            &command.data,
            0xCC,
            HidRawReportMode::FeatureReportWithReportId,
        );
        assert_eq!(wire.len(), 64);
        assert_eq!(wire, command.data);
    }
}
