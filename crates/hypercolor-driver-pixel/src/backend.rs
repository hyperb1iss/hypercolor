//! Pixel controller backend: implements [`DeviceBackend`] over UDP.
//!
//! Each connected device owns a session holding its resolved plan, a
//! reusable channel stream, and per-universe packets whose fixed headers
//! are built once. Every frame encodes colors into the stream, copies
//! stream ranges into universe buffers or DDP spans, and unicasts the
//! packets to the configured receiver.
//!
//! Only the live driver config decides where packets go: every adoption and
//! every connect resolves the device from the config at that moment, and
//! discovery metadata never names a receiver here.

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU8;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use hypercolor_driver_api::{
    BackendInfo, DeviceBackend, DeviceFrameSink, DiscoveredDevice, DriverConfigSource,
    DriverConfigView, DriverError, Frame, InstallationId, OutputPolicy, Submission,
};
use hypercolor_driver_support::{ConfiguredDevices, DeviceSession, Session, SessionTable};
use hypercolor_pixel_protocols::artnet::{
    ARTNET_PORT, ArtDmxPacket, ArtDmxSequenceTracker, PortAddress,
};
use hypercolor_pixel_protocols::ddp::{
    DDP_HEADER_SIZE, DDP_ID_DEFAULT, DdpSequence, encode_ddp_packet,
};
use hypercolor_pixel_protocols::e131::{E131Packet, E131SequenceTracker, E131SyncPacket};
use hypercolor_types::device::{DeviceError, DeviceId, DeviceInfo};
use tokio::net::UdpSocket;
use tokio::sync::OnceCell;
use tracing::{debug, info, warn};

use crate::color::encode_pixels;
use crate::config::{PixelConfig, PixelProtocol};
use crate::plan::{DmxPlan, OutputPlan, PixelDevicePlan, derived_cid, resolve_config};

/// Discovery metadata key describing the device's effective config as JSON.
pub const METADATA_DEVICE_CONFIG: &str = "pixel_device";

/// Longest silence before the last frame is resent.
///
/// E1.31 section 6.6.2 asks for a keep-alive every 800-1000 ms once output
/// is suppressed, and receivers declare data loss after 2.5 s. Art-Net 4
/// recommends the same 800-1000 ms retransmit window. One interval serves
/// all three protocols.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(800);

/// E1.31 section 6.2.6: three packets with `Stream_Terminated` set.
pub const E131_TERMINATION_PACKETS: usize = 3;

/// E1.31 section 6.6.2: three packets of unchanged data before a source
/// suppresses transmission.
pub const E131_IDENTICAL_SENDS: NonZeroU8 = NonZeroU8::new(3).expect("three is not zero");

const SIZE_MISMATCH_WARN_INTERVAL: Duration = Duration::from_mins(1);

/// Backend for manually configured sACN, Art-Net, and DDP receivers.
pub struct PixelBackend {
    /// The live config, the only authority on where packets may go.
    devices: ConfiguredDevices<PixelDevicePlan>,
    /// Identity that scopes derived E1.31 CIDs to this installation.
    installation_id: InstallationId,
    /// Connected sessions.
    sessions: SessionTable<PixelSession>,
    /// Sockets every session of this backend shares.
    sockets: Arc<PixelSockets>,
}

/// What a connect fixed about one session.
struct PixelFacts {
    plan: Arc<PixelDevicePlan>,
    local_addr: Option<SocketAddr>,
}

/// Every configured device with its plan, for [`ConfiguredDevices`].
fn configured_plans(
    config: DriverConfigView<'_>,
) -> Result<Vec<(DeviceId, PixelDevicePlan)>, DriverError> {
    let config = config.parse_settings::<PixelConfig>()?;
    let plans = resolve_config(&config).map_err(|error| DriverError::Configuration {
        message: error.to_string(),
    })?;
    Ok(plans
        .into_iter()
        .map(|plan| (crate::device_id_for(&plan.id), plan))
        .collect())
}

/// Sockets every session of one backend shares.
#[derive(Default)]
struct PixelSockets {
    /// Shared IPv4 socket on an ephemeral port (E1.31 and DDP).
    socket_v4: OnceCell<Arc<UdpSocket>>,
    /// Shared IPv6 socket on an ephemeral port (E1.31 and DDP).
    socket_v6: OnceCell<Arc<UdpSocket>>,
    /// Art-Net socket bound to UDP 6454. Sessions own it; the backend only
    /// keeps a weak handle, so the port is released when the last Art-Net
    /// session ends and another application can take it.
    artnet_socket: StdMutex<Weak<UdpSocket>>,
    /// Whether the ephemeral-port fallback for Art-Net was already logged.
    artnet_fallback_warned: AtomicBool,
}

impl PixelSockets {
    async fn socket_for(&self, plan: &PixelDevicePlan) -> Result<Arc<UdpSocket>> {
        if plan.protocol == PixelProtocol::ArtNet {
            match self.artnet_source_socket() {
                Ok(socket) => return Ok(socket),
                Err(error) => {
                    if !self.artnet_fallback_warned.swap(true, Ordering::Relaxed) {
                        let reason = if error.kind() == std::io::ErrorKind::AddrInUse {
                            "another Art-Net application owns UDP 6454"
                        } else {
                            "UDP 6454 could not be bound"
                        };
                        warn!(
                            error = %error,
                            port = ARTNET_PORT,
                            reason,
                            "sending ArtDmx from an ephemeral source port instead of 6454; \
                             nodes that only accept Art-Net from 6454 will ignore it"
                        );
                    }
                }
            }
        }
        self.ephemeral_socket(plan.target).await
    }

    /// The shared Art-Net source socket, binding UDP 6454 if no session
    /// holds it.
    ///
    /// The bind sets no reuse flags. With `SO_REUSEPORT` the kernel would
    /// load-balance another local Art-Net application's incoming unicast
    /// onto this socket, which never reads, so that application would lose
    /// packets. Without the flags the bind simply fails while another
    /// application owns the port, and the caller falls back.
    fn artnet_source_socket(&self) -> std::io::Result<Arc<UdpSocket>> {
        let mut held = self
            .artnet_socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = held.upgrade() {
            return Ok(socket);
        }
        let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ARTNET_PORT))?;
        socket.set_nonblocking(true)?;
        let socket = Arc::new(UdpSocket::from_std(socket)?);
        *held = Arc::downgrade(&socket);
        Ok(socket)
    }

    async fn ephemeral_socket(&self, target: SocketAddr) -> Result<Arc<UdpSocket>> {
        let (cell, bind) = if target.is_ipv4() {
            (&self.socket_v4, "0.0.0.0:0")
        } else {
            (&self.socket_v6, "[::]:0")
        };
        cell.get_or_try_init(|| async {
            UdpSocket::bind(bind)
                .await
                .map(Arc::new)
                .with_context(|| format!("failed to bind pixel output socket on {bind}"))
        })
        .await
        .map(Arc::clone)
    }
}

impl PixelBackend {
    /// Create a backend for this installation, authorized by `config`.
    #[must_use]
    pub fn new(config: Arc<dyn DriverConfigSource>, installation_id: InstallationId) -> Self {
        Self {
            devices: ConfiguredDevices::new(crate::DESCRIPTOR.id, config, configured_plans),
            installation_id,
            sessions: SessionTable::new(),
            sockets: Arc::default(),
        }
    }

    /// Local address of the socket a connected device sends from.
    #[must_use]
    pub fn connected_socket_local_addr(&self, id: &DeviceId) -> Option<SocketAddr> {
        self.sessions.facts(id).and_then(|facts| facts.local_addr)
    }
}

#[async_trait::async_trait]
impl DeviceBackend for PixelBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: crate::DESCRIPTOR.id.to_owned(),
            name: "Pixel Controllers (sACN / Art-Net / DDP)".to_owned(),
            description: "Manually configured E1.31, Art-Net, and DDP pixel receivers over UDP"
                .to_owned(),
        }
    }

    fn adopt_device(&self, discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        self.devices.current(&discovered.info.id).map(|_| ())
    }

    fn supports_temporary_direct_control(&self, _info: &DeviceInfo) -> bool {
        true
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        let device = self.devices.current(id)?;
        let plan = Arc::clone(device.plan());
        let keep = Arc::clone(&plan);
        let id = *id;
        // A device that moved closes first, so its old stream ends properly.
        self.sessions
            .open_unless(
                &id,
                |open| open.plan == keep,
                || {
                    let devices = self.devices.clone();
                    let sockets = Arc::clone(&self.sockets);
                    let installation_id = self.installation_id.clone();
                    async move {
                        let socket = sockets
                            .socket_for(&plan)
                            .await
                            .map_err(|error| DeviceError::connection(id, error))?;
                        // A session only ever goes live under the config it
                        // resolved.
                        devices.confirm(&id, &device)?;

                        info!(
                            device_id = %id,
                            pixel_device = %plan.id,
                            target = %plan.target,
                            protocol = plan.protocol.as_str(),
                            pixels = plan.total_pixels(),
                            universes = plan.universe_summary().unwrap_or_default(),
                            "Connected pixel controller"
                        );
                        let facts = PixelFacts {
                            plan: Arc::clone(&plan),
                            local_addr: socket.local_addr().ok(),
                        };
                        let session = PixelSession::new(id, plan, socket, &installation_id)
                            .map_err(|error| DeviceError::connection(id, error))?;
                        Ok(Session::new(id, facts, session))
                    }
                },
            )
            .await
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        self.sessions.close(id).await?;
        info!(device_id = %id, "Disconnected pixel controller");
        Ok(())
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        self.sessions.retire().await
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        self.sessions.require(id)?.write(colors).await
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        self.sessions.facts(id).map(|facts| {
            let plan = &facts.plan;
            let copies = if plan.protocol == PixelProtocol::E131 {
                E131_IDENTICAL_SENDS
            } else {
                NonZeroU8::MIN
            };
            OutputPolicy::from_fps(plan.max_fps)
                .with_replay_after(KEEPALIVE_INTERVAL)
                .with_copies_before_idle(copies)
        })
    }

    fn frame_sink(&self, id: &DeviceId) -> Option<Arc<dyn DeviceFrameSink>> {
        self.sessions.frame_sink(id)
    }
}

// ── Session ─────────────────────────────────────────────────────────────

/// One E1.31 universe: its packet (fixed header built once) and slot data.
struct E131Universe {
    universe: u16,
    packet: E131Packet,
    data: Vec<u8>,
}

/// One Art-Net universe: its packet and slot data.
struct ArtNetUniverse {
    port_address: PortAddress,
    packet: ArtDmxPacket,
    data: Vec<u8>,
}

/// E1.31 synchronization state: its own sequence space (section 6.3.2).
struct E131Sync {
    universe: u16,
    cid: uuid::Uuid,
    sequences: E131SequenceTracker,
}

enum WireState {
    E131 {
        universes: Vec<E131Universe>,
        sequences: E131SequenceTracker,
        sync: Option<E131Sync>,
    },
    ArtNet {
        universes: Vec<ArtNetUniverse>,
        sequences: ArtDmxSequenceTracker,
    },
    Ddp {
        sequence: DdpSequence,
        packet: Vec<u8>,
    },
}

struct PixelSession {
    device_id: DeviceId,
    plan: Arc<PixelDevicePlan>,
    /// Output socket, shared with every session on the same local port.
    socket: Arc<UdpSocket>,
    /// Encoded channel stream, reused every frame.
    stream: Vec<u8>,
    wire: WireState,
    /// Whether any frame has gone out, so shutdown frames are worth sending.
    has_sent: bool,
    last_size_mismatch_warn_at: Option<Instant>,
}

impl PixelSession {
    fn new(
        device_id: DeviceId,
        plan: Arc<PixelDevicePlan>,
        socket: Arc<UdpSocket>,
        installation_id: &InstallationId,
    ) -> Result<Self> {
        let wire = match &plan.output {
            OutputPlan::E131 { dmx, source } => {
                let cid = source
                    .cid
                    .unwrap_or_else(|| derived_cid(installation_id, &plan.id));
                WireState::E131 {
                    universes: dmx
                        .universes
                        .iter()
                        .map(|universe| {
                            let mut packet = E131Packet::new(
                                &source.source_name,
                                cid,
                                universe.universe,
                                source.priority,
                            );
                            if let Some(sync) = source.sync_universe {
                                packet.set_sync_address(sync);
                            }
                            E131Universe {
                                universe: universe.universe,
                                packet,
                                data: vec![0; universe.channel_count],
                            }
                        })
                        .collect(),
                    sequences: E131SequenceTracker::default(),
                    sync: source.sync_universe.map(|universe| E131Sync {
                        universe,
                        cid,
                        sequences: E131SequenceTracker::default(),
                    }),
                }
            }
            OutputPlan::ArtNet { dmx } => WireState::ArtNet {
                universes: dmx
                    .universes
                    .iter()
                    .map(|universe| {
                        let port_address =
                            PortAddress::new(universe.universe).with_context(|| {
                                format!(
                                    "Art-Net Port-Address {} is out of range",
                                    universe.universe
                                )
                            })?;
                        Ok(ArtNetUniverse {
                            port_address,
                            packet: ArtDmxPacket::new(port_address, 0),
                            data: vec![0; universe.channel_count],
                        })
                    })
                    .collect::<Result<_>>()?,
                sequences: ArtDmxSequenceTracker::default(),
            },
            OutputPlan::Ddp(ddp) => WireState::Ddp {
                sequence: DdpSequence::default(),
                packet: Vec::with_capacity(DDP_HEADER_SIZE + ddp.chunk_len),
            },
        };
        Ok(Self {
            device_id,
            stream: Vec::with_capacity(plan.total_channels()),
            plan,
            socket,
            wire,
            has_sent: false,
            last_size_mismatch_warn_at: None,
        })
    }

    fn encode(&mut self, colors: &[[u8; 3]]) {
        let pixel_count = self.plan.total_pixels() as usize;
        if colors.len() != pixel_count {
            let should_warn = self
                .last_size_mismatch_warn_at
                .is_none_or(|at| at.elapsed() >= SIZE_MISMATCH_WARN_INTERVAL);
            if should_warn {
                warn!(
                    device_id = %self.device_id,
                    expected_led_count = pixel_count,
                    actual_led_count = colors.len(),
                    "pixel controller frame size mismatch; truncating or padding"
                );
                self.last_size_mismatch_warn_at = Some(Instant::now());
            }
        }
        encode_pixels(
            colors,
            self.plan.color_order,
            self.plan.channels_per_pixel,
            pixel_count,
            &mut self.stream,
        );
    }

    /// Send a black frame and, for E1.31, terminate every universe stream.
    async fn shutdown(&mut self) -> Result<()> {
        if !self.has_sent {
            return Ok(());
        }
        self.stream.fill(0);
        self.send_stream(false).await?;
        if matches!(self.wire, WireState::E131 { .. }) {
            for _ in 0..E131_TERMINATION_PACKETS {
                self.send_stream(true).await?;
            }
        }
        Ok(())
    }

    async fn send_stream(&mut self, terminated: bool) -> Result<()> {
        let target = self.plan.target;
        let socket = self.socket.as_ref();
        match (&mut self.wire, &self.plan.output) {
            (
                WireState::E131 {
                    universes,
                    sequences,
                    sync,
                },
                OutputPlan::E131 { dmx, .. },
            ) => {
                fill_universes(dmx, &self.stream, universes, |universe| &mut universe.data);
                for universe in universes.iter_mut() {
                    let sequence = sequences.advance(universe.universe);
                    universe.packet.set_stream_terminated(terminated);
                    universe.packet.set_channels(&universe.data, sequence);
                    send(socket, universe.packet.as_bytes(), target, "E1.31").await?;
                }
                if let Some(sync) = sync.as_mut().filter(|_| !terminated) {
                    let sequence = sync.sequences.advance(sync.universe);
                    let packet = E131SyncPacket::new(sync.cid, sync.universe, sequence);
                    send(socket, packet.as_bytes(), target, "E1.31 sync").await?;
                }
            }
            (
                WireState::ArtNet {
                    universes,
                    sequences,
                },
                OutputPlan::ArtNet { dmx },
            ) => {
                fill_universes(dmx, &self.stream, universes, |universe| &mut universe.data);
                for universe in universes.iter_mut() {
                    let sequence = sequences.advance(universe.port_address);
                    universe.packet.set_data(&universe.data, sequence);
                    send(socket, universe.packet.as_bytes(), target, "Art-Net").await?;
                }
            }
            (WireState::Ddp { sequence, packet }, OutputPlan::Ddp(ddp)) => {
                for span in &ddp.spans {
                    let data = &self.stream[span.source.clone()];
                    for (index, chunk) in data.chunks(ddp.chunk_len).enumerate() {
                        let start = index * ddp.chunk_len;
                        let offset =
                            span.offset + u32::try_from(start).expect("validated DDP span");
                        let push = span.source.start + start + chunk.len() == self.stream.len();
                        encode_ddp_packet(
                            packet,
                            chunk,
                            offset,
                            push,
                            sequence.advance(),
                            ddp.data_type,
                            DDP_ID_DEFAULT,
                        );
                        send(socket, packet, target, "DDP").await?;
                    }
                }
            }
            _ => bail!("pixel controller session state does not match its plan"),
        }
        Ok(())
    }
}

impl DeviceSession for PixelSession {
    type Facts = PixelFacts;

    async fn submit(&mut self, frame: Frame) -> Submission {
        let (colors, attempt) = frame.into_parts();
        self.encode(colors.as_slice());
        let transmission = attempt.start();
        match self.send_stream(false).await {
            Ok(()) => {
                self.has_sent = true;
                transmission.written().into()
            }
            Err(error) => transmission
                .failed(DeviceError::write(self.device_id, error))
                .into(),
        }
    }

    /// Send the black frame and E1.31 termination. Dropping the session
    /// then releases its socket, which frees UDP 6454 for other applications
    /// once no open session uses it.
    async fn finish(&mut self) -> Result<(), DeviceError> {
        if let Err(error) = self.shutdown().await {
            debug!(
                device_id = %self.device_id,
                target = %self.plan.target,
                error = %error,
                "best-effort pixel controller shutdown frames failed"
            );
        }
        Ok(())
    }
}

/// Copy channel stream ranges into their universe slot buffers.
///
/// Slots no run writes keep the zeros they were allocated with.
fn fill_universes<U>(
    dmx: &DmxPlan,
    stream: &[u8],
    universes: &mut [U],
    data: impl Fn(&mut U) -> &mut Vec<u8>,
) {
    for run in &dmx.runs {
        let (Some(universe), Some(source)) = (
            universes.get_mut(run.universe_index),
            stream.get(run.source.clone()),
        ) else {
            continue;
        };
        if let Some(slots) = data(universe).get_mut(run.first_slot..run.first_slot + source.len()) {
            slots.copy_from_slice(source);
        }
    }
}

async fn send(socket: &UdpSocket, bytes: &[u8], target: SocketAddr, label: &str) -> Result<()> {
    socket
        .send_to(bytes, target)
        .await
        .with_context(|| format!("{label} send to {target} failed"))?;
    Ok(())
}
