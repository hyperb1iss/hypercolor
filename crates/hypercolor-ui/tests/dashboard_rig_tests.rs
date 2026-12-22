//! What the dashboard says about the devices.

use hypercolor_ui::pages::dashboard::rig::{
    DeviceStanding, DeviceTally, device_tally, devices_apart,
};

#[test]
fn a_device_known_from_before_is_not_connected() {
    assert_eq!(DeviceStanding::of("known"), DeviceStanding::NotConnected);
    assert_eq!(DeviceStanding::of("connected"), DeviceStanding::Connected);
    assert_eq!(DeviceStanding::of("active"), DeviceStanding::Connected);
    assert_eq!(
        DeviceStanding::of("reconnecting"),
        DeviceStanding::Reconnecting
    );
    assert_eq!(DeviceStanding::of("disabled"), DeviceStanding::TurnedOff);
    // A word from a newer daemon never reads as a working device.
    assert_eq!(
        DeviceStanding::of("hibernating"),
        DeviceStanding::NotConnected
    );
}

#[test]
fn the_tally_leaves_out_devices_turned_off_by_hand() {
    let statuses = ["connected", "active", "known", "reconnecting", "disabled"];
    assert_eq!(
        device_tally(statuses),
        DeviceTally {
            connected: 2,
            in_use: 4
        }
    );
    assert_eq!(device_tally([]), DeviceTally::default());
}

#[test]
fn only_devices_that_want_a_look_are_named() {
    let apart = devices_apart([
        ("Keyboard", "active"),
        ("Hue Bridge", "known"),
        ("Strip", "reconnecting"),
        ("Fans", "known"),
    ]);
    assert_eq!(
        apart,
        [
            (DeviceStanding::Reconnecting, vec!["Strip".to_owned()]),
            (
                DeviceStanding::NotConnected,
                vec!["Hue Bridge".to_owned(), "Fans".to_owned()]
            ),
        ]
    );
}
