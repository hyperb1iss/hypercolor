//! Philips Hue network driver for Hypercolor.
//!
//! Discovers Hue Bridge v2 via mDNS and Nupnp, pairs through the link-button
//! flow, streams via Hue Entertainment, and controls selected CLIP v2 lights.
//! CIE xy color-space conversion is applied by default for accurate gamut output.

pub mod backend;
mod bridge;
mod color;
mod paced;
mod scanner;
mod streaming;
mod types;

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Arc;

use anyhow::{Result, bail};
use async_trait::async_trait;
use hypercolor_driver_api::DeviceBackend;
use hypercolor_driver_api::{
    ControlApplyTarget, DeviceBackendFactory, DiscoveryBatch, DiscoveryCapability,
    DiscoveryRequest, DriverConfigProvider, DriverConfigView, DriverContext, DriverControlProvider,
    DriverCredentialStore, DriverDescriptor, DriverError, DriverHost, DriverModule,
    DriverPresentationProvider, DriverTrackedDevice, OutputBinding, PairingCapability,
    TrackedDeviceCtx, ValidatedControlChanges,
};
use hypercolor_driver_support::network::{
    metadata_value, network_port_from_metadata, push_lookup_key, tracked_fingerprints_by_ip,
    validate_ip,
};
use hypercolor_driver_support::pairing::{activate_if_requested, disconnect_after_unpair};
use hypercolor_driver_support::{CredentialStore, control_apply, control_surface};
use hypercolor_types::config::DriverConfigEntry;
use hypercolor_types::control::{ControlValue, IpText};
use hypercolor_types::controls::{
    ApplyControlChangesResponse, ApplyImpact, ControlChange, ControlFieldDescriptor,
    ControlGroupKind, ControlSurfaceDocument, ControlValueMap, ControlValueType,
};
use hypercolor_types::device::{DeviceClassHint, DriverPresentation, DriverTransportKind};
use hypercolor_types::identity::BackendId;
use hypercolor_types::pairing::{
    ClearPairingOutcome, DeviceAuthState, DeviceAuthSummary, PairDeviceOutcome, PairDeviceRequest,
    PairDeviceStatus, PairingDescriptor, PairingFlowKind,
};

pub use backend::{HueBackend, HueConfig};
pub use bridge::{DEFAULT_HUE_API_PORT, DEFAULT_HUE_STREAM_PORT, HueBridgeClient, HueNupnpBridge};
pub use color::{CieXyb, ColorGamut, GAMUT_A, GAMUT_B, GAMUT_C, rgb_to_cie_xyb};
pub use scanner::{HueKnownBridge, HueScanner};
pub use streaming::{HueStreamSession, encode_packet_into, encode_rgb_packet_into};
pub use types::{
    HueBridgeIdentity, HueChannel, HueChannelMember, HueDiscoveredBridge, HueEntertainmentConfig,
    HueEntertainmentType, HueLight, HuePairResult, HuePosition, build_device_info,
    choose_entertainment_config,
};

const HUE_PAIRING_INSTRUCTIONS: &[&str] = &[
    "Press the link button on the Hue Bridge.",
    "Return here within 30 seconds.",
    "Click Pair Bridge.",
];

pub static DESCRIPTOR: DriverDescriptor = DriverDescriptor::new(
    "hue",
    "Philips Hue",
    DriverTransportKind::Network,
    true,
    true,
);

const FIELD_BRIDGE_IPS: &str = "bridge_ips";
const FIELD_PACED_LIGHTS: &str = "paced_lights";
const FIELD_WHITE_KELVIN: &str = "white_kelvin";
const DEVICE_FIELD_LIGHTS: &str = "light_inventory";
const FIELD_USE_CIE_XY: &str = "use_cie_xy";
const DEVICE_FIELD_IP: &str = "ip";
const DEVICE_FIELD_API_PORT: &str = "api_port";
const DEVICE_FIELD_BRIDGE_ID: &str = "bridge_id";
const DEVICE_FIELD_BRIDGE_NAME: &str = "bridge_name";
const DEVICE_FIELD_ENTERTAINMENT_CONFIG_ID: &str = "entertainment_config_id";
const DEVICE_FIELD_ENTERTAINMENT_CONFIG_NAME: &str = "entertainment_config_name";
const DEVICE_FIELD_MODEL: &str = "model";
const DEVICE_FIELD_FIRMWARE_VERSION: &str = "firmware_version";
const DEVICE_FIELD_LED_COUNT: &str = "led_count";
const DEVICE_FIELD_MAX_FPS: &str = "max_fps";
const DEVICE_FIELD_STATE: &str = "state";

#[derive(Clone)]
pub struct HueDriverModule {
    credential_store: Arc<CredentialStore>,
}

impl HueDriverModule {
    #[must_use]
    pub fn new(credential_store: Arc<CredentialStore>) -> Self {
        Self { credential_store }
    }
}

impl DriverModule for HueDriverModule {
    fn descriptor(&self) -> &'static DriverDescriptor {
        &DESCRIPTOR
    }

    fn output(&self) -> OutputBinding<'_> {
        OutputBinding::Owned {
            id: BackendId::new(DESCRIPTOR.id).expect("Hue backend ID must be valid"),
            factory: self,
        }
    }

    fn pairing(&self) -> Option<&dyn PairingCapability> {
        Some(self)
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }

    fn config(&self) -> Option<&dyn DriverConfigProvider> {
        Some(self)
    }

    fn controls(&self) -> Option<&dyn DriverControlProvider> {
        Some(self)
    }

    fn presentation(&self) -> Option<&dyn DriverPresentationProvider> {
        Some(self)
    }
}

impl DeviceBackendFactory for HueDriverModule {
    fn build(
        &self,
        _context: DriverContext,
        config: DriverConfigView<'_>,
    ) -> std::result::Result<Arc<dyn DeviceBackend>, DriverError> {
        let config = config.parse_settings::<HueConfig>()?;
        Ok(Arc::new(HueBackend::new(
            config,
            Arc::clone(&self.credential_store),
        )))
    }
}

impl DriverPresentationProvider for HueDriverModule {
    fn presentation(&self) -> DriverPresentation {
        DriverPresentation {
            label: "Philips Hue".to_owned(),
            short_label: Some("Hue".to_owned()),
            accent_rgb: Some([241, 250, 140]),
            secondary_rgb: Some([225, 53, 255]),
            icon: Some("bridge".to_owned()),
            default_device_class: Some(DeviceClassHint::Light),
        }
    }
}

#[async_trait]
impl DiscoveryCapability for HueDriverModule {
    async fn discover(
        &self,
        host: &dyn DriverHost,
        request: &DiscoveryRequest,
        config: DriverConfigView<'_>,
    ) -> std::result::Result<DiscoveryBatch, DriverError> {
        let config = config.parse_settings::<HueConfig>()?;
        let tracked_devices = host.discovery_state().tracked_devices(DESCRIPTOR.id).await;
        let known_bridges = resolve_hue_probe_bridges_from_sources(&config, &tracked_devices);
        let mut scanner = HueScanner::with_options(
            known_bridges,
            Arc::clone(&self.credential_store),
            request.timeout,
            request.mdns_enabled,
            config.entertainment_config.clone(),
        )
        .with_paced_lights(config.paced_lights)
        .with_tracked(tracked_fingerprints_by_ip(&tracked_devices));
        scanner.scan().await.map_err(DriverError::discovery)
    }
}

impl DriverConfigProvider for HueDriverModule {
    fn default_config(&self) -> DriverConfigEntry {
        DriverConfigEntry::enabled(BTreeMap::from([
            (FIELD_BRIDGE_IPS.to_owned(), serde_json::json!([])),
            (FIELD_USE_CIE_XY.to_owned(), serde_json::json!(true)),
        ]))
    }

    fn validate_config(&self, config: &DriverConfigEntry) -> std::result::Result<(), DriverError> {
        let config = DriverConfigView {
            driver_id: DESCRIPTOR.id,
            entry: config,
        }
        .parse_settings::<HueConfig>()?;
        validate_light_ids(config.paced_lights.iter().map(String::as_str)).map_err(|error| {
            DriverError::Configuration {
                message: error.to_string(),
            }
        })?;
        if !(1000..=10000).contains(&config.white_kelvin) {
            return Err(DriverError::Configuration {
                message: "Hue white_kelvin must be between 1000 and 10000".to_owned(),
            });
        }
        for ip in config.bridge_ips {
            validate_ip(ip).map_err(|error| DriverError::Configuration {
                message: format!("invalid Hue bridge IP {ip}: {error}"),
            })?;
        }
        Ok(())
    }
}

#[async_trait]
impl DriverControlProvider for HueDriverModule {
    async fn driver_surface(
        &self,
        _host: &dyn DriverHost,
        config: DriverConfigView<'_>,
    ) -> Result<Option<ControlSurfaceDocument>> {
        Ok(Some(hue_driver_control_surface(
            &config.parse_settings::<HueConfig>()?,
        )))
    }

    async fn device_surface(
        &self,
        _host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
    ) -> Result<Option<ControlSurfaceDocument>> {
        Ok(Some(hue_device_control_surface(device)))
    }

    async fn validate_changes(
        &self,
        _host: &dyn DriverHost,
        target: &ControlApplyTarget<'_>,
        changes: &[ControlChange],
    ) -> Result<ValidatedControlChanges> {
        validate_hue_driver_changes(target, changes)
    }

    async fn apply_changes(
        &self,
        host: &dyn DriverHost,
        target: &ControlApplyTarget<'_>,
        changes: ValidatedControlChanges,
    ) -> Result<ApplyControlChangesResponse> {
        let ControlApplyTarget::Driver { driver_id, config } = target else {
            bail!("Hue controls cannot apply to device targets");
        };
        if *driver_id != DESCRIPTOR.id {
            bail!("Hue controls cannot apply to driver '{driver_id}'");
        }

        let values = hue_config_values(&config.parse_settings::<HueConfig>()?);
        control_apply::apply_driver_value_changes(host, DESCRIPTOR.id, values, changes).await
    }
}

#[must_use]
pub fn hue_driver_control_surface(config: &HueConfig) -> ControlSurfaceDocument {
    let mut document = control_surface::driver_surface(DESCRIPTOR.id);
    document.groups.extend([
        control_surface::group("connection", "Connection", ControlGroupKind::Connection, 0),
        control_surface::group("output", "Output", ControlGroupKind::Output, 10),
    ]);
    document.fields = hue_driver_control_fields();
    document.values = hue_config_values(config);
    document.revision = control_surface::value_map_revision(&document.values);
    document
}

#[must_use]
pub fn hue_device_control_surface(device: &TrackedDeviceCtx<'_>) -> ControlSurfaceDocument {
    let mut document = control_surface::device_surface(DESCRIPTOR.id, device.device_id);
    document.groups.extend([
        control_surface::group("connection", "Connection", ControlGroupKind::Connection, 0),
        control_surface::group(
            "entertainment",
            "Entertainment",
            ControlGroupKind::Output,
            10,
        ),
        control_surface::group(
            "diagnostics",
            "Diagnostics",
            ControlGroupKind::Diagnostics,
            20,
        ),
    ]);

    if let Some(metadata) = device.metadata {
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_LIGHTS,
            "Lights and resource IDs",
            "diagnostics",
            control_surface::string_value_type(None),
            |raw| Some(ControlValue::Text(raw)),
            50,
        );
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_IP,
            "IP Address",
            "connection",
            ControlValueType::IpAddress,
            |raw| IpText::new(raw).ok().map(ControlValue::Ip),
            0,
        );
        if let Some(api_port) = metadata
            .get(DEVICE_FIELD_API_PORT)
            .and_then(|raw| raw.parse::<i64>().ok())
        {
            control_surface::push_readonly_value(
                &mut document,
                DESCRIPTOR.id,
                DEVICE_FIELD_API_PORT,
                "API Port",
                "connection",
                control_surface::integer_value_type(0, Some(i64::from(u16::MAX))),
                ControlValue::Int(api_port),
                10,
            );
        }
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_BRIDGE_ID,
            "Bridge ID",
            "connection",
            control_surface::string_value_type(Some(255)),
            |raw| Some(ControlValue::Text(raw)),
            20,
        );
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_BRIDGE_NAME,
            "Bridge Name",
            "connection",
            control_surface::string_value_type(Some(255)),
            |raw| Some(ControlValue::Text(raw)),
            30,
        );
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_ENTERTAINMENT_CONFIG_ID,
            "Entertainment Config ID",
            "entertainment",
            control_surface::string_value_type(Some(255)),
            |raw| Some(ControlValue::Text(raw)),
            0,
        );
        push_hue_metadata_field(
            &mut document,
            metadata,
            DEVICE_FIELD_ENTERTAINMENT_CONFIG_NAME,
            "Entertainment Config",
            "entertainment",
            control_surface::string_value_type(Some(255)),
            |raw| Some(ControlValue::Text(raw)),
            10,
        );
    }

    if let Some(model) = &device.info.model {
        control_surface::push_readonly_value(
            &mut document,
            DESCRIPTOR.id,
            DEVICE_FIELD_MODEL,
            "Model",
            "diagnostics",
            control_surface::string_value_type(Some(80)),
            ControlValue::Text(model.clone()),
            0,
        );
    }
    if let Some(firmware_version) = &device.info.firmware_version {
        control_surface::push_readonly_value(
            &mut document,
            DESCRIPTOR.id,
            DEVICE_FIELD_FIRMWARE_VERSION,
            "Firmware",
            "diagnostics",
            control_surface::string_value_type(Some(80)),
            ControlValue::Text(firmware_version.clone()),
            10,
        );
    }
    control_surface::push_readonly_value(
        &mut document,
        DESCRIPTOR.id,
        DEVICE_FIELD_LED_COUNT,
        "LED Count",
        "diagnostics",
        control_surface::integer_value_type(0, None),
        ControlValue::Int(i64::from(device.info.total_led_count())),
        20,
    );
    control_surface::push_readonly_value(
        &mut document,
        DESCRIPTOR.id,
        DEVICE_FIELD_MAX_FPS,
        "Max FPS",
        "diagnostics",
        control_surface::integer_value_type(0, None),
        ControlValue::Int(i64::from(device.info.capabilities.max_fps)),
        30,
    );
    control_surface::push_readonly_value(
        &mut document,
        DESCRIPTOR.id,
        DEVICE_FIELD_STATE,
        "State",
        "diagnostics",
        control_surface::string_value_type(Some(32)),
        ControlValue::Text(device.current_state.to_string()),
        40,
    );

    control_surface::mark_fields_available(&mut document);
    document.revision = control_surface::value_map_revision(&document.values);
    document
}

fn validate_light_ids<'a>(ids: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            bail!("invalid Hue light resource ID '{id}'");
        }
        if !seen.insert(id) {
            bail!("duplicate Hue light resource ID '{id}'");
        }
    }
    Ok(())
}

fn validate_hue_driver_changes(
    target: &ControlApplyTarget<'_>,
    changes: &[ControlChange],
) -> Result<ValidatedControlChanges> {
    let ControlApplyTarget::Driver { driver_id, .. } = target else {
        bail!("Hue controls cannot validate device targets");
    };
    if *driver_id != DESCRIPTOR.id {
        bail!("Hue controls cannot validate driver '{driver_id}'");
    }

    control_apply::validate_control_changes("Hue", hue_driver_control_fields(), changes, |change| {
        if change.field_id == FIELD_PACED_LIGHTS
            && let ControlValue::List(values) = &change.value
        {
            validate_light_ids(values.iter().filter_map(|value| match value {
                ControlValue::Text(id) => Some(id.as_str()),
                _ => None,
            }))?;
        }
        if change.field_id == FIELD_BRIDGE_IPS {
            control_surface::validate_control_ip_list("Hue bridge IP", &change.value)?;
        }
        Ok(())
    })
}

fn hue_driver_control_fields() -> Vec<ControlFieldDescriptor> {
    vec![
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_BRIDGE_IPS,
            "Bridge IPs",
            None,
            Some("connection"),
            control_surface::ip_list_value_type(32),
            ApplyImpact::DiscoveryRescan,
            0,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_PACED_LIGHTS,
            "Additional lights",
            Some(
                "Enter light resource IDs from the bridge diagnostics. These lights follow the canvas outside the Entertainment area.",
            ),
            Some("output"),
            ControlValueType::List {
                item_type: Box::new(control_surface::string_value_type(None)),
                min_items: None,
                max_items: None,
            },
            ApplyImpact::BackendRebind,
            20,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_WHITE_KELVIN,
            "White temperature (K)",
            Some(
                "White point for additional tunable lights. Each light uses its closest supported temperature.",
            ),
            Some("output"),
            control_surface::integer_value_type(1000, Some(10000)),
            ApplyImpact::BackendRebind,
            30,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_USE_CIE_XY,
            "CIE xy Streaming",
            Some(
                "Use gamut-aware color and relative luminance. Disable for direct RGB and more vivid lighting.",
            ),
            Some("output"),
            ControlValueType::Bool,
            ApplyImpact::BackendRebind,
            10,
        ),
    ]
}

fn push_hue_metadata_field(
    document: &mut ControlSurfaceDocument,
    metadata: &HashMap<String, String>,
    id: &str,
    label: &str,
    group_id: &str,
    value_type: ControlValueType,
    value: impl FnOnce(String) -> Option<ControlValue>,
    ordering: i32,
) {
    control_surface::push_metadata_value(
        document,
        DESCRIPTOR.id,
        metadata,
        id,
        label,
        group_id,
        value_type,
        value,
        ordering,
    );
}

fn hue_config_values(config: &HueConfig) -> ControlValueMap {
    ControlValueMap::from([
        (
            FIELD_BRIDGE_IPS.to_owned(),
            ControlValue::List(
                config
                    .bridge_ips
                    .iter()
                    .map(|ip| ControlValue::Ip(IpText::from(*ip)))
                    .collect(),
            ),
        ),
        (
            FIELD_PACED_LIGHTS.to_owned(),
            ControlValue::List(
                config
                    .paced_lights
                    .iter()
                    .cloned()
                    .map(ControlValue::Text)
                    .collect(),
            ),
        ),
        (
            FIELD_WHITE_KELVIN.to_owned(),
            ControlValue::Int(i64::from(config.white_kelvin)),
        ),
        (
            FIELD_USE_CIE_XY.to_owned(),
            ControlValue::Bool(config.use_cie_xy),
        ),
    ])
}

#[async_trait]
impl PairingCapability for HueDriverModule {
    async fn auth_summary(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
    ) -> std::result::Result<Option<DeviceAuthSummary>, DriverError> {
        let last_error = device
            .metadata
            .and_then(|values| values.get("auth_error").cloned());
        let configured = hue_credentials_present(host.credentials(), device.metadata)
            .await
            .map_err(DriverError::pairing)?;

        Ok(Some(DeviceAuthSummary {
            state: if last_error.is_some() {
                DeviceAuthState::Error
            } else if configured {
                DeviceAuthState::Configured
            } else {
                DeviceAuthState::Required
            },
            can_pair: true,
            descriptor: Some(hue_pairing_descriptor()),
            last_error,
        }))
    }

    async fn pair(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
        request: &PairDeviceRequest,
    ) -> std::result::Result<PairDeviceOutcome, DriverError> {
        if hue_credentials_present(host.credentials(), device.metadata)
            .await
            .map_err(DriverError::pairing)?
        {
            let activated = activate_if_requested(
                host,
                request.activate_after_pair,
                device.device_id,
                DESCRIPTOR.id,
            )
            .await;
            let message = if activated {
                "Hue bridge credentials are already configured and the device was activated."
            } else {
                "Hue bridge credentials are already configured."
            };
            return Ok(PairDeviceOutcome {
                status: PairDeviceStatus::AlreadyPaired,
                message: message.to_owned(),
                auth_state: DeviceAuthState::Configured,
                activated,
            });
        }

        let Some(bridge_ip) = pairing_ip_from_metadata(device.metadata) else {
            return Ok(PairDeviceOutcome {
                status: PairDeviceStatus::InvalidInput,
                message: "Hue bridge is missing network address metadata".to_owned(),
                auth_state: DeviceAuthState::Required,
                activated: false,
            });
        };
        let bridge_port =
            network_port_from_metadata(device.metadata, "api_port").unwrap_or(DEFAULT_HUE_API_PORT);

        match pair_hue_bridge_at_ip(&self.credential_store, bridge_ip, bridge_port)
            .await
            .map_err(DriverError::pairing)?
        {
            Some(_) => {
                let activated = activate_if_requested(
                    host,
                    request.activate_after_pair,
                    device.device_id,
                    DESCRIPTOR.id,
                )
                .await;
                let message = if activated {
                    "Hue bridge paired and activated."
                } else {
                    "Hue bridge paired. Credentials are stored."
                };
                Ok(PairDeviceOutcome {
                    status: PairDeviceStatus::Paired,
                    message: message.to_owned(),
                    auth_state: DeviceAuthState::Configured,
                    activated,
                })
            }
            None => Ok(PairDeviceOutcome {
                status: PairDeviceStatus::ActionRequired,
                message: "Press the Hue bridge link button, then retry pairing.".to_owned(),
                auth_state: DeviceAuthState::Required,
                activated: false,
            }),
        }
    }

    async fn clear_credentials(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
    ) -> std::result::Result<ClearPairingOutcome, DriverError> {
        clear_hue_credentials(host.credentials(), device.metadata)
            .await
            .map_err(DriverError::pairing)?;
        let disconnected = disconnect_after_unpair(host, device.device_id, DESCRIPTOR.id).await;

        Ok(ClearPairingOutcome {
            message: "Hue bridge credentials removed.".to_owned(),
            auth_state: DeviceAuthState::Required,
            disconnected,
        })
    }
}

/// Merge Hue bridge probe hints from config and tracked devices.
#[must_use]
pub fn resolve_hue_probe_bridges_from_sources(
    config: &HueConfig,
    tracked_devices: &[DriverTrackedDevice],
) -> Vec<HueKnownBridge> {
    let mut known_bridges: HashMap<IpAddr, HueKnownBridge> = config
        .bridge_ips
        .iter()
        .copied()
        .map(HueKnownBridge::from_ip)
        .map(|bridge| (bridge.ip, bridge))
        .collect();

    for tracked in tracked_devices {
        let Some(ip) = tracked
            .metadata
            .get("ip")
            .and_then(|value| value.parse::<IpAddr>().ok())
            .and_then(|addr| validate_ip(addr).ok())
        else {
            continue;
        };

        let api_port = network_port_from_metadata(Some(&tracked.metadata), "api_port")
            .unwrap_or(DEFAULT_HUE_API_PORT);
        let bridge_id = tracked
            .metadata
            .get("bridge_id")
            .cloned()
            .unwrap_or_default();
        let model_id = tracked
            .metadata
            .get("model_id")
            .cloned()
            .or_else(|| tracked.info.model.clone())
            .unwrap_or_default();
        let sw_version = tracked
            .metadata
            .get("sw_version")
            .cloned()
            .or_else(|| tracked.info.firmware_version.clone())
            .unwrap_or_default();

        known_bridges
            .entry(ip)
            .and_modify(|existing| {
                if existing.bridge_id.is_empty() {
                    existing.bridge_id.clone_from(&bridge_id);
                }
                if existing.api_port == 0 {
                    existing.api_port = api_port;
                }
                if existing.name.is_empty() {
                    existing.name.clone_from(&tracked.info.name);
                }
                if existing.model_id.is_empty() {
                    existing.model_id.clone_from(&model_id);
                }
                if existing.sw_version.is_empty() {
                    existing.sw_version.clone_from(&sw_version);
                }
            })
            .or_insert_with(|| HueKnownBridge {
                bridge_id,
                ip,
                api_port,
                name: tracked.info.name.clone(),
                model_id,
                sw_version,
            });
    }

    let mut resolved: Vec<_> = known_bridges.into_values().collect();
    resolved.sort_by_key(|bridge| bridge.ip);
    resolved
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHuePairingResult {
    pub device_key: Option<String>,
    pub name: Option<String>,
}

/// Pair directly against a Hue bridge IP and persist credentials.
///
/// # Errors
///
/// Returns an error if the Hue pairing exchange or credential persistence fails.
pub async fn pair_hue_bridge_at_ip(
    credential_store: &CredentialStore,
    bridge_ip: IpAddr,
    bridge_port: u16,
) -> Result<Option<StoredHuePairingResult>> {
    let client = HueBridgeClient::with_port(bridge_ip, bridge_port);
    let Some(pair_result) = client.pair_with_status("hypercolor").await? else {
        return Ok(None);
    };

    let bridge_identity = client.bridge_identity().await.ok();
    let credentials = serde_json::json!({
        "api_key": pair_result.api_key,
        "client_key": pair_result.client_key,
    });

    if let Some(identity) = bridge_identity.as_ref() {
        credential_store
            .store_driver_json(DESCRIPTOR.id, &identity.bridge_id, credentials.clone())
            .await?;
    }
    credential_store
        .store_driver_json(DESCRIPTOR.id, &format!("ip:{bridge_ip}"), credentials)
        .await?;

    Ok(Some(StoredHuePairingResult {
        device_key: bridge_identity
            .as_ref()
            .map(|identity| identity.bridge_id.clone()),
        name: bridge_identity
            .as_ref()
            .map(|identity| identity.name.clone()),
    }))
}

fn hue_credential_keys(metadata: Option<&HashMap<String, String>>) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(bridge_id) = metadata_value(metadata, "bridge_id") {
        push_lookup_key(&mut keys, bridge_id.to_owned());
    }
    if let Some(ip) = metadata_value(metadata, "ip") {
        push_lookup_key(&mut keys, format!("ip:{ip}"));
    }
    keys
}

async fn hue_credentials_present(
    credential_store: &dyn DriverCredentialStore,
    metadata: Option<&HashMap<String, String>>,
) -> Result<bool> {
    for key in hue_credential_keys(metadata) {
        let Some(credentials) = credential_store.get_json(DESCRIPTOR.id, &key).await? else {
            continue;
        };
        if credentials
            .get("api_key")
            .and_then(serde_json::Value::as_str)
            .is_some()
            && credentials
                .get("client_key")
                .and_then(serde_json::Value::as_str)
                .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn clear_hue_credentials(
    credential_store: &dyn DriverCredentialStore,
    metadata: Option<&HashMap<String, String>>,
) -> Result<()> {
    for key in hue_credential_keys(metadata) {
        credential_store.remove(DESCRIPTOR.id, &key).await?;
    }
    Ok(())
}

fn pairing_ip_from_metadata(metadata: Option<&HashMap<String, String>>) -> Option<IpAddr> {
    metadata_value(metadata, "ip").and_then(|value| value.parse::<IpAddr>().ok())
}

fn hue_pairing_descriptor() -> PairingDescriptor {
    PairingDescriptor {
        kind: PairingFlowKind::PhysicalAction,
        title: "Pair Hue Bridge".to_owned(),
        instructions: HUE_PAIRING_INSTRUCTIONS
            .iter()
            .map(|step| (*step).to_owned())
            .collect(),
        action_label: "Pair Bridge".to_owned(),
        fields: Vec::new(),
    }
}
