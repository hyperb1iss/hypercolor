//! ITE lighting controller registry (Spec 97 §2).

use hypercolor_types::device::{DeviceFamily, DriverStability};

use crate::protocol::Protocol;
use crate::registry::{DeviceDescriptor, HidRawReportMode, ProtocolBinding, TransportType};

use super::packet::{REPORT_ID, REPORT_LEN};
use super::protocol::RgbFusion2Protocol;

/// ITE Tech, which makes the controllers on Gigabyte boards.
pub const ITE_VENDOR_ID: u16 = 0x048D;

/// IT8297, on boards from about 2019.
pub const PID_IT8297: u16 = 0x8297;
/// IT5702, on boards from about 2020.
pub const PID_IT5702: u16 = 0x5702;

/// Usage page both collections of the controller share.
pub const LIGHTING_USAGE_PAGE: u16 = 0xFF89;
/// Usage of the collection that takes lighting reports. The other one, usage
/// `0x10`, is never opened.
pub const LIGHTING_USAGE: u16 = 0xCC;

/// Build a protocol instance for either controller.
#[must_use]
pub fn build_rgb_fusion2_protocol() -> Box<dyn Protocol> {
    Box::new(RgbFusion2Protocol::new())
}

/// The collection is picked by usage, never by interface number: the USB
/// function has a single interface, and Windows reports no number for it.
const fn descriptor(product_id: u16, name: &'static str) -> DeviceDescriptor {
    DeviceDescriptor {
        vendor_id: ITE_VENDOR_ID,
        product_id,
        name,
        family: DeviceFamily::new_static("ite", "Gigabyte"),
        transport: TransportType::UsbHidApi {
            interface: None,
            report_id: REPORT_ID,
            report_mode: HidRawReportMode::FeatureReportWithReportId,
            max_report_len: REPORT_LEN,
            usage_page: Some(LIGHTING_USAGE_PAGE),
            usage: Some(LIGHTING_USAGE),
        },
        protocol: ProtocolBinding {
            id: "ite/rgb-fusion2",
            build: build_rgb_fusion2_protocol,
        },
        firmware_predicate: None,
        release_predicate: None,
        serial_quirk: None,
        stability: DriverStability::Experimental,
    }
}

static ITE_DESCRIPTORS: [DeviceDescriptor; 2] = [
    descriptor(PID_IT5702, "Gigabyte RGB Fusion 2 Motherboard (IT5702)"),
    descriptor(PID_IT8297, "Gigabyte RGB Fusion 2 Motherboard (IT8297)"),
];

/// Static ITE descriptors for HAL registration.
#[must_use]
pub fn descriptors() -> &'static [DeviceDescriptor] {
    &ITE_DESCRIPTORS
}
