use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_hal::registry::{HidRawReportMode, TransportType};

#[test]
fn only_the_captured_release_and_lighting_collection_are_eligible() {
    assert!(ProtocolDatabase::lookup(0x0b05, 0x1cd2).is_none());
    assert!(ProtocolDatabase::lookup_with_firmware(0x0b05, 0x1cd2, None, Some(0x0101)).is_none());
    let descriptor = ProtocolDatabase::lookup_with_firmware(0x0b05, 0x1cd2, None, Some(0x0100));
    if cfg!(any(target_os = "linux", windows)) {
        let descriptor = descriptor.expect("NEO logo");
        assert_eq!(
            descriptor.transport,
            TransportType::UsbHidApi {
                interface: Some(1),
                report_id: 0x41,
                report_mode: HidRawReportMode::OutputReport,
                max_report_len: 64,
                usage_page: Some(0xff0a),
                usage: Some(1),
            }
        );
        assert_eq!(descriptor.driver_id(), "asus");
        assert_eq!(descriptor.protocol.id, "asus/neo-logo");
        assert!(descriptor.stability.is_experimental());
        assert!(
            ProtocolDatabase::lookup_with_firmware_for_driver_ids(
                0x0b05,
                0x1cd2,
                None,
                Some(0x0100),
                Some(&std::collections::BTreeSet::new())
            )
            .is_none()
        );
    } else {
        assert!(descriptor.is_none());
    }
}

#[cfg(any(target_os = "linux", windows))]
mod logo {
    use std::time::Duration;

    use hypercolor_hal::database::ProtocolDatabase;
    use hypercolor_hal::protocol::{
        FrameBatch, FrameToken, Protocol, ProtocolCommand, TransferType,
    };
    use hypercolor_hal::registry::HidRawReportMode;
    use hypercolor_hal::transport::hidapi::encode_hidapi_packet_for_testing;
    use hypercolor_types::device::DeviceTopologyHint;

    fn logo() -> Box<dyn Protocol> {
        let descriptor = ProtocolDatabase::lookup_with_firmware(0x0b05, 0x1cd2, None, Some(0x0100))
            .expect("NEO logo");
        (descriptor.protocol.build)()
    }

    fn write(batch: FrameBatch) -> FrameToken {
        let FrameBatch::Write {
            completion: Some(token),
            ..
        } = batch
        else {
            panic!("a logo update must wait for the batch result");
        };
        token
    }

    #[test]
    fn match_all_nine_captured_onboard_reports_including_reserved_bytes() {
        // Captured Windows control SET_REPORT payloads. See spec 24 for provenance.
        let mut captured = include_str!("fixtures/asus-neo-onboard.hex").lines();
        let protocol = logo();
        assert!(protocol.init_sequence().is_empty());
        assert!(protocol.connection_diagnostics().is_empty());
        assert!(protocol.keepalive().is_none());
        assert!(protocol.encode_frame(&[]).is_empty());
        assert!(protocol.parse_response(&[]).is_err());
        let mut commands = Vec::new();
        for (index, rgb) in [[255, 0, 0], [0, 255, 0], [0, 0, 255]]
            .into_iter()
            .enumerate()
        {
            let token = write(protocol.encode_frame_into(&[rgb], &mut commands));
            let waits = commands
                .iter()
                .map(|c| c.post_delay.as_millis())
                .collect::<Vec<_>>();
            if index == 0 {
                assert_eq!(waits, [0, 2200, 1000, 0, 0]);
            } else {
                assert_eq!(waits, [0, 0]);
            }
            for command in &commands {
                assert_eq!(command.transfer_type, TransferType::Primary);
                assert_eq!(command.response_delay, Duration::ZERO);
                assert!(!command.expects_response);
                let packet = encode_hidapi_packet_for_testing(
                    &command.data,
                    0x41,
                    HidRawReportMode::OutputReport,
                );
                let expected = captured.next().expect("captured report");
                assert_eq!(packet.len(), 64);
                assert_eq!(expected.len(), 128);
                for (byte, hex) in packet
                    .into_iter()
                    .zip(expected.as_bytes().as_chunks::<2>().0)
                {
                    assert_eq!(
                        byte,
                        u8::from_str_radix(std::str::from_utf8(hex).expect("hex"), 16)
                            .expect("byte")
                    );
                }
            }
            protocol.frame_write_finished(token, true);
        }
        assert!(captured.next().is_none());
        assert!(protocol.shutdown_sequence().is_empty());
    }

    #[test]
    fn final_clear_never_activates_an_idle_or_failed_controller() {
        let protocol = logo();
        let mut commands = Vec::new();
        assert!(!protocol.clear_on_shutdown());
        let token = write(protocol.encode_frame_into(&[[1, 2, 3]], &mut commands));
        assert!(!protocol.clear_on_shutdown());
        protocol.frame_write_finished(token, true);
        assert!(protocol.clear_on_shutdown());
        let token = write(protocol.encode_frame_into(&[[0; 3]], &mut commands));
        assert_eq!(commands.len(), 2);
        for command in &commands {
            assert_eq!(&command.data[17..20], &[0, 0, 0]);
            assert_eq!(command.post_delay, Duration::ZERO);
        }
        protocol.frame_write_finished(token, false);
        assert!(!protocol.clear_on_shutdown());
    }

    #[test]
    fn failed_missing_and_stale_completions_cannot_leave_the_logo_ready() {
        let protocol = logo();
        let mut commands = Vec::<ProtocolCommand>::new();
        let mut submit = |expected| {
            let token = write(protocol.encode_frame_into(&[[0x12, 0x34, 0x56]], &mut commands));
            assert_eq!(commands.len(), expected);
            token
        };
        let failed_setup = submit(5);
        protocol.frame_write_finished(failed_setup, false);
        protocol.frame_write_finished(failed_setup, true);
        let ready = submit(5);
        protocol.frame_write_finished(ready, true);
        let failed_color = submit(2);
        protocol.frame_write_finished(failed_color, false);
        let missing = submit(5);
        let fresh = submit(5);
        protocol.frame_write_finished(missing, true);
        protocol.frame_write_finished(fresh, false);
        let cold = submit(5);
        protocol.frame_write_finished(cold, true);
        let cancelled = submit(2);
        assert!(protocol.shutdown_sequence().is_empty());
        protocol.frame_write_finished(cancelled, true);
        submit(5);
    }

    #[test]
    fn one_logical_pixel_mirrors_to_both_outputs_even_for_an_oversize_frame() {
        let protocol = logo();
        assert_eq!(protocol.total_leds(), 1);
        assert_eq!(protocol.capabilities().led_count, 1);
        let zones = protocol.zones();
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].topology, DeviceTopologyHint::Point);
        assert_eq!(zones[0].led_count, 1);
        let commands = protocol.encode_frame(&[[2, 3, 4], [99; 3]]);
        for (command, output) in commands[3..].iter().zip([0, 1]) {
            assert_eq!(command.data[1], 1);
            assert_eq!(command.data[5], output);
            assert_eq!(&command.data[15..20], &[1, 0, 3, 2, 4]);
        }
    }
}
