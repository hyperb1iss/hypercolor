//! HTTP + WebSocket client for daemon communication.
//!
//! Manages the connection to Hypercolor daemons, including mDNS discovery,
//! server switching, REST bootstrap, and WebSocket subscriptions.

use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hypercolor_core::config::{paths, servers};
use hypercolor_core::device::discover_servers;
use hypercolor_types::api::ApiResponse;
use hypercolor_types::api::devices::{DeviceListResponse, DeviceSummary};
use hypercolor_types::api::drivers::{DriverListResponse, DriverSummary};
use hypercolor_types::api::effects::{EffectListResponse, EffectSummary};
use hypercolor_types::api::output::{OutputPowerMode, OutputResource};
use hypercolor_types::api::scene::{
    PatchZoneRequest, SceneDocument, ZoneListResponse, ZoneSummary,
};
use hypercolor_types::api::scenes::{SceneListResponse, SceneSummary};
use hypercolor_types::api::system::{SystemResource, SystemStatus};
use hypercolor_types::scene::ZoneRole;
use hypercolor_types::server::{DiscoveredServer, ServerIdentity};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use tracing::{debug, error, info, warn};
use url::Url;

use crate::state::{
    AppState, DaemonMessage, EffectInfo, SceneInfo, ServerEntry, StateUpdate, TrayCommand,
    WsEventMessage, WsHello,
};
use crate::zone_tracker::{LifecycleRoute, ZoneTracker};

/// Interval between reconnection attempts when the daemon is unreachable.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(5);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const SUBSCRIPTION_TIMEOUT: Duration = Duration::from_secs(5);
/// How long zone events gather before one zone list refetch answers them
/// all. A slider drag elsewhere sends a zone event per tick; the menu needs
/// the state the burst lands on, not every step of it.
const ZONES_REFRESH_COALESCE: Duration = Duration::from_millis(150);

/// Fetch the daemon's registered driver modules (`GET /api/v1/drivers`).
///
/// Loopback reads need no credential, so this is a plain request against
/// `base_url`; the caller supplies the client so timeouts stay in one place.
///
/// # Errors
///
/// Returns an error when the daemon is unreachable, answers with a non-2xx
/// status, or returns a body that does not match the drivers contract.
pub async fn fetch_driver_summaries(
    http: &reqwest::Client,
    base_url: &str,
) -> anyhow::Result<Vec<DriverSummary>> {
    let url = format!("{}/api/v1/drivers", base_url.trim_end_matches('/'));
    let response = http.get(&url).send().await?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("GET /api/v1/drivers answered {status}");
    }
    let body: ApiResponse<DriverListResponse> = response.json().await?;
    Ok(body.data.items)
}

/// Largest page size `GET /api/v1/devices` accepts.
const DEVICE_PAGE_LIMIT: u64 = 200;

/// Fetch every device the daemon knows (`GET /api/v1/devices`), following
/// the offset pages until `has_more` clears.
///
/// # Errors
///
/// Returns an error when the daemon is unreachable, answers with a non-2xx
/// status, or returns a body that does not match the devices contract.
pub async fn fetch_device_summaries(
    http: &reqwest::Client,
    base_url: &str,
) -> anyhow::Result<Vec<DeviceSummary>> {
    let base = base_url.trim_end_matches('/');
    let mut devices = Vec::new();
    let mut offset: u64 = 0;
    loop {
        let url = format!("{base}/api/v1/devices?offset={offset}&limit={DEVICE_PAGE_LIMIT}");
        let response = http.get(&url).send().await?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("GET /api/v1/devices answered {status}");
        }
        let body: ApiResponse<DeviceListResponse> = response.json().await?;
        let fetched = u64::try_from(body.data.items.len()).unwrap_or(u64::MAX);
        devices.extend(body.data.items);
        match body.data.page {
            Some(page) if page.has_more && fetched > 0 => {
                offset = page.offset.saturating_add(page.limit.max(fetched));
            }
            _ => return Ok(devices),
        }
    }
}

type EventSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Build an HTTP client for a daemon.
///
/// Building one loads the system's CA certificates and fails when there are
/// none. The daemon on this computer speaks plain HTTP, so the app does
/// without them, and only a daemon behind HTTPS stays out of reach.
pub(crate) fn http_client(timeout: Option<Duration>) -> reqwest::Result<reqwest::Client> {
    let builder = || {
        let builder = reqwest::Client::builder();
        match timeout {
            Some(timeout) => builder.timeout(timeout),
            None => builder,
        }
    };
    builder().build().or_else(|error| {
        tracing::warn!(%error, "no usable CA certificates; daemons behind HTTPS stay out of reach");
        builder().tls_certs_only([]).build()
    })
}

/// Manages communication with the Hypercolor daemon.
pub struct DaemonClient {
    base_url: String,
    app_url: String,
    app_peer: Option<DiscoveredServer>,
    active_server_id: Option<String>,
    active_api_key: Option<String>,
    known_servers: Vec<ServerEntry>,
    stored_api_keys: Vec<StoredServerApiKey>,
    tx: mpsc::Sender<DaemonMessage>,
    http: reqwest::Client,
    /// When the zone list refetch that answers pending zone events runs.
    zones_refresh_at: Option<tokio::time::Instant>,
    /// The zone list, and which zone news the tray thread has to hear.
    zones: ZoneTracker,
}

impl DaemonClient {
    /// Create a tray client for the same daemon the app supervises.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured endpoint cannot serve the daemon API.
    pub fn new(tx: mpsc::Sender<DaemonMessage>) -> anyhow::Result<Self> {
        Self::with_target(tx, &crate::daemon_base_url(), load_server_api_keys())
    }

    fn with_target(
        tx: mpsc::Sender<DaemonMessage>,
        target: &str,
        stored_api_keys: Vec<StoredServerApiKey>,
    ) -> anyhow::Result<Self> {
        let url = Url::parse(target)?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https"),
            "HYPERCOLOR_URL must use HTTP or HTTPS"
        );
        let app_url = url.origin().ascii_serialization();
        Ok(Self {
            base_url: app_url.clone(),
            app_url,
            app_peer: None,
            active_server_id: None,
            active_api_key: None,
            known_servers: Vec::new(),
            stored_api_keys,
            tx,
            http: http_client(Some(HTTP_TIMEOUT))?,
            zones_refresh_at: None,
            zones: ZoneTracker::default(),
        })
    }

    /// Watch the selected daemon until the tray quits.
    pub async fn run(&mut self, mut commands: UnboundedReceiver<TrayCommand>) {
        self.refresh_servers().await;
        self.run_connections(&mut commands).await;
    }

    async fn run_connections(&mut self, commands: &mut UnboundedReceiver<TrayCommand>) {
        let mut retry = tokio::time::Instant::now();
        loop {
            // A server choice can interrupt a pending handshake or retry.
            // Never replay lighting commands queued for an earlier connection.
            let connection = tokio::select! {
                biased;
                command = commands.recv() => {
                    match command {
                        None | Some(TrayCommand::Quit) => return,
                        Some(command @ (TrayCommand::SwitchServer(_)
                            | TrayCommand::UseDefaultServer
                            | TrayCommand::RefreshServers)) => {
                            if self.handle_command(command).await {
                                retry = tokio::time::Instant::now();
                            }
                        }
                        Some(_) => {}
                    }
                    continue;
                }
                result = async {
                    tokio::time::sleep_until(retry).await;
                    self.connect().await
                } => result,
            };
            let result = match connection {
                Ok(socket) => self.watch(socket, commands).await,
                Err(error) => Err(error),
            };
            let _ = self.tx.send(DaemonMessage::Disconnected);
            match result {
                Ok(true) => return,
                Ok(false) => retry = tokio::time::Instant::now(),
                Err(error) => {
                    debug!("Daemon connection failed: {error}; retrying in 5s");
                    retry = tokio::time::Instant::now() + RECONNECT_INTERVAL;
                }
            }
        }
    }

    fn ws_url(&self) -> anyhow::Result<String> {
        let base = crate::supervisor::daemon_events_socket_url(&Url::parse(&self.base_url)?)
            .ok_or_else(|| anyhow::anyhow!("unsupported daemon URL"))?;
        Ok(match &self.active_api_key {
            Some(key) => format!("{base}?token={}", percent_encode(key)),
            None => base.to_string(),
        })
    }

    async fn connect(&mut self) -> anyhow::Result<EventSocket> {
        let (mut socket, _) = connect_async(self.ws_url()?).await?;
        let subscribe_msg = serde_json::json!({
            "type": "subscribe",
            "topics": [{ "topic": "events" }]
        });
        socket
            .send(Message::Text(subscribe_msg.to_string().into()))
            .await?;
        wait_for_subscription_ack(&mut socket, SUBSCRIPTION_TIMEOUT).await?;

        let state = self.fetch_initial_state().await?;
        if let (Some(expected_id), Some(server)) = (&self.active_server_id, &state.server_identity)
            && expected_id != &server.instance_id
        {
            anyhow::bail!(
                "discovered server identity changed from {expected_id} to {}",
                server.instance_id
            );
        }
        if self.active_server_id.is_none() {
            self.active_server_id = state
                .server_identity
                .as_ref()
                .map(|server| server.instance_id.clone());
        }
        self.send_connected(state);

        info!("Connected to daemon WebSocket");
        Ok(socket)
    }

    async fn watch(
        &mut self,
        mut socket: EventSocket,
        commands: &mut UnboundedReceiver<TrayCommand>,
    ) -> anyhow::Result<bool> {
        loop {
            let zones_due = self.zones_refresh_at;
            tokio::select! {
                () = async move {
                    match zones_due {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.zones_refresh_at = None;
                    self.refresh_zones().await;
                }
                ws_msg = socket.next() => {
                    match ws_msg {
                        Some(Ok(Message::Text(text))) => {
                            self.handle_ws_message(&text).await?;
                        }
                        Some(Ok(Message::Ping(payload))) => {
                            let _ = socket.send(Message::Pong(payload)).await;
                        }
                        Some(Ok(Message::Close(_))) | None => anyhow::bail!("WebSocket connection closed"),
                        Some(Err(error)) => return Err(error.into()),
                        _ => {}
                    }
                }
                cmd = commands.recv() => {
                    match cmd {
                        Some(TrayCommand::Quit) | None => return Ok(true),
                        Some(command) => {
                            if self.handle_command(command).await {
                                return Ok(false);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Fetch initial state from the daemon REST API.
    async fn fetch_initial_state(&mut self) -> anyhow::Result<AppState> {
        let system = self.fetch_system().await?;
        let server = system.identity;
        let status = system
            .status
            .ok_or_else(|| anyhow::anyhow!("System status requires daemon read access"))?;
        let power = self.fetch_output().await?;

        let effects_url = format!("{}/api/v1/effects", self.base_url);
        let effects_resp: ApiResponse<EffectListResponse> = self
            .auth_request(self.http.get(&effects_url))
            .send()
            .await?
            .json()
            .await?;
        let effects: Vec<EffectInfo> = effects_resp
            .data
            .items
            .into_iter()
            .map(|item: EffectSummary| EffectInfo {
                id: item.id,
                name: item.name,
            })
            .collect();

        let scenes_url = format!("{}/api/v1/scenes", self.base_url);
        let scenes: Vec<SceneInfo> =
            match self.auth_request(self.http.get(&scenes_url)).send().await {
                Ok(response) => {
                    let scene_resp: Result<ApiResponse<SceneListResponse>, _> =
                        response.json().await;
                    scene_resp
                        .ok()
                        .map(|list| {
                            list.data
                                .items
                                .into_iter()
                                .map(|item: SceneSummary| SceneInfo {
                                    id: item.id,
                                    name: item.name,
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                }
                Err(error) => {
                    debug!("Failed to fetch scenes: {error}");
                    Vec::new()
                }
            };

        // A daemon from before the zone list route has none; the tray then
        // follows the primary zone the way it always did.
        let listing = match self.fetch_zones().await {
            Ok(summaries) => Some(summaries),
            Err(error) => {
                debug!("Failed to fetch zones: {error}");
                None
            }
        };
        let zones = self.zones.connected(listing);

        let active_effect = status.active_effect.and_then(|name| {
            effects
                .iter()
                .find(|effect| effect.name == name)
                .cloned()
                .or_else(|| {
                    Some(EffectInfo {
                        id: String::new(),
                        name,
                    })
                })
        });

        let server_identity = ServerIdentity {
            instance_id: server.instance_id,
            instance_name: server.instance_name,
            version: server.version,
        };

        let mut state = AppState {
            connected: true,
            running: status.running,
            paused: power.power == OutputPowerMode::Paused,
            brightness: status.global_brightness,
            active_effect,
            zones: Vec::new(),
            active_scene_name: status.active_scene,
            scene_snapshot_locked: status.active_scene_snapshot_locked,
            device_count: status.device_count,
            effects,
            scenes,
            server_identity: Some(server_identity.clone()),
            servers: self.known_servers.clone(),
            active_server: self.active_peer_index(),
        };
        // The zone list names the primary zone's effect with its id, which
        // the status's bare effect name cannot.
        if !zones.is_empty() {
            state
                .apply_daemon_message(DaemonMessage::StateUpdate(StateUpdate::ZonesChanged(zones)));
        }
        Ok(state)
    }

    /// Hand the tray thread a full state.
    fn send_connected(&mut self, state: AppState) {
        self.zones_refresh_at = None;
        let _ = self.tx.send(DaemonMessage::Connected(Box::new(state)));
    }

    /// Fetch the live scene's zones (`GET /api/v1/scene/zones`).
    async fn fetch_zones(&self) -> anyhow::Result<Vec<ZoneSummary>> {
        let url = format!("{}/api/v1/scene/zones", self.base_url);
        let response = self.auth_request(self.http.get(&url)).send().await?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("GET /api/v1/scene/zones answered {status}");
        }
        let body: ApiResponse<ZoneListResponse> = response.json().await?;
        Ok(body.data.items)
    }

    /// Whether `zone_id` is the live scene's primary zone, read from
    /// `GET /api/v1/scene`: the header's zone when there is no zone list.
    async fn is_primary_zone(&self, zone_id: &str) -> bool {
        let url = format!("{}/api/v1/scene", self.base_url);
        let scene = async {
            let response: ApiResponse<SceneDocument> = self
                .auth_request(self.http.get(&url))
                .send()
                .await?
                .json()
                .await?;
            anyhow::Ok(response.data)
        };
        match scene.await {
            Ok(scene) => scene
                .zones
                .iter()
                .any(|zone| zone.role == ZoneRole::Primary && zone.id.to_string() == zone_id),
            Err(error) => {
                debug!("Failed to resolve primary zone for lifecycle event: {error}");
                false
            }
        }
    }

    /// Run one zone list refetch soon, answering every zone event that
    /// arrives before it.
    fn schedule_zones_refresh(&mut self) {
        if self.zones_refresh_at.is_none() {
            self.zones_refresh_at = Some(tokio::time::Instant::now() + ZONES_REFRESH_COALESCE);
        }
    }

    /// Refetch the zone list and pass it on when it changed.
    async fn refresh_zones(&mut self) {
        match self.fetch_zones().await {
            Ok(summaries) => {
                if let Some(zones) = self.zones.refreshed(summaries) {
                    let _ = self
                        .tx
                        .send(DaemonMessage::StateUpdate(StateUpdate::ZonesChanged(zones)));
                }
            }
            Err(error) => debug!("Failed to refresh tray zones: {error}"),
        }
    }

    async fn fetch_status(&self) -> anyhow::Result<SystemStatus> {
        self.fetch_system()
            .await?
            .status
            .ok_or_else(|| anyhow::anyhow!("System status requires daemon read access"))
    }

    async fn fetch_system(&self) -> anyhow::Result<SystemResource> {
        let url = format!("{}/api/v1/system", self.base_url);
        let response: ApiResponse<SystemResource> = self
            .auth_request(self.http.get(&url))
            .send()
            .await?
            .json()
            .await?;
        Ok(response.data)
    }

    async fn fetch_output(&self) -> anyhow::Result<OutputResource> {
        let url = format!("{}/api/v1/output", self.base_url);
        let response: ApiResponse<OutputResource> = self
            .auth_request(self.http.get(&url))
            .send()
            .await?
            .json()
            .await?;
        Ok(response.data)
    }

    /// Parse a WebSocket text message and send a state update if relevant.
    async fn handle_ws_message(&mut self, text: &str) -> anyhow::Result<()> {
        let Ok(msg) = serde_json::from_str::<WsEventMessage>(text) else {
            debug!("Ignoring unparseable WS message");
            return Ok(());
        };

        if msg.msg_type == "hello"
            && let Ok(hello) = serde_json::from_str::<WsHello>(text)
            && let Some(state) = hello.state
        {
            let _ = self
                .tx
                .send(DaemonMessage::StateUpdate(StateUpdate::Snapshot {
                    running: state.running,
                    paused: state.paused,
                    brightness: state.brightness,
                    device_count: state.device_count,
                }));
            return Ok(());
        }

        if msg.msg_type != "event" {
            return Ok(());
        }

        if msg.requires_full_resync() {
            let state = self.fetch_initial_state().await?;
            self.send_connected(state);
            return Ok(());
        }

        if msg.changes_zone_list() {
            self.schedule_zones_refresh();
        }

        // Effect events arrive for every zone; only the header's zone
        // changes what the tray shows.
        if let Some(route) = self.zones.route(&msg) {
            let update = match route {
                LifecycleRoute::Header(update) => Some(update),
                LifecycleRoute::Quiet => None,
                LifecycleRoute::UnknownZone => {
                    self.schedule_zones_refresh();
                    None
                }
                LifecycleRoute::Unlisted(update) => {
                    self.schedule_zones_refresh();
                    match msg.zone_id() {
                        Some(zone_id) if self.is_primary_zone(zone_id).await => Some(update),
                        _ => None,
                    }
                }
            };
            if let Some(update) = update {
                let _ = self.tx.send(DaemonMessage::StateUpdate(update));
            }
            return Ok(());
        }

        let update = match msg.event.as_str() {
            "active_scene_changed" => {
                let scene_name = msg
                    .data
                    .get("current_name")
                    .or_else(|| msg.data.get("scene_name"))
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned);
                let snapshot_locked = msg
                    .data
                    .get("current_snapshot_locked")
                    .or_else(|| msg.data.get("snapshot_locked"))
                    .and_then(serde_json::Value::as_bool);

                match (scene_name, snapshot_locked) {
                    (Some(name), Some(snapshot_locked)) => Some(StateUpdate::SceneChanged {
                        name: Some(name),
                        snapshot_locked,
                    }),
                    _ => match self.fetch_status().await {
                        Ok(status) => Some(StateUpdate::SceneChanged {
                            name: status.active_scene,
                            snapshot_locked: status.active_scene_snapshot_locked,
                        }),
                        Err(error) => {
                            debug!("Failed to refresh tray scene state: {error}");
                            None
                        }
                    },
                }
            }
            "brightness_changed" => {
                let new_value = msg.data["new_value"].as_u64().unwrap_or(0);
                #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
                let brightness = new_value.min(100) as u8;
                Some(StateUpdate::BrightnessChanged(brightness))
            }
            "paused" => Some(StateUpdate::Paused),
            "resumed" => Some(StateUpdate::Resumed),
            _ => None,
        };

        if let Some(update) = update {
            let _ = self.tx.send(DaemonMessage::StateUpdate(update));
        }
        Ok(())
    }

    /// Handle a command from the tray UI thread.
    ///
    /// Returns `true` when the current connection should be torn down so the
    /// outer loop can reconnect with updated target settings.
    async fn handle_command(&mut self, command: TrayCommand) -> bool {
        match command {
            TrayCommand::ApplyEffect(id) => {
                let url = format!("{}/api/v1/effects/{}/apply", self.base_url, id);
                if let Err(error) = self
                    .send_command(self.auth_request(self.http.post(&url)), "apply effect")
                    .await
                {
                    error!("Failed to apply effect {id}: {error}");
                }
                false
            }
            TrayCommand::ActivateScene(id) => {
                let url = format!("{}/api/v1/scenes/{}/activate", self.base_url, id);
                if let Err(error) = self
                    .send_command(self.auth_request(self.http.post(&url)), "activate scene")
                    .await
                {
                    error!("Failed to activate scene {id}: {error}");
                }
                false
            }
            TrayCommand::StopEffect => {
                let url = format!("{}/api/v1/scene/clear", self.base_url);
                if let Err(error) = self
                    .send_command(self.auth_request(self.http.post(&url)), "clear scene")
                    .await
                {
                    error!("Failed to clear scene: {error}");
                }
                false
            }
            TrayCommand::SetBrightness(value) => {
                let url = format!("{}/api/v1/output", self.base_url);
                let body = serde_json::json!({ "brightness": f32::from(value) / 100.0 });
                if let Err(error) = self
                    .send_command(
                        self.auth_request(self.http.patch(&url)).json(&body),
                        "set brightness",
                    )
                    .await
                {
                    error!("Failed to set brightness: {error}");
                }
                false
            }
            TrayCommand::SetPaused(paused) => {
                let url = format!("{}/api/v1/output", self.base_url);
                let state = if paused { "paused" } else { "running" };
                let body = serde_json::json!({ "power": state });
                if let Err(error) = self
                    .send_command(
                        self.auth_request(self.http.patch(&url)).json(&body),
                        "set output power",
                    )
                    .await
                {
                    error!("Failed to set output power to {state}: {error}");
                }
                false
            }
            TrayCommand::SetZoneEnabled { zone_id, enabled } => {
                let body = PatchZoneRequest {
                    enabled: Some(enabled),
                    ..PatchZoneRequest::default()
                };
                self.patch_zone(&zone_id, &body, "set zone power").await;
                false
            }
            TrayCommand::SetZoneBrightness { zone_id, percent } => {
                let body = PatchZoneRequest {
                    brightness: Some(f32::from(percent.min(100)) / 100.0),
                    ..PatchZoneRequest::default()
                };
                self.patch_zone(&zone_id, &body, "set zone brightness")
                    .await;
                false
            }
            TrayCommand::OpenWebUi => {
                let url = self.base_url.clone();
                tokio::task::spawn_blocking(move || open_web_ui(&url));
                false
            }
            TrayCommand::SwitchServer(index) => self.switch_server(index),
            TrayCommand::UseDefaultServer => self.use_default_server(),
            TrayCommand::RefreshServers => self.refresh_servers().await,
            TrayCommand::Quit => false,
        }
    }

    /// Patch one zone without a revision fence: the tray sets an absolute
    /// value, so the last writer wins. Success comes back as a zone event
    /// that refreshes the menu; a failure resends the zone list so a check
    /// mark the click already flipped snaps back to the daemon's state.
    async fn patch_zone(&mut self, zone_id: &str, body: &PatchZoneRequest, action: &str) {
        let url = format!(
            "{}/api/v1/scene/zones/{}",
            self.base_url,
            percent_encode(zone_id)
        );
        if let Err(error) = self
            .send_command(self.auth_request(self.http.patch(&url)).json(body), action)
            .await
        {
            error!("Failed to {action} for zone {zone_id}: {error}");
            self.zones.write_failed();
            self.schedule_zones_refresh();
        }
    }

    async fn refresh_servers(&mut self) -> bool {
        match discover_servers(DISCOVERY_TIMEOUT).await {
            Ok(servers) => self.apply_discovery(servers),
            Err(error) => {
                debug!("Failed to refresh Hypercolor servers: {error}");
                false
            }
        }
    }

    fn apply_discovery(&mut self, servers: Vec<DiscoveredServer>) -> bool {
        let selected = self
            .active_peer_index()
            .map(|index| self.known_servers[index].clone());
        self.known_servers.clear();
        let mut advertised = None;
        let mut conflicting = false;
        for server in servers {
            if discovered_origin(&server) == self.app_url {
                // Discovery already deduplicates instance IDs. Two entries
                // for one endpoint therefore claim different identities.
                conflicting |= advertised.replace(server).is_some();
            } else {
                let has_api_key = self.api_key_for_server(&server).is_some();
                self.known_servers.push(ServerEntry {
                    server,
                    has_api_key,
                });
            }
        }

        let at_default = self.base_url == self.app_url;
        if let Some(server) = advertised {
            let identity_matches = !at_default
                || self
                    .active_server_id
                    .as_ref()
                    .is_none_or(|id| *id == server.identity.instance_id);
            self.app_peer =
                (!conflicting && identity_matches && self.api_key_for_server(&server).is_some())
                    .then_some(server);
        }

        // Keep a vanished peer selectable until the user leaves it. The
        // default server must remain reachable even after an empty scan.
        if let Some(selected) = selected
            && self.active_peer_index().is_none()
        {
            self.known_servers.push(selected);
        }
        let reconnect = at_default && self.use_default_server();
        let _ = self.tx.send(DaemonMessage::ServersUpdated {
            servers: self.known_servers.clone(),
            active: self.active_peer_index(),
        });
        reconnect
    }

    fn active_peer_index(&self) -> Option<usize> {
        self.known_servers.iter().position(|entry| {
            Some(&entry.server.identity.instance_id) == self.active_server_id.as_ref()
                && discovered_origin(&entry.server) == self.base_url
        })
    }

    fn use_default_server(&mut self) -> bool {
        if self.base_url == self.app_url && self.app_peer.is_none() {
            // Keep checking the connected identity, but stop sending its
            // credential as soon as a conflicting advertisement arrives.
            return self.active_api_key.take().is_some();
        }
        let id = self
            .app_peer
            .as_ref()
            .map(|server| server.identity.instance_id.clone());
        let key = self
            .app_peer
            .as_ref()
            .and_then(|server| self.api_key_for_server(server))
            .map(str::to_owned);
        self.set_target(self.app_url.clone(), id, key)
    }

    fn switch_server(&mut self, index: usize) -> bool {
        let Some(entry) = self.known_servers.get(index) else {
            return false;
        };
        self.set_target(
            discovered_origin(&entry.server),
            Some(entry.server.identity.instance_id.clone()),
            self.api_key_for_server(&entry.server).map(str::to_owned),
        )
    }

    fn set_target(&mut self, base: String, id: Option<String>, key: Option<String>) -> bool {
        let changed =
            self.base_url != base || self.active_server_id != id || self.active_api_key != key;
        self.base_url = base;
        self.active_server_id = id;
        self.active_api_key = key;
        changed
    }

    fn auth_request(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(api_key) = &self.active_api_key {
            return request.bearer_auth(api_key);
        }

        request
    }

    fn api_key_for_server(&self, server: &DiscoveredServer) -> Option<&str> {
        api_key_for_server(&self.stored_api_keys, server)
    }

    async fn send_command(
        &self,
        request: reqwest::RequestBuilder,
        action: &str,
    ) -> anyhow::Result<()> {
        let response = request.send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }

        let body = response
            .text()
            .await
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        match body {
            Some(body) => Err(anyhow::anyhow!("{action} returned HTTP {status}: {body}")),
            None => Err(anyhow::anyhow!("{action} returned HTTP {status}")),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SubscriptionAdmission {
    Subscribed,
    Error {
        message: Option<String>,
    },
    #[serde(other)]
    Other,
}

async fn wait_for_subscription_ack<S>(read: &mut S, timeout: Duration) -> anyhow::Result<()>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    tokio::time::timeout(timeout, async {
        loop {
            match read.next().await {
                Some(Ok(Message::Text(text))) => {
                    let Ok(message) = serde_json::from_str::<SubscriptionAdmission>(&text) else {
                        continue;
                    };
                    match message {
                        SubscriptionAdmission::Subscribed => return Ok(()),
                        SubscriptionAdmission::Error { message } => {
                            let detail = message.as_deref().unwrap_or("subscription rejected");
                            anyhow::bail!("daemon rejected event subscription: {detail}");
                        }
                        SubscriptionAdmission::Other => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None => {
                    anyhow::bail!("WebSocket closed before subscription acknowledgment");
                }
                Some(Err(error)) => return Err(error.into()),
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("event subscription acknowledgment timed out"))?
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredServerApiKey {
    pub instance_id: String,
    pub host: IpAddr,
    pub port: u16,
    pub api_key: String,
}

impl StoredServerApiKey {
    fn from_credential(credential: servers::StoredServerCredential) -> Option<Self> {
        let Some((host, port)) = credential.endpoint() else {
            warn!(
                instance_id = credential.instance_id(),
                "Ignoring servers.toml entry without a host/port binding; re-authenticate this daemon"
            );
            return None;
        };
        Some(Self {
            instance_id: credential.instance_id().to_owned(),
            host,
            port,
            api_key: credential.api_key().to_owned(),
        })
    }

    fn matches_server(&self, server: &DiscoveredServer) -> bool {
        self.instance_id == server.identity.instance_id
            && self.host == server.host
            && self.port == server.port
    }
}

fn load_server_api_keys() -> Vec<StoredServerApiKey> {
    let path = paths::config_dir().join("servers.toml");
    match servers::load_server_credentials(&path) {
        Ok(credentials) => credentials
            .into_iter()
            .filter_map(StoredServerApiKey::from_credential)
            .collect(),
        Err(error) => {
            debug!(path = %path.display(), %error, "Failed to load stored server credentials");
            Vec::new()
        }
    }
}

pub fn api_key_for_server<'a>(
    stored_api_keys: &'a [StoredServerApiKey],
    server: &DiscoveredServer,
) -> Option<&'a str> {
    stored_api_keys
        .iter()
        .rfind(|credential| credential.matches_server(server))
        .map(|credential| credential.api_key.as_str())
}

fn discovered_origin(server: &DiscoveredServer) -> String {
    let address = SocketAddr::new(server.host, server.port);
    Url::parse(&format!("http://{address}"))
        .expect("a socket address is a valid authority")
        .origin()
        .ascii_serialization()
}

fn percent_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            encoded.push(char::from(byte));
        } else {
            let _ = std::fmt::Write::write_fmt(&mut encoded, format_args!("%{byte:02X}"));
        }
    }
    encoded
}

/// Open the Hypercolor web UI in the default browser.
fn open_web_ui(base_url: &str) {
    if let Err(error) = open::that(base_url) {
        error!("Failed to open web UI: {error}");
    }
}

#[cfg(test)]
mod subscription_tests {
    use std::time::Duration;

    use futures_util::stream;
    use tokio_tungstenite::tungstenite::{Error, Message};

    use super::wait_for_subscription_ack;

    #[tokio::test]
    async fn subscription_rejection_fails_connection_admission() {
        let mut messages = stream::iter([Ok::<_, Error>(Message::Text(
            r#"{"type":"error","message":"forbidden"}"#.into(),
        ))]);

        let error = wait_for_subscription_ack(&mut messages, Duration::from_secs(1))
            .await
            .expect_err("subscription rejection must fail admission");

        assert!(error.to_string().contains("forbidden"));
    }

    #[tokio::test]
    async fn subscribed_ack_admits_authoritative_rest_reconciliation() {
        let mut messages = stream::iter([Ok::<_, Error>(Message::Text(
            r#"{"type":"subscribed","topics":[{"topic":"events"}]}"#.into(),
        ))]);

        wait_for_subscription_ack(&mut messages, Duration::from_secs(1))
            .await
            .expect("typed acknowledgment should admit REST reconciliation");
    }

    #[tokio::test]
    async fn subscription_timeout_fails_connection_admission() {
        let mut messages = stream::pending::<Result<Message, Error>>();

        let error = wait_for_subscription_ack(&mut messages, Duration::ZERO)
            .await
            .expect_err("missing acknowledgment must fail admission");

        assert!(error.to_string().contains("timed out"));
    }
}

#[cfg(test)]
mod target_tests;
