use hypercolor_types::device::{
    DRIVER_MODULE_API_SCHEMA_VERSION, DriverCapabilitySet, DriverModuleDescriptor,
    DriverModuleKind, DriverPresentation, DriverStability, DriverTransportDescriptor,
    DriverTransportKind,
};

use hypercolor_ui::api::{
    DriverConfigResponse, DriverListResponse, DriverSummary, driver_config_url,
};
use hypercolor_ui::driver_settings::{
    DiscoveryDriverSetting, EXPERIMENTAL_DRIVER_HINT, discovery_driver_settings,
};

fn driver(
    id: &str,
    display_name: &str,
    discovery: bool,
    pairing: bool,
    transports: Vec<DriverTransportDescriptor>,
) -> DriverSummary {
    DriverSummary {
        descriptor: DriverModuleDescriptor {
            id: id.to_string(),
            display_name: display_name.to_string(),
            vendor_name: None,
            module_kind: DriverModuleKind::Network,
            transports,
            capabilities: DriverCapabilitySet {
                discovery,
                pairing,
                ..DriverCapabilitySet::empty()
            },
            api_schema_version: DRIVER_MODULE_API_SCHEMA_VERSION,
            config_version: 1,
            default_enabled: true,
            stability: DriverStability::Stable,
        },
        presentation: DriverPresentation {
            label: display_name.to_string(),
            short_label: None,
            accent_rgb: None,
            secondary_rgb: None,
            icon: None,
            default_device_class: None,
        },
        enabled: true,
        config_key: format!("drivers.{id}"),
        protocols: Vec::new(),
        control_surface_id: None,
        control_surface_path: None,
    }
}

#[test]
fn discovery_settings_follow_driver_descriptors() {
    let settings = discovery_driver_settings(&[
        driver(
            "leaf",
            "Leaf Driver",
            true,
            true,
            vec![DriverTransportDescriptor::available(
                DriverTransportKind::Network,
            )],
        ),
        driver(
            "catalog",
            "Catalog Only",
            false,
            false,
            vec![DriverTransportDescriptor::available(
                DriverTransportKind::Usb,
            )],
        ),
        driver(
            "bridge",
            "Bridge Driver",
            true,
            false,
            vec![DriverTransportDescriptor::available(
                DriverTransportKind::Bridge,
            )],
        ),
        driver(
            "external",
            "External Driver",
            true,
            false,
            vec![DriverTransportDescriptor::available(
                DriverTransportKind::Custom("open-link-hub".to_string()),
            )],
        ),
        driver(
            "asus",
            "ASUS Aura",
            true,
            false,
            vec![
                DriverTransportDescriptor::available(DriverTransportKind::Usb),
                DriverTransportDescriptor::unsupported_platform(
                    DriverTransportKind::Smbus,
                    "macOS",
                ),
            ],
        ),
    ]);

    assert_eq!(
        settings,
        vec![
            DiscoveryDriverSetting {
                id: "leaf".to_string(),
                label: "Leaf Driver".to_string(),
                key: "drivers.leaf.enabled".to_string(),
                transport_labels: vec!["Network".to_string()],
                supports_pairing: true,
                hint: None,
                enabled: true,
            },
            DiscoveryDriverSetting {
                id: "bridge".to_string(),
                label: "Bridge Driver".to_string(),
                key: "drivers.bridge.enabled".to_string(),
                transport_labels: vec!["Bridge".to_string()],
                supports_pairing: false,
                hint: None,
                enabled: true,
            },
            DiscoveryDriverSetting {
                id: "external".to_string(),
                label: "External Driver".to_string(),
                key: "drivers.external.enabled".to_string(),
                transport_labels: vec!["Open Link Hub".to_string()],
                supports_pairing: false,
                hint: None,
                enabled: true,
            },
            DiscoveryDriverSetting {
                id: "asus".to_string(),
                label: "ASUS Aura".to_string(),
                key: "drivers.asus.enabled".to_string(),
                transport_labels: vec![
                    "USB".to_string(),
                    "SMBus (not available on macOS)".to_string(),
                ],
                supports_pairing: false,
                hint: None,
                enabled: true,
            }
        ]
    );
}

#[test]
fn experimental_drivers_get_one_quiet_hint_and_an_ordinary_toggle() {
    let network = vec![DriverTransportDescriptor::available(
        DriverTransportKind::Network,
    )];
    let mut untested = driver("untested", "Untested Lights", true, false, network.clone());
    untested.descriptor.stability = DriverStability::Experimental;
    let proven = driver("proven", "Proven Lights", true, false, network);

    let settings = discovery_driver_settings(&[untested, proven]);

    assert_eq!(settings.len(), 2);
    assert_eq!(settings[0].id, "untested");
    assert_eq!(settings[0].key, "drivers.untested.enabled");
    assert!(settings[0].enabled, "experimental drivers default on");
    assert_eq!(settings[0].hint, Some(EXPERIMENTAL_DRIVER_HINT));
    assert_eq!(settings[1].id, "proven");
    assert_eq!(settings[1].hint, None);
}

#[test]
fn experimental_protocols_add_no_settings_rows() {
    let usb = vec![DriverTransportDescriptor::available(
        DriverTransportKind::Usb,
    )];
    let mut family = driver("family", "Family", false, false, usb);
    family.protocols = vec![
        serde_json::from_value(serde_json::json!({
            "driver_id": "family",
            "protocol_id": "family/untested",
            "display_name": "Untested",
            "family_id": "family",
            "transport": "usb",
            "route_backend_id": "usb",
            "stability": "experimental"
        }))
        .expect("protocol descriptor"),
    ];

    assert!(discovery_driver_settings(&[family]).is_empty());
}

/// The USB and SMBus drivers run whenever a device family needs them, and
/// say they are off while they do. Adalight finds and drives its own boards.
#[test]
fn a_driver_that_only_carries_others_gets_no_switch() {
    let over = |kind| vec![DriverTransportDescriptor::available(kind)];
    let routed = |id: &str, transport: &str, backend: &str| {
        serde_json::from_value(serde_json::json!({
            "driver_id": id,
            "protocol_id": format!("{id}/{backend}"),
            "display_name": id,
            "family_id": id,
            "transport": transport,
            "route_backend_id": backend,
        }))
        .expect("protocol descriptor")
    };
    let mut usb = driver(
        "usb",
        "USB Transport",
        true,
        false,
        over(DriverTransportKind::Usb),
    );
    usb.enabled = false;
    let mut smbus = driver(
        "smbus",
        "SMBus Transport",
        true,
        false,
        over(DriverTransportKind::Smbus),
    );
    smbus.enabled = false;
    let mut asus = driver(
        "asus",
        "ASUS Aura",
        false,
        false,
        over(DriverTransportKind::Usb),
    );
    asus.protocols = vec![
        routed("asus", "usb", "usb"),
        routed("asus", "smbus", "smbus"),
    ];
    let mut adalight = driver(
        "adalight",
        "Adalight Serial",
        true,
        false,
        over(DriverTransportKind::Serial),
    );
    adalight.protocols = vec![routed("adalight", "serial", "adalight")];

    let shown = |drivers: &[DriverSummary]| {
        discovery_driver_settings(drivers)
            .into_iter()
            .map(|setting| setting.id)
            .collect::<Vec<_>>()
    };
    let mut drivers = [usb, smbus, asus, adalight];
    assert_eq!(shown(&drivers), ["adalight"]);

    // Turned on by hand, or with the family itself turned off, it is still
    // the family that decides.
    drivers[0].enabled = true;
    drivers[2].enabled = false;
    assert_eq!(shown(&drivers), ["adalight"]);
}

#[test]
fn driver_list_response_deserializes_daemon_data() {
    let json = r#"{
        "total": 1,
        "items": [{
            "descriptor": {
                "id": "testnet",
                "display_name": "Test Network",
                "module_kind": "network",
                "transports": [{
                    "kind": "network",
                    "availability": { "status": "available" }
                }],
                "capabilities": {
                    "config": false,
                    "discovery": true,
                    "pairing": false,
                    "output_backend": true,
                    "protocol_catalog": false,
                    "runtime_cache": false,
                    "credentials": false,
                    "presentation": false,
                    "controls": false
                },
                "api_schema_version": __SCHEMA_VERSION__,
                "config_version": 1,
                "default_enabled": true
            },
            "presentation": {
                "label": "Test Network",
                "accent_rgb": [128, 255, 234]
            },
            "enabled": true,
            "config_key": "drivers.testnet",
            "protocols": [{
                "driver_id": "testnet",
                "protocol_id": "testnet/proto",
                "display_name": "Test Protocol",
                "vendor_id": 4660,
                "product_id": 22136,
                "family_id": "testnet",
                "transport": "network",
                "route_backend_id": "network"
            }]
        }]
    }"#
    .replace(
        "__SCHEMA_VERSION__",
        &DRIVER_MODULE_API_SCHEMA_VERSION.to_string(),
    );

    let response: DriverListResponse = serde_json::from_str(&json).expect("driver list response");

    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].descriptor.id, "testnet");
    assert_eq!(response.items[0].presentation.label, "Test Network");
    assert_eq!(
        response.items[0].presentation.accent_rgb,
        Some([128, 255, 234])
    );
    assert_eq!(response.items[0].config_key, "drivers.testnet");
    assert_eq!(response.items[0].protocols[0].protocol_id, "testnet/proto");
    assert_eq!(response.items[0].protocols[0].route_backend_id, "network");
}

#[test]
fn driver_config_url_encodes_driver_id_path_segment() {
    assert_eq!(
        driver_config_url("external driver/one"),
        "/api/v1/drivers/external%20driver%2Fone/config"
    );
}

#[test]
fn driver_config_response_deserializes_flattened_entries() {
    let json = r#"{
        "driver_id": "wled",
        "config_key": "drivers.wled",
        "configurable": true,
        "current": {
            "enabled": true,
            "known_ips": ["192.168.1.50"]
        },
        "default": {
            "enabled": true,
            "known_ips": [],
            "default_protocol": "ddp"
        }
    }"#;

    let response: DriverConfigResponse =
        serde_json::from_str(json).expect("driver config response");

    assert_eq!(response.driver_id, "wled");
    assert_eq!(response.config_key, "drivers.wled");
    assert!(response.configurable);
    assert_eq!(
        response.current.settings["known_ips"],
        serde_json::json!(["192.168.1.50"])
    );
    let default = response.default.expect("default config should deserialize");
    assert_eq!(default.settings["default_protocol"], "ddp");
}

#[test]
fn driver_config_response_handles_non_configurable_entries() {
    let json = r#"{
        "driver_id": "nollie",
        "config_key": "drivers.nollie",
        "configurable": false,
        "current": {
            "enabled": false
        }
    }"#;

    let response: DriverConfigResponse =
        serde_json::from_str(json).expect("non-configurable driver config response");

    assert_eq!(response.driver_id, "nollie");
    assert!(!response.configurable);
    assert!(!response.current.enabled);
    assert!(response.current.settings.is_empty());
    assert!(response.default.is_none());
}

/// The generic config surface masks the whole `drivers` namespace, so
/// the discovery toggles read their state from the driver inventory.
#[test]
fn discovery_settings_carry_the_inventory_enabled_flag() {
    let mut disabled = driver(
        "leaf",
        "Leaf Driver",
        true,
        false,
        vec![DriverTransportDescriptor::available(
            DriverTransportKind::Network,
        )],
    );
    disabled.enabled = false;

    let settings = discovery_driver_settings(&[disabled]);

    assert_eq!(settings.len(), 1);
    assert!(!settings[0].enabled);
}
