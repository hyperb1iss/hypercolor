//! ITE motherboard lighting controllers (Spec 97).
//!
//! Gigabyte solders an ITE microcontroller to its boards and calls the result
//! RGB Fusion 2. The controller takes 64-byte HID feature reports: one per
//! onboard zone, and a run of pixel reports per addressable header.

pub mod devices;
pub mod packet;
pub mod protocol;

pub use devices::{ITE_VENDOR_ID, PID_IT5702, PID_IT8297, descriptors};
pub use protocol::RgbFusion2Protocol;
