//! Descriptor registration for Thermalright LCD panels.

use std::sync::LazyLock;

use hypercolor_types::device::{DeviceFamily, DriverStability};

use crate::protocol::Protocol;
use crate::registry::{DeviceDescriptor, HidRawReportMode, ProtocolBinding};
use crate::transport::{
    HidAccessMode, HidTransportIntent, TransportIntent, resolve_current_transport,
};

use super::hid_lcd::{
    HID_LCD_PACKET_LEN, HID_LCD_REPORT_ID, HidLcdProtocol, THERMALRIGHT_HID_LCD_PID,
    THERMALRIGHT_VENDOR_ID,
};

/// The HID interface; interface 1 is a vendor function nothing drives.
const HID_LCD_INTERFACE: u8 = 0;

/// Interface 0 through the host HID stack, one unnumbered output report per
/// 512 bytes. The report ID byte rides in every packet.
const HID_LCD_TRANSPORT_INTENT: TransportIntent = TransportIntent::Hid(HidTransportIntent {
    access: HidAccessMode::HostManaged,
    interface: HID_LCD_INTERFACE,
    report_id: HID_LCD_REPORT_ID,
    report_mode: HidRawReportMode::OutputReportWithReportId,
    max_report_len: HID_LCD_PACKET_LEN,
    usage_page: None,
    usage: None,
});

/// The firmware release (`bcdDevice`) of the streaming Frozen Warframe SE,
/// which reboots on the handshake. Other panels ship it too and only a
/// reply the panel volunteers tells them apart, so a unit on this release
/// is listened to before anything is written to it.
pub const THERMALRIGHT_STREAMING_FIRMWARE_RELEASE: u16 = 0x0407;

fn handshakes_at_once(release: u16) -> bool {
    release != THERMALRIGHT_STREAMING_FIRMWARE_RELEASE
}

fn listens_first(release: u16) -> bool {
    release == THERMALRIGHT_STREAMING_FIRMWARE_RELEASE
}

/// Build a Thermalright HID LCD protocol instance.
#[must_use]
pub fn build_hid_lcd_protocol() -> Box<dyn Protocol> {
    Box::new(HidLcdProtocol::new())
}

/// Build the protocol for a unit on firmware 4.07, which listens before it
/// sends the handshake.
#[must_use]
pub fn build_listen_first_hid_lcd_protocol() -> Box<dyn Protocol> {
    Box::new(HidLcdProtocol::listen_first())
}

/// One descriptor per way of opening the session; the release picks it.
fn descriptor(
    build: fn() -> Box<dyn Protocol>,
    release_predicate: fn(u16) -> bool,
) -> DeviceDescriptor {
    DeviceDescriptor {
        vendor_id: THERMALRIGHT_VENDOR_ID,
        product_id: THERMALRIGHT_HID_LCD_PID,
        name: "Thermalright LCD",
        family: DeviceFamily::new_static("thermalright", "Thermalright"),
        transport: resolve_current_transport(HID_LCD_TRANSPORT_INTENT)
            .expect("Thermalright HID transport should support the current platform"),
        protocol: ProtocolBinding {
            id: "thermalright/hid-lcd",
            build,
        },
        firmware_predicate: None,
        release_predicate: Some(release_predicate),
        serial_quirk: None,
        stability: DriverStability::Experimental,
    }
}

static THERMALRIGHT_DESCRIPTORS: LazyLock<Vec<DeviceDescriptor>> = LazyLock::new(|| {
    vec![
        descriptor(build_hid_lcd_protocol, handshakes_at_once),
        descriptor(build_listen_first_hid_lcd_protocol, listens_first),
    ]
});

/// Static Thermalright descriptors for HAL registration.
#[must_use]
pub fn descriptors() -> &'static [DeviceDescriptor] {
    THERMALRIGHT_DESCRIPTORS.as_slice()
}
