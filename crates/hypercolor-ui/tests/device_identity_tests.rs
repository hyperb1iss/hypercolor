//! Names, summaries, and groups of the Devices page.

use hypercolor_ui::api::{DeviceMetrics, DeviceSummary};
use hypercolor_ui::components::device_card::identity::{
    DeviceEntry, DeviceGroup, Remedy, SceneOutput, can_identify, device_titles, grouped_entries,
    kind_summary, offline_device_name, plain_name, standing, updates_failing,
};
use hypercolor_ui::components::device_card::{DeviceClass, classify_device};
use serde_json::{Value, json};

/// A connected device, with `changes` laid over it.
fn device(id: &str, name: &str, changes: Value) -> DeviceSummary {
    let mut summary = json!({
        "id": id, "layout_device_id": format!("layout-{id}"), "name": name,
        "origin": {
            "driver_id": "fixture", "backend_id": "usb", "transport": "usb",
            "protocol_id": "fixture/test",
        },
        "presentation": { "label": "Fixture" },
        "status": "connected", "brightness": 100, "total_leds": 40,
        "connection": { "transport": "usb" },
        "segments": [segment("main", 40, Value::Null)],
    });
    let (Some(summary_map), Some(changes)) = (summary.as_object_mut(), changes.as_object()) else {
        panic!("fixtures are objects");
    };
    summary_map.extend(changes.clone());
    serde_json::from_value(summary).expect("valid device fixture")
}

fn segment(id: &str, leds: u32, topology: Value) -> Value {
    json!({
        "id": id, "name": id, "led_count": leds,
        "topology": "strip", "topology_hint": topology,
    })
}

fn screen(id: &str, name: &str, address: &str) -> DeviceSummary {
    let round = json!({ "type": "display", "width": 480, "height": 480, "circular": true });
    device(
        id,
        name,
        json!({
            "total_leds": 0,
            "connection": { "transport": "usb", "label": address },
            "segments": [segment("display", 0, round)],
        }),
    )
}

fn entry(device: DeviceSummary, title: &str, zones: Option<Vec<String>>) -> DeviceEntry {
    let mut titles = device_titles(std::slice::from_ref(&device), &[]);
    let mut named = titles.remove(&device.id).expect("every device is titled");
    named.title = title.to_owned();
    DeviceEntry {
        title: named,
        standing: standing(&device),
        brand: Some("Lian Li".to_owned()),
        zones,
        device,
    }
}

#[test]
fn a_name_drops_the_address_and_keeps_the_rest() {
    let dram = device(
        "a",
        "ASUS Aura DRAM (SMBus 0x71)",
        json!({ "connection": { "transport": "smbus", "label": "/dev/i2c-6 0x71" } }),
    );
    assert_eq!(plain_name(&dram.name, &dram.connection), "ASUS Aura DRAM");

    let board = device("b", "ASUS Aura Motherboard (Gen 3)", json!({}));
    assert_eq!(
        plain_name(&board.name, &board.connection),
        "ASUS Aura Motherboard (Gen 3)"
    );

    let panel = device(
        "c",
        "Nanoleaf ip:10.0.0.6",
        json!({ "connection": { "transport": "network", "ip": "10.0.0.6" } }),
    );
    assert_eq!(plain_name(&panel.name, &panel.connection), "Nanoleaf");
}

#[test]
fn twins_borrow_the_names_a_person_gave_them() {
    let devices = [
        screen("a", "TL Wireless LCD", "1-3"),
        screen("b", "TL Wireless LCD", "1-1"),
        device("k", "Keyboard", json!({})),
    ];
    let outputs = [
        SceneOutput {
            layout_device_id: "layout-a",
            name: "TL LCD 1",
        },
        SceneOutput {
            layout_device_id: "layout-b",
            name: "TL LCD 2",
        },
    ];
    let titles = device_titles(&devices, &outputs);
    assert_eq!(titles["a"].title, "TL LCD 1");
    assert_eq!(titles["a"].product.as_deref(), Some("TL Wireless LCD"));
    assert_eq!(titles["a"].twins, 2);
    assert_eq!(titles["b"].title, "TL LCD 2");
    assert_eq!(titles["k"].title, "Keyboard");
    assert_eq!(titles["k"].product, None);
}

#[test]
fn twins_without_good_names_are_numbered_by_address() {
    let ram = |id: &str, address: &str| {
        device(
            id,
            &format!("DRAM ({address})"),
            json!({ "connection": { "transport": "smbus", "label": format!("bus {address}") } }),
        )
    };
    let devices = [ram("late", "0x73"), ram("early", "0x71")];
    // Outputs named after the address say no more than the driver did.
    let outputs = [
        SceneOutput {
            layout_device_id: "layout-late",
            name: "Stick 0x73",
        },
        SceneOutput {
            layout_device_id: "layout-early",
            name: "Stick 0x71",
        },
    ];
    let titles = device_titles(&devices, &outputs);
    assert_eq!(titles["early"].title, "DRAM 1");
    assert_eq!(titles["late"].title, "DRAM 2");

    // One twin named and one not: both are numbered.
    let half = [SceneOutput {
        layout_device_id: "layout-late",
        name: "Rear stick",
    }];
    assert_eq!(device_titles(&devices, &half)["late"].title, "DRAM 2");
}

#[test]
fn the_summary_says_what_the_device_is() {
    assert_eq!(
        kind_summary(&screen("a", "LCD", "1-1")),
        "Round screen \u{b7} 480 \u{d7} 480"
    );
    assert_eq!(kind_summary(&device("b", "Ring", json!({}))), "40 LEDs");

    let channels = json!({
        "total_leds": 5348,
        "segments": [segment("one", 5000, Value::Null), segment("two", 348, Value::Null)],
    });
    let hub = device("c", "Fan Hub", channels.clone());
    assert_eq!(kind_summary(&hub), "Hub \u{b7} 5,348 LEDs");
    let unknown = device("c", "Nollie 32", channels);
    assert_eq!(kind_summary(&unknown), "2 channels \u{b7} 5,348 LEDs");

    let bulbs = device(
        "d",
        "Bulbs",
        json!({
            "total_leds": 2,
            "segments": [segment("one", 1, Value::Null), segment("two", 1, Value::Null)],
        }),
    );
    assert_eq!(kind_summary(&bulbs), "2 lights");

    // A screen with lights of its own says "Screen" once, and a device of
    // another kind that carries one says so.
    let lit_screen = |name: &str| {
        let panel = json!({ "type": "display", "width": 400, "height": 400, "circular": true });
        device(
            "e",
            name,
            json!({
                "total_leds": 26,
                "segments": [segment("ring", 26, Value::Null), segment("panel", 0, panel)],
            }),
        )
    };
    assert_eq!(
        kind_summary(&lit_screen("TL LCD Fan")),
        "Screen \u{b7} 26 LEDs"
    );
    assert_eq!(
        kind_summary(&lit_screen("Fan Hub")),
        "Hub \u{b7} 26 LEDs \u{b7} screen"
    );

    let empty = device("e", "New", json!({ "total_leds": 0, "segments": [] }));
    assert_eq!(kind_summary(&empty), "No lights found yet");
}

#[test]
fn a_kind_is_read_from_whole_words_and_most_of_the_lights() {
    let key_grid = |leds| {
        segment(
            "backlight",
            leds,
            json!({ "type": "matrix", "rows": 6, "cols": 20 }),
        )
    };
    let board = device(
        "a",
        "Huntsman V2",
        json!({ "total_leds": 120, "segments": [key_grid(120)] }),
    );
    assert_eq!(classify_device(&board), DeviceClass::Keyboard);

    // A lit power cable is the same grid on a controller of long strips.
    let controller = device(
        "b",
        "Nollie 32",
        json!({
            "total_leds": 632,
            "segments": [segment("one", 512, Value::Null), key_grid(120)],
        }),
    );
    assert_eq!(classify_device(&controller), DeviceClass::Other);

    let named = |name| classify_device(&device("c", name, json!({})));
    assert_eq!(named("Desk Light"), DeviceClass::SmartLight);
    assert_eq!(named("Lightpad Block M"), DeviceClass::Other);
    assert_eq!(named("QuadCast Microphone"), DeviceClass::Audio);
    assert_eq!(named("Dynamic Ring"), DeviceClass::Other);
}

#[test]
fn a_state_says_what_to_do_about_it() {
    let unpaired = device(
        "a",
        "Panels",
        json!({
            "status": "known",
            "auth": { "state": "required", "can_pair": true },
        }),
    );
    let state = standing(&unpaired);
    assert_eq!(state.group, DeviceGroup::Attention);
    assert_eq!(state.remedy, Some(Remedy::Pair));

    let off = standing(&device("b", "Strip", json!({ "status": "disabled" })));
    assert_eq!(off.group, DeviceGroup::Off);
    assert_eq!(off.remedy, Some(Remedy::TurnOn));

    let away = standing(&device("c", "Strip", json!({ "status": "reconnecting" })));
    assert_eq!(away.group, DeviceGroup::Away);
    assert!(away.help.is_some());

    let fine = standing(&device("d", "Strip", json!({ "status": "active" })));
    assert_eq!(fine.group, DeviceGroup::Connected);
    assert_eq!(fine.help, None);
}

#[test]
fn only_a_connected_device_with_lights_can_flash() {
    assert!(can_identify(&device("a", "Strip", json!({}))));
    assert!(!can_identify(&screen("b", "LCD", "1-1")));
    assert!(!can_identify(&device(
        "c",
        "Strip",
        json!({ "status": "known" })
    )));
}

#[test]
fn an_idle_device_is_not_failing() {
    let idle = DeviceMetrics {
        fps_queued: 30.0,
        ..DeviceMetrics::default()
    };
    assert!(!updates_failing(&idle));
    assert!(!updates_failing(&DeviceMetrics {
        errors_total: 12,
        last_transport_failed_sequence: 8,
        last_transport_completed_sequence: 9,
        ..idle.clone()
    }));
    assert!(updates_failing(&DeviceMetrics {
        last_transport_failed_sequence: 9,
        last_transport_completed_sequence: 8,
        ..idle
    }));
}

#[test]
fn groups_come_in_order_and_empty_ones_do_not_come() {
    let entries = vec![
        entry(
            device("a", "x", json!({ "status": "known" })),
            "Desk lamp",
            None,
        ),
        entry(device("b", "x", json!({})), "Fan 10", None),
        entry(device("c", "x", json!({})), "Fan 2", None),
        entry(
            device(
                "d",
                "x",
                json!({ "auth": { "state": "required", "can_pair": true } }),
            ),
            "Panels",
            None,
        ),
    ];
    let groups = grouped_entries(entries)
        .into_iter()
        .map(|(group, entries)| {
            let titles = entries
                .into_iter()
                .map(|entry| entry.title.title)
                .collect::<Vec<_>>();
            (group, titles)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        groups,
        vec![
            (DeviceGroup::Attention, vec!["Panels".to_owned()]),
            (
                DeviceGroup::Connected,
                vec!["Fan 2".to_owned(), "Fan 10".to_owned()]
            ),
            (DeviceGroup::Away, vec!["Desk lamp".to_owned()]),
        ]
    );
}

#[test]
fn search_reads_what_the_page_says_and_the_address() {
    let fan = entry(
        device(
            "a",
            "Uni Fan",
            json!({ "connection": { "transport": "network", "ip": "10.0.0.9" } }),
        ),
        "Front fans",
        Some(vec!["Case".to_owned()]),
    );
    for query in ["", "front", "lian FAN", "case", "10.0.0.9", "40 leds"] {
        assert!(fan.matches(query), "{query:?} finds it");
    }
    assert!(!fan.matches("front keyboard"));
}

#[test]
fn a_device_no_zone_holds_is_unplaced_once_the_scene_is_known() {
    let strip = || device("a", "Strip", json!({}));
    assert!(entry(strip(), "Strip", Some(Vec::new())).is_unplaced());
    assert!(!entry(strip(), "Strip", None).is_unplaced());
    let held = entry(
        strip(),
        "Strip",
        Some(vec!["Case".to_owned(), "Desk".to_owned()]),
    );
    assert!(!held.is_unplaced());
    assert_eq!(held.zone_phrase().as_deref(), Some("Case and Desk"));
    // A screen shows its own face and plays without a zone.
    assert!(!entry(screen("b", "LCD", "1-1"), "LCD", Some(Vec::new())).is_unplaced());
}

#[test]
fn a_numbered_twin_never_takes_another_device_s_name() {
    let strip = |id: &str, name: &str, address: &str| {
        device(
            id,
            name,
            json!({ "connection": { "transport": "network", "ip": address } }),
        )
    };
    let devices = [
        strip("a", "WLED", "10.0.0.1"),
        strip("b", "WLED", "10.0.0.2"),
        strip("c", "wled 2", "10.0.0.3"),
    ];
    let titles = device_titles(&devices, &[]);
    let title = |id: &str| titles[id].title.as_str();
    assert_eq!(title("c"), "wled 2");
    assert_eq!(title("a"), "WLED 1");
    assert_eq!(title("b"), "WLED 3");
}

#[test]
fn an_offline_device_is_named_by_its_saved_outputs() {
    let name = |id: &str, outputs: &[(&'static str, Option<&'static str>)]| {
        offline_device_name(id, outputs.iter().copied())
    };

    // One output: its name is the device's, or the one somebody gave it.
    assert_eq!(name("wiz:a1", &[("Hall lamp", Some("Main"))]), "Hall lamp");
    // Generated names lead with the device, from the daemon or from here.
    assert_eq!(
        name("lianli:hub", &[("SL Hub: Fan 1", Some("Fan 1"))]),
        "SL Hub"
    );
    assert_eq!(
        name(
            "lianli:hub",
            &[
                ("SL Hub \u{b7} Top", Some("Fan 1")),
                ("SL Hub \u{b7} Rear", Some("Fan 2")),
            ]
        ),
        "SL Hub"
    );
    // A chosen name that only looks generated is left whole.
    assert_eq!(
        name("wled:desk", &[("Desk \u{b7} Left", Some("Main"))]),
        "Desk \u{b7} Left"
    );
}

#[test]
fn outputs_that_do_not_name_their_offline_device_follow_its_brand() {
    let name = |id: &str, outputs: &[(&'static str, Option<&'static str>)]| {
        offline_device_name(id, outputs.iter().copied())
    };

    assert_eq!(
        name("prismrgb:1", &[("Channel 1", Some("Channel 1"))]),
        "PrismRGB: Channel 1"
    );
    assert_eq!(
        name(
            "prismrgb:1",
            &[
                ("Front fan", Some("ch1")),
                ("Rear fan", Some("ch2")),
                ("Strimer", Some("ch3")),
            ]
        ),
        "PrismRGB: Front fan and 2 more"
    );
    // The driver's own name covers brands the vendor registry has never
    // heard of, and boards whose driver is named for a chip.
    assert_eq!(name("adalight:tty", &[]), "Adalight");
    assert_eq!(name("ite:board", &[(" ", None)]), "Gigabyte");
    assert_eq!(name("", &[]), "Device");
}
