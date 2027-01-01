//! Connection upgrade, handshake, heartbeat, and client message dispatch.
//!
//! Owns the per-connection state machine: sends the initial hello, spawns
//! relay tasks and the command lane, runs the select loop that muxes
//! incoming client frames, command responses, outbound JSON/binary queues,
//! and the ping/pong heartbeat.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, close_code};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use hypercolor_leptos_ext::axum::upgrade_handler;
use hypercolor_leptos_ext::ws::registry::{
    CanvasConfig, CanvasFormat, InteractivePreviewConfig, InteractivePreviewTarget,
    ScreenZonesConfig, SpectrumConfig, TopicId,
};
use hypercolor_leptos_ext::ws::topic::ActiveSubscription;
use hypercolor_leptos_ext::ws::{HYPERCOLOR_WS_VERSION, PreviewStreamId, PreviewTransportLimits};
use serde::Serialize;
use serde_json::json;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

use hypercolor_core::input::screen::consumer::PixelExtent;
use hypercolor_core::input::screen::planner::{
    ScreenExtentRequest, ScreenPublicationKind, ScreenUpscalePolicy,
};
use hypercolor_core::input::{
    BrowserConnectionIncarnation, BrowserInputAttachment, BrowserInputChildKey, BrowserInputHandle,
    BrowserInputRegistryError, BrowserPreviewId,
};
use hypercolor_types::canvas::{DEFAULT_CANVAS_HEIGHT, DEFAULT_CANVAS_WIDTH};
use hypercolor_types::config::CaptureConfig;
use hypercolor_types::scene::{Scene, ZoneId};
use hypercolor_types::spatial::SpatialLayout;

use super::cache::{
    WS_BUFFER_SIZE, WsClientGuard, resolve_canvas_output_size, track_ws_bytes_sent,
};
use super::command::dispatch_command;
use super::interactive_preview_relay::spawn_interactive_preview_relay;
use super::protocol::{
    BrowserInputEdgeWire, ClientMessage, HelloFps, HelloState, MAX_WS_MESSAGE_BYTES, SceneRef,
    ServerMessage, SubscriptionFps, SubscriptionState, TopicSelection, WsProtocolError,
    hello_clock, parse_selectors, parse_subscriptions, stamp_command_response,
    validate_interactive_preview_shape, ws_capabilities,
};
use super::relays::{
    PreviewCursorQueue, PreviewOutboundItem, PreviewOutboundReceiver, PreviewOutboundSender,
    PreviewPublication, PreviewSendCursor, WS_PREVIEW_CHUNK_SENT_COUNT,
    WS_PREVIEW_PUBLICATION_SENT_COUNT, preview_outbound_channel, publish_subscriptions,
};
use super::topics::{RelayContext, spawn_relays};
use crate::api::extract::{ApiRequestExtension, ApiWebSocketUpgrade};
use crate::api::local::{
    TrustedLocalSocketTransport, TrustedLocalWebSocket, trusted_local_socket_pair,
};
use crate::api::security::{CredentialGrant, RequestAuthContext};
use crate::app_state::AppState;
use crate::domain::layout::validate_layout_sampling_radii;
use crate::domain::output::brightness_percent;
use crate::interaction_routing::{
    AuthoritativeClaimError, AuthoritativeClaimOutcome, InteractionRoutingControl,
};
use crate::interactive_preview::{
    InteractivePreviewExecutor, InteractivePreviewLaneLease,
    InteractivePreviewSpec as RuntimeInteractivePreviewSpec,
    InteractivePreviewTarget as RuntimeInteractivePreviewTarget,
};
use crate::preview_runtime::PreviewPixelFormat;
use crate::render_thread::InputScreenBranchRequest;
use crate::render_thread::{
    InputPublicationConsumer, InputPublicationDemand, InputPublicationDemandHandle,
    InputPublicationDemandRegistration,
};
use crate::zone_layout_preview::ZoneLayoutPreviewOwner;

const WS_PING_INTERVAL: Duration = Duration::from_secs(30);
/// How long a revoked session waits to deliver its close frame. The frame
/// is a courtesy; a peer that stopped reading must not hold the session.
const REVOKED_CLOSE_DEADLINE: Duration = Duration::from_secs(1);
const WS_PONG_TIMEOUT: Duration = Duration::from_secs(10);
const SENSOR_STREAM_HZ: u32 = 1;
/// Commands a session hands its command lane ahead of the one running.
const WS_COMMAND_QUEUE: usize = 16;
/// Responses the command lane finishes ahead of the session sending them.
const WS_COMMAND_RESPONSE_QUEUE: usize = 8;
/// Client messages a session reads ahead while earlier commands run. A
/// full backlog stops reading the socket, so the peer is held to the
/// session's pace instead of growing it without bound.
const WS_INBOUND_BACKLOG: usize = 64;

/// `GET /api/v1/ws` — Upgrade to WebSocket.
pub(crate) async fn ws_handler(
    ApiWebSocketUpgrade(ws): ApiWebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<ApiRequestExtension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    auth_context: Option<ApiRequestExtension<RequestAuthContext>>,
    credential_grant: Option<ApiRequestExtension<CredentialGrant>>,
) -> Response {
    let auth_context = auth_context.map_or_else(
        RequestAuthContext::unsecured,
        |ApiRequestExtension(context)| context,
    );
    if !ws_origin_allowed(&state, &headers, auth_context) {
        return crate::domain::DomainError::forbidden(
            "Origin is not permitted to open a WebSocket against this daemon",
        )
        .into_response();
    }

    // A revoked credential ends the session it opened, along with every
    // command the session would have dispatched under it.
    let grant = credential_grant.map(|ApiRequestExtension(grant)| grant);
    let ws = ws
        .max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES);
    let peer = crate::api::access_log::peer_identity(
        connect_info.map(|ApiRequestExtension(axum::extract::ConnectInfo(address))| address),
        &headers,
    );
    upgrade_handler(ws, move |socket| {
        crate::audit_log::with_ws_peer(
            peer,
            handle_socket(
                SessionSocket::network(socket, grant),
                state,
                auth_context,
                None,
            ),
        )
    })
}

pub(crate) fn spawn_trusted_local_socket(
    state: Arc<AppState>,
    runtime: &tokio::runtime::Handle,
) -> TrustedLocalWebSocket {
    spawn_local_socket_with_context(
        state,
        runtime,
        crate::api::security::trusted_local_control_context(),
    )
}

fn spawn_local_socket_with_context(
    state: Arc<AppState>,
    runtime: &tokio::runtime::Handle,
    auth_context: RequestAuthContext,
) -> TrustedLocalWebSocket {
    spawn_local_socket(state, runtime, auth_context, None)
}

fn spawn_local_socket(
    state: Arc<AppState>,
    runtime: &tokio::runtime::Handle,
    auth_context: RequestAuthContext,
    grant: Option<CredentialGrant>,
) -> TrustedLocalWebSocket {
    let (socket, transport) = trusted_local_socket_pair();
    let shutdown = transport.shutdown_token();
    drop(runtime.spawn(crate::audit_log::with_ws_peer(
        crate::audit_log::AuditPeer::in_process(),
        handle_socket(
            SessionSocket {
                transport: SessionTransport::Local(transport),
                grant,
                closing: false,
            },
            state,
            auth_context,
            Some(shutdown),
        ),
    )));
    socket
}

#[cfg(test)]
pub(super) fn spawn_test_local_socket(
    state: Arc<AppState>,
    runtime: &tokio::runtime::Handle,
    auth_context: RequestAuthContext,
) -> TrustedLocalWebSocket {
    spawn_local_socket_with_context(state, runtime, auth_context)
}

/// A test session opened by `grant`, which the test can revoke.
#[cfg(test)]
pub(super) fn spawn_test_granted_local_socket(
    state: Arc<AppState>,
    runtime: &tokio::runtime::Handle,
    auth_context: RequestAuthContext,
    grant: CredentialGrant,
) -> TrustedLocalWebSocket {
    spawn_local_socket(state, runtime, auth_context, Some(grant))
}

/// A session's transport, plus the authority credential that opened it.
///
/// Every send races the credential's revocation, so a revoked session
/// neither waits on a peer that stopped reading nor delivers anything
/// more to it.
struct SessionSocket {
    transport: SessionTransport,
    grant: Option<CredentialGrant>,
    /// Set once the session is tearing down: its replies have nowhere
    /// useful to go, and a peer that stopped reading must not hold it.
    closing: bool,
}

enum SessionTransport {
    Network(WebSocket),
    Local(TrustedLocalSocketTransport),
}

#[derive(Debug, thiserror::Error)]
enum SessionSocketError {
    #[error(transparent)]
    Network(#[from] axum::Error),
    #[error("trusted local websocket transport closed")]
    LocalClosed,
    #[error("the session's credential was revoked")]
    Revoked,
    #[error("the session is closing")]
    Closing,
}

impl SessionSocket {
    const fn network(socket: WebSocket, grant: Option<CredentialGrant>) -> Self {
        Self {
            transport: SessionTransport::Network(socket),
            grant,
            closing: false,
        }
    }

    fn revocation(&self) -> Option<CancellationToken> {
        self.grant.as_ref().map(|grant| grant.revocation().clone())
    }

    async fn send(&mut self, message: Message) -> Result<(), SessionSocketError> {
        if self.closing {
            return Err(SessionSocketError::Closing);
        }
        let Some(revocation) = self.revocation() else {
            return self.transport.send(message).await;
        };
        tokio::select! {
            biased;
            () = revocation.cancelled() => Err(SessionSocketError::Revoked),
            result = self.transport.send(message) => result,
        }
    }

    /// Write one message, returning whether the session should requeue this cursor.
    async fn send_preview_chunk(
        &mut self,
        cursor: &mut PreviewSendCursor,
        current: bool,
    ) -> Result<bool, SessionSocketError> {
        if current {
            let started = cursor.has_started();
            match cursor.next_message() {
                Ok(Some(message)) => {
                    let sent_len = message.len();
                    if self
                        .send_preview_bytes(message, cursor.publication().fresh_until)
                        .await?
                    {
                        track_ws_bytes_sent(sent_len);
                        if cursor.is_chunked() {
                            WS_PREVIEW_CHUNK_SENT_COUNT
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if cursor.is_complete() {
                            WS_PREVIEW_PUBLICATION_SENT_COUNT
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        return Ok(!cursor.is_complete());
                    }
                    if !started {
                        return Ok(false);
                    }
                }
                Ok(None) if !started || cursor.is_complete() => return Ok(false),
                Ok(None) => {}
                Err(error) => warn!(%error, "Failed to encode WebSocket preview chunk"),
            }
        }

        // An expired partial publication must release the peer's reassembly buffer.
        let cancellation = hypercolor_leptos_ext::ws::PreviewCancelFrame {
            stream: cursor.publication().stream().clone(),
            publication_id: cursor.publication().publication_id(),
        };
        if let Ok(message) = cancellation.try_encode() {
            let sent_len = message.len();
            self.send(Message::Binary(message)).await?;
            track_ws_bytes_sent(sent_len);
        }
        Ok(false)
    }

    async fn send_preview_bytes(
        &mut self,
        message: Bytes,
        fresh_until: Option<tokio::time::Instant>,
    ) -> Result<bool, SessionSocketError> {
        if let Some(until) = fresh_until {
            // Chunk encoding may have consumed the rest of the delivery window.
            if tokio::time::Instant::now() > until {
                return Ok(false);
            }
            // Local sends wait for a channel slot and can be dropped until committed.
            // A network send can already have written bytes when it yields.
            if matches!(self.transport, SessionTransport::Local(_)) {
                tokio::select! {
                    biased;
                    () = tokio::time::sleep_until(until) => return Ok(false),
                    result = self.send(Message::Binary(message)) => return result.map(|()| true),
                }
            }
        }
        self.send(Message::Binary(message)).await.map(|()| true)
    }

    async fn recv(&mut self) -> Option<Result<Message, SessionSocketError>> {
        self.transport.recv().await
    }

    /// When the session's credential was revoked, tell its peer why it is
    /// closing, without letting a peer that stopped reading hold the
    /// session open.
    async fn close_if_revoked(&mut self) {
        if !self
            .grant
            .as_ref()
            .is_some_and(|grant| grant.revocation().is_cancelled())
        {
            return;
        }
        let close = Message::Close(Some(CloseFrame {
            code: close_code::POLICY,
            reason: Utf8Bytes::from_static("credential revoked"),
        }));
        let _ = tokio::time::timeout(REVOKED_CLOSE_DEADLINE, self.transport.send(close)).await;
    }
}

impl SessionTransport {
    async fn send(&mut self, message: Message) -> Result<(), SessionSocketError> {
        match self {
            Self::Network(socket) => socket.send(message).await.map_err(Into::into),
            Self::Local(socket) => socket
                .send(message)
                .await
                .map_err(|()| SessionSocketError::LocalClosed),
        }
    }

    async fn recv(&mut self) -> Option<Result<Message, SessionSocketError>> {
        match self {
            Self::Network(socket) => socket.recv().await.map(|result| result.map_err(Into::into)),
            Self::Local(socket) => socket.recv().await.map(Ok),
        }
    }
}

/// The cursor that sends `publication`, or nothing once a refused one has
/// released its place in the router.
fn preview_cursor(
    publication: PreviewPublication,
    limits: PreviewTransportLimits,
    router: &PreviewOutboundReceiver,
) -> Option<PreviewSendCursor> {
    let stream = publication.stream().clone();
    let publication_id = publication.publication_id();
    PreviewSendCursor::with_limits(publication, limits)
        .inspect_err(|error| {
            warn!(%error, "Rejected queued WebSocket preview publication");
            router.complete_publication(&stream, publication_id);
        })
        .ok()
}

/// Whether a browser `Origin` may open a session.
///
/// The allowlist keeps a foreign page from riding ambient authority: the
/// anonymous control a loopback caller holds, or an unsecured daemon. An
/// upgrade that presented its own credential carries nothing ambient, so
/// it is admitted from any origin. So is a page the daemon served itself,
/// such as the bundled UI opened at the daemon's LAN address.
fn ws_origin_allowed(
    state: &AppState,
    headers: &HeaderMap,
    auth_context: RequestAuthContext,
) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };

    if auth_context.presented_credential() {
        return true;
    }

    if is_loopback_origin(origin)
        || crate::api::security::is_trusted_tauri_origin(origin)
        || crate::api::security::is_own_origin(origin, headers)
    {
        return true;
    }

    if !state.security_state.security_enabled() {
        return false;
    }

    state
        .config_manager
        .as_ref()
        .map(|config| config.get().web.cors_origins.clone())
        .unwrap_or_default()
        .into_iter()
        .any(|allowed| header_value_eq_origin(origin, &allowed))
}

fn header_value_eq_origin(origin: &HeaderValue, allowed: &str) -> bool {
    origin
        .to_str()
        .is_ok_and(|value| value.eq_ignore_ascii_case(allowed.trim()))
}

fn is_loopback_origin(origin: &HeaderValue) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let Ok(uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return false;
    }

    let Some(host) = uri.host() else {
        return false;
    };
    // `Uri::host()` keeps the brackets on IPv6 literals (`[::1]`), which
    // `IpAddr` will not parse — strip them before classifying the address.
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Process a single WebSocket connection.
#[expect(
    clippy::too_many_lines,
    reason = "Socket loop coordinates handshake, heartbeats, relay queues, and client messages"
)]
async fn handle_socket(
    mut socket: SessionSocket,
    state: Arc<AppState>,
    auth_context: RequestAuthContext,
    shutdown: Option<CancellationToken>,
) {
    let _client_guard = WsClientGuard::register();
    let revocation = socket.revocation();

    let initial_subscriptions = SubscriptionState::default();
    let (subscriptions_tx, subscriptions_rx) = watch::channel(initial_subscriptions.clone());
    let mut subscriptions = initial_subscriptions;
    let default_capture = CaptureConfig::default();
    let (screen_base_width, screen_base_height, screen_grid_cols, screen_grid_rows) =
        state.config_manager.as_ref().map_or(
            (
                DEFAULT_CANVAS_WIDTH,
                DEFAULT_CANVAS_HEIGHT,
                default_capture.grid_cols,
                default_capture.grid_rows,
            ),
            |manager| {
                let config = manager.get();
                (
                    config.daemon.canvas_width,
                    config.daemon.canvas_height,
                    config.capture.grid_cols,
                    config.capture.grid_rows,
                )
            },
        );
    let Ok(screen_base_extent) = PixelExtent::new(screen_base_width, screen_base_height) else {
        warn!(
            width = screen_base_width,
            height = screen_base_height,
            "Cannot open WebSocket with an empty passive screen extent"
        );
        socket.close_if_revoked().await;
        return;
    };
    let mut input_demand_leases = WsInputDemandLeases::new(
        state.input_publication_demands.clone(),
        state.configured_max_fps_tier.get().fps(),
        screen_base_extent,
        screen_grid_cols,
        screen_grid_rows,
    );

    // Attach every relay before snapshotting the handshake. The event relay's
    // receiver is therefore live before hello reads state, and queued events
    // remain behind the directly written hello on the wire.
    let (json_tx, mut json_rx) = tokio::sync::mpsc::channel::<Utf8Bytes>(WS_BUFFER_SIZE);
    let (binary_tx, mut binary_rx) = tokio::sync::mpsc::channel::<Bytes>(WS_BUFFER_SIZE);
    let (preview_tx, preview_rx) = preview_outbound_channel();
    let relay_handles = spawn_relays(&RelayContext {
        state: Arc::clone(&state),
        json_tx: json_tx.clone(),
        binary_tx: binary_tx.clone(),
        preview_tx: preview_tx.clone(),
        subscriptions: subscriptions_rx.clone(),
    });

    let hello = {
        let hello_state = build_hello_state(&state).await;
        ServerMessage::Hello {
            version: HYPERCOLOR_WS_VERSION.to_owned(),
            server: state.server_identity.clone(),
            clock: hello_clock(state.event_bus.clock()),
            state: hello_state,
            capabilities: ws_capabilities(),
            subscriptions: subscriptions.projection(),
        }
    };
    if send_json(&mut socket, &hello).await.is_err() {
        abort_and_join_relays(relay_handles).await;
        socket.close_if_revoked().await;
        return;
    }

    let mut browser_previews = BrowserPreviewSession::new(
        state.browser_input.clone(),
        state.interaction_routing.clone(),
        state.preview_runtime.interactive_executor(),
        preview_tx.clone(),
    );

    let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    let mut ping_sent_at = Instant::now();
    // Whether the session stopped reading at any point since the last ping.
    // A full backlog leaves the pong unread, so it cannot count as silence.
    let mut reading_paused = false;
    let zone_layout_preview_owner = ZoneLayoutPreviewOwner::new();
    let mut zone_layout_preview_keys = HashSet::<ZoneId>::new();
    let preview_limits = PreviewTransportLimits::default();
    let mut preview_cursors = PreviewCursorQueue::with_limits(preview_limits);
    let mut commands = CommandLane::spawn(Arc::clone(&state), auth_context, socket.grant.clone());
    let mut inbound = VecDeque::<InboundMessage>::new();
    // Main loop: multiplex between incoming client messages and outbound events.
    'session: loop {
        reading_paused |= inbound.len() >= WS_INBOUND_BACKLOG;
        tokio::select! {
            () = wait_for_shutdown(shutdown.as_ref()) => break,

            () = state.domains.requests.cancelled() => break,

            () = wait_for_shutdown(revocation.as_ref()) => break,

            // Outbound JSON: bounded queue (drop under pressure in producer tasks).
            json_msg = json_rx.recv() => {
                match json_msg {
                    Some(msg) => {
                        let sent_len = msg.len();
                        if socket.send(Message::Text(msg)).await.is_err() {
                            break;
                        }
                        track_ws_bytes_sent(sent_len);
                    }
                    None => break,
                }
            }

            binary_msg = binary_rx.recv() => {
                let Some(bytes) = binary_msg else {
                    break;
                };
                let sent_len = bytes.len();
                if socket.send(Message::Binary(bytes)).await.is_err() {
                    break;
                }
                track_ws_bytes_sent(sent_len);
            }

            outbound = preview_rx.recv() => {
                match outbound {
                    PreviewOutboundItem::Cancellation(cancellation) => {
                        if let Some(cursor) = preview_cursors.remove_cancelled(&cancellation) {
                            preview_rx.complete(cursor.publication());
                        }
                        match cancellation.try_encode() {
                            Ok(message) => {
                                let sent_len = message.len();
                                if socket.send(Message::Binary(message)).await.is_err() {
                                    break;
                                }
                                track_ws_bytes_sent(sent_len);
                            }
                            Err(error) => warn!(%error, "Failed to encode WebSocket preview cancellation"),
                        }
                    }
                    PreviewOutboundItem::Publication(publication) => {
                        let stream = publication.stream().clone();
                        let publication_id = publication.publication_id();
                        if let Some(cursor) =
                            preview_cursor(publication, preview_limits, &preview_rx)
                        {
                            match preview_cursors.try_insert(cursor) {
                                Ok(Some(replaced)) => preview_rx.complete(replaced.publication()),
                                Ok(None) => {}
                                Err(error) => {
                                    warn!(%error, "Rejected queued WebSocket preview cursor");
                                    preview_rx.complete_publication(&stream, publication_id);
                                }
                            }
                        }
                    }
                }
            }

            () = tokio::task::yield_now(), if !preview_cursors.is_empty() => {
                let mut cursor = preview_cursors
                    .pop_next()
                    .expect("preview cursor exists behind select guard");
                if !cursor.has_started()
                    && let Some(newer) = preview_rx.take_newer(cursor.publication())
                    && let Some(newer) = preview_cursor(newer, preview_limits, &preview_rx)
                {
                    cursor = newer;
                }
                let interactive_is_current = cursor
                    .publication()
                    .interactive_fence()
                    .is_none_or(|(preview_id, publication_id)| {
                        browser_previews.is_current_publication(preview_id, publication_id)
                    });
                let current = interactive_is_current && preview_rx.is_current(cursor.publication());
                match socket.send_preview_chunk(&mut cursor, current).await {
                    Ok(true) => preview_cursors.requeue(cursor),
                    Ok(false) => preview_rx.complete(cursor.publication()),
                    Err(_) => {
                        preview_rx.complete(cursor.publication());
                        break;
                    }
                }
            }

            // Keepalive heartbeat.
            _ = ping_interval.tick() => {
                if awaiting_pong && !reading_paused && ping_sent_at.elapsed() >= WS_PONG_TIMEOUT {
                    warn!("WebSocket client timed out waiting for pong");
                    break;
                }

                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
                awaiting_pong = true;
                ping_sent_at = Instant::now();
                reading_paused = inbound.len() >= WS_INBOUND_BACKLOG;
            }

            // Command responses, in the order the commands arrived.
            response = commands.responses.recv() => {
                let Some(response) = response else {
                    // The lane only stops early once the session's
                    // credential is revoked, which ends the session too.
                    break;
                };
                commands.in_flight = commands.in_flight.saturating_sub(1);
                // The command has finished on its lane; nothing but
                // serialization sits between this reading and the socket, so
                // it falls inside the client's round trip.
                let mut response = response;
                stamp_command_response(&mut response, state.event_bus.clock());
                let _ = send_json(&mut socket, &response).await;
            }

            // Inbound: read client messages into the ordered backlog.
            msg = socket.recv(), if inbound.len() < WS_INBOUND_BACKLOG => {
                // `select!` picks among ready branches at random, so a
                // message that arrives with the revocation must not run.
                if revocation.as_ref().is_some_and(CancellationToken::is_cancelled) {
                    break;
                }
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        inbound.push_back(InboundMessage::parse(&text));
                    }
                    Some(Ok(Message::Pong(_))) => {
                        awaiting_pong = false;
                    }
                    Some(Ok(Message::Ping(payload)))
                        if socket
                            .send(Message::Pong(payload.clone()))
                            .await
                            .is_err() =>
                    {
                        break;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        warn!("WebSocket recv error: {e}");
                        break;
                    }
                    _ => {} // Ignore binary/ping/pong for now.
                }
            }
        }

        // Take client messages in arrival order. A command joins the lane
        // behind the ones already queued; anything else waits until every
        // earlier command has answered, so it observes their effects just
        // as it did when commands ran inline.
        while let Some(next) = inbound.front() {
            if revocation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                break 'session;
            }
            let ready = match next {
                InboundMessage::Client(ClientMessage::Command { .. }) => commands.has_room(),
                _ => commands.in_flight == 0,
            };
            if !ready {
                break;
            }
            let Some(next) = inbound.pop_front() else {
                break;
            };
            match next {
                InboundMessage::Client(message) => {
                    handle_client_message(
                        message,
                        &state,
                        auth_context,
                        &mut subscriptions,
                        &subscriptions_tx,
                        &mut input_demand_leases,
                        zone_layout_preview_owner,
                        &mut zone_layout_preview_keys,
                        &mut browser_previews,
                        &preview_tx,
                        &mut commands,
                        &mut socket,
                    )
                    .await;
                }
                InboundMessage::Invalid(error) => {
                    let _ = send_json(&mut socket, &error.into_message()).await;
                }
            }
        }
    }

    // However the loop ended, a revoked session tells its peer why, once.
    socket.close_if_revoked().await;
    // On an ordinary disconnect, messages still run in their received order;
    // only replies are discarded. Revocation stops queued commands. Process
    // shutdown also cancels admitted handlers before stores shut down.
    socket.closing = true;
    let revoked = || {
        state.domains.requests.is_closed()
            || revocation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
    };
    while let Some(next) = inbound.pop_front() {
        if revoked() {
            break;
        }
        match next {
            InboundMessage::Client(ClientMessage::Command {
                id,
                method,
                path,
                body,
            }) => {
                commands
                    .submit_draining(QueuedCommand {
                        id,
                        method,
                        path,
                        body,
                    })
                    .await;
            }
            InboundMessage::Client(message) => {
                commands.wait_idle().await;
                if revoked() {
                    break;
                }
                handle_client_message(
                    message,
                    &state,
                    auth_context,
                    &mut subscriptions,
                    &subscriptions_tx,
                    &mut input_demand_leases,
                    zone_layout_preview_owner,
                    &mut zone_layout_preview_keys,
                    &mut browser_previews,
                    &preview_tx,
                    &mut commands,
                    &mut socket,
                )
                .await;
            }
            InboundMessage::Invalid(_) => {}
        }
    }
    commands.finish(revoked()).await;
    abort_and_join_relays(relay_handles).await;
    browser_previews.shutdown().await;
    while let Some(cursor) = preview_cursors.pop_next() {
        preview_rx.complete(cursor.publication());
    }
    drop(input_demand_leases);
    state
        .zone_layout_previews
        .clear_owned_many(zone_layout_preview_owner, zone_layout_preview_keys)
        .await;
    debug!("WebSocket client disconnected");
}

async fn wait_for_shutdown(shutdown: Option<&CancellationToken>) {
    match shutdown {
        Some(shutdown) => shutdown.cancelled().await,
        None => std::future::pending().await,
    }
}

async fn abort_and_join_relays(handles: Vec<JoinHandle<()>>) {
    for handle in &handles {
        handle.abort();
    }
    for handle in handles {
        let _ = handle.await;
    }
}

pub(super) fn screen_canvas_extent(config: CanvasConfig) -> ScreenExtentRequest {
    ScreenExtentRequest::bounded(
        NonZeroU32::new(config.width),
        NonZeroU32::new(config.height),
        ScreenUpscalePolicy::Never,
    )
}

pub(super) struct WsInputDemandLeases {
    demands: InputPublicationDemandHandle,
    interaction_hz: u32,
    screen_base_extent: PixelExtent,
    screen_grid_cols: NonZeroU32,
    screen_grid_rows: NonZeroU32,
    spectrum: Option<InputPublicationDemandRegistration>,
    screen: Option<InputPublicationDemandRegistration>,
    interaction: Option<InputPublicationDemandRegistration>,
    sensors: Option<InputPublicationDemandRegistration>,
    current_spectrum: Option<InputPublicationDemand>,
    current_screen: Option<InputPublicationDemand>,
    current_interaction: Option<InputPublicationDemand>,
    current_sensors: Option<InputPublicationDemand>,
    #[cfg(test)]
    screen_requested_extent: Option<PixelExtent>,
}

impl WsInputDemandLeases {
    pub(super) fn new(
        demands: InputPublicationDemandHandle,
        interaction_hz: u32,
        screen_base_extent: PixelExtent,
        screen_grid_cols: u32,
        screen_grid_rows: u32,
    ) -> Self {
        Self {
            demands,
            interaction_hz,
            screen_base_extent,
            screen_grid_cols: NonZeroU32::new(screen_grid_cols)
                .expect("validated capture grid columns are non-zero"),
            screen_grid_rows: NonZeroU32::new(screen_grid_rows)
                .expect("validated capture grid rows are non-zero"),
            spectrum: None,
            screen: None,
            interaction: None,
            sensors: None,
            current_spectrum: None,
            current_screen: None,
            current_interaction: None,
            current_sensors: None,
            #[cfg(test)]
            screen_requested_extent: None,
        }
    }

    /// Work out what engine demand a subscription state implies,
    /// without registering any of it. Every rejection this projection
    /// can raise happens before a single lease moves, so a subscribe
    /// that fails here leaves the engine exactly as it was.
    pub(super) fn project(
        &self,
        subscriptions: &SubscriptionState,
    ) -> Result<ProjectedInputDemand, WsProtocolError> {
        let screen_canvas = subscriptions.config_of::<CanvasConfig>(TopicId::ScreenCanvas, None);
        let screen_zones = subscriptions.config_of::<ScreenZonesConfig>(TopicId::ScreenZones, None);
        let screen_active = subscriptions.contains(TopicId::ScreenCanvas)
            || subscriptions.contains(TopicId::ScreenZones);
        let (screen_demand, screen_requested_extent) = if screen_active {
            // Each screen topic paces itself from its own config, so a
            // subscriber is never refused for a field it does not own
            // (Spec 78 §7.1).
            let canvas_hz = NonZeroU32::new(screen_canvas.fps).ok_or_else(|| {
                WsProtocolError::invalid_config(
                    "config.screen_canvas.fps",
                    "expected a non-zero cadence",
                )
            })?;
            let zones_hz = NonZeroU32::new(screen_zones.fps).ok_or_else(|| {
                WsProtocolError::invalid_config(
                    "config.screen_zones.fps",
                    "expected a non-zero cadence",
                )
            })?;
            let mut branches = Vec::with_capacity(2);
            let mut requested_extent = None;
            if subscriptions.contains(TopicId::ScreenCanvas) {
                let output = resolve_canvas_output_size(
                    self.screen_base_extent.width(),
                    self.screen_base_extent.height(),
                    screen_canvas.width,
                    screen_canvas.height,
                )
                .map_err(|error| {
                    WsProtocolError::invalid_config_resource(
                        "config.screen_canvas",
                        screen_canvas.width,
                        screen_canvas.height,
                        error.to_string(),
                    )
                })?;
                let canvas_extent =
                    PixelExtent::new(output.width, output.height).map_err(|error| {
                        WsProtocolError::invalid_config_resource(
                            "config.screen_canvas",
                            output.width,
                            output.height,
                            error.to_string(),
                        )
                    })?;
                branches.push(InputScreenBranchRequest::processed(
                    ScreenPublicationKind::Surface,
                    screen_canvas_extent(screen_canvas),
                    canvas_hz,
                ));
                requested_extent = Some(canvas_extent);
            }
            if subscriptions.contains(TopicId::ScreenZones) {
                let extent_request = ScreenExtentRequest::bounded(
                    NonZeroU32::new(self.screen_base_extent.width()),
                    NonZeroU32::new(self.screen_base_extent.height()),
                    ScreenUpscalePolicy::Never,
                );
                branches.push(InputScreenBranchRequest::processed(
                    ScreenPublicationKind::Zones {
                        columns: self.screen_grid_cols,
                        rows: self.screen_grid_rows,
                    },
                    extent_request,
                    zones_hz,
                ));
                requested_extent.get_or_insert(self.screen_base_extent);
            }
            let requested_extent =
                requested_extent.expect("an active screen subscription has an extent");
            let demand = InputPublicationDemand::default().with_renderer_screen_requests(branches);
            (Some(demand), Some(requested_extent))
        } else {
            (None, None)
        };

        // Only the tests read the resolved extent back; production
        // reads it through the registered branches instead.
        #[cfg(not(test))]
        let _ = screen_requested_extent;

        Ok(ProjectedInputDemand {
            spectrum: subscriptions.contains(TopicId::Spectrum).then(|| {
                InputPublicationDemand::default().with_source(
                    hypercolor_core::input::SourceKind::Audio,
                    subscriptions
                        .config_of::<SpectrumConfig>(TopicId::Spectrum, None)
                        .fps,
                )
            }),
            screen: screen_demand,
            interaction: subscriptions.contains(TopicId::InputEvents).then(|| {
                InputPublicationDemand::default().with_source(
                    hypercolor_core::input::SourceKind::Interaction,
                    self.interaction_hz,
                )
            }),
            sensors: subscriptions.contains(TopicId::Sensors).then(|| {
                InputPublicationDemand::default().with_source(
                    hypercolor_core::input::SourceKind::Sensors,
                    SENSOR_STREAM_HZ,
                )
            }),
            #[cfg(test)]
            screen_requested_extent,
        })
    }

    /// Register a projection. Infallible by construction: everything
    /// that could refuse already did.
    pub(super) fn commit(&mut self, projected: ProjectedInputDemand) {
        Self::synchronize_domain(
            &self.demands,
            &mut self.spectrum,
            &mut self.current_spectrum,
            projected.spectrum,
        );
        Self::synchronize_domain(
            &self.demands,
            &mut self.screen,
            &mut self.current_screen,
            projected.screen,
        );
        Self::synchronize_domain(
            &self.demands,
            &mut self.interaction,
            &mut self.current_interaction,
            projected.interaction,
        );
        Self::synchronize_domain(
            &self.demands,
            &mut self.sensors,
            &mut self.current_sensors,
            projected.sensors,
        );
        #[cfg(test)]
        {
            self.screen_requested_extent = projected.screen_requested_extent;
        }
    }

    /// Project and commit in one step. Production splits the two so a
    /// later rejection cannot strand a half-applied lease.
    #[cfg(test)]
    pub(super) fn synchronize(
        &mut self,
        subscriptions: &SubscriptionState,
    ) -> Result<(), WsProtocolError> {
        let projected = self.project(subscriptions)?;
        self.commit(projected);
        Ok(())
    }

    #[cfg(test)]
    pub(super) const fn screen_requested_extent(&self) -> Option<PixelExtent> {
        self.screen_requested_extent
    }

    fn synchronize_domain(
        demands: &InputPublicationDemandHandle,
        registration: &mut Option<InputPublicationDemandRegistration>,
        current: &mut Option<InputPublicationDemand>,
        demand: Option<InputPublicationDemand>,
    ) {
        match (registration.as_ref(), demand) {
            (Some(registration), Some(demand)) => {
                if !current
                    .as_ref()
                    .is_some_and(|current| current.same_publication_request(&demand))
                {
                    registration.update(demand.clone());
                    *current = Some(demand);
                }
            }
            (None, Some(demand)) => {
                *registration =
                    Some(demands.register(InputPublicationConsumer::PassiveStream, demand.clone()));
                *current = Some(demand);
            }
            (Some(_), None) => {
                *registration = None;
                *current = None;
            }
            (None, None) => *current = None,
        }
    }
}

/// The engine demand one subscription state implies, computed but not
/// yet registered.
pub(super) struct ProjectedInputDemand {
    spectrum: Option<InputPublicationDemand>,
    screen: Option<InputPublicationDemand>,
    interaction: Option<InputPublicationDemand>,
    sensors: Option<InputPublicationDemand>,
    #[cfg(test)]
    screen_requested_extent: Option<PixelExtent>,
}

/// A stable server-assigned identity for one WebSocket connection lifetime.
fn next_browser_connection_incarnation() -> BrowserConnectionIncarnation {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let value = COUNTER
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .expect("browser connection incarnation exhausted");
    BrowserConnectionIncarnation::new(value)
}

/// Owns every interactive preview attached to one WebSocket connection.
pub(super) struct BrowserPreviewSession {
    connection: BrowserConnectionIncarnation,
    browser_input: BrowserInputHandle,
    interaction_routing: InteractionRoutingControl,
    executor: Option<Arc<InteractivePreviewExecutor>>,
    outbound: PreviewOutboundSender,
    previews: HashMap<String, BrowserPreviewBinding>,
}

/// One change a reconcile made, and what it takes to undo it.
enum AppliedPreviewChange {
    /// The preview did not exist before; closing it undoes the change.
    Opened { preview_id: String },
    /// The preview existed with this shape; restoring it undoes the change.
    Reshaped {
        preview_id: String,
        previous: InteractivePreviewConfig,
    },
}

struct BrowserPreviewBinding {
    attachment: BrowserInputAttachment,
    config: InteractivePreviewConfig,
    lane: InteractivePreviewLaneLease,
    relay_cancel: CancellationToken,
    relay: Option<JoinHandle<()>>,
}

impl BrowserPreviewSession {
    pub(super) fn new(
        browser_input: BrowserInputHandle,
        interaction_routing: InteractionRoutingControl,
        executor: Option<Arc<InteractivePreviewExecutor>>,
        outbound: PreviewOutboundSender,
    ) -> Self {
        Self {
            connection: next_browser_connection_incarnation(),
            browser_input,
            interaction_routing,
            executor,
            outbound,
            previews: HashMap::new(),
        }
    }

    /// Bring the open previews in line with the connection's live
    /// `interactive_preview` subscriptions.
    ///
    /// Opens and reshapes run first, because they are the only steps that
    /// can refuse. A failure undoes everything this call did — closing
    /// what it opened and restoring the shape of what it resized — so the
    /// caller can abandon the whole subscribe with nothing half-applied.
    /// Closes run last and cannot fail.
    pub(super) async fn reconcile(
        &mut self,
        subscriptions: &SubscriptionState,
    ) -> Result<(), WsProtocolError> {
        let desired =
            subscriptions.keyed_configs::<InteractivePreviewConfig>(TopicId::InteractivePreview);

        let changed_existing = desired
            .iter()
            .filter_map(|(preview_id, config)| {
                self.previews
                    .get(preview_id)
                    .filter(|binding| binding.config != *config)
                    .map(|_| preview_id.clone())
            })
            .collect::<Vec<_>>();
        for preview_id in &changed_existing {
            self.suspend_relay(preview_id).await;
        }

        let mut applied: Vec<AppliedPreviewChange> = Vec::new();
        for (preview_id, config) in &desired {
            let previous = self
                .previews
                .get(preview_id)
                .map(|binding| binding.config.clone());
            if previous.as_ref() == Some(config) {
                continue;
            }
            if let Err(error) = self.open(preview_id.clone(), config.clone()).await {
                self.undo(applied).await;
                self.resume_relays(&changed_existing);
                return Err(error);
            }
            applied.push(match previous {
                Some(previous) => AppliedPreviewChange::Reshaped {
                    preview_id: preview_id.clone(),
                    previous,
                },
                None => AppliedPreviewChange::Opened {
                    preview_id: preview_id.clone(),
                },
            });
        }

        let reshaped_streams = applied
            .iter()
            .filter_map(|change| match change {
                AppliedPreviewChange::Reshaped { preview_id, .. } => {
                    Some(PreviewStreamId::Interactive(preview_id.clone()))
                }
                AppliedPreviewChange::Opened { .. } => None,
            })
            .collect::<Vec<_>>();
        if let Err(error) = self.outbound.cancel_many(&reshaped_streams) {
            self.undo(applied).await;
            self.resume_relays(&changed_existing);
            return Err(WsProtocolError::invalid_request(error.to_string()));
        }
        let changed = applied
            .iter()
            .map(|change| match change {
                AppliedPreviewChange::Opened { preview_id }
                | AppliedPreviewChange::Reshaped { preview_id, .. } => preview_id.clone(),
            })
            .collect::<Vec<_>>();
        self.resume_relays(&changed);

        let stale: Vec<String> = self
            .previews
            .keys()
            .filter(|open| !desired.iter().any(|(wanted, _)| wanted == *open))
            .cloned()
            .collect();
        for preview_id in stale {
            let _ = self.close(preview_id).await;
        }
        Ok(())
    }

    /// Undo this reconcile's changes in reverse order.
    ///
    /// Restoring a shape can itself refuse — the lane it targets may be
    /// gone by now — and there is nothing better to do than say so: the
    /// subscription state the caller is about to abandon is still the one
    /// the next reconcile will measure against, so the lane converges on
    /// the next subscribe either way.
    async fn undo(&mut self, applied: Vec<AppliedPreviewChange>) {
        for change in applied.into_iter().rev() {
            match change {
                AppliedPreviewChange::Opened { preview_id } => {
                    self.close_unpublished(preview_id).await;
                }
                AppliedPreviewChange::Reshaped {
                    preview_id,
                    previous,
                } => {
                    if let Err(error) = self.open(preview_id.clone(), previous).await {
                        warn!(
                            %preview_id,
                            %error.message,
                            "Failed to restore an interactive preview shape after a refused subscribe"
                        );
                    }
                }
            }
        }
    }

    async fn open(
        &mut self,
        preview_id: String,
        config: InteractivePreviewConfig,
    ) -> Result<(), WsProtocolError> {
        let error_preview_id = preview_id.clone();
        self.open_unscoped(preview_id, config)
            .await
            .map_err(|error| scope_preview_error(error, &error_preview_id))
    }

    async fn open_unscoped(
        &mut self,
        preview_id: String,
        config: InteractivePreviewConfig,
    ) -> Result<(), WsProtocolError> {
        validate_interactive_preview_shape(config.width, config.height, config.format)?;
        let spec = runtime_preview_spec(&config)?;
        if let Some(binding) = self.previews.get_mut(&preview_id) {
            binding
                .lane
                .resize_or_retarget(spec)
                .await
                .map_err(interactive_preview_error)?;
            binding.config = config;
            return Ok(());
        }

        let executor = self.executor.clone().ok_or_else(|| {
            WsProtocolError::from(crate::domain::DomainError::service_unavailable_details(
                "Interactive preview rendering is unavailable",
                json!({"capability": "interactive_preview"}),
            ))
        })?;
        let key =
            BrowserInputChildKey::new(self.connection, BrowserPreviewId::new(preview_id.clone()));
        let attachment = self
            .browser_input
            .attach(key)
            .map_err(browser_registry_error)?;
        let lane = match executor.open(&attachment, spec).await {
            Ok(lane) => lane,
            Err(error) => {
                self.interaction_routing.close_preview(&attachment);
                return Err(interactive_preview_error(error));
            }
        };
        self.previews.insert(
            preview_id,
            BrowserPreviewBinding {
                attachment,
                config,
                lane,
                relay_cancel: CancellationToken::new(),
                relay: None,
            },
        );
        Ok(())
    }

    async fn suspend_relay(&mut self, preview_id: &str) {
        let relay = self.previews.get_mut(preview_id).and_then(|binding| {
            binding.relay_cancel.cancel();
            binding.relay.take()
        });
        if let Some(relay) = relay {
            let _ = relay.await;
        }
    }

    fn resume_relays(&mut self, preview_ids: &[String]) {
        for preview_id in preview_ids {
            let Some(binding) = self.previews.get_mut(preview_id) else {
                continue;
            };
            if binding.relay.is_some() {
                continue;
            }
            let relay_cancel = CancellationToken::new();
            binding.relay = Some(spawn_interactive_preview_relay(
                preview_id.clone(),
                binding.attachment.publication_id(),
                binding.lane.frame_receiver(),
                binding.lane.spec_generation_receiver(),
                binding.lane.encode_workers(),
                self.outbound.clone(),
                relay_cancel.clone(),
            ));
            binding.relay_cancel = relay_cancel;
        }
    }

    async fn close_unpublished(&mut self, preview_id: String) {
        if let Some(binding) = self.previews.remove(&preview_id) {
            binding.relay_cancel.cancel();
            close_preview_binding_and_wait(&self.interaction_routing, binding).await;
        }
        self.outbound
            .discard_unsent(&PreviewStreamId::Interactive(preview_id));
    }

    async fn close(&mut self, preview_id: String) -> bool {
        let binding = self.previews.remove(&preview_id);
        if let Some(binding) = &binding {
            binding.relay_cancel.cancel();
        }
        if let Err(error) =
            self.outbound
                .cancel(&hypercolor_leptos_ext::ws::PreviewStreamId::Interactive(
                    preview_id.clone(),
                ))
        {
            warn!(%error, %preview_id, "Failed to queue interactive preview cancellation");
        }
        if let Some(binding) = binding {
            close_preview_binding_and_wait(&self.interaction_routing, binding).await;
            true
        } else {
            false
        }
    }

    /// The shape one open preview is currently rendering at.
    #[cfg(test)]
    pub(super) fn preview_config(&self, preview_id: &str) -> Option<InteractivePreviewConfig> {
        self.previews
            .get(preview_id)
            .map(|binding| binding.config.clone())
    }

    /// What one open preview's lane is rendering right now.
    #[cfg(test)]
    pub(super) fn preview_lane_target(
        &self,
        preview_id: &str,
    ) -> Option<RuntimeInteractivePreviewTarget> {
        self.previews
            .get(preview_id)
            .map(|binding| binding.lane.snapshot().spec.target)
    }

    /// This connection's server-assigned identity. Interactive preview
    /// children are keyed by it, so two connections naming the same
    /// preview id still get independent lanes.
    #[cfg(test)]
    pub(super) const fn connection_incarnation(&self) -> BrowserConnectionIncarnation {
        self.connection
    }

    pub(super) fn is_current_publication(
        &self,
        preview_id: &str,
        publication_id: hypercolor_core::input::BrowserInputPublicationId,
    ) -> bool {
        self.publication_id(preview_id) == Some(publication_id)
    }

    pub(super) fn publication_id(
        &self,
        preview_id: &str,
    ) -> Option<hypercolor_core::input::BrowserInputPublicationId> {
        self.previews
            .get(preview_id)
            .map(|binding| binding.attachment.publication_id())
    }

    pub(super) fn inject(
        &self,
        preview_id: String,
        events: Vec<BrowserInputEdgeWire>,
    ) -> Result<ServerMessage, WsProtocolError> {
        let attachment = self.active_attachment(&preview_id)?;
        let accepted_events = events.len();
        attachment
            .inject(events.into_iter().map(BrowserInputEdgeWire::into_edge))
            .map_err(browser_registry_error)?;
        Ok(ServerMessage::InputInjected {
            preview_id,
            accepted_events,
        })
    }

    pub(super) fn claim_authoritative(
        &self,
        preview_id: String,
    ) -> Result<ServerMessage, WsProtocolError> {
        let attachment = self.active_attachment(&preview_id)?;
        let outcome = self
            .interaction_routing
            .claim_authoritative(attachment)
            .map_err(|error| authoritative_claim_error(&preview_id, error))?;
        Ok(ServerMessage::InteractivePreviewAuthoritativeClaimed {
            preview_id,
            already_owned: outcome == AuthoritativeClaimOutcome::AlreadyOwned,
        })
    }

    pub(super) fn release_authoritative(&self, preview_id: String) -> ServerMessage {
        let released = self.previews.get(&preview_id).is_some_and(|binding| {
            self.interaction_routing
                .release_authoritative(&binding.attachment)
        });
        ServerMessage::InteractivePreviewAuthoritativeReleased {
            preview_id,
            released,
        }
    }

    async fn shutdown(&mut self) {
        let bindings = self
            .previews
            .drain()
            .map(|(_, binding)| binding)
            .collect::<Vec<_>>();
        for binding in bindings {
            close_preview_binding_and_wait(&self.interaction_routing, binding).await;
        }
    }

    fn active_attachment(
        &self,
        preview_id: &str,
    ) -> Result<&BrowserInputAttachment, WsProtocolError> {
        self.previews
            .get(preview_id)
            .map(|binding| &binding.attachment)
            .ok_or_else(|| {
                WsProtocolError::invalid_request(format!(
                    "Interactive preview '{preview_id}' is not active on this connection"
                ))
            })
    }
}

impl Drop for BrowserPreviewSession {
    fn drop(&mut self) {
        for (_, binding) in self.previews.drain() {
            begin_preview_binding_cleanup(&self.interaction_routing, binding);
        }
    }
}

fn begin_preview_binding_cleanup(
    interaction_routing: &InteractionRoutingControl,
    binding: BrowserPreviewBinding,
) {
    binding.relay_cancel.cancel();
    interaction_routing.close_preview(&binding.attachment);
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        drop(runtime.spawn(finish_preview_binding_cleanup(binding)));
    } else {
        let mut lane = binding.lane;
        if let Some(relay) = binding.relay {
            relay.abort();
        }
        let _ = lane.close();
    }
}

async fn close_preview_binding_and_wait(
    interaction_routing: &InteractionRoutingControl,
    binding: BrowserPreviewBinding,
) {
    binding.relay_cancel.cancel();
    interaction_routing.close_preview(&binding.attachment);
    finish_preview_binding_cleanup(binding).await;
}

async fn finish_preview_binding_cleanup(binding: BrowserPreviewBinding) {
    let BrowserPreviewBinding {
        mut lane,
        relay,
        attachment: _,
        config: _,
        relay_cancel: _,
    } = binding;
    if let Some(relay) = relay {
        let _ = relay.await;
    }
    let _ = lane.close_and_wait().await;
}

fn runtime_preview_spec(
    config: &InteractivePreviewConfig,
) -> Result<RuntimeInteractivePreviewSpec, WsProtocolError> {
    Ok(RuntimeInteractivePreviewSpec {
        target: runtime_preview_target(&config.target)?,
        fps: config.fps,
        width: config.width,
        height: config.height,
        format: match config.format {
            CanvasFormat::Rgb => PreviewPixelFormat::Rgb,
            CanvasFormat::Rgba => PreviewPixelFormat::Rgba,
            CanvasFormat::Jpeg => PreviewPixelFormat::Jpeg,
        },
    })
}

/// Resolve a wire target into the lane's. The wire already holds a zone
/// target to a UUID; whether the active scene holds that zone is the
/// lane's question, and one it does not hold renders nothing until it
/// appears.
fn runtime_preview_target(
    target: &InteractivePreviewTarget,
) -> Result<RuntimeInteractivePreviewTarget, WsProtocolError> {
    match target {
        InteractivePreviewTarget::ActiveScene => Ok(RuntimeInteractivePreviewTarget::ActiveScene),
        InteractivePreviewTarget::Zone(zone_id) => Uuid::parse_str(zone_id)
            .map(|zone_id| RuntimeInteractivePreviewTarget::Zone(ZoneId(zone_id)))
            .map_err(|_| {
                WsProtocolError::invalid_config(
                    format!("config.{}.target", TopicId::InteractivePreview.as_str()),
                    "zone must be a zone id (a UUID)",
                )
            }),
    }
}

fn interactive_preview_error(
    error: crate::interactive_preview::InteractivePreviewError,
) -> WsProtocolError {
    WsProtocolError::invalid_request(error.to_string())
}

/// Address a refused subscribe or unsubscribe to the one interactive
/// preview it named.
///
/// A client tracks each preview's open, retarget, and close requests by
/// preview id, so a refusal it cannot attribute leaves that preview waiting
/// on an answer that never comes. A request naming exactly one interactive
/// preview was refused as a whole, that preview's part included, so the
/// refusal is its answer. An error that already names a preview, or a
/// subscribe naming several, is left as it is.
pub(super) fn address_refusal_to_interactive_preview(
    error: WsProtocolError,
    selections: &[TopicSelection],
) -> WsProtocolError {
    let already_addressed = error
        .details
        .as_ref()
        .is_some_and(|details| details.get("preview_id").is_some());
    let mut previews = selections
        .iter()
        .filter(|selection| selection.topic == TopicId::InteractivePreview)
        .filter_map(|selection| selection.key.as_deref());
    match (previews.next(), previews.next()) {
        (Some(preview_id), None) if !already_addressed => scope_preview_error(error, preview_id),
        _ => error,
    }
}

fn scope_preview_error(mut error: WsProtocolError, preview_id: &str) -> WsProtocolError {
    match error.details.as_mut() {
        Some(serde_json::Value::Object(details)) => {
            details.insert("preview_id".to_owned(), json!(preview_id));
        }
        _ => error.details = Some(json!({"preview_id": preview_id})),
    }
    error
}

fn browser_registry_error(error: BrowserInputRegistryError) -> WsProtocolError {
    WsProtocolError::invalid_request(error.to_string())
}

fn authoritative_claim_error(preview_id: &str, error: AuthoritativeClaimError) -> WsProtocolError {
    match error {
        AuthoritativeClaimError::PreviewInactive => WsProtocolError::invalid_request(format!(
            "Interactive preview '{preview_id}' is not active on this connection"
        )),
        AuthoritativeClaimError::Conflict => crate::domain::DomainError::conflict_details(
            "Another interactive preview owns authoritative browser input",
            json!({"preview_id": preview_id}),
        )
        .into(),
    }
}

pub(super) fn authorize_subscription_topics(
    auth_context: RequestAuthContext,
    selections: &[TopicSelection],
) -> Result<(), WsProtocolError> {
    if auth_context.can_protected_control() {
        return Ok(());
    }

    let restricted_topics: Vec<&'static str> = selections
        .iter()
        .map(|selection| selection.topic)
        .filter(|topic| topic.requires_control())
        .map(TopicId::as_str)
        .collect();

    if restricted_topics.is_empty() {
        Ok(())
    } else {
        Err(WsProtocolError::forbidden(
            "Sensitive screen and input subscriptions require a control credential",
            json!({"topics": restricted_topics, "required_tier": "control"}),
        ))
    }
}

/// The subscription snapshot an acknowledgment carries, with each
/// interactive preview's live publication filled in so the client can
/// fence its frames against a previous incarnation's stragglers.
fn subscription_projection(
    subscriptions: &SubscriptionState,
    browser_previews: &BrowserPreviewSession,
) -> Vec<ActiveSubscription> {
    let mut projection = subscriptions.projection();
    for entry in &mut projection {
        if entry.topic == TopicId::InteractivePreview.as_str()
            && let Some(key) = entry.key.as_deref()
        {
            entry.publication_id = browser_previews
                .publication_id(key)
                .map(hypercolor_core::input::BrowserInputPublicationId::get);
        }
    }
    projection
}

/// One client text frame, parsed when it was read.
enum InboundMessage {
    Client(ClientMessage),
    Invalid(WsProtocolError),
}

impl InboundMessage {
    fn parse(text: &str) -> Self {
        serde_json::from_str::<ClientMessage>(text).map_or_else(
            |error| {
                Self::Invalid(WsProtocolError::invalid_request(format!(
                    "Invalid JSON message: {error}"
                )))
            },
            Self::Client,
        )
    }
}

/// A command waiting for the session's command lane.
struct QueuedCommand {
    id: String,
    method: String,
    path: String,
    body: Option<serde_json::Value>,
}

/// The session's commands, run one at a time and in arrival order on a task
/// of their own, so a slow command never stalls the session loop that
/// drains its outbound topics.
struct CommandLane {
    commands: Option<tokio::sync::mpsc::Sender<QueuedCommand>>,
    responses: tokio::sync::mpsc::Receiver<ServerMessage>,
    /// Commands handed to the lane that have not answered yet.
    in_flight: usize,
    closed: CancellationToken,
    worker: Option<JoinHandle<()>>,
}

impl CommandLane {
    fn spawn(
        state: Arc<AppState>,
        auth_context: RequestAuthContext,
        grant: Option<CredentialGrant>,
    ) -> Self {
        let (command_tx, mut command_rx) =
            tokio::sync::mpsc::channel::<QueuedCommand>(WS_COMMAND_QUEUE);
        let (response_tx, responses) = tokio::sync::mpsc::channel(WS_COMMAND_RESPONSE_QUEUE);
        let closed = CancellationToken::new();
        let session_closed = closed.clone();
        let revocation = grant.as_ref().map(|grant| grant.revocation().clone());
        let worker = async move {
            while let Some(command) = command_rx.recv().await {
                // A command queued before its credential was revoked, or
                // before the session stopped its queue, must never start.
                // One already running finishes.
                if session_closed.is_cancelled()
                    || revocation
                        .as_ref()
                        .is_some_and(CancellationToken::is_cancelled)
                {
                    break;
                }
                let response = dispatch_command(
                    &state,
                    auth_context,
                    grant.clone(),
                    command.id,
                    command.method,
                    command.path,
                    command.body,
                )
                .await;
                // A session whose peer went away still runs what it read;
                // only the response has nowhere to go.
                let _ = response_tx.send(response).await;
            }
        };
        // The audit trail names the session's client as the sender of every
        // command, so the lane runs as that peer too.
        let worker = match crate::audit_log::current_ws_peer() {
            Some(peer) => tokio::spawn(crate::audit_log::with_ws_peer(
                peer.as_ref().clone(),
                worker,
            )),
            None => tokio::spawn(worker),
        };
        Self {
            commands: Some(command_tx),
            responses,
            in_flight: 0,
            closed,
            worker: Some(worker),
        }
    }

    fn has_room(&self) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.capacity() > 0)
    }

    /// Queue `command` behind the ones already waiting. The session checks
    /// [`Self::has_room`] first and is the lane's only sender, so this only
    /// fails once the worker has stopped for a revocation, when the session
    /// is ending anyway.
    fn submit(&mut self, command: QueuedCommand) {
        let Some(commands) = self.commands.as_ref() else {
            return;
        };
        match commands.try_send(command) {
            Ok(()) => self.in_flight += 1,
            Err(error) => warn!(%error, "WebSocket command lane refused a command"),
        }
    }

    /// Queue `command` while the session tears down, waiting for room and
    /// discarding the responses that free it.
    async fn submit_draining(&mut self, command: QueuedCommand) {
        let Some(sender) = self.commands.clone() else {
            return;
        };
        let send = sender.send(command);
        tokio::pin!(send);
        loop {
            tokio::select! {
                sent = &mut send => {
                    if sent.is_ok() {
                        self.in_flight += 1;
                    }
                    return;
                }
                response = self.responses.recv() => {
                    if response.is_none() {
                        return;
                    }
                    self.in_flight = self.in_flight.saturating_sub(1);
                }
            }
        }
    }

    /// Wait until every queued command has answered, discarding responses,
    /// or until the lane stops.
    async fn wait_idle(&mut self) {
        while self.in_flight > 0 {
            if self.responses.recv().await.is_none() {
                self.in_flight = 0;
                return;
            }
            self.in_flight -= 1;
        }
    }

    /// End the lane and wait for its worker.
    ///
    /// With `stop_queued`, nothing queued starts and only a running command
    /// finishes. Otherwise every queued command runs. Responses are
    /// discarded either way, since the session no longer sends them.
    async fn finish(&mut self, stop_queued: bool) {
        self.responses.close();
        if stop_queued {
            self.closed.cancel();
        }
        self.commands = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.await;
        }
    }
}

impl Drop for CommandLane {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

/// Process one client message. Commands join the session's command lane.
async fn handle_client_message(
    msg: ClientMessage,
    state: &Arc<AppState>,
    auth_context: RequestAuthContext,
    subscriptions: &mut SubscriptionState,
    subscriptions_tx: &watch::Sender<SubscriptionState>,
    input_demand_leases: &mut WsInputDemandLeases,
    zone_layout_preview_owner: ZoneLayoutPreviewOwner,
    zone_layout_preview_keys: &mut HashSet<ZoneId>,
    browser_previews: &mut BrowserPreviewSession,
    preview_outbound: &PreviewOutboundSender,
    commands: &mut CommandLane,
    socket: &mut SessionSocket,
) {
    match msg {
        ClientMessage::Subscribe { topics } => {
            // Validate the whole request first. Every step below builds
            // a candidate and refuses on its own terms, so a request
            // that names four subscriptions and mis-configures the fourth
            // leaves the connection exactly as it was.
            let requests = match parse_subscriptions(&topics) {
                Ok(parsed) => parsed,
                Err(error) => {
                    let _ = send_json(socket, &error.into_message()).await;
                    return;
                }
            };

            let selections: Vec<TopicSelection> = requests
                .iter()
                .map(|request| request.selection.clone())
                .collect();
            let refused = |error: WsProtocolError| {
                address_refusal_to_interactive_preview(error, &selections).into_message()
            };
            if let Err(error) = authorize_subscription_topics(auth_context, &selections) {
                let _ = send_json(socket, &refused(error)).await;
                return;
            }

            let next_subscriptions = match subscriptions.subscribe(&requests) {
                Ok(next) => next,
                Err(error) => {
                    let _ = send_json(socket, &refused(error)).await;
                    return;
                }
            };

            let projected_demand = match input_demand_leases.project(&next_subscriptions) {
                Ok(projected) => projected,
                Err(error) => {
                    let _ = send_json(socket, &refused(error)).await;
                    return;
                }
            };

            if let Err(error) = browser_previews.reconcile(&next_subscriptions).await {
                let _ = send_json(socket, &refused(error)).await;
                return;
            }
            input_demand_leases.commit(projected_demand);
            *subscriptions = next_subscriptions;

            publish_subscriptions(subscriptions_tx, subscriptions);
            // Subscribe before reading the target. A transition before admission
            // is in the snapshot; queued events carry revisions so they cannot
            // roll this snapshot back after the acknowledgment is sent.
            let fps = if selections
                .iter()
                .any(|selection| selection.topic == TopicId::Events)
            {
                Some(event_subscription_fps(state).await)
            } else {
                None
            };
            let ack = ServerMessage::Subscribed {
                topics: subscription_projection(subscriptions, browser_previews),
                fps,
            };
            let _ = send_json(socket, &ack).await;
        }
        ClientMessage::Unsubscribe { topics } => {
            let selections = match parse_selectors(&topics) {
                Ok(parsed) => parsed,
                Err(error) => {
                    let _ = send_json(socket, &error.into_message()).await;
                    return;
                }
            };

            let next_subscriptions = subscriptions.unsubscribe(&selections);
            let projected_demand = match input_demand_leases.project(&next_subscriptions) {
                Ok(projected) => projected,
                Err(error) => {
                    let refused = address_refusal_to_interactive_preview(error, &selections);
                    let _ = send_json(socket, &refused.into_message()).await;
                    return;
                }
            };
            input_demand_leases.commit(projected_demand);
            // Retiring a subscription can only close interactive preview
            // lanes, never open one, so this cannot refuse.
            if let Err(error) = browser_previews.reconcile(&next_subscriptions).await {
                warn!(%error.message, "Failed to release interactive previews on unsubscribe");
            }
            *subscriptions = next_subscriptions;
            // Cancellation wakes relays waiting for capacity or completion.
            // They must see the new subscriptions before they can retry.
            publish_subscriptions(subscriptions_tx, subscriptions);
            for selection in &selections {
                if let Err(error) =
                    preview_outbound.cancel_subscription(selection.topic, selection.key.as_deref())
                {
                    warn!(%error, topic = selection.topic.as_str(), "Failed to cancel unsubscribed preview stream");
                }
            }

            let ack = ServerMessage::Unsubscribed {
                topics: subscription_projection(subscriptions, browser_previews),
            };
            let _ = send_json(socket, &ack).await;
        }
        ClientMessage::Command {
            id,
            method,
            path,
            body,
        } => commands.submit(QueuedCommand {
            id,
            method,
            path,
            body,
        }),
        ClientMessage::ZoneLayoutPreview { zone_id, layout } => {
            if let Err(error) = ensure_control_tier(auth_context) {
                let _ = send_json(socket, &error.into_message()).await;
                return;
            }

            if let Err(error) = handle_zone_layout_preview(
                state,
                zone_layout_preview_owner,
                zone_layout_preview_keys,
                zone_id,
                layout,
            )
            .await
            {
                let _ = send_json(socket, &error.into_message()).await;
            }
        }
        ClientMessage::ZoneLayoutPreviewClear { zone_id } => {
            if let Err(error) = ensure_control_tier(auth_context) {
                let _ = send_json(socket, &error.into_message()).await;
                return;
            }

            if let Err(error) = handle_zone_layout_preview_clear(
                state,
                zone_layout_preview_owner,
                zone_layout_preview_keys,
                &zone_id,
            )
            .await
            {
                let _ = send_json(socket, &error.into_message()).await;
            }
        }
        ClientMessage::InputInject { preview_id, events } => {
            let result = ensure_control_tier(auth_context)
                .and_then(|()| browser_previews.inject(preview_id, events));
            send_protocol_result(socket, result).await;
        }
        ClientMessage::InteractivePreviewClaimAuthoritative { preview_id } => {
            let result = ensure_control_tier(auth_context)
                .and_then(|()| browser_previews.claim_authoritative(preview_id));
            send_protocol_result(socket, result).await;
        }
        ClientMessage::InteractivePreviewReleaseAuthoritative { preview_id } => {
            let result = ensure_control_tier(auth_context)
                .map(|()| browser_previews.release_authoritative(preview_id));
            send_protocol_result(socket, result).await;
        }
    }
}

/// Capture the target and its revision under the same render-state lock.
pub(super) async fn event_subscription_fps(state: &AppState) -> SubscriptionFps {
    let render_loop = state.render_loop.read().await;
    SubscriptionFps {
        target: render_loop.stats().tier.fps(),
        revision: render_loop.fps_revision(),
    }
}

async fn send_protocol_result(
    socket: &mut SessionSocket,
    result: Result<ServerMessage, WsProtocolError>,
) {
    let message = result.unwrap_or_else(WsProtocolError::into_message);
    let _ = send_json(socket, &message).await;
}

fn ensure_control_tier(auth_context: RequestAuthContext) -> Result<(), WsProtocolError> {
    if auth_context.can_control() {
        Ok(())
    } else {
        Err(WsProtocolError::forbidden(
            "Read-only API key cannot perform write operations",
            serde_json::json!({"required_tier": "control"}),
        ))
    }
}

/// Stage a drag preview against the live tree.
///
/// The caller names a zone and nothing else: previews only ever apply
/// to what is rendering, so the scene comes from the daemon rather
/// than from the request (Spec 78 §1.5).
async fn handle_zone_layout_preview(
    state: &Arc<AppState>,
    owner: ZoneLayoutPreviewOwner,
    zone_layout_preview_keys: &mut HashSet<ZoneId>,
    zone_id_raw: String,
    layout: SpatialLayout,
) -> Result<(), WsProtocolError> {
    let zone_id = parse_zone_preview_id(&zone_id_raw)?;
    state
        .scene_manager
        .stage_zone_layout_preview(owner, zone_id, |scene| {
            let scene = scene.ok_or_else(|| WsProtocolError::invalid_request("No active scene"))?;
            validated_zone_layout_preview(scene, zone_id, layout)
        })
        .await?;
    zone_layout_preview_keys.insert(zone_id);
    Ok(())
}

async fn handle_zone_layout_preview_clear(
    state: &Arc<AppState>,
    owner: ZoneLayoutPreviewOwner,
    zone_layout_preview_keys: &mut HashSet<ZoneId>,
    zone_id_raw: &str,
) -> Result<(), WsProtocolError> {
    let zone_id = parse_zone_preview_id(zone_id_raw)?;
    if zone_layout_preview_keys.remove(&zone_id) {
        state
            .zone_layout_previews
            .clear_owned_many(owner, [zone_id])
            .await;
    }
    Ok(())
}

pub(super) fn validated_zone_layout_preview(
    scene: &Scene,
    zone_id: ZoneId,
    layout: SpatialLayout,
) -> Result<SpatialLayout, WsProtocolError> {
    validate_layout_sampling_radii(&layout).map_err(WsProtocolError::invalid_request)?;

    // Where a lighting zone's outputs sit is the rig's, so no scene's lock
    // stands in the way of trying a layout.
    let Some(zone) = scene.zones.iter().find(|zone| zone.id == zone_id) else {
        return Err(WsProtocolError::invalid_request(format!(
            "Zone not found: {zone_id}"
        )));
    };

    let stored_ids = zone
        .layout
        .zones
        .iter()
        .map(|zone| zone.id.as_str())
        .collect::<HashSet<_>>();
    let request_ids = layout
        .zones
        .iter()
        .map(|zone| zone.id.as_str())
        .collect::<HashSet<_>>();
    if request_ids.len() != layout.zones.len() || stored_ids != request_ids {
        return Err(WsProtocolError::invalid_request(
            "zone layout preview must contain exactly the selected zone outputs",
        ));
    }

    let mut stored = zone
        .layout
        .zones
        .iter()
        .cloned()
        .map(|zone| (zone.id.clone(), zone))
        .collect::<HashMap<_, _>>();
    let mut preview = zone.layout.clone();
    preview.zones = layout
        .zones
        .into_iter()
        .filter_map(|incoming| {
            let mut merged = stored.remove(&incoming.id)?;
            merged.name = incoming.name;
            merged.position = incoming.position;
            merged.size = incoming.size;
            merged.rotation = incoming.rotation;
            merged.scale = incoming.scale;
            merged.display_order = incoming.display_order;
            merged.orientation = incoming.orientation;
            merged.shape = incoming.shape;
            merged.shape_preset = incoming.shape_preset;
            merged.sampling_mode = incoming.sampling_mode;
            merged.edge_behavior = incoming.edge_behavior;
            merged.brightness = incoming.brightness;
            Some(merged)
        })
        .collect();
    preview.canvas_width = layout.canvas_width;
    preview.canvas_height = layout.canvas_height;
    preview.default_sampling_mode = layout.default_sampling_mode;
    preview.default_edge_behavior = layout.default_edge_behavior;

    Ok(preview)
}

fn parse_zone_preview_id(raw: &str) -> Result<ZoneId, WsProtocolError> {
    Uuid::parse_str(raw)
        .map(ZoneId)
        .map_err(|_| WsProtocolError::invalid_request("zone_id must be a valid UUID"))
}

pub(super) async fn build_hello_state(state: &AppState) -> HelloState {
    let render_snapshot = state.render_loop.read().await.stats();
    let target_fps = render_snapshot.tier.fps();
    let capacity_fps = paced_fps(render_snapshot.avg_frame_time.as_secs_f64(), target_fps);
    let delivered_fps =
        if render_snapshot.state == hypercolor_core::engine::RenderLoopState::Running {
            state.performance.read().await.snapshot().delivered_fps
        } else {
            0.0
        };

    let run_epoch = state.scene_manager.run_epoch();
    let active_scene = state
        .scene_manager
        .read_with_revision(|scene_manager, revision| {
            scene_manager.active_scene().map(|scene| SceneRef {
                id: scene.id.to_string(),
                name: scene.name.clone(),
                snapshot_locked: scene.blocks_runtime_mutation(),
                revision,
                run_epoch: run_epoch.to_owned(),
            })
        })
        .await;

    let devices = state.device_registry.list().await;
    let total_leds = devices.iter().fold(0_usize, |acc, tracked| {
        let led_count = usize::try_from(tracked.info.total_led_count()).unwrap_or_default();
        acc.saturating_add(led_count)
    });

    let power_state = state.output_power.snapshot();
    HelloState {
        running: !power_state.sleeping(),
        paused: power_state.reported_paused(),
        brightness: brightness_percent(state.output_power.global_brightness()),
        fps: HelloFps {
            target: target_fps,
            capacity: (capacity_fps * 10.0).round() / 10.0,
            delivered: (delivered_fps * 10.0).round() / 10.0,
        },
        scene: active_scene,
        layout: None,
        device_count: devices.len(),
        total_leds,
    }
}

fn paced_fps(avg_frame_secs: f64, target_fps: u32) -> f64 {
    if avg_frame_secs <= 0.0 {
        return f64::from(target_fps);
    }

    (1.0 / avg_frame_secs).clamp(0.0, f64::from(target_fps))
}

/// Serialize and send a JSON message over the WebSocket.
async fn send_json(
    socket: &mut SessionSocket,
    msg: &impl Serialize,
) -> Result<(), SessionSocketError> {
    let json = serde_json::to_string(msg).unwrap_or_default();
    socket.send(Message::Text(json.into())).await.map_err(|e| {
        debug!("WebSocket send error: {e}");
        e
    })
}

#[cfg(test)]
mod preview_delivery_tests {
    use std::time::Duration;

    use axum::extract::ws::Message;
    use futures_util::FutureExt;
    use hypercolor_leptos_ext::ws::{PreviewCancelFrame, PreviewFrameChannel, PreviewStreamId};
    use tokio::time::{Instant, advance, timeout};

    use super::{SessionSocket, SessionTransport, trusted_local_socket_pair};
    use crate::api::ws::relays::{
        PreviewOutboundItem, PreviewOutboundReceiver, PreviewPayload, PreviewSendCursor,
        preview_outbound_channel,
    };
    use crate::api::ws::tests::preview_test_frame;

    const WINDOW: Duration = Duration::from_millis(33);

    fn queued_screen() -> PreviewOutboundReceiver {
        let (sender, receiver) = preview_outbound_channel();
        let channel = PreviewFrameChannel::ScreenCanvas;
        sender
            .publish(
                PreviewStreamId::Passive(channel),
                PreviewPayload {
                    encoded: preview_test_frame(channel, 42, 512),
                    fresh_until: Some(Instant::now() + WINDOW),
                },
                None,
            )
            .expect("queue fresh screen");
        receiver
    }

    fn dequeue(receiver: &PreviewOutboundReceiver, max_bytes: usize) -> PreviewSendCursor {
        let Some(PreviewOutboundItem::Publication(publication)) = receiver.try_recv() else {
            panic!("expected screen publication");
        };
        PreviewSendCursor::new(publication, max_bytes).expect("screen cursor")
    }

    fn pair() -> (super::TrustedLocalWebSocket, SessionSocket) {
        let (peer, transport) = trusted_local_socket_pair();
        (
            peer,
            SessionSocket {
                transport: SessionTransport::Local(transport),
                grant: None,
                closing: false,
            },
        )
    }

    #[tokio::test(start_paused = true)]
    async fn screen_expiring_in_the_outbound_queue_never_reaches_the_socket() {
        let (mut peer, mut socket) = pair();
        let queue = queued_screen();
        advance(WINDOW * 2).await;
        let mut cursor = dequeue(&queue, 1024);
        assert!(
            !socket
                .send_preview_chunk(&mut cursor, true)
                .await
                .expect("skip stale frame")
        );
        assert!(peer.recv().now_or_never().is_none());
        queue.complete(cursor.publication());
        assert!(!queue.is_current(cursor.publication()));
    }

    #[tokio::test(start_paused = true)]
    async fn screen_expiring_between_chunks_cancels_the_partial_publication() {
        let (mut peer, mut socket) = pair();
        let queue = queued_screen();
        let mut cursor = dequeue(&queue, 128);
        assert!(
            socket
                .send_preview_chunk(&mut cursor, true)
                .await
                .expect("first chunk")
        );
        assert!(matches!(
            peer.recv().now_or_never(),
            Some(Some(Message::Binary(_)))
        ));
        advance(WINDOW * 2).await;
        assert!(
            !socket
                .send_preview_chunk(&mut cursor, true)
                .await
                .expect("cancel stale remainder")
        );
        let Some(Some(Message::Binary(bytes))) = peer.recv().now_or_never() else {
            panic!("expected cancellation");
        };
        let cancel =
            PreviewCancelFrame::decode_bytes(&bytes).expect("cancel instead of another chunk");
        assert_eq!(&cancel.stream, cursor.publication().stream());
        assert_eq!(cancel.publication_id, cursor.publication().publication_id());
        queue.complete(cursor.publication());
    }

    #[tokio::test(start_paused = true)]
    async fn blocked_local_screen_write_releases_control_at_the_source_deadline() {
        let (mut peer, mut socket) = pair();
        let filler = Message::Text("queued".into());
        let mut filled = 0;
        while let Some(result) = socket.send(filler.clone()).now_or_never() {
            result.expect("fill transport");
            filled += 1;
            tokio::task::yield_now().await;
        }
        let queue = queued_screen();
        let mut cursor = dequeue(&queue, 1024);
        let pending = socket.send_preview_chunk(&mut cursor, true);
        let requeue = timeout(WINDOW * 2, pending)
            .await
            .expect("writer released before peer reads")
            .expect("transport remains open");
        assert!(!requeue);
        assert!(Instant::now() >= cursor.publication().fresh_until.expect("source deadline"));
        queue.complete(cursor.publication());

        peer.send(Message::Text("control".into()))
            .await
            .expect("client remains live");
        assert!(matches!(socket.recv().await, Some(Ok(Message::Text(text))) if text == "control"));
        for _ in 0..filled {
            assert_eq!(peer.recv().await, Some(filler.clone()));
        }
        assert!(peer.recv().now_or_never().is_none());
    }
}

#[cfg(test)]
mod hello_state_tests {
    use hypercolor_types::session::OffOutputBehavior;

    use super::build_hello_state;
    use crate::app_state::AppState;

    #[tokio::test]
    async fn hello_reports_effective_pause_and_actual_brightness() {
        let state = AppState::new();
        state
            .output_power
            .set_global_brightness(&state.event_bus, 0.42)
            .await
            .expect("brightness should persist");
        let generation = state.output_power.begin_session_transition();
        state
            .output_power
            .pause_for_session(
                &state.event_bus,
                generation,
                OffOutputBehavior::Static,
                [0, 0, 0],
            )
            .await;

        let hello = build_hello_state(&state).await;

        assert!(hello.paused);
        assert_eq!(hello.brightness, 42);
    }

    #[tokio::test]
    async fn hello_reports_a_destructive_stop_as_paused() {
        let state = AppState::new();
        state
            .output_power
            .set_output_stopped(&state.event_bus)
            .await;

        let hello = build_hello_state(&state).await;

        // Paused is the exact complement of running on every surface,
        // so the handshake agrees with GET /output about a stop rather
        // than contradicting it (Spec 78 §7.1).
        assert!(hello.paused);
    }

    #[tokio::test]
    async fn hello_says_nothing_about_what_is_rendering() {
        let state = AppState::new();
        let hello =
            serde_json::to_value(build_hello_state(&state).await).expect("hello state serializes");

        for singleton in ["effect", "active_preset_id", "profile"] {
            assert!(
                hello.get(singleton).is_none(),
                "{singleton} is the pre-multi-zone vocabulary; clients read /scene instead"
            );
        }
    }
}

#[cfg(test)]
mod zone_layout_preview_race_tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::sync::oneshot;

    use super::{ZoneLayoutPreviewOwner, handle_zone_layout_preview};
    use crate::app_state::AppState;
    use crate::domain::zone::{CreateZone, DeleteZone, create_zone, delete_zone};

    async fn block_preview_writes(
        state: &Arc<AppState>,
    ) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let store = Arc::clone(&state.zone_layout_previews);
        let blocker = tokio::spawn(async move {
            store.block_writes_for_test(entered_tx, release_rx).await;
        });
        entered_rx.await.expect("preview write lock should engage");
        (release_tx, blocker)
    }

    async fn wait_for_preview_scene_read(state: &AppState) {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if state.scene_manager.scene_write_is_blocked_for_test() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("preview setter should acquire the scene read guard");
    }

    #[tokio::test]
    async fn zone_delete_cleanup_cannot_run_before_a_preview_insert() {
        let tempdir = tempfile::tempdir().expect("tempdir");
        let state = Arc::new(AppState::new_with_data_dir(tempdir.path().join("data")));
        let created = create_zone(
            &state.domains.scene,
            CreateZone {
                name: "temporary".to_owned(),
                color: None,
                fallback_canvas: (640, 480),
                fence: None,
            },
        )
        .await
        .expect("custom zone should be created");

        let (release, blocker) = block_preview_writes(&state).await;
        let setter_state = Arc::clone(&state);
        let zone_id = created.zone.id;
        let layout = created.zone.layout.clone();
        let setter = tokio::spawn(async move {
            let mut keys = HashSet::new();
            handle_zone_layout_preview(
                &setter_state,
                ZoneLayoutPreviewOwner::new(),
                &mut keys,
                zone_id.to_string(),
                layout,
            )
            .await
        });
        wait_for_preview_scene_read(&state).await;

        let delete_state = Arc::clone(&state);
        let deletion = tokio::spawn(async move {
            delete_zone(
                &delete_state.domains.scene,
                DeleteZone {
                    zone_id,
                    fence: None,
                },
            )
            .await
        });
        tokio::task::yield_now().await;
        assert!(!deletion.is_finished());

        release.send(()).expect("release preview write lock");
        blocker.await.expect("preview blocker task");
        setter
            .await
            .expect("preview setter task")
            .expect("preview setter result");
        deletion
            .await
            .expect("zone deletion task")
            .expect("zone deletion result");

        assert!(state.zone_layout_previews.overrides().await.is_empty());
    }
}

#[cfg(test)]
mod security_tests {
    use super::ensure_control_tier;
    use crate::api::security::RequestAuthContext;

    #[test]
    fn read_only_auth_cannot_mutate_zone_layout_previews() {
        let error = ensure_control_tier(RequestAuthContext::read_only())
            .expect_err("read-only auth context should be rejected for mutating preview messages");
        assert_eq!(error.code, "forbidden");
        assert_eq!(
            error.message,
            "Read-only API key cannot perform write operations"
        );
        assert_eq!(
            error.details,
            Some(serde_json::json!({"required_tier": "control"}))
        );
    }

    #[test]
    fn unsecured_auth_can_mutate_zone_layout_previews() {
        ensure_control_tier(RequestAuthContext::unsecured())
            .expect("unsecured context should continue to allow local mutations");
    }
}

#[cfg(test)]
mod origin_tests {
    use super::{header_value_eq_origin, is_loopback_origin, ws_origin_allowed};
    use crate::api::security::RequestAuthContext;
    use crate::app_state::AppState;
    use axum::http::{HeaderMap, HeaderValue, header};

    #[test]
    fn loopback_origin_is_allowed() {
        assert!(is_loopback_origin(&HeaderValue::from_static(
            "http://localhost:9430"
        )));
        assert!(is_loopback_origin(&HeaderValue::from_static(
            "https://127.0.0.1:9430"
        )));
        assert!(is_loopback_origin(&HeaderValue::from_static(
            "http://[::1]:9430"
        )));
    }

    #[test]
    fn non_loopback_origin_is_rejected() {
        assert!(!is_loopback_origin(&HeaderValue::from_static(
            "https://evil.example"
        )));
    }

    #[test]
    fn exact_bundled_tauri_origins_are_allowed_but_lookalikes_are_rejected() {
        let state = AppState::new();
        for origin in [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::ORIGIN,
                origin.parse().expect("native origin should parse"),
            );
            assert!(ws_origin_allowed(
                &state,
                &headers,
                RequestAuthContext::unsecured()
            ));
        }

        for origin in ["tauri://attacker.example", "https://tauri.localhost.evil"] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::ORIGIN,
                origin.parse().expect("lookalike origin should parse"),
            );
            assert!(!ws_origin_allowed(
                &state,
                &headers,
                RequestAuthContext::unsecured()
            ));
        }
    }

    #[test]
    fn a_keyless_daemon_admits_the_pages_it_served_itself() {
        let state = AppState::new();
        let upgrade = |origin: &'static str, host: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
            headers.insert(header::HOST, HeaderValue::from_static(host));
            ws_origin_allowed(&state, &headers, RequestAuthContext::unsecured())
        };

        assert!(upgrade("http://192.168.1.10:9420", "192.168.1.10:9420"));
        assert!(upgrade("https://Hypercolor.Home", "hypercolor.home"));
        assert!(!upgrade("http://192.168.1.10:9420", "192.168.1.10:9421"));
        assert!(!upgrade("http://evil.example", "192.168.1.10:9420"));
        assert!(!upgrade("file://192.168.1.10:9420", "192.168.1.10:9420"));
    }

    #[test]
    fn origin_comparison_is_case_insensitive() {
        let origin = HeaderValue::from_static("https://studio.example");
        assert!(header_value_eq_origin(&origin, "HTTPS://STUDIO.EXAMPLE"));
    }

    #[test]
    fn unsecured_daemon_rejects_non_loopback_browser_origins() {
        let state = AppState::new();

        // No Origin header: native and CLI clients are always allowed.
        assert!(ws_origin_allowed(
            &state,
            &HeaderMap::new(),
            RequestAuthContext::unsecured()
        ));

        let mut loopback = HeaderMap::new();
        loopback.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost:9430"),
        );
        assert!(ws_origin_allowed(
            &state,
            &loopback,
            RequestAuthContext::unsecured()
        ));

        // A non-loopback browser origin is rejected on the default
        // unsecured daemon, where no cors_origins allowlist applies.
        let mut remote = HeaderMap::new();
        remote.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!ws_origin_allowed(
            &state,
            &remote,
            RequestAuthContext::unsecured()
        ));
    }
}
