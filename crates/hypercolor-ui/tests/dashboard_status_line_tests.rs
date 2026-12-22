//! The dashboard status line's health dot and value labels.

use hypercolor_ui::pages::dashboard::header::{
    DaemonHealth, HealthTone, StatusValue, daemon_health, device_count_label, device_count_title,
    fps_label, separator_class,
};
use hypercolor_ui::pages::dashboard::rig::DeviceTally;
use hypercolor_ui::ws::messages::ConnectionState;

#[test]
fn a_connected_daemon_is_running() {
    let health = daemon_health(ConnectionState::Connected, false);
    assert_eq!(health, DaemonHealth::Running);
    assert_eq!(health.label(), "Running");
    assert_eq!(health.tone(), HealthTone::Success);
}

#[test]
fn paused_output_warns() {
    let health = daemon_health(ConnectionState::Connected, true);
    assert_eq!(health, DaemonHealth::Paused);
    assert_eq!(health.tone(), HealthTone::Warning);
}

#[test]
fn the_socket_decides_before_the_pause() {
    for paused in [false, true] {
        assert_eq!(
            daemon_health(ConnectionState::Connecting, paused),
            DaemonHealth::Connecting
        );
        for state in [ConnectionState::Disconnected, ConnectionState::Error] {
            let health = daemon_health(state, paused);
            assert_eq!(health, DaemonHealth::Offline);
            assert_eq!(health.tone(), HealthTone::Error);
        }
    }
    assert_eq!(DaemonHealth::Connecting.tone(), HealthTone::Warning);
}

fn tally(connected: usize, in_use: usize) -> DeviceTally {
    DeviceTally { connected, in_use }
}

#[test]
fn the_device_count_says_when_some_are_not_connected() {
    assert_eq!(device_count_label(tally(1, 1)), "1 device");
    assert_eq!(device_count_label(tally(23, 23)), "23 devices");
    assert_eq!(device_count_label(tally(0, 0)), "0 devices");
    assert_eq!(device_count_label(tally(24, 27)), "24 of 27 devices");
    assert_eq!(device_count_label(tally(0, 1)), "0 of 1 device");
    assert_eq!(
        device_count_title(tally(24, 27)),
        "24 connected, 3 not connected. Open Devices"
    );
    assert_eq!(
        device_count_title(tally(24, 24)),
        "24 connected. Open Devices"
    );
}

#[test]
fn the_frame_rate_reads_as_a_whole_number() {
    assert_eq!(fps_label(60.0), "60 fps");
    assert_eq!(fps_label(59.6), "60 fps");
}

#[test]
fn the_first_value_shown_drops_its_separator_with_the_word_on_phones() {
    let all = [StatusValue::Uptime, StatusValue::Devices, StatusValue::Fps];
    assert!(separator_class(StatusValue::Uptime, &all).contains("max-md:hidden"));
    assert!(!separator_class(StatusValue::Devices, &all).contains("max-md:hidden"));
    assert!(!separator_class(StatusValue::Fps, &all).contains("max-md:hidden"));

    // Before the uptime lands, the device count leads the line.
    let no_uptime = [StatusValue::Devices, StatusValue::Fps];
    assert!(separator_class(StatusValue::Devices, &no_uptime).contains("max-md:hidden"));
    assert!(!separator_class(StatusValue::Fps, &no_uptime).contains("max-md:hidden"));
}

#[test]
fn wider_screens_keep_every_separator() {
    // Only the phone breakpoint hides a separator; the health word shows
    // above it, so each value keeps the dot that sets it apart.
    let all = [StatusValue::Uptime, StatusValue::Devices, StatusValue::Fps];
    for value in all {
        let class = separator_class(value, &all);
        assert!(
            class
                .split_whitespace()
                .all(|token| token == "text-edge-strong" || token.starts_with("max-md:")),
            "{class}"
        );
    }
}
