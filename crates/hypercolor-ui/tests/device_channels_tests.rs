//! Names, order, and use of a device's channels.

use hypercolor_types::attachment::ComponentSlot;
use hypercolor_ui::api::{ComponentBindingSummary, DeviceSummary};
use hypercolor_ui::components::attachment_panel::channels::{
    component_name, device_channels, layout_channel_names, shown_first, tidy_channel_name,
};
use serde_json::json;

fn device(class: &str, segments: &[(&str, u32)]) -> DeviceSummary {
    let segments = segments
        .iter()
        .map(|(id, leds)| json!({ "id": id, "name": id, "led_count": leds, "topology": "strip" }))
        .collect::<Vec<_>>();
    serde_json::from_value(json!({
        "id": "hub", "layout_device_id": "usb:hub", "name": "Hub",
        "origin": {
            "driver_id": "fixture", "backend_id": "usb", "transport": "usb",
            "protocol_id": "fixture/test",
        },
        "presentation": { "label": "Fixture", "default_device_class": class },
        "status": "connected", "brightness": 100, "total_leds": 100, "segments": segments,
    }))
    .expect("valid device fixture")
}

fn slot(id: &str, led_count: u32) -> ComponentSlot {
    ComponentSlot {
        id: id.to_owned(),
        name: id.to_owned(),
        led_start: 0,
        led_count,
        suggested_categories: Vec::new(),
        allowed_templates: Vec::new(),
        allow_custom: true,
    }
}

fn binding(slot_id: &str, instances: u32) -> ComponentBindingSummary {
    ComponentBindingSummary {
        slot_id: slot_id.to_owned(),
        template_id: "fan".to_owned(),
        template_name: "Fan".to_owned(),
        name: None,
        enabled: true,
        instances,
        led_offset: 0,
        effective_led_count: 16 * instances,
    }
}

#[test]
fn a_controller_with_one_output_still_says_what_is_plugged_in() {
    // WLED calls its only output "Main", and so does a hand-configured
    // pixel controller.
    for class in ["controller", "hub"] {
        let channels = device_channels(&device(class, &[("Main", 144)]), &[slot("Main", 144)], &[]);
        assert_eq!(channels.len(), 1, "{class}");
        assert!(channels[0].takes_components, "{class}");
    }
}

#[test]
fn a_serial_number_is_not_part_of_a_channel_name() {
    assert_eq!(
        tidy_channel_name("iCUE LINK H-Series AIO (0242EC0E0018B364036A7A0100)"),
        "iCUE LINK H-Series AIO"
    );
    assert_eq!(tidy_channel_name("Header 1 (5V)"), "Header 1 (5V)");
}

#[test]
fn a_component_name_drops_the_count_shown_beside_it() {
    assert_eq!(component_name("GPU Light Bar - 10 LED"), "GPU Light Bar");
    assert_eq!(
        component_name("Strimer - Dual 8 Pin"),
        "Strimer - Dual 8 Pin"
    );
}

#[test]
fn a_controller_takes_components_and_a_keyboard_does_not() {
    let hub = device("controller", &[("one", 60), ("two", 60)]);
    let channels = device_channels(
        &hub,
        &[slot("one", 60), slot("two", 60)],
        &[binding("two", 3)],
    );
    assert!(channels.iter().all(|channel| channel.takes_components));
    assert_eq!(channels[0].components, 0);
    assert_eq!(channels[1].components, 3);
    assert_eq!(channels[1].segment_id.as_deref(), Some("two"));

    // One built-in part is the keyboard itself.
    let keyboard = device("keyboard", &[("keys", 100)]);
    assert!(device_channels(&keyboard, &[slot("keys", 100)], &[]).is_empty());

    // So is the one part of a mouse whose driver does not say it is one.
    let mut mouse = device("other", &[("Main", 11)]);
    mouse.name = "Basilisk V3".to_owned();
    assert!(device_channels(&mouse, &[slot("Main", 11)], &[]).is_empty());

    // A screen has no light to wire.
    let lcd = device("display", &[]);
    assert!(device_channels(&lcd, &[slot("display", 0)], &[]).is_empty());
}

#[test]
fn a_long_list_leads_with_the_channels_in_use() {
    let ids = (0..10).map(|n| format!("c{n}")).collect::<Vec<_>>();
    let segments = ids.iter().map(|id| (id.as_str(), 60)).collect::<Vec<_>>();
    let hub = device("controller", &segments);
    let slots = ids.iter().map(|id| slot(id, 60)).collect::<Vec<_>>();

    let used = shown_first(&device_channels(&hub, &slots, &[binding("c7", 1)]));
    assert_eq!(used.iter().filter(|shown| **shown).count(), 1);
    assert!(used[7]);

    let unused = shown_first(&device_channels(&hub, &slots, &[]));
    assert_eq!(unused.iter().filter(|shown| **shown).count(), 6);
    assert!(unused[0] && !unused[9]);

    let short = shown_first(&device_channels(&hub, &slots[..3], &[binding("c1", 1)]));
    assert_eq!(short, vec![true; 3]);
}

#[test]
fn channels_take_the_names_the_layout_gives_them() {
    let output = |name: &str, zone: &str, attachment: serde_json::Value| {
        json!({
            "id": name, "name": name, "device_id": "usb:hub", "zone_name": zone,
            "position": { "x": 0.5, "y": 0.5 }, "size": { "x": 0.2, "y": 0.2 },
            "rotation": 0.0, "orientation": null,
            "topology": { "type": "strip", "count": 10, "direction": "left_to_right" },
            "sampling_mode": null, "edge_behavior": null, "shape": null, "shape_preset": null,
            "attachment": attachment,
        })
    };
    let outputs: Vec<hypercolor_types::spatial::Output> = serde_json::from_value(json!([
        output("Hub \u{b7} Pump", "one", serde_json::Value::Null),
        output("Radiator", "two", serde_json::Value::Null),
        output(
            "Front fan",
            "three",
            json!({ "template_id": "fan", "slot_id": "three", "instance": 0 })
        ),
        output("Hubcap ring", "four", serde_json::Value::Null),
        output("Hub", "five", serde_json::Value::Null),
    ]))
    .expect("valid outputs");
    let names = layout_channel_names(&outputs, "usb:hub", "Hub");
    assert_eq!(names.get("one").map(String::as_str), Some("Pump"));
    assert_eq!(names.get("two").map(String::as_str), Some("Radiator"));
    // Named for the fan on the channel, not for the channel.
    assert!(!names.contains_key("three"));
    // Only a separator says that the device's name was put in front.
    assert_eq!(names.get("four").map(String::as_str), Some("Hubcap ring"));
    assert!(!names.contains_key("five"));
}
