use hypercolor_types::device::{
    DriverTransportAvailability, DriverTransportDescriptor, DriverTransportKind,
};

use crate::api::DriverSummary;
use crate::label_utils::humanize_identifier_label;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryDriverSetting {
    pub id: String,
    pub label: String,
    pub key: String,
    /// Whether the driver is enabled, read from the driver inventory:
    /// the generic config surface masks the whole `drivers` namespace.
    pub enabled: bool,
    pub transport_labels: Vec<String>,
    pub supports_pairing: bool,
    /// Optional muted maturity label below the driver name.
    pub hint: Option<&'static str>,
}

/// The hint a driver row carries when its module is labeled experimental.
pub const EXPERIMENTAL_DRIVER_HINT: &str = "Beta";

/// The drivers a person can turn on and off.
///
/// A driver that only carries others gets no switch. It runs while any of
/// them is on, whatever its own setting says, so a switch would read "off"
/// beside working devices and turning it off would not stop them.
pub fn discovery_driver_settings(drivers: &[DriverSummary]) -> Vec<DiscoveryDriverSetting> {
    drivers
        .iter()
        .filter(|driver| driver.descriptor.capabilities.discovery)
        .filter(|driver| !carries_another(driver, drivers))
        .map(discovery_driver_setting)
        .collect()
}

/// Whether another driver's devices are reached through `driver`.
fn carries_another(driver: &DriverSummary, drivers: &[DriverSummary]) -> bool {
    let id = &driver.descriptor.id;
    drivers.iter().any(|other| {
        other.descriptor.id != *id
            && other
                .protocols
                .iter()
                .any(|protocol| protocol.route_backend_id == *id)
    })
}

fn discovery_driver_setting(driver: &DriverSummary) -> DiscoveryDriverSetting {
    let descriptor = &driver.descriptor;
    let label = &driver.presentation.label;

    DiscoveryDriverSetting {
        id: descriptor.id.clone(),
        label: label.clone(),
        key: format!("{}.enabled", driver.config_key),
        enabled: driver.enabled,
        transport_labels: transport_labels(&descriptor.transports),
        supports_pairing: descriptor.capabilities.pairing,
        hint: descriptor
            .stability
            .is_experimental()
            .then_some(EXPERIMENTAL_DRIVER_HINT),
    }
}

fn transport_labels(transports: &[DriverTransportDescriptor]) -> Vec<String> {
    let labels = transports.iter().map(transport_label).collect::<Vec<_>>();
    if labels.is_empty() {
        vec!["Configured".to_owned()]
    } else {
        labels
    }
}

fn transport_label(transport: &DriverTransportDescriptor) -> String {
    let label = match &transport.kind {
        DriverTransportKind::Network => "Network".to_owned(),
        DriverTransportKind::Usb => "USB".to_owned(),
        DriverTransportKind::Smbus => "SMBus".to_owned(),
        DriverTransportKind::Midi => "MIDI".to_owned(),
        DriverTransportKind::Serial => "Serial".to_owned(),
        DriverTransportKind::Bridge => "Bridge".to_owned(),
        DriverTransportKind::Virtual => "Virtual".to_owned(),
        DriverTransportKind::Custom(label) => humanize_identifier_label(label),
    };

    match &transport.availability {
        DriverTransportAvailability::Available => label,
        DriverTransportAvailability::UnsupportedPlatform { platform } => {
            format!("{label} (not available on {platform})")
        }
    }
}
