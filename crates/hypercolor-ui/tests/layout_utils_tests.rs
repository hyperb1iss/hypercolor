use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, OutputComponent, SamplingMode,
    SpatialLayout, ZoneShape,
};
use hypercolor_ui::{api, channel_names, layout_geometry, layout_utils};
use std::collections::HashMap;

fn ring_zone(
    id: &str,
    name: &str,
    device_id: &str,
    zone_name: Option<&str>,
    display_order: i32,
    attachment: Option<OutputComponent>,
) -> Output {
    Output {
        id: id.to_owned(),
        name: name.to_owned(),
        device_id: device_id.to_owned(),
        zone_name: zone_name.map(str::to_owned),
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.12, 0.12),
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Ring {
            count: 20,
            start_angle: 0.0,
            direction: hypercolor_types::spatial::Winding::Clockwise,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: Some(ZoneShape::Ring),
        shape_preset: None,
        display_order,
        attachment,
        brightness: None,
    }
}

fn sample_zone_summary(id: &str, name: &str, led_count: u32) -> api::SegmentSummary {
    api::SegmentSummary {
        id: id.to_owned(),
        name: name.to_owned(),
        led_count,
        topology: "ring".to_owned(),
        topology_hint: Some(api::SegmentTopologySummary::Ring { count: led_count }),
        layout_hint: None,
    }
}

fn sample_device_summary(name: &str, segments: Vec<api::SegmentSummary>) -> api::DeviceSummary {
    api::DeviceSummary {
        id: "physical:prism8".to_owned(),
        layout_device_id: "usb:prism8:test".to_owned(),
        name: name.to_owned(),
        origin: hypercolor_types::device::DeviceOrigin::new(
            "fixture-driver",
            "test",
            hypercolor_types::device::DriverTransportKind::Usb,
        ),
        presentation: hypercolor_types::device::DriverPresentation {
            label: "Fixture Driver".to_owned(),
            short_label: Some("Fixture".to_owned()),
            accent_rgb: Some([128, 255, 234]),
            secondary_rgb: Some([255, 106, 193]),
            icon: None,
            default_device_class: Some(hypercolor_types::device::DeviceClassHint::Controller),
        },
        status: "connected".to_owned(),
        brightness: 100,
        display_rotation: None,
        firmware_version: None,
        connection: api::DeviceConnectionSummary {
            transport: "usb".to_owned(),
            label: None,
            endpoint: None,
            ip: None,
            hostname: None,
        },
        total_leds: 20,
        auth: None,
        segments,
        attachments: None,
        bridge: None,
        experimental: false,
    }
}

fn sample_attachment_profile(name: Option<&str>) -> api::DeviceComponentsResponse {
    api::DeviceComponentsResponse {
        device_id: "physical:prism8".to_owned(),
        device_name: "Prism 8".to_owned(),
        slots: vec![hypercolor_types::attachment::ComponentSlot {
            id: "channel-1".to_owned(),
            name: "Channel 1".to_owned(),
            led_start: 0,
            led_count: 20,
            suggested_categories: Vec::new(),
            allowed_templates: Vec::new(),
            allow_custom: true,
        }],
        bindings: vec![api::ComponentBindingSummary {
            slot_id: "channel-1".to_owned(),
            template_id: "fan-template-1".to_owned(),
            template_name: "Halo Ring".to_owned(),
            name: name.map(str::to_owned),
            enabled: true,
            instances: 1,
            led_offset: 0,
            effective_led_count: 20,
        }],
        suggested_zones: Vec::new(),
    }
}

fn prism_attachment_layout() -> SpatialLayout {
    SpatialLayout {
        id: "layout".to_owned(),
        name: "Layout".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![
            ring_zone(
                "source-channel-1",
                "Prism 8 · Channel 1",
                "usb:prism8:test",
                Some("Channel 1"),
                0,
                None,
            ),
            ring_zone(
                "front-fan-1",
                "Front Fan 1",
                "usb:prism8:test",
                Some("channel-1"),
                1,
                Some(OutputComponent {
                    template_id: "fan-template-1".to_owned(),
                    slot_id: "channel-1".to_owned(),
                    instance: 0,
                    led_start: Some(0),
                    led_count: Some(20),
                    led_mapping: None,
                }),
            ),
            ring_zone(
                "front-fan-2",
                "Front Fan 2",
                "usb:prism8:test",
                Some("channel-1"),
                2,
                Some(OutputComponent {
                    template_id: "fan-template-2".to_owned(),
                    slot_id: "channel-1".to_owned(),
                    instance: 1,
                    led_start: Some(20),
                    led_count: Some(20),
                    led_mapping: None,
                }),
            ),
        ],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn prism_seeded_attachment_layout() -> layout_geometry::SeededAttachmentLayout {
    layout_geometry::SeededAttachmentLayout {
        zones: vec![
            ring_zone(
                "front-fan-1",
                "Front Fan 1",
                "usb:prism8:test",
                Some("channel-1"),
                1,
                Some(OutputComponent {
                    template_id: "fan-template-1".to_owned(),
                    slot_id: "channel-1".to_owned(),
                    instance: 0,
                    led_start: Some(0),
                    led_count: Some(20),
                    led_mapping: None,
                }),
            ),
            ring_zone(
                "front-fan-2",
                "Front Fan 2",
                "usb:prism8:test",
                Some("channel-1"),
                2,
                Some(OutputComponent {
                    template_id: "fan-template-2".to_owned(),
                    slot_id: "channel-1".to_owned(),
                    instance: 1,
                    led_start: Some(20),
                    led_count: Some(20),
                    led_mapping: None,
                }),
            ),
        ],
    }
}

#[test]
fn zone_name_slot_alias_matching_is_symmetric() {
    assert!(layout_utils::channel_name_matches_slot_alias(
        Some("channel-1"),
        Some("Channel 1"),
    ));
    assert!(layout_utils::channel_name_matches_slot_alias(
        Some("Channel 1"),
        Some("channel-1"),
    ));
    assert!(layout_utils::channel_name_matches_slot_alias(
        Some("channel-01"),
        Some("Channel 1"),
    ));
    assert!(layout_utils::channel_name_matches_slot_alias(
        Some("gpu_strimer"),
        Some("GPU Strimer"),
    ));
    assert!(!layout_utils::channel_name_matches_slot_alias(
        Some("channel-1"),
        Some("Channel 2"),
    ));
}

#[test]
fn attachment_binding_slot_alias_matches_generated_zone_ids_and_names() {
    assert!(layout_utils::attachment_binding_matches_slot_alias(
        "gpu-strimer",
        [Some("zone_1"), Some("GPU Strimer")],
    ));
    assert!(layout_utils::attachment_binding_matches_slot_alias(
        "channel-1",
        [Some("channel-1"), None],
    ));
    assert!(!layout_utils::attachment_binding_matches_slot_alias(
        "atx-strimer",
        [Some("zone_1"), Some("GPU Strimer")],
    ));
    assert!(!layout_utils::attachment_binding_matches_slot_alias(
        "channel-1",
        [None, None],
    ));
}

#[test]
fn apply_slot_display_names_to_seeded_attachment_layout_renames_matching_zones() {
    let mut seeded = prism_seeded_attachment_layout();
    let slot_display_names = HashMap::from([("channel-1".to_owned(), "Radiator".to_owned())]);

    layout_utils::apply_slot_display_names_to_seeded_attachment_layout(
        &mut seeded,
        "Prism 8",
        &slot_display_names,
    );

    assert_eq!(seeded.zones[0].name, "Radiator");
    assert_eq!(seeded.zones[0].zone_name.as_deref(), Some("channel-1"));
}

#[test]
fn sync_channel_display_name_in_layout_updates_slot_zone_name() {
    let mut layout = prism_attachment_layout();

    assert!(layout_utils::sync_channel_display_name_in_layout(
        &mut layout,
        "usb:prism8:test",
        "Prism 8",
        "channel-1",
        "Channel 1",
        "Channel 1",
        "Radiator",
    ));

    let source_zone = layout
        .zones
        .iter()
        .find(|zone| zone.id == "source-channel-1")
        .expect("source slot zone should exist");
    assert_eq!(source_zone.name, "Prism 8 · Radiator");
    assert_eq!(source_zone.zone_name.as_deref(), Some("Channel 1"));
    assert_eq!(layout.zones[1].name, "Front Fan 1");
}

#[test]
fn effective_zone_display_uses_physical_device_channel_override() {
    let zone = ring_zone(
        "source-channel-1",
        "Prism 8 · Channel 1",
        "usb:prism8:test",
        Some("Channel 1"),
        0,
        None,
    );
    let devices = vec![sample_device_summary(
        "Prism 8",
        vec![sample_zone_summary("channel-1", "Channel 1", 20)],
    )];
    // Persist a channel display-name override the same way the settings UI does.
    channel_names::save_channel_name("physical:prism8", "channel-1", "Channel 1", "Radiator");

    let display = layout_utils::effective_zone_display(&zone, &devices, &HashMap::new());

    assert_eq!(display.label, "Prism 8 · Radiator");
    assert_eq!(display.default_label, "Prism 8 · Radiator");
    assert_eq!(
        display.identify_target,
        Some(layout_utils::OutputIdentifyTarget::Segment {
            device_id: "physical:prism8".to_owned(),
            segment: "channel-1".to_owned(),
        })
    );
}

#[test]
fn effective_zone_display_uses_attachment_binding_override() {
    let zone = ring_zone(
        "front-fan-1",
        "Halo Ring",
        "usb:prism8:test",
        Some("channel-1"),
        1,
        Some(OutputComponent {
            template_id: "fan-template-1".to_owned(),
            slot_id: "channel-1".to_owned(),
            instance: 0,
            led_start: Some(0),
            led_count: Some(20),
            led_mapping: None,
        }),
    );
    let devices = vec![sample_device_summary(
        "Prism 8",
        vec![sample_zone_summary("channel-1", "Channel 1", 20)],
    )];
    let attachment_profiles = HashMap::from([(
        "usb:prism8:test".to_owned(),
        sample_attachment_profile(Some("Front Fan")),
    )]);

    let display = layout_utils::effective_zone_display(&zone, &devices, &attachment_profiles);

    assert_eq!(display.label, "Front Fan");
    assert_eq!(display.default_label, "Front Fan");
    assert_eq!(
        display.identify_target,
        Some(layout_utils::OutputIdentifyTarget::Attachment {
            device_id: "physical:prism8".to_owned(),
            slot_id: "channel-1".to_owned(),
            binding_index: Some(0),
            instance: Some(0),
        })
    );
}

#[test]
fn sync_device_display_name_in_layout_updates_plain_and_prefixed_defaults() {
    let mut layout = SpatialLayout {
        id: "layout".to_owned(),
        name: "Layout".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones: vec![
            ring_zone("single", "Prism 8", "usb:prism8:test", None, 0, None),
            ring_zone(
                "slot",
                "Prism 8 · Channel 1",
                "usb:prism8:test",
                Some("Channel 1"),
                1,
                None,
            ),
            ring_zone(
                "custom",
                "Top Radiator",
                "usb:prism8:test",
                Some("Channel 2"),
                2,
                None,
            ),
        ],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };

    assert!(layout_utils::sync_device_display_name_in_layout(
        &mut layout,
        "usb:prism8:test",
        "Prism 8",
        "Aurora Hub",
    ));

    assert_eq!(layout.zones[0].name, "Aurora Hub");
    assert_eq!(layout.zones[1].name, "Aurora Hub · Channel 1");
    assert_eq!(layout.zones[2].name, "Top Radiator");
}

#[test]
fn a_display_output_reports_its_resolution_and_an_led_output_none() {
    let mut lcd = ring_zone(
        "lcd",
        "TL LCD 2",
        "usb:prism8:test",
        Some("Display"),
        0,
        None,
    );
    lcd.topology = LedTopology::Matrix {
        width: 400,
        height: 400,
        serpentine: false,
        start_corner: hypercolor_types::spatial::Corner::TopLeft,
    };
    let fan = ring_zone("fan", "Fan", "usb:prism8:test", Some("Channel 1"), 1, None);
    let devices = vec![sample_device_summary(
        "TL LCD",
        vec![
            api::SegmentSummary {
                id: "segment_0".to_owned(),
                name: "Display".to_owned(),
                led_count: 160_000,
                topology: "display".to_owned(),
                topology_hint: Some(api::SegmentTopologySummary::Display {
                    width: 400,
                    height: 400,
                    circular: true,
                }),
                layout_hint: None,
            },
            sample_zone_summary("channel-1", "Channel 1", 20),
        ],
    )];

    assert_eq!(
        layout_utils::display_resolution(&lcd, &devices),
        Some((400, 400))
    );
    assert_eq!(layout_utils::display_resolution(&fan, &devices), None);
    assert_eq!(layout_utils::display_resolution(&lcd, &[]), None);
}

fn plain_output(name: &str, channel: Option<&str>) -> Output {
    ring_zone("output", name, "usb:prism8:test", channel, 0, None)
}

fn panel_device() -> Vec<api::DeviceSummary> {
    vec![sample_device_summary(
        "Canvas 449E",
        vec![
            sample_zone_summary("segment_0", "Panel 22959", 1),
            sample_zone_summary("segment_1", "Panel 53948", 1),
        ],
    )]
}

#[test]
fn a_generated_output_name_takes_its_channel_row_from_the_rail() {
    let devices = panel_device();
    let rail = |name: &str| {
        layout_utils::rail_output_name(&plain_output(name, Some("Panel 22959")), &devices)
    };
    let row = Some(layout_utils::RailOutputName {
        name: "Panel 22959".to_owned(),
        card: Some("Canvas 449E".to_owned()),
    });

    // The daemon's auto layout wrote the device's name as it was then.
    assert_eq!(rail("Canvas-449E.local: Panel 22959"), row);
    assert_eq!(rail("Canvas 449E · Panel 22959"), row);
    assert_eq!(rail("Canvas 449E · panel 22959"), row);
    assert_eq!(rail("Panel 22959"), row);
}

#[test]
fn a_renamed_channel_reads_the_same_in_the_bar_as_on_the_rail() {
    let devices = panel_device();
    // The Devices page saves it under the channel's slot, not its segment.
    channel_names::save_channel_name("physical:prism8", "panel-22959", "Panel 22959", "Corner");

    let rail = layout_utils::rail_output_name(
        &plain_output("Canvas 449E: Panel 22959", Some("Panel 22959")),
        &devices,
    );

    assert_eq!(rail.map(|rail| rail.name).as_deref(), Some("Corner"));
    assert_eq!(
        channel_names::effective_channel_name(&devices[0], &devices[0].segments[0]),
        "Corner"
    );
}

#[test]
fn channels_that_share_a_slot_name_keep_their_own() {
    let device = sample_device_summary(
        "Hub",
        vec![
            sample_zone_summary("segment_0", "Fan", 20),
            sample_zone_summary("segment_1", "Fan", 20),
        ],
    );
    channel_names::save_channel_name("physical:prism8", "fan", "Fan", "Radiator");

    for channel in &device.segments {
        assert_eq!(
            channel_names::effective_channel_name(&device, channel),
            "Fan"
        );
    }
}

#[test]
fn a_single_channel_device_is_named_by_its_card() {
    let devices = vec![sample_device_summary(
        "Razer Basilisk V3",
        vec![sample_zone_summary("segment_0", "Main", 11)],
    )];
    let card = Some(layout_utils::RailOutputName {
        name: "Razer Basilisk V3".to_owned(),
        card: None,
    });

    for name in ["Razer Basilisk V3 · Main", "Razer Basilisk V3"] {
        assert_eq!(
            layout_utils::rail_output_name(&plain_output(name, Some("Main")), &devices),
            card,
            "{name}"
        );
    }
    assert!(!layout_utils::card_lists_channels(0));
    assert!(!layout_utils::card_lists_channels(1));
    assert!(layout_utils::card_lists_channels(2));
}

/// Whether a search for `query` finds an output of the panel device saved
/// under `name`.
fn search_finds(query: &str, name: &str) -> bool {
    let output = plain_output(name, Some("Panel 22959"));
    layout_utils::searched_output_names(&output, &panel_device(), query)
        .iter()
        .any(|name| name.to_lowercase().contains(query))
}

#[test]
fn a_search_finds_an_output_by_any_name_it_has() {
    assert!(search_finds("desk corner", "Desk corner"));
    // Somebody chose it, though it reads like a generated one.
    assert!(search_finds("desk corner", "Desk corner: Panel 22959"));
    assert!(search_finds("panel 22959", "Desk corner: Panel 22959"));
    // The device was called this when the output was named.
    assert!(search_finds("449e.local", "Canvas-449E.local: Panel 22959"));
}

/// Searching a device by name must not single out the outputs whose saved
/// names happen to repeat it.
#[test]
fn a_search_for_the_device_finds_none_of_its_outputs_by_that_name() {
    assert!(!search_finds("canvas", "Canvas 449E: Panel 22959"));
    assert!(!search_finds("canvas", "Canvas-449E.local: Panel 22959"));
    assert!(search_finds("canvas", "Behind the canvas"));
}

#[test]
fn a_chosen_output_name_is_not_replaced_by_the_rail() {
    let devices = panel_device();
    let rail = |output: &Output| layout_utils::rail_output_name(output, &devices);

    // Somebody named it; the rail's channel name says less.
    assert_eq!(
        rail(&plain_output("Desk corner", Some("Panel 22959"))),
        None
    );
    // Ends like the channel, but not behind a device prefix.
    assert_eq!(
        rail(&plain_output("Spare Panel 22959", Some("Panel 22959"))),
        None
    );
    assert_eq!(
        rail(&plain_output("A·Panel 22959", Some("Panel 22959"))),
        None
    );
    // A channel the device no longer reports has no row.
    assert_eq!(
        rail(&plain_output("Canvas 449E: Panel 7", Some("Panel 7"))),
        None
    );
    assert_eq!(rail(&plain_output("Canvas 449E", None)), None);
    // A component is named by its binding, not by a channel.
    let component = ring_zone(
        "fan",
        "Canvas 449E: Panel 22959",
        "usb:prism8:test",
        Some("Panel 22959"),
        0,
        Some(OutputComponent {
            template_id: "fan-template-1".to_owned(),
            slot_id: "segment_0".to_owned(),
            instance: 0,
            led_start: None,
            led_count: None,
            led_mapping: None,
        }),
    );
    assert_eq!(rail(&component), None);
    // No device, no rail.
    assert_eq!(
        layout_utils::rail_output_name(
            &plain_output("Canvas 449E: Panel 22959", Some("Panel 22959")),
            &[]
        ),
        None
    );
}

#[test]
fn a_rail_name_takes_the_title_the_pages_show() {
    let channel = layout_utils::RailOutputName {
        name: "Fan 1".to_owned(),
        card: Some("Hub".to_owned()),
    };
    let titled = channel.clone().titled(Some("Hub 2".to_owned()));
    assert_eq!(titled.name, "Fan 1");
    assert_eq!(titled.card.as_deref(), Some("Hub 2"));
    assert_eq!(channel.clone().titled(None), channel);

    let whole = layout_utils::RailOutputName {
        name: "TL LCD".to_owned(),
        card: None,
    };
    assert_eq!(whole.titled(Some("TL LCD 2".to_owned())).name, "TL LCD 2");
}
