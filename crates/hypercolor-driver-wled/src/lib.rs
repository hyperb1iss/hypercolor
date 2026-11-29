//! WLED network driver for Hypercolor.
//!
//! Discovers WLED controllers (ESP8266/ESP32) via mDNS and known-IP probing and
//! streams real-time pixel data using DDP (default) or E1.31/sACN. No authentication
//! is required. Both RGB and RGBW formats are supported; per-device protocol selection
//! overrides the driver-level default.

pub mod backend;
#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod describe_tests;
mod scanner;

use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use hypercolor_driver_api::DeviceBackend;
use hypercolor_driver_api::{
    ControlApplyTarget, DeviceBackendFactory, DiscoveryBatch, DiscoveryCapability,
    DiscoveryRequest, DriverConfigProvider, DriverConfigView, DriverContext, DriverControlProvider,
    DriverDescriptor, DriverError, DriverHost, DriverModule, DriverPresentationProvider,
    DriverRuntimeCacheProvider, DriverTrackedDevice, OutputBinding, TrackedDeviceCtx,
    ValidatedControlChanges,
};
use hypercolor_driver_support::http::{
    BoundedHttpClient, BoundedResponse, HttpError, ReadBudget, StatusCode,
};
use hypercolor_driver_support::network::{tracked_fingerprints_by_ip, validate_ip};
use hypercolor_driver_support::{MdnsScope, control_apply, control_surface};
use hypercolor_types::config::DriverConfigEntry;
use hypercolor_types::control::{ControlValue, IpText};
use hypercolor_types::controls::{
    ApplyControlChangesResponse, ApplyImpact, ControlChange, ControlEnumOption,
    ControlFieldDescriptor, ControlGroupKind, ControlSurfaceDocument, ControlValueMap,
    ControlValueType,
};
use hypercolor_types::device::{DeviceClassHint, DriverPresentation, DriverTransportKind};
use hypercolor_types::identity::BackendId;
use serde::{Deserialize, Serialize};
use tracing::debug;

pub use backend::{
    WledBackend, WledColorFormat, WledDevice, WledDeviceInfo, WledLedOutput,
    WledLiveReceiverConfig, WledOutputRun, WledProtocol, WledSegmentInfo,
};
pub use hypercolor_pixel_protocols::ddp::{DdpPacket, DdpSequence, build_ddp_frame};
pub use hypercolor_pixel_protocols::e131::{
    E131_PIXELS_PER_UNIVERSE_RGB, E131_PIXELS_PER_UNIVERSE_RGBW, E131Packet, E131SequenceTracker,
    universes_needed,
};
pub use scanner::{WledKnownTarget, WledScanner};

pub static DESCRIPTOR: DriverDescriptor =
    DriverDescriptor::new("wled", "WLED", DriverTransportKind::Network, true, false);

const FIELD_KNOWN_IPS: &str = "known_ips";
const FIELD_DEFAULT_PROTOCOL: &str = "default_protocol";
const FIELD_REALTIME_HTTP_ENABLED: &str = "realtime_http_enabled";
const FIELD_DEDUP_THRESHOLD: &str = "dedup_threshold";
const DEVICE_FIELD_PROTOCOL: &str = "protocol";
const DEVICE_FIELD_IP: &str = "ip";
const DEVICE_FIELD_HOSTNAME: &str = "hostname";
const DEVICE_FIELD_FIRMWARE_VERSION: &str = "firmware_version";
const DEVICE_FIELD_LED_COUNT: &str = "led_count";
const DEVICE_FIELD_MAX_FPS: &str = "max_fps";
const DEVICE_FIELD_DEDUP_THRESHOLD: &str = "dedup_threshold";
const DEVICE_FIELD_RGBW: &str = "rgbw";

const PROTOCOL_DESCRIPTION: &str =
    "Realtime pixel transport. DDP is preferred; use E1.31 only for sACN workflows.";
const DEDUP_THRESHOLD_DESCRIPTION: &str = "UDP frame suppression tolerance. Keep the default unless network load is causing trouble; 0 disables it.";

/// Largest `/json/info` or `/json/cfg` reply read. WLED serializes both
/// from a fixed JSON buffer of at most 32 KiB, so this is four times the
/// largest stock build, with room for forks that enlarge the buffer.
const WLED_JSON_REPLY_BYTES: usize = 128 * 1024;
const WLED_INFO_TIMEOUT: Duration = Duration::from_secs(5);
/// The least time `/json/cfg` gets after `/json/info`, so a slow info reply
/// still leaves the config a real chance inside the probe round.
const WLED_CFG_MIN_TIMEOUT: Duration = Duration::from_millis(500);

static WLED_INFO_HTTP_CLIENT: LazyLock<Result<BoundedHttpClient, String>> =
    LazyLock::new(|| BoundedHttpClient::new().map_err(|error| error.to_string()));

fn wled_info_http_client() -> Result<&'static BoundedHttpClient> {
    WLED_INFO_HTTP_CLIENT
        .as_ref()
        .map_err(|error| anyhow!("Failed to build shared WLED HTTP client: {error}"))
}

async fn fetch_json(
    client: &BoundedHttpClient,
    url: &str,
    timeout: Duration,
) -> Result<serde_json::Value> {
    client
        .get(url)
        .send(ReadBudget::new(WLED_JSON_REPLY_BYTES, timeout))
        .await
        .and_then(BoundedResponse::error_for_status)
        .with_context(|| format!("HTTP request to {url} failed"))?
        .json()
        .await
        .with_context(|| format!("Failed to parse JSON from {url}"))
}

/// What one probe learned about a controller.
#[derive(Debug)]
struct WledDescription {
    info: backend::WledDeviceInfo,
    /// The controller answered `/json/info` but its output list could not
    /// be read this time: a timeout, a dropped connection, a server error,
    /// or a reply that is not a config. The scan then renews the
    /// controller's presence and keeps the description it verified before,
    /// instead of guessing at its outputs and re-splitting a controller
    /// whose strips are already placed.
    outputs_unread: bool,
}

/// Describe a controller from `/json/info`, with its physical LED outputs
/// from `/json/cfg`.
///
/// Both reads share one probe's time budget. A controller that refuses the
/// config (a client error, or 501 from firmware without the endpoint) is
/// described as one strip.
async fn fetch_wled_info(ip: IpAddr) -> Result<WledDescription> {
    describe_controller(
        wled_info_http_client()?,
        &format!("http://{ip}"),
        WLED_INFO_TIMEOUT,
    )
    .await
}

async fn describe_controller(
    client: &BoundedHttpClient,
    origin: &str,
    budget: Duration,
) -> Result<WledDescription> {
    let deadline = tokio::time::Instant::now() + budget;
    let info_url = format!("{origin}/json/info");
    let json = fetch_json(client, &info_url, budget).await?;
    let mut info = backend::parse_wled_info(&json)?;

    let cfg_url = format!("{origin}/json/cfg");
    let cfg_timeout = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .max(WLED_CFG_MIN_TIMEOUT);
    let outputs_unread = match fetch_json(client, &cfg_url, cfg_timeout).await {
        Ok(cfg) => {
            info.outputs = backend::parse_wled_led_outputs(&cfg);
            false
        }
        Err(error) if config_refused(&error) => {
            debug!(
                origin,
                error = %format!("{error:#}"),
                "WLED controller does not serve its LED outputs; describing it as one strip"
            );
            false
        }
        Err(error) => {
            debug!(
                origin,
                error = %format!("{error:#}"),
                "WLED LED outputs unreadable this scan; keeping the controller's last description"
            );
            true
        }
    };
    Ok(WledDescription {
        info,
        outputs_unread,
    })
}

/// Whether a failed `/json/cfg` read is the controller's standing answer: a
/// client error, or 501 from firmware that has no config endpoint.
fn config_refused(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<HttpError>())
        .is_some_and(|http| match http {
            HttpError::Status(status) => {
                status.is_client_error() || *status == StatusCode::NOT_IMPLEMENTED
            }
            HttpError::ClientBuild(_)
            | HttpError::Transport(_)
            | HttpError::DeadlineExceeded
            | HttpError::BodyTooLarge { .. }
            | HttpError::Json(_) => false,
        })
}

/// Default protocol for WLED realtime streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WledProtocolConfig {
    /// Distributed Display Protocol.
    #[default]
    Ddp,
    /// E1.31 / sACN output.
    E131,
}

/// WLED driver configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WledConfig {
    /// IPs that are always probed during WLED discovery.
    #[serde(default)]
    pub known_ips: Vec<IpAddr>,

    /// Default realtime transport for newly connected WLED devices.
    #[serde(default)]
    pub default_protocol: WledProtocolConfig,

    /// Whether startup/shutdown should toggle WLED realtime mode over HTTP.
    #[serde(default = "bool_true")]
    pub realtime_http_enabled: bool,

    /// Fuzzy frame dedup threshold (0 disables deduplication).
    #[serde(default = "default_dedup_threshold")]
    pub dedup_threshold: u8,
}

impl Default for WledConfig {
    fn default() -> Self {
        Self {
            known_ips: Vec::new(),
            default_protocol: WledProtocolConfig::default(),
            realtime_http_enabled: true,
            dedup_threshold: default_dedup_threshold(),
        }
    }
}

const fn bool_true() -> bool {
    true
}

const fn default_dedup_threshold() -> u8 {
    2
}

#[derive(Clone, Default)]
pub struct WledDriverModule;

impl WledDriverModule {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DriverModule for WledDriverModule {
    fn descriptor(&self) -> &'static DriverDescriptor {
        &DESCRIPTOR
    }

    fn output(&self) -> OutputBinding<'_> {
        OutputBinding::Owned {
            id: BackendId::new(DESCRIPTOR.id).expect("WLED backend ID must be valid"),
            factory: self,
        }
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

    fn runtime_cache(&self) -> Option<&dyn DriverRuntimeCacheProvider> {
        Some(self)
    }
}

impl DeviceBackendFactory for WledDriverModule {
    fn build(
        &self,
        _context: DriverContext,
        config: DriverConfigView<'_>,
    ) -> std::result::Result<Arc<dyn DeviceBackend>, DriverError> {
        let config = config.parse_settings::<WledConfig>()?;
        Ok(Arc::new(build_wled_backend(&config)))
    }
}

impl DriverPresentationProvider for WledDriverModule {
    fn presentation(&self) -> DriverPresentation {
        DriverPresentation {
            label: "WLED".to_owned(),
            short_label: Some("WLED".to_owned()),
            accent_rgb: Some([255, 106, 193]),
            secondary_rgb: Some([128, 255, 234]),
            icon: Some("lightbulb".to_owned()),
            default_device_class: Some(DeviceClassHint::Controller),
        }
    }
}

#[async_trait]
impl DiscoveryCapability for WledDriverModule {
    async fn discover(
        &self,
        host: &dyn DriverHost,
        request: &DiscoveryRequest,
        config: DriverConfigView<'_>,
    ) -> std::result::Result<DiscoveryBatch, DriverError> {
        let config = config.parse_settings::<WledConfig>()?;
        let tracked_devices = host.discovery_state().tracked_devices(DESCRIPTOR.id).await;
        let cached_probe_ips = load_cached_probe_ips(host).map_err(DriverError::discovery)?;
        let cached_targets = load_cached_probe_targets(host).map_err(DriverError::discovery)?;
        let known_targets = resolve_wled_probe_targets_from_sources(
            &config,
            &tracked_devices,
            &cached_probe_ips,
            &cached_targets,
        );
        let mdns = request.mdns_enabled.then_some(MdnsScope::Network);
        let mut scanner = WledScanner::with_known_targets(known_targets, mdns, request.timeout)
            .with_tracked(tracked_fingerprints_by_ip(&tracked_devices));
        scanner.scan().await.map_err(DriverError::discovery)
    }
}

impl DriverConfigProvider for WledDriverModule {
    fn default_config(&self) -> DriverConfigEntry {
        DriverConfigEntry::enabled(BTreeMap::from([
            (FIELD_KNOWN_IPS.to_owned(), serde_json::json!([])),
            (FIELD_DEFAULT_PROTOCOL.to_owned(), serde_json::json!("ddp")),
            (
                FIELD_REALTIME_HTTP_ENABLED.to_owned(),
                serde_json::json!(true),
            ),
            (
                FIELD_DEDUP_THRESHOLD.to_owned(),
                serde_json::json!(default_dedup_threshold()),
            ),
        ]))
    }

    fn validate_config(&self, config: &DriverConfigEntry) -> std::result::Result<(), DriverError> {
        let config = DriverConfigView {
            driver_id: DESCRIPTOR.id,
            entry: config,
        }
        .parse_settings::<WledConfig>()?;
        for ip in config.known_ips {
            validate_ip(ip).map_err(|error| DriverError::Configuration {
                message: format!("invalid WLED known IP {ip}: {error}"),
            })?;
        }
        Ok(())
    }
}

#[async_trait]
impl DriverControlProvider for WledDriverModule {
    async fn driver_surface(
        &self,
        host: &dyn DriverHost,
        config: DriverConfigView<'_>,
    ) -> Result<Option<ControlSurfaceDocument>> {
        let _ = host;
        Ok(Some(wled_driver_control_surface(
            &config.parse_settings::<WledConfig>()?,
        )))
    }

    async fn device_surface(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
    ) -> Result<Option<ControlSurfaceDocument>> {
        let (driver_values, device_values) = if let Some(control_host) = host.control_host() {
            let driver_values = control_host
                .driver_config_store()
                .load_driver_values(DESCRIPTOR.id)
                .await
                .unwrap_or_else(|_| wled_config_values(&WledConfig::default()));
            let device_values = control_host
                .device_config_store()
                .load_device_values(device.device_id)
                .await
                .unwrap_or_default();
            (driver_values, device_values)
        } else {
            (
                wled_config_values(&WledConfig::default()),
                ControlValueMap::new(),
            )
        };

        Ok(Some(wled_device_control_surface(
            device,
            &driver_values,
            &device_values,
        )))
    }

    async fn validate_changes(
        &self,
        host: &dyn DriverHost,
        target: &ControlApplyTarget<'_>,
        changes: &[ControlChange],
    ) -> Result<ValidatedControlChanges> {
        let _ = host;
        validate_wled_driver_changes(target, changes)
    }

    async fn apply_changes(
        &self,
        host: &dyn DriverHost,
        target: &ControlApplyTarget<'_>,
        changes: ValidatedControlChanges,
    ) -> Result<ApplyControlChangesResponse> {
        match target {
            ControlApplyTarget::Driver { driver_id, config } => {
                if *driver_id != DESCRIPTOR.id {
                    bail!("WLED controls cannot apply to driver '{driver_id}'");
                }

                let values = wled_config_values(&config.parse_settings::<WledConfig>()?);
                control_apply::apply_driver_value_changes(host, DESCRIPTOR.id, values, changes)
                    .await
            }
            ControlApplyTarget::Device { device } => {
                if device.info.driver_id() != DESCRIPTOR.id {
                    bail!(
                        "WLED controls cannot apply to device owned by '{}'",
                        device.info.driver_id()
                    );
                }

                let control_host = host
                    .control_host()
                    .ok_or_else(|| anyhow!("driver control host services are unavailable"))?;
                let driver_values = control_host
                    .driver_config_store()
                    .load_driver_values(DESCRIPTOR.id)
                    .await
                    .unwrap_or_else(|_| wled_config_values(&WledConfig::default()));
                let existing_device_values = control_host
                    .device_config_store()
                    .load_device_values(device.device_id)
                    .await?;
                let values = wled_effective_device_values(&driver_values, &existing_device_values);
                let (values, previous_revision, revision) = control_apply::apply_value_changes(
                    values,
                    &changes.changes,
                    |values| wled_device_control_revision(device, values),
                    |change| {
                        if change.field_id == DEVICE_FIELD_PROTOCOL {
                            wled_protocol_control_value(Some(&change.value))
                        } else {
                            change.value.clone()
                        }
                    },
                );
                control_host
                    .device_config_store()
                    .save_device_values(device.device_id, values.clone())
                    .await?;

                Ok(control_apply::apply_response(
                    format!("driver:{}:device:{}", DESCRIPTOR.id, device.device_id),
                    previous_revision,
                    revision,
                    changes,
                    values,
                ))
            }
        }
    }
}

#[must_use]
pub fn wled_driver_control_surface(config: &WledConfig) -> ControlSurfaceDocument {
    let mut document = control_surface::driver_surface(DESCRIPTOR.id);
    document.groups.extend([
        control_surface::group("connection", "Connection", ControlGroupKind::Connection, 0),
        control_surface::group("output", "Output", ControlGroupKind::Output, 10),
    ]);
    document.fields = wled_driver_control_fields();
    document.values = wled_config_values(config);
    document.revision = control_surface::value_map_revision(&document.values);
    control_surface::mark_fields_available(&mut document);
    document
}

#[must_use]
pub fn wled_device_control_surface(
    device: &TrackedDeviceCtx<'_>,
    driver_values: &ControlValueMap,
    device_values: &ControlValueMap,
) -> ControlSurfaceDocument {
    let mut document = control_surface::device_surface(DESCRIPTOR.id, device.device_id);
    document.groups.extend([
        control_surface::group("connection", "Connection", ControlGroupKind::Connection, 0),
        control_surface::group("output", "Output", ControlGroupKind::Output, 10),
        control_surface::group(
            "diagnostics",
            "Diagnostics",
            ControlGroupKind::Diagnostics,
            20,
        ),
    ]);
    document.fields.extend(wled_device_control_fields());
    document.values = wled_effective_device_values(driver_values, device_values);

    if let Some(metadata) = device.metadata {
        control_surface::push_metadata_value(
            &mut document,
            DESCRIPTOR.id,
            metadata,
            DEVICE_FIELD_IP,
            "IP Address",
            "connection",
            ControlValueType::IpAddress,
            |raw| IpText::new(raw).ok().map(ControlValue::Ip),
            0,
        );
        control_surface::push_metadata_value(
            &mut document,
            DESCRIPTOR.id,
            metadata,
            DEVICE_FIELD_HOSTNAME,
            "Hostname",
            "connection",
            control_surface::string_value_type(Some(255)),
            |raw| Some(ControlValue::Text(raw)),
            10,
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
            20,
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
        30,
    );
    control_surface::push_readonly_value(
        &mut document,
        DESCRIPTOR.id,
        DEVICE_FIELD_MAX_FPS,
        "Max FPS",
        "diagnostics",
        control_surface::integer_value_type(0, None),
        ControlValue::Int(i64::from(device.info.capabilities.max_fps)),
        40,
    );

    if let Some(rgbw) = device.info.segments.first().map(|segment| {
        matches!(
            segment.color_format,
            hypercolor_types::device::DeviceColorFormat::Rgbw
        )
    }) {
        control_surface::push_readonly_value(
            &mut document,
            DESCRIPTOR.id,
            DEVICE_FIELD_RGBW,
            "RGBW",
            "diagnostics",
            ControlValueType::Bool,
            ControlValue::Bool(rgbw),
            50,
        );
    }

    control_surface::mark_fields_available(&mut document);
    document.revision = wled_device_control_revision(device, &document.values);
    document
}

fn validate_wled_driver_changes(
    target: &ControlApplyTarget<'_>,
    changes: &[ControlChange],
) -> Result<ValidatedControlChanges> {
    let fields = match target {
        ControlApplyTarget::Driver { driver_id, .. } => {
            if *driver_id != DESCRIPTOR.id {
                bail!("WLED controls cannot validate driver '{driver_id}'");
            }
            wled_driver_control_fields()
        }
        ControlApplyTarget::Device { device } => {
            if device.info.driver_id() != DESCRIPTOR.id {
                bail!(
                    "WLED controls cannot validate device owned by '{}'",
                    device.info.driver_id()
                );
            }
            wled_device_control_fields()
        }
    };

    control_apply::validate_control_changes("WLED", fields, changes, |change| {
        if change.field_id == FIELD_KNOWN_IPS {
            control_surface::validate_control_ip_list("WLED known IP", &change.value)?;
        }
        Ok(())
    })
}

fn wled_driver_control_fields() -> Vec<ControlFieldDescriptor> {
    vec![
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_KNOWN_IPS,
            "Known IPs",
            None,
            Some("connection"),
            control_surface::ip_list_value_type(64),
            ApplyImpact::DiscoveryRescan,
            0,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_DEFAULT_PROTOCOL,
            "Default Streaming Protocol",
            Some(PROTOCOL_DESCRIPTION),
            Some("output"),
            ControlValueType::Enum {
                options: vec![
                    ControlEnumOption::new("ddp", "DDP"),
                    ControlEnumOption::new("e131", "E1.31"),
                ],
            },
            ApplyImpact::BackendRebind,
            10,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_REALTIME_HTTP_ENABLED,
            "Realtime HTTP",
            None,
            Some("output"),
            ControlValueType::Bool,
            ApplyImpact::BackendRebind,
            20,
        ),
        control_surface::driver_field(
            DESCRIPTOR.id,
            FIELD_DEDUP_THRESHOLD,
            "Frame Dedup Tolerance",
            Some(DEDUP_THRESHOLD_DESCRIPTION),
            Some("output"),
            control_surface::integer_value_type(0, Some(i64::from(u8::MAX))),
            ApplyImpact::Live,
            30,
        ),
    ]
}

fn wled_device_control_fields() -> Vec<ControlFieldDescriptor> {
    vec![control_surface::device_config_field(
        DESCRIPTOR.id,
        DEVICE_FIELD_PROTOCOL,
        "Streaming Protocol",
        Some(PROTOCOL_DESCRIPTION),
        "output",
        ControlValueType::Enum {
            options: vec![
                ControlEnumOption::new("ddp", "DDP"),
                ControlEnumOption::new("e131", "E1.31"),
            ],
        },
        ApplyImpact::DeviceReconnect,
        0,
    )]
}

fn wled_device_control_revision(device: &TrackedDeviceCtx<'_>, values: &ControlValueMap) -> u64 {
    let mut payload = Vec::new();
    payload.extend_from_slice(device.device_id.to_string().as_bytes());
    payload.extend_from_slice(device.info.name.as_bytes());
    payload.extend_from_slice(&device.info.total_led_count().to_le_bytes());
    payload.extend_from_slice(&device.info.capabilities.max_fps.to_le_bytes());
    if let Some(firmware_version) = &device.info.firmware_version {
        payload.extend_from_slice(firmware_version.as_bytes());
    }
    control_surface::extend_metadata_revision(&mut payload, device.metadata);
    control_surface::extend_value_map_revision(&mut payload, values);
    control_surface::revision_hash(&payload)
}

fn wled_effective_device_values(
    driver_values: &ControlValueMap,
    device_values: &ControlValueMap,
) -> ControlValueMap {
    let mut values = ControlValueMap::from([(
        DEVICE_FIELD_PROTOCOL.to_owned(),
        wled_protocol_control_value(driver_values.get(FIELD_DEFAULT_PROTOCOL)),
    )]);
    for (key, value) in device_values {
        match key.as_str() {
            DEVICE_FIELD_PROTOCOL => {
                values.insert(key.clone(), wled_protocol_control_value(Some(value)));
            }
            DEVICE_FIELD_DEDUP_THRESHOLD => {}
            _ => {
                values.insert(key.clone(), value.clone());
            }
        }
    }
    values
}

fn wled_protocol_control_value(value: Option<&ControlValue>) -> ControlValue {
    match value {
        Some(ControlValue::Enum(protocol) | ControlValue::Text(protocol))
            if matches!(protocol.as_str(), "ddp" | "e131") =>
        {
            ControlValue::Enum(protocol.clone())
        }
        _ => ControlValue::Enum("ddp".to_owned()),
    }
}

fn wled_config_values(config: &WledConfig) -> ControlValueMap {
    ControlValueMap::from([
        (
            FIELD_KNOWN_IPS.to_owned(),
            ControlValue::List(
                config
                    .known_ips
                    .iter()
                    .map(|ip| ControlValue::Ip(IpText::from(*ip)))
                    .collect(),
            ),
        ),
        (
            FIELD_DEFAULT_PROTOCOL.to_owned(),
            ControlValue::Enum(
                match config.default_protocol {
                    WledProtocolConfig::Ddp => "ddp",
                    WledProtocolConfig::E131 => "e131",
                }
                .to_owned(),
            ),
        ),
        (
            FIELD_REALTIME_HTTP_ENABLED.to_owned(),
            ControlValue::Bool(config.realtime_http_enabled),
        ),
        (
            FIELD_DEDUP_THRESHOLD.to_owned(),
            ControlValue::Int(i64::from(config.dedup_threshold)),
        ),
    ])
}

#[async_trait]
impl DriverRuntimeCacheProvider for WledDriverModule {
    async fn snapshot(
        &self,
        host: &dyn DriverHost,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>> {
        let tracked_devices = host.discovery_state().tracked_devices(DESCRIPTOR.id).await;
        let cached_probe_ips = load_cached_probe_ips(host)?;
        let cached_targets = load_cached_probe_targets(host)?;
        let probe_ips = resolve_wled_probe_ips_from_sources(
            &WledConfig::default(),
            &tracked_devices,
            &cached_probe_ips,
            &cached_targets,
        );
        let probe_targets = resolve_wled_probe_targets_from_sources(
            &WledConfig::default(),
            &tracked_devices,
            &cached_probe_ips,
            &cached_targets,
        );

        Ok(std::collections::BTreeMap::from([
            (
                "probe_ips".to_owned(),
                serde_json::to_value(probe_ips).context("failed to serialize WLED probe IPs")?,
            ),
            (
                "probe_targets".to_owned(),
                serde_json::to_value(probe_targets)
                    .context("failed to serialize WLED probe targets")?,
            ),
        ]))
    }

    fn forget_device(
        &self,
        cache: &BTreeMap<String, serde_json::Value>,
        device: &DriverTrackedDevice,
    ) -> Result<BTreeMap<String, serde_json::Value>> {
        let mut updated = cache.clone();
        let mut probe_ips: Vec<IpAddr> = cache
            .get("probe_ips")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .context("failed to parse cached WLED probe IPs")?
            .unwrap_or_default();
        let mut probe_targets: Vec<WledKnownTarget> = cache
            .get("probe_targets")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .context("failed to parse cached WLED probe targets")?
            .unwrap_or_default();
        let device_ip = device
            .metadata
            .get("ip")
            .and_then(|ip| ip.parse::<IpAddr>().ok());
        let mut forgotten_ips = device_ip.into_iter().collect::<HashSet<_>>();

        probe_targets.retain(|target| {
            let fingerprint_matches = device
                .fingerprint
                .as_ref()
                .is_some_and(|fingerprint| target.fingerprint.as_ref() == Some(fingerprint));
            let ip_matches = device_ip.is_some_and(|ip| target.ip == ip);
            if fingerprint_matches || ip_matches {
                forgotten_ips.insert(target.ip);
                false
            } else {
                true
            }
        });
        probe_ips.retain(|ip| !forgotten_ips.contains(ip));

        updated.insert(
            "probe_ips".to_owned(),
            serde_json::to_value(probe_ips).context("failed to serialize WLED probe IPs")?,
        );
        updated.insert(
            "probe_targets".to_owned(),
            serde_json::to_value(probe_targets)
                .context("failed to serialize WLED probe targets")?,
        );
        Ok(updated)
    }
}

/// Build the runtime WLED backend using driver configuration.
#[must_use]
pub fn build_wled_backend(config: &WledConfig) -> WledBackend {
    let mut backend = WledBackend::new();
    let protocol = match config.default_protocol {
        WledProtocolConfig::Ddp => WledProtocol::Ddp,
        WledProtocolConfig::E131 => WledProtocol::E131,
    };
    backend.set_protocol(protocol);
    backend.set_realtime_http_enabled(config.realtime_http_enabled);
    backend.set_dedup_threshold(config.dedup_threshold);
    backend
}

/// Merge WLED probe IPs from config, tracked devices, and cached discovery.
#[must_use]
pub fn resolve_wled_probe_ips_from_sources(
    config: &WledConfig,
    tracked_devices: &[DriverTrackedDevice],
    cached_probe_ips: &[IpAddr],
    cached_targets: &[WledKnownTarget],
) -> Vec<IpAddr> {
    let configured_ips: HashSet<IpAddr> = config.known_ips.iter().copied().collect();
    let tracked_targets = tracked_devices
        .iter()
        .filter_map(tracked_wled_target)
        .collect::<Vec<_>>();
    let moved_ips = cached_targets
        .iter()
        .filter(|cached| {
            cached.fingerprint.as_ref().is_some_and(|fingerprint| {
                tracked_targets.iter().any(|tracked| {
                    tracked.fingerprint.as_ref() == Some(fingerprint) && tracked.ip != cached.ip
                })
            })
        })
        .map(|target| target.ip)
        .collect::<HashSet<_>>();
    let mut known_ips = configured_ips.clone();
    known_ips.extend(
        cached_probe_ips
            .iter()
            .copied()
            .filter(|ip| configured_ips.contains(ip) || !moved_ips.contains(ip)),
    );
    known_ips.extend(
        cached_targets
            .iter()
            .map(|target| target.ip)
            .filter(|ip| configured_ips.contains(ip) || !moved_ips.contains(ip)),
    );
    known_ips.extend(tracked_targets.iter().map(|target| target.ip));

    let mut resolved: Vec<IpAddr> = known_ips.into_iter().collect();
    resolved.sort_unstable();
    resolved
}

/// Merge WLED probe targets from config, tracked devices, and cached discovery.
#[must_use]
pub fn resolve_wled_probe_targets_from_sources(
    config: &WledConfig,
    tracked_devices: &[DriverTrackedDevice],
    cached_probe_ips: &[IpAddr],
    cached_targets: &[WledKnownTarget],
) -> Vec<WledKnownTarget> {
    let configured_ips = config.known_ips.iter().copied().collect::<HashSet<_>>();
    let mut known_targets: std::collections::HashMap<IpAddr, WledKnownTarget> = config
        .known_ips
        .iter()
        .copied()
        .map(WledKnownTarget::from_ip)
        .map(|target| (target.ip, target))
        .collect();

    for ip in cached_probe_ips {
        known_targets
            .entry(*ip)
            .or_insert_with(|| WledKnownTarget::from_ip(*ip));
    }

    for target in cached_targets {
        known_targets
            .entry(target.ip)
            .and_modify(|existing| existing.merge_from(target))
            .or_insert_with(|| target.clone());
    }

    for mut target in tracked_devices.iter().filter_map(tracked_wled_target) {
        if let Some(fingerprint) = target.fingerprint.as_ref() {
            let prior_ips = known_targets
                .iter()
                .filter(|(ip, known)| {
                    **ip != target.ip && known.fingerprint.as_ref() == Some(fingerprint)
                })
                .map(|(ip, _)| *ip)
                .collect::<Vec<_>>();
            for prior_ip in prior_ips {
                if let Some(prior) = known_targets.remove(&prior_ip) {
                    target.merge_from(&prior);
                }
                if configured_ips.contains(&prior_ip) {
                    known_targets.insert(prior_ip, WledKnownTarget::from_ip(prior_ip));
                }
            }
        }

        known_targets
            .entry(target.ip)
            .and_modify(|existing| {
                existing.merge_from(&target);
                existing.refresh_from(&target);
            })
            .or_insert(target);
    }

    let mut resolved: Vec<WledKnownTarget> = known_targets.into_values().collect();
    resolved.sort_by_key(|target| target.ip);
    resolved
}

fn tracked_wled_target(tracked: &DriverTrackedDevice) -> Option<WledKnownTarget> {
    let ip = tracked.metadata.get("ip")?.parse::<IpAddr>().ok()?;
    let ip = validate_ip(ip).ok()?;

    Some(WledKnownTarget {
        ip,
        hostname: tracked.metadata.get("hostname").cloned(),
        fingerprint: tracked.fingerprint.clone(),
        extra: BTreeMap::new(),
    })
}

fn load_cached_probe_ips(host: &dyn DriverHost) -> Result<Vec<IpAddr>> {
    host.discovery_state()
        .load_cached_json(DESCRIPTOR.id, "probe_ips")?
        .map(serde_json::from_value)
        .transpose()
        .context("failed to parse cached WLED probe IPs")
        .map(Option::unwrap_or_default)
}

fn load_cached_probe_targets(host: &dyn DriverHost) -> Result<Vec<WledKnownTarget>> {
    host.discovery_state()
        .load_cached_json(DESCRIPTOR.id, "probe_targets")?
        .map(serde_json::from_value)
        .transpose()
        .context("failed to parse cached WLED probe targets")
        .map(Option::unwrap_or_default)
}
