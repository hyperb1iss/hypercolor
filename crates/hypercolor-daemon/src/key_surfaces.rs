//! The lit keyboards a host key press lands on.
//!
//! Follows the device registry and tells
//! [`KeyContacts`](hypercolor_core::input::KeyContacts) which connected
//! devices are per-key keyboards. A keyboard is a device whose driver
//! declares a [`KeyMatrix`](hypercolor_types::device::KeyMatrix) and reports
//! a matrix segment the key grid fits; nothing here reads a device's name.

use std::collections::HashMap;
use std::sync::Arc;

use hypercolor_core::device::DeviceRegistry;
use hypercolor_core::input::{KeyContacts, KeySurface};
use hypercolor_types::device::{DeviceInfo, DeviceState, DeviceTopologyHint};
use hypercolor_types::host_input::HostUsbId;
use hypercolor_types::key_layout::KeyGrid;

/// Keep `contacts` pointed at the connected keyboards until cancelled.
pub(crate) async fn run(registry: DeviceRegistry, contacts: KeyContacts) {
    loop {
        // Armed before the registry is read, so a change during the read
        // still wakes the next pass.
        let changed = registry.changed();
        tokio::pin!(changed);
        changed.as_mut().enable();
        reconcile(&registry, &contacts).await;
        changed.await;
    }
}

async fn reconcile(registry: &DeviceRegistry, contacts: &KeyContacts) {
    let mut surfaces = Vec::new();
    for tracked in registry.list().await {
        let metadata = registry.metadata_for_id(&tracked.info.id).await;
        if let Some(surface) = key_surface(&tracked.info, &tracked.state, metadata.as_ref()) {
            surfaces.push(surface);
        }
    }
    surfaces.sort_by_key(|surface| surface.device_id);
    contacts.set_surfaces(surfaces);
}

/// The key surface of a connected per-key keyboard.
///
/// `None` for a device that is not connected, declares no key matrix, or
/// has no matrix segment the key grid fits.
pub(crate) fn key_surface(
    info: &DeviceInfo,
    state: &DeviceState,
    metadata: Option<&HashMap<String, String>>,
) -> Option<KeySurface> {
    if !matches!(state, DeviceState::Connected | DeviceState::Active) {
        return None;
    }
    let key_matrix = info.capabilities.features.key_matrix?;
    let (segment, grid) = info.segments.iter().find_map(|segment| {
        let DeviceTopologyHint::Matrix { rows, cols } = segment.topology else {
            return None;
        };
        Some((segment, KeyGrid::for_matrix(key_matrix, rows, cols)?))
    })?;
    Some(KeySurface {
        device_id: info.id,
        label: Arc::from(info.name.as_str()),
        usb_id: metadata.and_then(usb_id),
        // A touch that names no segment resolves through the device's only
        // output, whatever the layout calls it.
        segment: (info.segments.len() > 1).then(|| Arc::from(segment.name.as_str())),
        grid,
    })
}

/// The USB identity the scanner recorded for a device, when it is on USB.
fn usb_id(metadata: &HashMap<String, String>) -> Option<HostUsbId> {
    Some(HostUsbId {
        vendor_id: hex_u16(metadata.get("vendor_id")?)?,
        product_id: hex_u16(metadata.get("product_id")?)?,
    })
}

fn hex_u16(value: &str) -> Option<u16> {
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    u16::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests;
