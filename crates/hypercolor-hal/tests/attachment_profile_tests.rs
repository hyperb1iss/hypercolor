use hypercolor_hal::attachment_profile::effective_attachment_slots;
use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_types::attachment::ComponentBinding;
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceId, DeviceInfo,
    DeviceOrigin, DeviceTopologyHint, DriverTransportKind, SegmentInfo,
};

fn prism_s_info() -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "PrismRGB Prism S".to_owned(),
        vendor: "PrismRGB".to_owned(),
        family: DeviceFamily::new_static("prismrgb", "PrismRGB"),
        model: Some("prism_s".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("prismrgb", "usb", ConnectionType::Usb)
            .with_protocol_id("prismrgb/prism-s"),
        segments: vec![
            SegmentInfo {
                name: "ATX Strimer".to_owned(),
                led_count: 120,
                topology: DeviceTopologyHint::Matrix { rows: 6, cols: 20 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "GPU Strimer".to_owned(),
                led_count: 162,
                topology: DeviceTopologyHint::Matrix { rows: 6, cols: 27 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
        ],
        capabilities: DeviceCapabilities::default(),
        firmware_version: None,
    }
}

fn nollie32_info() -> DeviceInfo {
    DeviceInfo {
        id: DeviceId::new(),
        name: "Nollie 32".to_owned(),
        vendor: "Nollie".to_owned(),
        family: DeviceFamily::new_static("nollie", "Nollie"),
        model: Some("nollie_32".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("nollie", "usb", ConnectionType::Usb)
            .with_protocol_id("nollie/nollie-32"),
        segments: (1..=20)
            .map(|index| SegmentInfo {
                name: format!("Channel {index}"),
                led_count: 256,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Grb,
                layout_hint: None,
            })
            .collect(),
        capabilities: DeviceCapabilities::default(),
        firmware_version: None,
    }
}

fn nollie32_nos2_info() -> DeviceInfo {
    let mut info = nollie32_info();
    info.origin = DeviceOrigin::native("nollie", "usb", ConnectionType::Usb)
        .with_protocol_id("nollie/nollie-32-nos2");
    info
}

fn binding(slot_id: &str, template_id: &str) -> ComponentBinding {
    ComponentBinding {
        slot_id: slot_id.to_owned(),
        template_id: template_id.to_owned(),
        name: None,
        enabled: true,
        instances: 1,
        led_offset: 0,
    }
}

#[test]
fn prism_s_gpu_only_slots_are_rebased_to_zero() {
    let slots = effective_attachment_slots(
        &prism_s_info(),
        &[binding("gpu-strimer", "lian-li-gpu-strimer-4x27")],
    );
    let gpu = slots
        .iter()
        .find(|slot| slot.id == "gpu-strimer")
        .expect("gpu slot should exist");

    assert_eq!(gpu.led_start, 0);
}

#[test]
fn prism_s_dual_slot_profiles_keep_gpu_after_atx() {
    let slots = effective_attachment_slots(
        &prism_s_info(),
        &[
            binding("atx-strimer", "lian-li-atx-strimer"),
            binding("gpu-strimer", "lian-li-gpu-strimer-4x27"),
        ],
    );
    let gpu = slots
        .iter()
        .find(|slot| slot.id == "gpu-strimer")
        .expect("gpu slot should exist");

    assert_eq!(gpu.led_start, 120);
}

#[test]
fn nollie8_os2_1_channels_accept_fan_attachments() {
    use hypercolor_types::attachment::ComponentCategory;

    let descriptor = ProtocolDatabase::lookup(0x16D5, 0x2A08).expect("Nollie 8 OS2_1");
    let protocol = (descriptor.protocol.build)();
    let info = DeviceInfo {
        id: DeviceId::new(),
        name: descriptor.name.to_owned(),
        vendor: descriptor.family.vendor_name().to_owned(),
        family: descriptor.family.clone(),
        model: None,
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native(descriptor.driver_id(), "usb", ConnectionType::Usb)
            .with_protocol_id(descriptor.protocol.id),
        segments: protocol.zones(),
        capabilities: protocol.capabilities(),
        firmware_version: None,
    };

    let slots = effective_attachment_slots(&info, &[]);
    assert_eq!(slots.len(), 8);
    for slot in slots {
        assert_eq!(slot.led_count, 126);
        for category in [
            ComponentCategory::Strip,
            ComponentCategory::Fan,
            ComponentCategory::Aio,
            ComponentCategory::Heatsink,
            ComponentCategory::Ring,
        ] {
            assert!(
                slot.suggested_categories.contains(&category),
                "{} should offer {category:?}",
                slot.id
            );
        }
    }
}

#[test]
fn nollie32_attachment_slots_append_strimer_cables() {
    let slots = effective_attachment_slots(
        &nollie32_info(),
        &[binding("atx-strimer", "lian-li-atx-strimer")],
    );
    let atx = slots
        .iter()
        .find(|slot| slot.id == "atx-strimer")
        .expect("ATX slot should exist");
    let gpu = slots
        .iter()
        .find(|slot| slot.id == "gpu-strimer")
        .expect("GPU slot should exist");

    assert_eq!(atx.led_start, 5120);
    assert_eq!(gpu.led_start, 5240);
}

#[test]
fn nollie32_gpu_slot_rebases_when_atx_is_not_enabled() {
    let slots = effective_attachment_slots(
        &nollie32_info(),
        &[binding("gpu-strimer", "lian-li-gpu-strimer-6x27")],
    );
    let gpu = slots
        .iter()
        .find(|slot| slot.id == "gpu-strimer")
        .expect("GPU slot should exist");

    assert_eq!(gpu.led_start, 5120);
}

#[test]
fn nollie32_nos2_attachment_slots_append_strimer_cables() {
    let slots = effective_attachment_slots(
        &nollie32_nos2_info(),
        &[binding("atx-strimer", "lian-li-atx-strimer")],
    );
    let gpu = slots
        .iter()
        .find(|slot| slot.id == "gpu-strimer")
        .expect("GPU slot should exist");

    assert_eq!(gpu.led_start, 5240);
}

fn bridged_hub_info() -> DeviceInfo {
    let strip = |name: &str, led_count: u32| SegmentInfo {
        name: name.to_owned(),
        led_count,
        topology: DeviceTopologyHint::Strip,
        color_format: DeviceColorFormat::Rgb,
        layout_hint: None,
    };
    DeviceInfo {
        id: DeviceId::new(),
        name: "Nollie 32CH".to_owned(),
        vendor: "Nollie".to_owned(),
        family: DeviceFamily::new_static("openrgb-strip", "OpenRGB Strip"),
        model: None,
        connection_type: ConnectionType::Network,
        origin: DeviceOrigin::new("openrgb", "openrgb", DriverTransportKind::Bridge)
            .with_protocol_id("openrgb-sdk"),
        segments: vec![strip("Channel 1", 60), strip("Zone A", 30)],
        capabilities: DeviceCapabilities::default(),
        firmware_version: None,
    }
}

#[test]
fn bridged_strip_slots_allow_fan_attachments() {
    use hypercolor_types::attachment::ComponentCategory;

    let slots = effective_attachment_slots(&bridged_hub_info(), &[]);
    assert_eq!(slots.len(), 2, "one slot per bridged segment");

    for slot in &slots {
        for category in [
            ComponentCategory::Strip,
            ComponentCategory::Fan,
            ComponentCategory::Aio,
            ComponentCategory::Ring,
        ] {
            assert!(
                slot.suggested_categories.contains(&category),
                "bridged slot {} should offer {category:?}",
                slot.id
            );
        }
    }
}

#[test]
fn native_non_generic_strip_slots_stay_strip_only() {
    use hypercolor_types::attachment::ComponentCategory;

    let mut info = bridged_hub_info();
    info.origin =
        DeviceOrigin::native("wled", "wled", ConnectionType::Network).with_protocol_id("wled/ddp");

    let slots = effective_attachment_slots(&info, &[]);
    for slot in &slots {
        assert!(
            !slot.suggested_categories.contains(&ComponentCategory::Fan),
            "native strip slot {} should not gain fan categories",
            slot.id
        );
    }
}

#[test]
fn gigabyte_headers_accept_fan_attachments_and_onboard_zones_do_not() {
    use hypercolor_types::attachment::ComponentCategory;

    for product_id in [0x5702, 0x8297] {
        let descriptor = ProtocolDatabase::lookup(0x048D, product_id).expect("RGB Fusion 2");
        let protocol = (descriptor.protocol.build)();
        let info = DeviceInfo {
            id: DeviceId::new(),
            name: descriptor.name.to_owned(),
            vendor: descriptor.family.vendor_name().to_owned(),
            family: descriptor.family.clone(),
            model: None,
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native(descriptor.driver_id(), "usb", ConnectionType::Usb)
                .with_protocol_id(descriptor.protocol.id),
            segments: protocol.zones(),
            capabilities: protocol.capabilities(),
            firmware_version: None,
        };

        let slots = effective_attachment_slots(&info, &[]);
        let (headers, onboard): (Vec<_>, Vec<_>) = slots
            .iter()
            .partition(|slot| slot.name.starts_with("D_LED"));
        assert_eq!(headers.len(), 2);
        assert_eq!(onboard.len(), 6);
        for slot in headers {
            assert_eq!(slot.led_count, 120);
            for category in [
                ComponentCategory::Strip,
                ComponentCategory::Fan,
                ComponentCategory::Aio,
                ComponentCategory::Heatsink,
                ComponentCategory::Ring,
            ] {
                assert!(
                    slot.suggested_categories.contains(&category),
                    "{} should offer {category:?}",
                    slot.name
                );
            }
        }
        for slot in onboard {
            assert!(
                !slot.suggested_categories.contains(&ComponentCategory::Fan),
                "{} is one LED, not a header",
                slot.name
            );
        }
    }
}
