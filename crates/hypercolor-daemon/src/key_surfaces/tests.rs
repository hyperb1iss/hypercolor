use std::collections::HashMap;

use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceFeatures, DeviceId,
    DeviceInfo, DeviceOrigin, DeviceState, DeviceTopologyHint, KeyMatrix, SegmentInfo,
};
use hypercolor_types::host_input::HostUsbId;
use hypercolor_types::key_layout::KeyGrid;

use hypercolor_core::device::DeviceRegistry;
use hypercolor_core::input::{DeviceInputHandle, KeyContacts};

use super::{key_surface, reconcile};

fn segment(name: &str, topology: DeviceTopologyHint) -> SegmentInfo {
    SegmentInfo {
        name: name.to_owned(),
        led_count: 132,
        topology,
        color_format: DeviceColorFormat::Rgb,
        layout_hint: None,
    }
}

fn device(key_matrix: Option<KeyMatrix>, segments: Vec<SegmentInfo>) -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "Razer Huntsman V2".to_owned(),
        vendor: "Razer".to_owned(),
        family: DeviceFamily::new_static("razer", "Razer"),
        model: None,
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("razer", "usb", ConnectionType::Usb),
        segments,
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: 132,
            features: DeviceFeatures {
                key_matrix,
                ..DeviceFeatures::default()
            },
            ..DeviceCapabilities::default()
        },
    }
}

fn matrix(rows: u32, cols: u32) -> DeviceTopologyHint {
    DeviceTopologyHint::Matrix { rows, cols }
}

fn usb_metadata() -> HashMap<String, String> {
    HashMap::from([
        ("vendor_id".to_owned(), "0x1532".to_owned()),
        ("product_id".to_owned(), "0x026C".to_owned()),
    ])
}

const ONE_LEADING: KeyMatrix = KeyMatrix { leading_columns: 1 };

#[test]
fn a_connected_keyboard_is_a_key_surface_with_its_usb_identity() {
    let info = device(Some(ONE_LEADING), vec![segment("Keyboard", matrix(6, 22))]);

    let surface = key_surface(&info, &DeviceState::Active, Some(&usb_metadata()))
        .expect("keyboard is a key surface");

    assert_eq!(surface.device_id, info.id);
    assert_eq!(&*surface.label, "Razer Huntsman V2");
    assert_eq!(
        surface.usb_id,
        Some(HostUsbId {
            vendor_id: 0x1532,
            product_id: 0x026c,
        })
    );
    // The only segment is the device's only surface, so a touch names none.
    assert_eq!(surface.segment, None);
    assert_eq!(Some(surface.grid), KeyGrid::for_matrix(ONE_LEADING, 6, 22));
}

#[test]
fn a_keyboard_off_usb_has_no_usb_identity() {
    let info = device(Some(ONE_LEADING), vec![segment("Keyboard", matrix(6, 22))]);

    let bare = key_surface(&info, &DeviceState::Connected, None).expect("key surface");
    assert_eq!(bare.usb_id, None);

    let network = HashMap::from([("ip".to_owned(), "10.0.0.7".to_owned())]);
    let surface = key_surface(&info, &DeviceState::Connected, Some(&network)).expect("surface");
    assert_eq!(surface.usb_id, None);
}

#[test]
fn only_devices_that_declare_a_key_matrix_are_keyboards() {
    // A matrix of the same shape on a device that is not a keyboard, such
    // as a cable or a panel, takes no key presses.
    let panel = device(None, vec![segment("Keyboard", matrix(6, 22))]);

    assert_eq!(key_surface(&panel, &DeviceState::Active, None), None);
}

#[test]
fn a_keyboard_that_is_not_connected_takes_no_key_presses() {
    let info = device(Some(ONE_LEADING), vec![segment("Keyboard", matrix(6, 22))]);

    for state in [
        DeviceState::Known,
        DeviceState::Reconnecting,
        DeviceState::Disabled,
    ] {
        assert_eq!(key_surface(&info, &state, Some(&usb_metadata())), None);
    }
}

#[test]
fn the_key_matrix_segment_is_named_when_the_keyboard_has_other_segments() {
    let info = device(
        Some(ONE_LEADING),
        vec![
            segment("Underglow", DeviceTopologyHint::Strip),
            segment("Keys", matrix(6, 22)),
        ],
    );

    let surface = key_surface(&info, &DeviceState::Active, None).expect("key surface");

    assert_eq!(surface.segment.as_deref(), Some("Keys"));
}

#[test]
fn a_keyboard_without_a_key_sized_matrix_is_no_key_surface() {
    let zoned = device(
        Some(KeyMatrix::default()),
        vec![segment("Keyboard", matrix(1, 12))],
    );
    let strip = device(
        Some(KeyMatrix::default()),
        vec![segment("Keyboard", DeviceTopologyHint::Strip)],
    );

    assert_eq!(key_surface(&zoned, &DeviceState::Active, None), None);
    assert_eq!(key_surface(&strip, &DeviceState::Active, None), None);
}

#[tokio::test]
async fn reconciling_follows_keyboards_as_they_connect_and_leave() {
    let registry = DeviceRegistry::new();
    let device_input = DeviceInputHandle::new();
    let contacts = KeyContacts::new(device_input.clone());
    let keyboard = registry
        .add(device(
            Some(ONE_LEADING),
            vec![segment("Keyboard", matrix(6, 22))],
        ))
        .await;
    let panel = registry
        .add(device(None, vec![segment("Panel", matrix(6, 22))]))
        .await;
    let attached = |id| device_input.registry().snapshot().child(id).is_some();

    // Known to the registry, not yet connected.
    reconcile(&registry, &contacts).await;
    assert!(!attached(keyboard));

    registry.set_state(&keyboard, DeviceState::Connected).await;
    registry.set_state(&panel, DeviceState::Connected).await;
    reconcile(&registry, &contacts).await;
    assert!(attached(keyboard));
    assert!(!attached(panel));

    registry.set_state(&keyboard, DeviceState::Disabled).await;
    reconcile(&registry, &contacts).await;
    assert!(!attached(keyboard));
}
