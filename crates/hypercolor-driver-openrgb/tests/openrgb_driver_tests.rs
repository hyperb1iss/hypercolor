use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use hypercolor_driver_api::{
    DeliveryResult, DeviceBackend, DeviceBackendFactory, DiscoveredDevice, DiscoveryBatch,
    DiscoveryConnectBehavior, DiscoveryObservation, DiscoveryRequest, DriverConfigSource,
    DriverConfigView, DriverContext, DriverContextProvider, DriverCredentialStore,
    DriverDiscoveryState, DriverHost, DriverModule, DriverRuntimeActions, DriverTrackedDevice,
    InstallationId, IoStage, SkipReason, Submission,
};
use hypercolor_driver_conformance::{
    DeliveryLog, OfferToSink, SessionRig, assert_session_contract, assert_written,
};
use hypercolor_driver_openrgb::{
    DESCRIPTOR, OpenRgbConfig, OpenRgbDriverModule, OpenRgbOwnership, OpenRgbOwnershipMode,
    OpenRgbTeardownPolicy,
};
use hypercolor_openrgb_sdk::{
    CLIENT_MAX_PROTOCOL_VERSION, ColorMode, ModeFlag, Packet, PacketDecoder, PacketHeader,
    PacketId, RgbColor,
};
use hypercolor_types::config::DriverConfigEntry;
use hypercolor_types::device::{DeviceError, DeviceId};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct FixtureClock {
    stop: std::sync::mpsc::Sender<()>,
    watchdog: tokio::sync::oneshot::Receiver<()>,
    guard: tokio::task::JoinHandle<()>,
}

impl FixtureClock {
    fn pause() -> Self {
        // A blocking task inhibits idle auto-advance while real socket I/O runs.
        // Dropping the sender also releases the task if an assertion unwinds.
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (expired, watchdog) = tokio::sync::oneshot::channel();
        let guard = tokio::task::spawn_blocking(move || {
            if stopped.recv_timeout(Duration::from_secs(5))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                let _ = expired.send(());
            }
        });
        tokio::time::pause();
        Self {
            stop,
            watchdog,
            guard,
        }
    }

    async fn wait<T>(
        &mut self,
        operation: impl std::future::Future<Output = T>,
        context: &str,
    ) -> T {
        // This real-time watchdog catches deadlocks. Timing assertions use only
        // the explicitly advanced Tokio clock.
        tokio::select! {
            result = operation => result,
            _ = &mut self.watchdog => panic!("fixture stalled waiting for {context}"),
        }
    }

    async fn resume(self) {
        tokio::time::resume();
        drop(self.stop);
        self.guard.await.expect("clock guard should finish");
    }
}

fn reported_devices(batch: DiscoveryBatch) -> Vec<DiscoveredDevice> {
    batch
        .observations
        .into_iter()
        .filter_map(|observation| match observation {
            DiscoveryObservation::Device(device) => Some(device),
            DiscoveryObservation::Present(_) => None,
        })
        .collect()
}

async fn discover_and_adopt(
    module: &OpenRgbDriverModule,
    backend: &Arc<dyn DeviceBackend>,
    host: &dyn DriverHost,
    config: DriverConfigView<'_>,
) -> Vec<DiscoveredDevice> {
    let batch = module
        .discovery()
        .expect("OpenRGB should expose discovery")
        .discover(
            host,
            &DiscoveryRequest {
                timeout: Duration::from_secs(2),
                mdns_enabled: false,
            },
            config,
        )
        .await
        .expect("driver discovery should read the fake OpenRGB server");
    let devices = reported_devices(batch);
    for device in &devices {
        backend
            .adopt_device(device)
            .expect("backend should adopt the canonical discovery result");
    }
    devices
}

#[tokio::test]
async fn driver_discovers_connects_and_writes_through_sdk_bridge() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_driver_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::DetectorPartitioned,
            allowed_detector_classes: vec!["hid".to_owned()],
            native_claimed_detector_classes: Vec::new(),
            allow_low_confidence: false,
        },
        detector_partition_confirmed: true,
        controller_fps: BTreeMap::from([("hid".to_owned(), 45)]),
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;

    let batch = module
        .discovery()
        .expect("OpenRGB should expose discovery")
        .discover(
            &host,
            &DiscoveryRequest {
                timeout: Duration::from_secs(2),
                mdns_enabled: false,
            },
            view,
        )
        .await
        .expect("discovery should read fake OpenRGB controller");
    let discovery = reported_devices(batch);

    assert_eq!(discovery.len(), 1);
    let discovered = &discovery[0];
    assert_eq!(
        discovered.connect_behavior,
        DiscoveryConnectBehavior::AutoConnect
    );
    assert_eq!(discovered.metadata["endpoint"], endpoint.to_string());
    assert_eq!(discovered.metadata["detector_class"], "hid");
    assert_eq!(discovered.metadata["identity_confidence"], "high");
    assert_eq!(discovered.metadata["output_enabled"], "true");
    assert_eq!(discovered.metadata["serial"], "SER123");
    assert_eq!(discovered.metadata["location"], "hidraw0");
    assert_eq!(discovered.info.name, "Acme Board");
    assert_eq!(discovered.info.capabilities.led_count, 2);
    assert_eq!(discovered.info.capabilities.max_fps, 45);
    assert!(discovered.info.capabilities.supports_direct);

    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    backend
        .adopt_device(discovered)
        .expect("backend should adopt the canonical discovery result");
    let device_id = discovered.info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    assert_eq!(
        backend
            .output_policy(&device_id)
            .map(hypercolor_driver_api::OutputPolicy::display_fps),
        Some(45)
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    backend
        .write_colors(&device_id, &[[10, 20, 30], [40, 50, 60]])
        .await
        .expect("backend should stream colors through SDK");

    let update = server.await.expect("server task should join");
    assert_eq!(update.header.device_index, 1);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(update.payload.len(), 14);
    assert_eq!(&update.payload[0..4], &14_u32.to_le_bytes());
    assert_eq!(&update.payload[4..6], &2_u16.to_le_bytes());
    assert_eq!(&update.payload[6..10], &[10, 20, 30, 0]);
    assert_eq!(&update.payload[10..14], &[40, 50, 60, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn sparse_keyboard_uses_physical_keys_but_streams_in_led_order_and_restores_mode() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("listen");
    let config = OpenRgbConfig {
        endpoints: vec![listener.local_addr().expect("test endpoint")],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::RestorePreviousOrLeave,
        ..OpenRgbConfig::default()
    };
    let server = tokio::spawn(async move {
        let mut active = 1;
        let mut update = None;
        loop {
            let (mut stream, _) = listener.accept().await.expect("OpenRGB connection");
            let mut decoder = PacketDecoder::new();
            while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
                match packet.header.packet_id {
                    PacketId::UpdateMode => {
                        let mode = &packet.payload[4..8];
                        if active == 0 {
                            assert_eq!(mode, &1_u32.to_le_bytes());
                            return update.expect("keyboard frame before restore");
                        }
                        assert_eq!(mode, &0_u32.to_le_bytes());
                        active = 0;
                    }
                    PacketId::UpdateLeds => {
                        assert_eq!(active, 0);
                        assert!(update.replace(packet.payload).is_none());
                    }
                    id => {
                        answer_standard_client_packet(
                            &mut stream,
                            id,
                            &packet,
                            &sparse_keyboard_v5(active),
                        )
                        .await;
                    }
                }
            }
        }
    });
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let module = OpenRgbDriverModule;
    let backend = module
        .build(NullHost.driver_context(DESCRIPTOR.id), view)
        .expect("backend");
    let devices = discover_and_adopt(&module, &backend, &NullHost, view).await;
    let info = &devices[0].info;
    assert_eq!(info.family.id(), "openrgb-keyboard");
    assert_eq!(info.capabilities.led_count, 4);
    assert_eq!(
        info.segments[0].layout_hint,
        Some(hypercolor_types::device::SegmentLayoutHint::custom_grid(
            3,
            2,
            &[(2, 0), (0, 1), (0, 0), (1, 1)]
        ))
    );
    backend
        .connect(&info.id)
        .await
        .expect("keyboard connection");
    let sink = backend.frame_sink(&info.id).expect("keyboard sink");
    let log = Arc::new(DeliveryLog::default());
    let frame = log.frame(info.id, 1, vec![[1, 0, 0], [0, 2, 0], [0, 0, 3], [4; 3]]);
    let Submission::Settled(receipt) = sink.submit(frame).await else {
        panic!("keyboard frame should settle");
    };
    assert_written(&receipt);
    backend.disconnect(&info.id).await.expect("restore mode");
    let update = tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("restore packet")
        .expect("keyboard server");
    assert_eq!(
        &update[4..],
        &[4, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0, 0, 3, 0, 4, 4, 4, 0]
    );
    assert!(
        sink.write_direct(info.id, Arc::new(vec![[0; 3]; 4]))
            .await
            .is_err()
    );
}

// Synthetic SDK controller with four keys and two holes, independent of any
// particular manufacturer's matrix, firmware or USB detector.
fn sparse_keyboard_v5(active: i32) -> Vec<u8> {
    let mut body = Vec::new();
    push_u32(&mut body, 0);
    push_i32(&mut body, 5);
    for field in ["TKL", "Acme", "Keyboard", "1.0", "KEYS", "hidraw2"] {
        push_str(&mut body, field);
    }
    push_u16(&mut body, 2);
    push_i32(&mut body, active);
    push_mode_with_brightness(&mut body, 100);
    push_restore_mode(&mut body);
    push_u16(&mut body, 1);
    push_str(&mut body, "Keys");
    push_i32(&mut body, 2);
    for _ in 0..3 {
        push_u32(&mut body, 4);
    }
    push_u16(&mut body, 32);
    for word in [2, 3, 2, u32::MAX, 0, 1, 3, u32::MAX] {
        push_u32(&mut body, word);
    }
    push_u16(&mut body, 0);
    push_u32(&mut body, 0);
    push_u16(&mut body, 4);
    for key in 0..4 {
        push_str(&mut body, &format!("Key {key}"));
        push_u32(&mut body, key);
    }
    push_u16(&mut body, 4);
    body.extend_from_slice(&[0; 16]);
    push_u16(&mut body, 0);
    push_u32(&mut body, 0);
    let size = u32::try_from(body.len()).expect("fixture size");
    body[..4].copy_from_slice(&size.to_le_bytes());
    body
}

#[tokio::test]
async fn endpoint_reconnects_with_bounded_backoff_after_socket_close() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_reconnect_backoff_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose a frame sink");
    let ack = sink
        .offer_to_sink(device_id, Arc::new(vec![[90, 80, 70], [60, 50, 40]]))
        .await;

    assert!(
        ack.into_result().is_err(),
        "the dropped socket surfaces on the next frame"
    );

    // The link is down now, so a frame fails before it reaches any I/O.
    let refused = sink
        .offer_to_sink(device_id, Arc::new(vec![[11, 22, 33], [44, 55, 66]]))
        .await;
    assert!(
        matches!(
            refused.result(),
            DeliveryResult::Failed {
                stage: IoStage::Admission,
                ..
            }
        ),
        "{:?}",
        refused.result()
    );
    assert_eq!(refused.transport_latency(), Duration::ZERO);

    let mut recovered = false;
    for _ in 0..40 {
        let ack = tokio::time::timeout(
            Duration::from_secs(1),
            sink.offer_to_sink(device_id, Arc::new(vec![[11, 22, 33], [44, 55, 66]])),
        )
        .await
        .expect("frames during backoff must fail fast, not hang");
        if matches!(ack.result(), DeliveryResult::Written { .. }) {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        recovered,
        "writer should recover once the endpoint reconnects"
    );

    let (reaccept_delay, update) = server.await.expect("server task should join");
    assert!(
        reaccept_delay >= Duration::from_millis(850)
            && reaccept_delay <= Duration::from_millis(1600),
        "first reconnect should land after the 1 s (+-10%) backoff, got {reaccept_delay:?}"
    );
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(&update.payload[6..10], &[11, 22, 33, 0]);
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect after recovery");
}

#[tokio::test]
async fn startup_rescan_skips_protocol_below_v5() {
    let saw_rescan = discover_with_startup_rescan_server(4).await;

    assert!(!saw_rescan);
}

#[tokio::test]
async fn startup_rescan_sends_for_protocol_v5() {
    let saw_rescan = discover_with_startup_rescan_server(CLIENT_MAX_PROTOCOL_VERSION).await;

    assert!(saw_rescan);
}

#[tokio::test]
async fn connect_re_resolves_controller_index_before_mode_setup() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_connect_remap_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect remapped controller");
    backend
        .write_colors(&device_id, &[[9, 8, 7], [6, 5, 4]])
        .await
        .expect("backend should stream to remapped index");

    let update = server.await.expect("server task should join");
    assert_eq!(update.header.device_index, 1);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(&update.payload[6..10], &[9, 8, 7, 0]);
    assert_eq!(&update.payload[10..14], &[6, 5, 4, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn connect_fails_when_re_resolved_controller_disappears() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_connect_missing_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    let error = backend
        .connect(&device_id)
        .await
        .expect_err("backend should reject disappeared remap");
    assert!(error.to_string().contains("disappeared"));
    server.await.expect("server task should join");
}

#[tokio::test]
async fn connect_handshake_timeout_preserves_configured_deadline() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let (handshake_tx, handshake_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(run_connect_handshake_timeout_server(listener, handshake_tx));
    let mut clock = FixtureClock::pause();
    let read_timeout = Duration::from_millis(20);
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        read_timeout_ms: u64::try_from(read_timeout.as_millis())
            .expect("test timeout should fit u64"),
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = clock
        .wait(
            discover_and_adopt(&module, &backend, &host, view),
            "discovery",
        )
        .await;
    assert_eq!(
        devices.len(),
        1,
        "discovery should finish before timeout testing"
    );
    let device_id = devices[0].info.id;

    let connecting = backend.connect(&device_id);
    tokio::pin!(connecting);
    tokio::select! {
        result = &mut connecting => panic!("connect finished before the server observed negotiation: {result:?}"),
        ready = clock.wait(handshake_rx, "protocol negotiation") => ready.expect("server should signal negotiation"),
    }
    // Poll after the server receipt so the read deadline is armed before time moves.
    tokio::select! {
        biased;
        result = &mut connecting => panic!("silent handshake completed without advancing time: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    tokio::time::advance(
        read_timeout
            .checked_sub(Duration::from_millis(1))
            .expect("configured deadline exceeds one millisecond"),
    )
    .await;
    tokio::select! {
        biased;
        result = &mut connecting => panic!("handshake timed out before its configured deadline: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    // Tokio rounds timer deadlines up to milliseconds; cross that boundary
    // while leaving the configured timeout and returned duration at 20 ms.
    tokio::time::advance(Duration::from_millis(2)).await;
    let error = clock
        .wait(&mut connecting, "configured handshake timeout")
        .await
        .expect_err("silent handshake should reach the configured read timeout");

    assert_eq!(
        error,
        DeviceError::Timeout {
            after: read_timeout
        }
    );
    clock
        .wait(server, "server EOF cleanup")
        .await
        .expect("server task should join");
    clock.resume().await;
}

#[tokio::test]
async fn connect_rejects_unapproved_active_mode_after_setup() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_setup_readback_server(
        listener,
        controller_payload_v5_with_restore_mode("Board", "SER123", "hidraw0"),
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    let error = backend
        .connect(&device_id)
        .await
        .expect_err("backend should reject non-writable active readback");
    assert!(error.to_string().contains("active mode"));
    server.await.expect("server task should join");
}

#[tokio::test]
async fn connect_rejects_missing_active_mode_after_setup() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_setup_readback_server(
        listener,
        controller_payload_v5_with_invalid_active_mode("Board", "SER123", "hidraw0"),
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    let error = backend
        .connect(&device_id)
        .await
        .expect_err("backend should reject missing active readback");
    assert!(error.to_string().contains("no active mode"));
    server.await.expect("server task should join");
}

#[tokio::test]
async fn frame_sink_collapses_burst_to_latest_openrgb_frame() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_latest_value_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");

    // Posted together, so the newest replaces the others before the writer
    // takes one.
    let (first, second, third) = tokio::join!(
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[1, 2, 3], [4, 5, 6]])),
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[7, 8, 9], [10, 11, 12]])),
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[13, 14, 15], [16, 17, 18]])),
    );
    for stale in [&first, &second] {
        assert!(matches!(
            stale.result(),
            DeliveryResult::NotWritten(SkipReason::Superseded)
        ));
    }
    assert_written(&third);

    let update = server.await.expect("server task should join");
    assert_eq!(update.header.device_index, 0);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(&update.payload[6..10], &[13, 14, 15, 0]);
    assert_eq!(&update.payload[10..14], &[16, 17, 18, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn write_colors_does_not_wait_for_slow_openrgb_socket() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_slow_update_read_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");

    tokio::time::timeout(
        Duration::from_millis(50),
        backend.write_colors(&device_id, &[[21, 22, 23], [24, 25, 26]]),
    )
    .await
    .expect("write_colors should enqueue without waiting for socket I/O")
    .expect("write_colors should accept queued frame");

    let update = server.await.expect("server task should join");
    assert_eq!(update.header.device_index, 0);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(&update.payload[6..10], &[21, 22, 23, 0]);
    assert_eq!(&update.payload[10..14], &[24, 25, 26, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn frame_sink_acknowledges_completed_openrgb_transport() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_slow_update_read_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");
    let log = Arc::new(DeliveryLog::default());
    let delivery = frame_sink.submit(log.frame(device_id, 29, vec![[21, 22, 23], [24, 25, 26]]));
    let submission = tokio::time::timeout(Duration::from_secs(1), delivery)
        .await
        .expect("delivery acknowledgement should arrive");
    let Submission::Settled(receipt) = submission else {
        panic!("the sink waits for the writer");
    };
    assert_eq!(receipt.id().sequence, 29);
    assert!(matches!(
        receipt.result(),
        DeliveryResult::Written { bytes: 6, .. }
    ));
    assert_eq!(log.started(), [29]);

    let update = server.await.expect("server task should join");
    assert_eq!(update.header.device_index, 0);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_completes_while_frame_sink_writers_race() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_drain_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");

    let mut writers = Vec::new();
    for writer_index in 0_u8..4 {
        let frame_sink = Arc::clone(&frame_sink);
        writers.push(tokio::spawn(async move {
            for frame_index in 0_u8..64 {
                let color = writer_index.saturating_mul(64).saturating_add(frame_index);
                let _ = frame_sink
                    .write_direct(device_id, Arc::new(vec![[color, 10, 20], [color, 30, 40]]))
                    .await;
                tokio::task::yield_now().await;
            }
        }));
    }
    tokio::task::yield_now().await;

    tokio::time::timeout(Duration::from_millis(500), backend.disconnect(&device_id))
        .await
        .expect("disconnect should not hang while sink writers race")
        .expect("disconnect should complete successfully");

    for writer in writers {
        writer.await.expect("writer task should join");
    }
    server.abort();
}

#[tokio::test]
async fn disconnect_restores_previous_openrgb_mode() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_teardown_on_disconnect_server(
        listener,
        controller_payload_v5_with_restore_mode("Board", "SER123", "hidraw0"),
        DisconnectExpectation::RestoreMode(1),
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::RestorePreviousOrLeave,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should restore previous mode on disconnect");
    let error = frame_sink
        .write_direct(device_id, Arc::new(vec![[20, 30, 40]; 2]))
        .await
        .expect_err("stale frame sink should stop after disconnect");
    assert!(error.to_string().contains("disconnected"));
    let log = Arc::new(DeliveryLog::default());
    let _ = frame_sink
        .submit(log.frame(device_id, 8, vec![[20, 30, 40]; 2]))
        .await;
    let rejected = log.settled(1).await.remove(0);
    assert_eq!(rejected.id().sequence, 8);
    assert!(matches!(
        rejected.result(),
        DeliveryResult::Failed {
            stage: IoStage::Admission,
            ..
        }
    ));
    assert!(log.started().is_empty());

    let TeardownOutcome::Packet(restore) = server.await.expect("server task should join") else {
        panic!("restore teardown should write a packet");
    };
    assert_eq!(restore.header.device_index, 0);
    assert_eq!(restore.header.packet_id, PacketId::UpdateMode);
    assert_eq!(&restore.payload[4..8], &1_u32.to_le_bytes());
}

#[tokio::test]
async fn disconnect_fallback_blacks_out_without_previous_mode() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_teardown_on_disconnect_server(
        listener,
        controller_payload_v5("Board", "SER123", "hidraw0"),
        DisconnectExpectation::Blackout,
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::RestorePreviousOrBlackout,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should blackout on disconnect");

    let TeardownOutcome::Packet(blackout) = server.await.expect("server task should join") else {
        panic!("blackout teardown should write a packet");
    };
    assert_blackout_packet(&blackout);
}

#[tokio::test]
async fn disconnect_blackout_policy_writes_zero_frame() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_teardown_on_disconnect_server(
        listener,
        controller_payload_v5_with_restore_mode("Board", "SER123", "hidraw0"),
        DisconnectExpectation::Blackout,
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::Blackout,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should blackout on disconnect");

    let TeardownOutcome::Packet(blackout) = server.await.expect("server task should join") else {
        panic!("blackout teardown should write a packet");
    };
    assert_blackout_packet(&blackout);
}

#[tokio::test]
async fn disconnect_leave_last_frame_sends_no_teardown_packet() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_teardown_on_disconnect_server(
        listener,
        controller_payload_v5_with_restore_mode("Board", "SER123", "hidraw0"),
        DisconnectExpectation::LeaveLastFrame,
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should leave last frame on disconnect");

    let TeardownOutcome::NoPacket = server.await.expect("server task should join") else {
        panic!("leave-last-frame teardown should not write a packet");
    };
}

#[tokio::test]
async fn connect_writes_brightness_max_and_verifies_readback() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_brightness_server(
        listener,
        controller_payload_v5_with_brightness(40),
        controller_payload_v5_with_brightness(100),
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect once readback reports full brightness");
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");

    let update_mode = server
        .await
        .expect("server task should join")
        .expect("connect should write the output mode");
    assert_eq!(update_mode.header.packet_id, PacketId::UpdateMode);
    assert_eq!(&update_mode.payload[4..8], &0_u32.to_le_bytes());
    assert_eq!(
        update_mode_brightness(&update_mode.payload),
        100,
        "mode with a brightness range is written at brightness_max"
    );
}

#[tokio::test]
async fn connect_rejects_readback_below_brightness_max() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_brightness_server(
        listener,
        controller_payload_v5_with_brightness(40),
        controller_payload_v5_with_brightness(40),
    ));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    let error = backend
        .connect(&device_id)
        .await
        .expect_err("dark readback should fail output setup");
    assert!(
        error.to_string().contains("brightness 40"),
        "unexpected error: {error}"
    );
    assert!(server.await.expect("server task should join").is_some());
}

async fn run_brightness_server(
    listener: TcpListener,
    initial_payload: Vec<u8>,
    readback_payload: Vec<u8>,
) -> Option<Packet> {
    let mut update_mode = None;
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        let mut decoder = PacketDecoder::new();
        let mut saw_output_mode_setup = false;
        while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
            match packet.header.packet_id {
                PacketId::UpdateMode => {
                    assert_eq!(packet.header.device_index, 0);
                    saw_output_mode_setup = true;
                    update_mode = Some(packet);
                }
                other => {
                    let payload = if saw_output_mode_setup {
                        &readback_payload
                    } else {
                        &initial_payload
                    };
                    answer_standard_client_packet(&mut stream, other, &packet, payload).await;
                }
            }
        }
        if saw_output_mode_setup {
            return update_mode;
        }
    }
}

#[tokio::test]
async fn writer_paces_to_target_fps_and_drops_superseded_frames() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_collect_updates_server(listener, 2));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        default_target_fps: 20,
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;
    assert_eq!(devices[0].info.capabilities.max_fps, 20);

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    assert_eq!(
        backend
            .output_policy(&device_id)
            .map(hypercolor_driver_api::OutputPolicy::display_fps),
        Some(20)
    );
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");

    let first = tokio::time::timeout(
        Duration::from_secs(1),
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[1, 1, 1], [1, 1, 1]])),
    )
    .await
    .expect("first frame should be written immediately");
    assert_written(&first);
    let first_done = tokio::time::Instant::now();

    let (superseded, latest) = tokio::join!(
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[2, 2, 2], [2, 2, 2]])),
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[3, 3, 3], [3, 3, 3]])),
    );
    let latest_done = tokio::time::Instant::now();

    assert!(
        matches!(
            superseded.result(),
            DeliveryResult::NotWritten(SkipReason::Superseded)
        ),
        "the superseded frame must never reach the socket: {:?}",
        superseded.result()
    );
    assert_written(&latest);
    assert!(
        latest_done.duration_since(first_done) >= Duration::from_millis(40),
        "second write must wait for the 50 ms slot, got {:?}",
        latest_done.duration_since(first_done)
    );

    let updates = server.await.expect("server task should join");
    assert_eq!(updates.len(), 2);
    assert_eq!(&updates[0].payload[6..10], &[1, 1, 1, 0]);
    assert_eq!(&updates[1].payload[6..10], &[3, 3, 3, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn slow_controller_cadence_does_not_throttle_fast_controller() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let payloads = vec![
        controller_payload_v5_typed(5, "Board", "SER123", "hidraw0", false, 0, 2, 100),
        controller_payload_v5_typed(1, "Stick", "SER999", "i2c-0", false, 0, 2, 100),
    ];
    let (observed_tx, mut observed_rx) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(run_counting_server(listener, payloads, 1, observed_tx));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        controller_fps: BTreeMap::from([("hid".to_owned(), 100), ("smbus".to_owned(), 5)]),
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    assert_eq!(devices.len(), 2);
    let fast = devices
        .iter()
        .find(|device| device.metadata["detector_class"] == "hid")
        .expect("keyboard should be discovered");
    let slow = devices
        .iter()
        .find(|device| device.metadata["detector_class"] == "smbus")
        .expect("DRAM should be discovered");
    assert_eq!(fast.info.capabilities.max_fps, 100);
    assert_eq!(slow.info.capabilities.max_fps, 5);

    for device in [fast, slow] {
        backend
            .connect(&device.info.id)
            .await
            .expect("backend should connect controller");
    }
    let (fast_id, slow_id) = (fast.info.id, slow.info.id);
    let fast_sink = backend
        .frame_sink(&fast.info.id)
        .expect("fast controller should expose a frame sink");
    let slow_sink = backend
        .frame_sink(&slow.info.id)
        .expect("slow controller should expose a frame sink");

    let mut clock = FixtureClock::pause();
    let started = tokio::time::Instant::now();
    let mut observations: HashMap<u32, Vec<tokio::time::Instant>> = HashMap::new();
    for millis in 0_u16..300 {
        if millis % 5 == 0 {
            let tick = u8::try_from(millis / 5).expect("fixture tick fits");
            // A sink waits for its writer, which waits for this paused clock.
            let frame = Arc::new(vec![[tick, 0, 0], [tick, 0, 0]]);
            let sink = Arc::clone(&fast_sink);
            drop(tokio::spawn(async move {
                let _ = sink.write_direct(fast_id, frame).await;
            }));
            let frame = Arc::new(vec![[0, tick, 0], [0, tick, 0]]);
            let sink = Arc::clone(&slow_sink);
            drop(tokio::spawn(async move {
                let _ = sink.write_direct(slow_id, frame).await;
            }));
            tokio::task::yield_now().await;
        }
        // Tokio rounds timer deadlines to milliseconds. Observe each 10 ms
        // fast slot after that rounding boundary, without changing either rate.
        if millis % 11 == 0 || millis == 201 {
            let expected_fast = usize::from(millis / 11) + 1;
            let expected_slow = usize::from(millis >= 201) + 1;
            while observations.get(&0).map_or(0, Vec::len) < expected_fast
                || observations.get(&1).map_or(0, Vec::len) < expected_slow
            {
                let context = format!(
                    "controller update at {:?}: expected fast={expected_fast}, slow={expected_slow}; observed {observations:?}",
                    started.elapsed()
                );
                let (index, observed_at) = clock
                    .wait(observed_rx.recv(), &context)
                    .await
                    .expect("server should observe the due controller update");
                observations.entry(index).or_default().push(observed_at);
            }
        }
        tokio::time::advance(Duration::from_millis(1)).await;
    }
    assert_eq!(started.elapsed(), Duration::from_millis(300));
    let fast_observations = observations.get(&0).expect("fast frames were observed");
    let fast_frames = fast_observations.len();
    clock.resume().await;
    for device in [fast, slow] {
        backend
            .disconnect(&device.info.id)
            .await
            .expect("backend should disconnect controller");
    }

    let counts = server.await.expect("server task should join");
    assert!(counts.get(&0).copied().unwrap_or_default() >= fast_frames);
    let slow_frames = counts.get(&1).copied().unwrap_or_default();
    assert!(
        fast_frames >= 15,
        "fast controller should keep its cadence, got {fast_frames} frames"
    );
    assert!(
        slow_frames <= 3,
        "slow controller must stay at its 5 FPS ceiling, got {slow_frames} frames"
    );
}

async fn run_counting_server(
    listener: TcpListener,
    payloads: Vec<Vec<u8>>,
    output_connections: usize,
    observed: tokio::sync::mpsc::UnboundedSender<(u32, tokio::time::Instant)>,
) -> HashMap<u32, usize> {
    let payloads = Arc::new(payloads);
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel();
    let accept = {
        let payloads = Arc::clone(&payloads);
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener
                    .accept()
                    .await
                    .expect("fake OpenRGB server should accept client");
                let payloads = Arc::clone(&payloads);
                let done_tx = done_tx.clone();
                let observed = observed.clone();
                tokio::spawn(async move {
                    let result = handle_counting_connection(stream, &payloads, observed).await;
                    let _ = done_tx.send(result);
                });
            }
        })
    };
    let mut totals = HashMap::new();
    let mut finished = 0;
    while finished < output_connections {
        let (saw_setup, counts) = done_rx
            .recv()
            .await
            .expect("connection handler should report");
        for (index, count) in counts {
            *totals.entry(index).or_insert(0) += count;
        }
        if saw_setup {
            finished += 1;
        }
    }
    accept.abort();
    totals
}

async fn handle_counting_connection(
    mut stream: TcpStream,
    payloads: &[Vec<u8>],
    observed: tokio::sync::mpsc::UnboundedSender<(u32, tokio::time::Instant)>,
) -> (bool, HashMap<u32, usize>) {
    let mut decoder = PacketDecoder::new();
    let mut counts = HashMap::new();
    let mut saw_setup = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {}
            PacketId::RequestControllerCount => {
                let count = u32::try_from(payloads.len()).expect("fixture count fits u32");
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    count.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                let index = packet.header.device_index;
                let payload = payloads[usize::try_from(index).expect("index fits usize")].clone();
                send_packet(&mut stream, PacketId::RequestControllerData, index, payload).await;
            }
            PacketId::SetCustomMode => {}
            PacketId::UpdateMode => saw_setup = true,
            PacketId::UpdateLeds => {
                *counts.entry(packet.header.device_index).or_insert(0) += 1;
                observed
                    .send((packet.header.device_index, tokio::time::Instant::now()))
                    .expect("test should observe controller updates");
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    (saw_setup, counts)
}

#[tokio::test]
async fn connect_applies_configured_zone_sizes_and_republishes_shape() {
    assert_configured_zone_resize(2, false).await;
}

#[tokio::test]
async fn connect_restores_configured_zone_sizes_from_zero_leds() {
    assert_configured_zone_resize(0, false).await;
}

#[tokio::test]
async fn rebuilding_a_connected_backend_applies_new_resize_policy_before_drop_cleanup() {
    assert_configured_zone_resize(2, true).await;
}

async fn assert_configured_zone_resize(initial_led_count: u32, rebound: bool) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_zone_resize_server(listener, initial_led_count));
    let base_config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;

    let base_entry = config_entry(&base_config);
    let base_view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &base_entry,
    };
    let probe = module
        .build(host.driver_context(DESCRIPTOR.id), base_view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &probe, &host, base_view).await;
    let discovered = &devices[0];
    assert_eq!(discovered.info.capabilities.led_count, initial_led_count);
    let fingerprint = discovered.metadata["fingerprint"].clone();
    assert!(fingerprint.starts_with("bridge:openrgb:"), "{fingerprint}");
    if rebound {
        probe
            .connect(&discovered.info.id)
            .await
            .expect("connect original policy");
    }

    let sized_config = OpenRgbConfig {
        zone_sizes: BTreeMap::from([(
            fingerprint.to_ascii_uppercase(),
            BTreeMap::from([("Main".to_owned(), 4)]),
        )]),
        ..base_config
    };
    let sized_entry = config_entry(&sized_config);
    let sized_view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &sized_entry,
    };
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), sized_view)
        .expect("backend with zone sizes should build");
    let devices = if rebound {
        backend
            .adopt_device(&devices[0])
            .expect("adopt existing route");
        devices
    } else {
        discover_and_adopt(&module, &backend, &host, sized_view).await
    };
    // No yield between dropping the old backend and acquiring the new link:
    // asynchronous pool cleanup has not run when connect sees the old entry.
    drop(probe);
    let discovered = &devices[0];
    assert_eq!(
        discovered.connect_behavior,
        DiscoveryConnectBehavior::AutoConnect
    );
    let device_id = discovered.info.id;

    backend
        .connect(&device_id)
        .await
        .expect("connect should resize the zone and re-enumerate");
    let refreshed = backend
        .connected_device_info(&device_id)
        .await
        .expect("connected info should be available")
        .expect("connected controller should report refreshed info");
    assert_eq!(refreshed.capabilities.led_count, 4);
    assert_eq!(refreshed.segments.len(), 1);
    assert_eq!(refreshed.segments[0].name, "Main");
    assert_eq!(refreshed.segments[0].led_count, 4);
    assert!(refreshed.capabilities.supports_direct);
    let metadata = backend
        .connected_device_metadata(&device_id)
        .await
        .expect("metadata lookup")
        .expect("connected metadata");
    assert_eq!(metadata["output_enabled"], "true");
    assert!(!metadata.contains_key("disabled_reason"));

    backend
        .write_colors(&device_id, &[[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4]])
        .await
        .expect("write should accept the new shape");
    let (resize, update) = server.await.expect("server task should join");
    assert_eq!(resize.header.device_index, 0);
    assert_eq!(resize.header.packet_id, PacketId::ResizeZone);
    assert_eq!(resize.payload, [0, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(&update.payload[4..6], &4_u16.to_le_bytes());
    assert_eq!(update.payload.len(), 4 + 2 + 4 * 4);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

/// Serves one resizable controller. A RESIZEZONE changes the reported LED
/// count and is answered with DEVICE_LIST_UPDATED, like OpenRGB does.
async fn run_zone_resize_server(listener: TcpListener, mut led_count: u32) -> (Packet, Packet) {
    let mut resize = None;
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        let mut decoder = PacketDecoder::new();
        while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
            match packet.header.packet_id {
                PacketId::ResizeZone => {
                    assert_eq!(packet.header.device_index, 0);
                    assert_eq!(&packet.payload[0..4], &0_u32.to_le_bytes(), "zone index");
                    led_count = u32::from_le_bytes([
                        packet.payload[4],
                        packet.payload[5],
                        packet.payload[6],
                        packet.payload[7],
                    ]);
                    resize = Some(packet);
                    send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                }
                PacketId::UpdateLeds => {
                    return (resize.expect("resize must precede the first frame"), packet);
                }
                other => {
                    answer_standard_client_packet(
                        &mut stream,
                        other,
                        &packet,
                        &controller_payload_v5_resizable(led_count),
                    )
                    .await;
                }
            }
        }
    }
}

#[tokio::test]
async fn discovery_reuses_the_open_endpoint_link() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let accepted = Arc::new(AtomicUsize::new(0));
    let server = tokio::spawn(run_accept_counting_server(listener, Arc::clone(&accepted)));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;
    assert_eq!(accepted.load(Ordering::Acquire), 1, "discovery probes once");

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    assert_eq!(
        accepted.load(Ordering::Acquire),
        2,
        "connect opens the endpoint link"
    );

    let rediscovered = discover_and_adopt(&module, &backend, &host, view).await;
    assert_eq!(rediscovered.len(), 1);
    assert_eq!(rediscovered[0].info.id, device_id);
    assert_eq!(
        accepted.load(Ordering::Acquire),
        2,
        "discovery must reuse the open link instead of opening a third connection"
    );
    backend
        .write_colors(&device_id, &[[1, 2, 3], [4, 5, 6]])
        .await
        .expect("link stays usable for output after a discovery pass");

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let probed = discover_and_adopt(&module, &backend, &host, view).await;
    assert_eq!(probed.len(), 1);
    assert_eq!(
        accepted.load(Ordering::Acquire),
        3,
        "with no controller connected the link is closed and discovery probes again"
    );
    server.abort();
}

async fn run_accept_counting_server(listener: TcpListener, accepted: Arc<AtomicUsize>) {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        accepted.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            let mut stream = stream;
            let mut decoder = PacketDecoder::new();
            while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
                if packet.header.packet_id == PacketId::UpdateLeds {
                    continue;
                }
                answer_standard_client_packet(
                    &mut stream,
                    packet.header.packet_id,
                    &packet,
                    &controller_payload_v5("Board", "SER123", "hidraw0"),
                )
                .await;
            }
        });
    }
}

#[tokio::test]
async fn write_path_pads_and_truncates_frames_to_controller_shape() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_collect_updates_server(listener, 2));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;
    assert_eq!(devices[0].info.capabilities.led_count, 2);

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");

    let oversized =
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]]));
    let ack = tokio::time::timeout(Duration::from_secs(1), oversized)
        .await
        .expect("oversized frame should be acknowledged");
    assert_written(&ack);

    let undersized = frame_sink.offer_to_sink(device_id, Arc::new(vec![[9, 9, 9]]));
    let ack = tokio::time::timeout(Duration::from_secs(1), undersized)
        .await
        .expect("undersized frame should be acknowledged");
    assert_written(&ack);

    let updates = server.await.expect("server task should join");
    assert_eq!(updates.len(), 2);
    for update in &updates {
        assert_eq!(update.header.packet_id, PacketId::UpdateLeds);
        assert_eq!(update.payload.len(), 14, "every frame is shaped to 2 LEDs");
        assert_eq!(&update.payload[4..6], &2_u16.to_le_bytes());
    }
    assert_eq!(&updates[0].payload[6..14], &[1, 2, 3, 0, 4, 5, 6, 0]);
    assert_eq!(&updates[1].payload[6..14], &[9, 9, 9, 0, 0, 0, 0, 0]);

    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect");
}

#[tokio::test]
async fn device_list_update_with_new_shape_disables_output_until_rescan() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_shape_change_server(listener));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let device_id = devices[0].info.id;

    backend
        .connect(&device_id)
        .await
        .expect("backend should connect selected controller");
    let frame_sink = backend
        .frame_sink(&device_id)
        .expect("connected controller should expose frame sink");
    let ack = tokio::time::timeout(
        Duration::from_secs(2),
        frame_sink.offer_to_sink(device_id, Arc::new(vec![[1, 2, 3], [4, 5, 6]])),
    )
    .await
    .expect("frame after shape change should be acknowledged");

    let error = ack
        .into_result()
        .expect_err("a failed frame should carry the shape-change error");
    assert!(
        error
            .to_string()
            .contains("zone shape changed (was 2, now 3); rescan"),
        "unexpected error: {error}"
    );
    backend
        .disconnect(&device_id)
        .await
        .expect("backend should disconnect the disabled controller");
    assert!(server.await.expect("server task should join"));
}

#[tokio::test]
async fn idle_shape_change_requests_lifecycle_reconnect_without_a_frame() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let endpoint = listener.local_addr().expect("address");
    let server = tokio::spawn(run_shape_change_server(listener));
    let (requests, mut received) = tokio::sync::mpsc::unbounded_channel();
    let host = ReconnectHost(Arc::new(ReconnectRuntime(requests)));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("build");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let id = devices[0].info.id;
    backend.connect(&id).await.expect("connect");
    let request = tokio::time::timeout(Duration::from_secs(3), received.recv())
        .await
        .expect("idle shape update should request reconnect")
        .expect("request");
    assert_eq!(request, (id, DESCRIPTOR.id.to_owned()));
    backend.disconnect(&id).await.expect("disconnect");
    assert!(server.await.expect("server"));
}

struct ReconnectHost<R: DriverRuntimeActions>(Arc<R>);

struct ReconnectRuntime(tokio::sync::mpsc::UnboundedSender<(DeviceId, String)>);

#[async_trait]
impl DriverRuntimeActions for ReconnectRuntime {
    async fn request_reconnect(
        &self,
        id: DeviceId,
        backend: &str,
        updated: Option<DiscoveredDevice>,
    ) -> Result<bool> {
        let updated = updated.expect("reconnect publishes refreshed shape and metadata");
        assert_eq!(updated.info.id, id);
        assert_eq!(updated.info.capabilities.led_count, 3);
        assert_eq!(updated.metadata["output_enabled"], "false");
        assert!(updated.metadata["disabled_reason"].contains("zone shape changed"));
        self.0.send((id, backend.to_owned()))?;
        Ok(true)
    }

    async fn activate_device(&self, _: DeviceId, _: &str) -> Result<bool> {
        Ok(false)
    }

    async fn disconnect_device(&self, _: DeviceId, _: &str, _: bool) -> Result<bool> {
        panic!("reconnect must use an explicit lifecycle request")
    }
}

impl<R: DriverRuntimeActions + 'static> DriverHost for ReconnectHost<R> {
    fn credentials(&self) -> &dyn DriverCredentialStore {
        &NullHost
    }
    fn runtime(&self) -> &dyn DriverRuntimeActions {
        self.0.as_ref()
    }
    fn discovery_state(&self) -> &dyn DriverDiscoveryState {
        &NullHost
    }
}

impl<R: DriverRuntimeActions + 'static> DriverContextProvider for ReconnectHost<R> {
    fn driver_context(&self, driver_id: &str) -> DriverContext {
        DriverContext {
            runtime: self.0.clone(),
            ..NullHost.driver_context(driver_id)
        }
    }
}

async fn run_collect_updates_server(listener: TcpListener, expected: usize) -> Vec<Packet> {
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        let mut updates = Vec::new();
        let mut decoder = PacketDecoder::new();
        while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
            match packet.header.packet_id {
                PacketId::UpdateLeds => {
                    updates.push(packet);
                    if updates.len() == expected {
                        return updates;
                    }
                }
                other => {
                    answer_standard_client_packet(
                        &mut stream,
                        other,
                        &packet,
                        &controller_payload_v5("Board", "SER123", "hidraw0"),
                    )
                    .await;
                }
            }
        }
    }
}

async fn run_shape_change_server(listener: TcpListener) -> bool {
    let mut saw_output_mode_setup = false;
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        let mut decoder = PacketDecoder::new();
        let mut notified = false;
        while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
            match packet.header.packet_id {
                PacketId::UpdateMode => {
                    saw_output_mode_setup = true;
                    if !notified {
                        notified = true;
                        send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                    }
                }
                PacketId::UpdateLeds => {
                    panic!("frame must not reach the server after a shape change")
                }
                other => {
                    let payload = if saw_output_mode_setup {
                        controller_payload_v5_with_led_count("Board", "SER123", "hidraw0", 3)
                    } else {
                        controller_payload_v5("Board", "SER123", "hidraw0")
                    };
                    answer_standard_client_packet(&mut stream, other, &packet, &payload).await;
                }
            }
        }
        if saw_output_mode_setup {
            return true;
        }
    }
}

async fn answer_standard_client_packet(
    stream: &mut TcpStream,
    packet_id: PacketId,
    packet: &Packet,
    controller_payload: &[u8],
) {
    match packet_id {
        PacketId::RequestProtocolVersion => {
            send_packet(
                stream,
                PacketId::RequestProtocolVersion,
                0,
                CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
            )
            .await;
        }
        PacketId::SetClientName => {
            assert_eq!(packet.payload, b"Hypercolor\0");
        }
        PacketId::RequestControllerCount => {
            send_packet(
                stream,
                PacketId::RequestControllerCount,
                0,
                1_u32.to_le_bytes().to_vec(),
            )
            .await;
        }
        PacketId::RequestControllerData => {
            assert_eq!(packet.header.device_index, 0);
            send_packet(
                stream,
                PacketId::RequestControllerData,
                0,
                controller_payload.to_vec(),
            )
            .await;
        }
        PacketId::SetCustomMode | PacketId::UpdateMode => {
            assert_eq!(packet.header.device_index, 0);
        }
        other => panic!("unexpected OpenRGB client packet: {other:?}"),
    }
}

fn assert_blackout_packet(packet: &Packet) {
    assert_eq!(packet.header.device_index, 0);
    assert_eq!(packet.header.packet_id, PacketId::UpdateLeds);
    assert_eq!(packet.payload.len(), 14);
    assert_eq!(&packet.payload[0..4], &14_u32.to_le_bytes());
    assert_eq!(&packet.payload[4..6], &2_u16.to_le_bytes());
    assert_eq!(&packet.payload[6..10], &[0, 0, 0, 0]);
    assert_eq!(&packet.payload[10..14], &[0, 0, 0, 0]);
}

async fn run_driver_server(listener: TcpListener) -> Packet {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if let Some(update) = handle_driver_connection(stream).await {
            return update;
        }
    }
}

async fn run_connect_remap_server(listener: TcpListener) -> Packet {
    let mut connection_index = 0_u32;
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if let Some(update) = handle_connect_remap_connection(stream, connection_index).await {
            return update;
        }
        connection_index = connection_index.saturating_add(1);
    }
}

async fn discover_with_startup_rescan_server(server_protocol_version: u32) -> bool {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let server = tokio::spawn(run_startup_rescan_server(listener, server_protocol_version));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        startup_rescan: true,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");

    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    assert!(devices.is_empty());

    server.await.expect("server task should join")
}

async fn run_startup_rescan_server(listener: TcpListener, server_protocol_version: u32) -> bool {
    let (mut stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept client");
    let mut decoder = PacketDecoder::new();
    let mut saw_rescan = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    server_protocol_version.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestRescanDevices => {
                assert_eq!(server_protocol_version, CLIENT_MAX_PROTOCOL_VERSION);
                saw_rescan = true;
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    0_u32.to_le_bytes().to_vec(),
                )
                .await;
                return saw_rescan;
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    saw_rescan
}

async fn run_connect_missing_server(listener: TcpListener) {
    let mut connection_index = 0_u32;
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if handle_connect_missing_connection(stream, connection_index).await {
            return;
        }
        connection_index = connection_index.saturating_add(1);
    }
}

async fn run_connect_handshake_timeout_server(
    listener: TcpListener,
    handshake: tokio::sync::oneshot::Sender<()>,
) {
    let (stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept discovery client");
    let discovery_update = handle_output_connection(stream, false).await;
    assert!(
        discovery_update.is_none(),
        "discovery should close without sending LED output"
    );

    let (mut stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept connect client");
    let mut decoder = PacketDecoder::new();
    let packet = read_next_packet(&mut stream, &mut decoder)
        .await
        .expect("connect client should send protocol negotiation");
    assert_eq!(packet.header.packet_id, PacketId::RequestProtocolVersion);
    handshake
        .send(())
        .expect("test should observe the handshake");
    assert!(
        read_next_packet(&mut stream, &mut decoder).await.is_none(),
        "timed-out client should close the silent handshake socket"
    );
}

async fn handle_connect_missing_connection(mut stream: TcpStream, connection_index: u32) -> bool {
    let mut decoder = PacketDecoder::new();
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                let payload = if connection_index == 0 {
                    controller_payload_v5("Board", "SER123", "hidraw0")
                } else {
                    controller_payload_v5("Other Board", "OTHER", "hidraw1")
                };
                send_packet(&mut stream, PacketId::RequestControllerData, 0, payload).await;
                if connection_index > 0 {
                    return true;
                }
            }
            PacketId::SetCustomMode | PacketId::UpdateMode | PacketId::UpdateLeds => {
                panic!("connect should fail before OpenRGB output setup")
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    false
}

async fn handle_connect_remap_connection(
    mut stream: TcpStream,
    connection_index: u32,
) -> Option<Packet> {
    let mut decoder = PacketDecoder::new();
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                let count = if connection_index == 0 { 1_u32 } else { 2_u32 };
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    count.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert!(
                    connection_index > 0 || packet.header.device_index == 0,
                    "discovery should only request the initial controller"
                );
                let payload = if connection_index > 0 && packet.header.device_index == 0 {
                    controller_payload_v5("Other Board", "OTHER", "hidraw1")
                } else {
                    controller_payload_v5("Board", "SER123", "hidraw0")
                };
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerData,
                    packet.header.device_index,
                    payload,
                )
                .await;
            }
            PacketId::SetCustomMode => {
                assert_eq!(connection_index, 1);
                assert_eq!(packet.header.device_index, 1);
            }
            PacketId::UpdateMode => {
                assert_eq!(connection_index, 1);
                assert_eq!(packet.header.device_index, 1);
                assert!(!packet.payload.is_empty());
            }
            PacketId::UpdateLeds => return Some(packet),
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    None
}

async fn handle_driver_connection(mut stream: TcpStream) -> Option<Packet> {
    let mut decoder = PacketDecoder::new();
    let mut reordered = false;
    let mut notified_reorder = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                let count = if reordered { 2_u32 } else { 1_u32 };
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    count.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                let payload = if reordered && packet.header.device_index == 0 {
                    controller_payload_v5("Other Board", "OTHER", "hidraw1")
                } else {
                    controller_payload_v5("Board", "SER123", "hidraw0")
                };
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerData,
                    packet.header.device_index,
                    payload,
                )
                .await;
            }
            PacketId::SetCustomMode => {
                assert!(packet.header.device_index <= 1);
            }
            PacketId::UpdateMode => {
                assert!(packet.header.device_index <= 1);
                assert!(!packet.payload.is_empty());
                if !notified_reorder {
                    send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                    reordered = true;
                    notified_reorder = true;
                }
            }
            PacketId::UpdateLeds => return Some(packet),
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisconnectExpectation {
    RestoreMode(u32),
    Blackout,
    LeaveLastFrame,
}

#[derive(Debug)]
enum TeardownOutcome {
    Packet(Packet),
    NoPacket,
}

async fn run_teardown_on_disconnect_server(
    listener: TcpListener,
    controller_payload: Vec<u8>,
    expectation: DisconnectExpectation,
) -> TeardownOutcome {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if let Some(outcome) =
            handle_teardown_connection(stream, &controller_payload, expectation).await
        {
            return outcome;
        }
    }
}

async fn handle_teardown_connection(
    mut stream: TcpStream,
    controller_payload: &[u8],
    expectation: DisconnectExpectation,
) -> Option<TeardownOutcome> {
    let mut decoder = PacketDecoder::new();
    let mut output_mode_updates = 0_u32;
    let mut saw_output_mode_setup = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                let payload = if saw_output_mode_setup {
                    controller_payload_v5("Board", "SER123", "hidraw0")
                } else {
                    controller_payload.to_vec()
                };
                send_packet(&mut stream, PacketId::RequestControllerData, 0, payload).await;
            }
            PacketId::SetCustomMode => {
                assert_eq!(packet.header.device_index, 0);
            }
            PacketId::UpdateMode => {
                assert_eq!(packet.header.device_index, 0);
                let mode_index = u32::from_le_bytes([
                    packet.payload[4],
                    packet.payload[5],
                    packet.payload[6],
                    packet.payload[7],
                ]);
                if output_mode_updates == 0 {
                    assert_eq!(mode_index, 0);
                    output_mode_updates += 1;
                    saw_output_mode_setup = true;
                } else {
                    let DisconnectExpectation::RestoreMode(expected_mode_index) = expectation
                    else {
                        panic!("unexpected restore mode teardown packet");
                    };
                    assert_eq!(mode_index, expected_mode_index);
                    return Some(TeardownOutcome::Packet(packet));
                }
            }
            PacketId::UpdateLeds => {
                assert_eq!(expectation, DisconnectExpectation::Blackout);
                assert_blackout_packet(&packet);
                return Some(TeardownOutcome::Packet(packet));
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    if saw_output_mode_setup && expectation == DisconnectExpectation::LeaveLastFrame {
        Some(TeardownOutcome::NoPacket)
    } else {
        None
    }
}

async fn run_setup_readback_server(listener: TcpListener, setup_readback_payload: Vec<u8>) {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if handle_setup_readback_connection(stream, &setup_readback_payload).await {
            return;
        }
    }
}

async fn handle_setup_readback_connection(
    mut stream: TcpStream,
    setup_readback_payload: &[u8],
) -> bool {
    let mut decoder = PacketDecoder::new();
    let mut saw_output_mode_setup = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                let payload = if saw_output_mode_setup {
                    setup_readback_payload.to_vec()
                } else {
                    controller_payload_v5("Board", "SER123", "hidraw0")
                };
                send_packet(&mut stream, PacketId::RequestControllerData, 0, payload).await;
                if saw_output_mode_setup {
                    return true;
                }
            }
            PacketId::SetCustomMode => {
                assert_eq!(packet.header.device_index, 0);
            }
            PacketId::UpdateMode => {
                assert_eq!(packet.header.device_index, 0);
                assert!(!packet.payload.is_empty());
                saw_output_mode_setup = true;
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    false
}

/// Discovery probe, then an endpoint link the server drops right after the
/// output-mode readback, then the reconnected link. Returns how long the
/// driver waited before reconnecting and the first frame on the new link.
async fn run_reconnect_backoff_server(listener: TcpListener) -> (Duration, Packet) {
    let (stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept discovery probe");
    assert!(handle_output_connection(stream, false).await.is_none());

    let (stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept endpoint link");
    assert!(handle_output_connection(stream, true).await.is_none());
    let closed_at = tokio::time::Instant::now();

    let (stream, _) = listener
        .accept()
        .await
        .expect("fake OpenRGB server should accept reconnect");
    let reaccept_delay = closed_at.elapsed();
    let update = handle_output_connection(stream, false).await.expect(
        "reconnected link should renegotiate, re-enumerate, set the mode, and carry a frame",
    );
    (reaccept_delay, update)
}

async fn run_latest_value_server(listener: TcpListener) -> Packet {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if let Some(update) = handle_output_connection(stream, false).await {
            return update;
        }
    }
}

async fn run_slow_update_read_server(listener: TcpListener) -> Packet {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        if let Some(update) = handle_slow_update_read_connection(stream).await {
            return update;
        }
    }
}

async fn run_drain_server(listener: TcpListener) {
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .expect("fake OpenRGB server should accept client");
        handle_drain_connection(stream).await;
    }
}

async fn handle_slow_update_read_connection(mut stream: TcpStream) -> Option<Packet> {
    let mut decoder = PacketDecoder::new();
    let mut saw_output_mode_setup = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerData,
                    0,
                    controller_payload_v5("Board", "SER123", "hidraw0"),
                )
                .await;
                if saw_output_mode_setup {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            PacketId::SetCustomMode => {
                assert_eq!(packet.header.device_index, 0);
            }
            PacketId::UpdateMode => {
                assert_eq!(packet.header.device_index, 0);
                assert!(!packet.payload.is_empty());
                saw_output_mode_setup = true;
            }
            PacketId::UpdateLeds => return Some(packet),
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    None
}

async fn handle_drain_connection(mut stream: TcpStream) {
    let mut decoder = PacketDecoder::new();
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerData,
                    0,
                    controller_payload_v5("Board", "SER123", "hidraw0"),
                )
                .await;
            }
            PacketId::SetCustomMode | PacketId::UpdateMode | PacketId::UpdateLeds => {
                assert_eq!(packet.header.device_index, 0);
            }
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
}

async fn handle_output_connection(
    mut stream: TcpStream,
    close_after_mode_readback: bool,
) -> Option<Packet> {
    let mut decoder = PacketDecoder::new();
    let mut saw_output_mode_setup = false;
    while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
        match packet.header.packet_id {
            PacketId::RequestProtocolVersion => {
                assert_eq!(
                    packet.payload,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec()
                );
                send_packet(
                    &mut stream,
                    PacketId::RequestProtocolVersion,
                    0,
                    CLIENT_MAX_PROTOCOL_VERSION.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::SetClientName => {
                assert_eq!(packet.payload, b"Hypercolor\0");
            }
            PacketId::RequestControllerCount => {
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerCount,
                    0,
                    1_u32.to_le_bytes().to_vec(),
                )
                .await;
            }
            PacketId::RequestControllerData => {
                assert_eq!(packet.header.device_index, 0);
                send_packet(
                    &mut stream,
                    PacketId::RequestControllerData,
                    0,
                    controller_payload_v5("Board", "SER123", "hidraw0"),
                )
                .await;
                if close_after_mode_readback && saw_output_mode_setup {
                    return None;
                }
            }
            PacketId::SetCustomMode => {
                assert_eq!(packet.header.device_index, 0);
            }
            PacketId::UpdateMode => {
                assert_eq!(packet.header.device_index, 0);
                assert!(!packet.payload.is_empty());
                saw_output_mode_setup = true;
            }
            PacketId::UpdateLeds => return Some(packet),
            other => panic!("unexpected OpenRGB client packet: {other:?}"),
        }
    }
    None
}

async fn read_next_packet(stream: &mut TcpStream, decoder: &mut PacketDecoder) -> Option<Packet> {
    loop {
        if let Some(packet) = decoder
            .next_packet()
            .expect("fake server should decode client packet")
        {
            return Some(packet);
        }

        let mut bytes = [0_u8; 1024];
        let read = stream
            .read(&mut bytes)
            .await
            .expect("fake server should read client packet");
        if read == 0 {
            return None;
        }
        decoder.push(&bytes[..read]);
    }
}

async fn send_packet(
    stream: &mut TcpStream,
    packet_id: PacketId,
    device_index: u32,
    payload: Vec<u8>,
) {
    let size = u32::try_from(payload.len()).expect("test packet should fit u32");
    let packet = Packet {
        header: PacketHeader {
            device_index,
            packet_id,
            size,
        },
        payload,
    };
    stream
        .write_all(&packet.encode())
        .await
        .expect("fake OpenRGB server should write packet");
}

fn config_entry(config: &OpenRgbConfig) -> DriverConfigEntry {
    let settings = serde_json::to_value(config).expect("config should serialize");
    let settings = settings
        .as_object()
        .expect("config should serialize to object")
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    DriverConfigEntry::enabled(settings)
}

fn controller_payload_v5(name: &str, serial: &str, location: &str) -> Vec<u8> {
    controller_payload_v5_inner(name, serial, location, false)
}

fn controller_payload_v5_with_restore_mode(name: &str, serial: &str, location: &str) -> Vec<u8> {
    controller_payload_v5_inner(name, serial, location, true)
}

fn controller_payload_v5_with_invalid_active_mode(
    name: &str,
    serial: &str,
    location: &str,
) -> Vec<u8> {
    controller_payload_v5_with_active_mode(name, serial, location, false, 99)
}

fn controller_payload_v5_inner(
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
) -> Vec<u8> {
    let active_mode = if include_restore_mode { 1 } else { 0 };
    controller_payload_v5_with_active_mode(
        name,
        serial,
        location,
        include_restore_mode,
        active_mode,
    )
}

fn controller_payload_v5_with_led_count(
    name: &str,
    serial: &str,
    location: &str,
    led_count: u32,
) -> Vec<u8> {
    controller_payload_v5_full(name, serial, location, false, 0, led_count)
}

fn controller_payload_v5_with_active_mode(
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
    active_mode: i32,
) -> Vec<u8> {
    controller_payload_v5_full(name, serial, location, include_restore_mode, active_mode, 2)
}

fn controller_payload_v5_with_brightness(brightness: u32) -> Vec<u8> {
    controller_payload_v5_shaped("Board", "SER123", "hidraw0", false, 0, 2, brightness)
}

fn controller_payload_v5_full(
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
    active_mode: i32,
    led_count: u32,
) -> Vec<u8> {
    controller_payload_v5_shaped(
        name,
        serial,
        location,
        include_restore_mode,
        active_mode,
        led_count,
        100,
    )
}

fn controller_payload_v5_shaped(
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
    active_mode: i32,
    led_count: u32,
    brightness: u32,
) -> Vec<u8> {
    controller_payload_v5_typed(
        5,
        name,
        serial,
        location,
        include_restore_mode,
        active_mode,
        led_count,
        brightness,
    )
}

/// A "Board"/SER123 controller whose single zone advertises a 1..=8 LED
/// range and currently reports `led_count` LEDs.
fn controller_payload_v5_resizable(led_count: u32) -> Vec<u8> {
    controller_payload_v5_bounded(
        5,
        "Board",
        "SER123",
        "hidraw0",
        false,
        0,
        (1, 8, led_count),
        100,
    )
}

fn controller_payload_v5_typed(
    device_type: i32,
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
    active_mode: i32,
    led_count: u32,
    brightness: u32,
) -> Vec<u8> {
    controller_payload_v5_bounded(
        device_type,
        name,
        serial,
        location,
        include_restore_mode,
        active_mode,
        (led_count, led_count, led_count),
        brightness,
    )
}

fn controller_payload_v5_bounded(
    device_type: i32,
    name: &str,
    serial: &str,
    location: &str,
    include_restore_mode: bool,
    active_mode: i32,
    zone: (u32, u32, u32),
    brightness: u32,
) -> Vec<u8> {
    let (leds_min, leds_max, led_count) = zone;
    let mut body = Vec::new();
    push_u32(&mut body, 0);
    push_i32(&mut body, device_type);
    push_str(&mut body, name);
    push_str(&mut body, "Acme");
    push_str(&mut body, "Keyboard controller");
    push_str(&mut body, "1.2.3");
    push_str(&mut body, serial);
    push_str(&mut body, location);
    push_u16(&mut body, if include_restore_mode { 2 } else { 1 });
    push_i32(&mut body, active_mode);
    push_mode_with_brightness(&mut body, brightness);
    if include_restore_mode {
        push_restore_mode(&mut body);
    }
    push_u16(&mut body, 1);
    push_zone_bounded(&mut body, leds_min, leds_max, led_count);
    let led_count_u16 = u16::try_from(led_count).expect("fixture LED count should fit u16");
    push_u16(&mut body, led_count_u16);
    for index in 0..led_count {
        push_str(&mut body, &format!("LED {index}"));
        push_u32(&mut body, index);
    }
    push_u16(&mut body, led_count_u16);
    for index in 0..led_count {
        let channel = u8::try_from(index % 250).expect("fixture color should fit u8");
        body.extend_from_slice(&RgbColor::new(channel, channel + 1, channel + 2).to_wire_bytes());
    }
    push_u16(&mut body, 0);
    push_u32(&mut body, 0);
    let size = u32::try_from(body.len()).expect("fixture should fit u32");
    body[0..4].copy_from_slice(&size.to_le_bytes());
    body
}

fn push_mode_with_brightness(body: &mut Vec<u8>, brightness: u32) {
    push_str(body, "Direct");
    push_i32(body, 0);
    push_u32(body, ModeFlag::PerLedColor.mask());
    push_u32(body, 0);
    push_u32(body, 100);
    push_u32(body, 0);
    push_u32(body, 100);
    push_u32(body, 0);
    push_u32(body, 0);
    push_u32(body, 0);
    push_u32(body, brightness);
    push_u32(body, 0);
    push_u32(body, ColorMode::PerLed.raw());
    push_u16(body, 0);
}

/// Read the brightness field out of an UPDATEMODE payload for the "Direct"
/// fixture mode: size, mode index, name (u16 length + bytes), then nine
/// u32 fields before brightness.
fn update_mode_brightness(payload: &[u8]) -> u32 {
    let name_len = usize::from(u16::from_le_bytes([payload[8], payload[9]]));
    let offset = 10 + name_len + 4 * 9;
    u32::from_le_bytes([
        payload[offset],
        payload[offset + 1],
        payload[offset + 2],
        payload[offset + 3],
    ])
}

fn push_restore_mode(body: &mut Vec<u8>) {
    push_str(body, "Static");
    push_i32(body, 1);
    push_u32(body, 0);
    push_u32(body, 0);
    push_u32(body, 100);
    push_u32(body, 0);
    push_u32(body, 100);
    push_u32(body, 0);
    push_u32(body, 0);
    push_u32(body, 0);
    push_u32(body, 50);
    push_u32(body, 0);
    push_u32(body, ColorMode::ModeSpecific.raw());
    push_u16(body, 1);
    body.extend_from_slice(&RgbColor::new(8, 9, 10).to_wire_bytes());
}

fn push_zone_bounded(body: &mut Vec<u8>, leds_min: u32, leds_max: u32, led_count: u32) {
    push_str(body, "Main");
    push_i32(body, 1);
    push_u32(body, leds_min);
    push_u32(body, leds_max);
    push_u32(body, led_count);
    push_u16(body, 0);
    push_u16(body, 1);
    push_str(body, "Half");
    push_i32(body, 1);
    push_u32(body, 0);
    push_u32(body, led_count);
    push_u32(body, 0);
}

fn push_str(body: &mut Vec<u8>, value: &str) {
    let len = u16::try_from(value.len() + 1).expect("fixture string should fit u16");
    push_u16(body, len);
    body.extend_from_slice(value.as_bytes());
    body.push(0);
}

fn push_u16(body: &mut Vec<u8>, value: u16) {
    body.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(body: &mut Vec<u8>, value: u32) {
    body.extend_from_slice(&value.to_le_bytes());
}

fn push_i32(body: &mut Vec<u8>, value: i32) {
    body.extend_from_slice(&value.to_le_bytes());
}

#[derive(Debug, Default)]
struct NullHost;

struct EmptyConfig;

impl DriverConfigSource for EmptyConfig {
    fn current(&self) -> DriverConfigEntry {
        DriverConfigEntry::default()
    }
}

impl DriverContextProvider for NullHost {
    fn driver_context(&self, _driver_id: &str) -> DriverContext {
        DriverContext {
            config: Arc::new(EmptyConfig),
            installation_id: InstallationId::new("openrgb-test"),
            runtime: Arc::new(Self),
            device_input: None,
        }
    }
}

#[async_trait]
impl DriverCredentialStore for NullHost {
    async fn get_json(&self, driver_id: &str, key: &str) -> Result<Option<Value>> {
        let _ = (driver_id, key);
        Ok(None)
    }

    async fn set_json(&self, driver_id: &str, key: &str, value: Value) -> Result<()> {
        let _ = (driver_id, key, value);
        Ok(())
    }

    async fn remove(&self, driver_id: &str, key: &str) -> Result<()> {
        let _ = (driver_id, key);
        Ok(())
    }
}

#[async_trait]
impl DriverRuntimeActions for NullHost {
    async fn activate_device(&self, device_id: DeviceId, backend_id: &str) -> Result<bool> {
        let _ = (device_id, backend_id);
        Ok(false)
    }

    async fn disconnect_device(
        &self,
        device_id: DeviceId,
        backend_id: &str,
        will_retry: bool,
    ) -> Result<bool> {
        let _ = (device_id, backend_id, will_retry);
        Ok(false)
    }
}

#[async_trait]
impl DriverDiscoveryState for NullHost {
    async fn tracked_devices(&self, driver_id: &str) -> Vec<DriverTrackedDevice> {
        let _ = driver_id;
        Vec::new()
    }

    fn load_cached_json(&self, driver_id: &str, key: &str) -> Result<Option<Value>> {
        let _ = (driver_id, key);
        Ok(None)
    }
}

impl DriverHost for NullHost {
    fn credentials(&self) -> &dyn DriverCredentialStore {
        self
    }

    fn runtime(&self) -> &dyn DriverRuntimeActions {
        self
    }

    fn discovery_state(&self) -> &dyn DriverDiscoveryState {
        self
    }
}

#[tokio::test]
async fn malformed_enumeration_replaces_the_invalid_session() {
    for response in [
        (PacketId::RequestControllerCount, vec![0]),
        (PacketId::RequestControllerData, vec![1, 0, 0, 0]),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let endpoint = listener.local_addr().expect("address");
        let (ready, reconnected) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("discovery");
            assert!(handle_output_connection(stream, false).await.is_none());
            let (mut stream, _) = listener.accept().await.expect("first output session");
            let mut decoder = PacketDecoder::new();
            let mut notified = false;
            while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
                if packet.header.packet_id == PacketId::UpdateMode {
                    notified = true;
                    send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                } else if notified && packet.header.packet_id == PacketId::RequestControllerCount {
                    send_packet(&mut stream, response.0, 0, response.1.clone()).await;
                    assert!(
                        tokio::time::timeout(
                            Duration::from_secs(2),
                            read_next_packet(&mut stream, &mut decoder)
                        )
                        .await
                        .expect("invalid session must close")
                        .is_none(),
                        "enumeration must not issue another request on a desynchronized stream"
                    );
                    break;
                } else {
                    answer_standard_client_packet(
                        &mut stream,
                        packet.header.packet_id,
                        &packet,
                        &controller_payload_v5("Board", "SER123", "hidraw0"),
                    )
                    .await;
                }
            }
            let (mut stream, _) = listener.accept().await.expect("replacement session");
            let mut decoder = PacketDecoder::new();
            let mut ready = Some(ready);
            let mut negotiated = false;
            while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
                match packet.header.packet_id {
                    PacketId::UpdateLeds => return packet,
                    PacketId::UpdateMode => {
                        assert!(negotiated, "replacement must negotiate protocol");
                        ready
                            .take()
                            .expect("setup once")
                            .send(())
                            .expect("waiting client");
                    }
                    other => {
                        negotiated |= other == PacketId::RequestProtocolVersion;
                        answer_standard_client_packet(
                            &mut stream,
                            other,
                            &packet,
                            &controller_payload_v5("Board", "SER123", "hidraw0"),
                        )
                        .await;
                    }
                }
            }
            panic!("replacement session ended before output");
        });
        let config = OpenRgbConfig {
            endpoints: vec![endpoint],
            ownership: OpenRgbOwnership {
                mode: OpenRgbOwnershipMode::OpenRgbOwned,
                ..OpenRgbOwnership::default()
            },
            teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
            ..OpenRgbConfig::default()
        };
        let entry = config_entry(&config);
        let view = DriverConfigView {
            driver_id: DESCRIPTOR.id,
            entry: &entry,
        };
        let module = OpenRgbDriverModule;
        let backend = module
            .build(NullHost.driver_context(DESCRIPTOR.id), view)
            .expect("build");
        let devices = discover_and_adopt(&module, &backend, &NullHost, view).await;
        let id = devices[0].info.id;
        backend.connect(&id).await.expect("connect");
        tokio::time::timeout(Duration::from_secs(5), reconnected)
            .await
            .expect("reconnect deadline")
            .expect("replacement ready");
        backend
            .write_colors(&id, &[[1, 2, 3]; 2])
            .await
            .expect("write recovered route");
        let packet = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("output deadline")
            .expect("server");
        assert_eq!(packet.header.packet_id, PacketId::UpdateLeds);
        backend.disconnect(&id).await.expect("disconnect");
    }
}

struct RetryReconnectRuntime {
    calls: AtomicUsize,
    requests: tokio::sync::mpsc::UnboundedSender<usize>,
}

#[async_trait]
impl DriverRuntimeActions for RetryReconnectRuntime {
    async fn request_reconnect(
        &self,
        _: DeviceId,
        _: &str,
        updated: Option<DiscoveredDevice>,
    ) -> Result<bool> {
        let updated = updated.expect("updated discovery");
        assert_eq!(updated.info.capabilities.led_count, 3);
        assert_eq!(updated.metadata["output_enabled"], "false");
        assert!(updated.metadata["disabled_reason"].contains("zone shape changed"));
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.send(attempt)?;
        match attempt {
            0 => anyhow::bail!("host temporarily unavailable"),
            1 => Ok(false),
            _ => Ok(true),
        }
    }
    async fn activate_device(&self, _: DeviceId, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn disconnect_device(&self, _: DeviceId, _: &str, _: bool) -> Result<bool> {
        Ok(false)
    }
}

#[tokio::test]
async fn rejected_lifecycle_requests_retry_on_unchanged_enumeration() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let endpoint = listener.local_addr().expect("address");
    let (notify, mut notifications) = tokio::sync::mpsc::unbounded_channel::<()>();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("discovery");
        assert!(handle_output_connection(stream, false).await.is_none());
        let (mut stream, _) = listener.accept().await.expect("output");
        let mut decoder = PacketDecoder::new();
        let mut changed = false;
        loop {
            let packet = tokio::select! {
                packet = read_next_packet(&mut stream, &mut decoder) => packet,
                Some(()) = notifications.recv() => {
                    send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                    continue;
                }
            };
            let Some(packet) = packet else {
                break;
            };
            match packet.header.packet_id {
                PacketId::UpdateMode => {
                    assert!(
                        !changed,
                        "pending lifecycle recovery must not re-arm output"
                    );
                    changed = true;
                    send_packet(&mut stream, PacketId::DeviceListUpdated, 0, Vec::new()).await;
                }
                PacketId::UpdateLeds => panic!("pending lifecycle recovery must not write output"),
                other => {
                    let count = if changed { 3 } else { 2 };
                    answer_standard_client_packet(
                        &mut stream,
                        other,
                        &packet,
                        &controller_payload_v5_with_led_count("Board", "SER123", "hidraw0", count),
                    )
                    .await;
                }
            }
        }
    });
    let (requests, mut received) = tokio::sync::mpsc::unbounded_channel();
    let runtime = Arc::new(RetryReconnectRuntime {
        calls: AtomicUsize::new(0),
        requests,
    });
    let host = ReconnectHost(Arc::clone(&runtime));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("build");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let id = devices[0].info.id;
    backend.connect(&id).await.expect("connect");
    for attempt in 0..3 {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), received.recv())
                .await
                .expect("callback deadline"),
            Some(attempt)
        );
        let metadata = backend
            .connected_device_metadata(&id)
            .await
            .expect("metadata")
            .expect("connected");
        assert_eq!(metadata["output_enabled"], "false");
        if attempt < 2 {
            notify.send(()).expect("same-shape notification");
        }
    }
    backend.disconnect(&id).await.expect("disconnect");
    server.await.expect("server");
    assert_eq!(runtime.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn cancelling_connect_does_not_pin_the_previous_resize_policy() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let endpoint = listener.local_addr().expect("address");
    let (stalled, handshake) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("discovery");
        let mut decoder = PacketDecoder::new();
        while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
            answer_standard_client_packet(
                &mut stream,
                packet.header.packet_id,
                &packet,
                &controller_payload_v5_resizable(2),
            )
            .await;
        }
        let (mut stream, _) = listener.accept().await.expect("cancelled connection");
        let mut decoder = PacketDecoder::new();
        let packet = read_next_packet(&mut stream, &mut decoder)
            .await
            .expect("handshake");
        assert_eq!(packet.header.packet_id, PacketId::RequestProtocolVersion);
        stalled.send(()).expect("waiting client");
        assert!(
            read_next_packet(&mut stream, &mut decoder).await.is_none(),
            "cancelled handshake socket must close"
        );
        run_zone_resize_server(listener, 2).await
    });
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let module = OpenRgbDriverModule;
    let backend = module
        .build(NullHost.driver_context(DESCRIPTOR.id), view)
        .expect("build");
    let devices = discover_and_adopt(&module, &backend, &NullHost, view).await;
    let discovered = &devices[0];
    let id = discovered.info.id;
    let mut connecting = Box::pin(backend.connect(&id));
    tokio::select! {
        result = &mut connecting => panic!("handshake must remain pending: {result:?}"),
        ready = handshake => ready.expect("server stalled handshake"),
    }
    drop(connecting);
    let resized = OpenRgbConfig {
        zone_sizes: BTreeMap::from([(
            discovered.metadata["fingerprint"].clone(),
            BTreeMap::from([("Main".to_owned(), 4)]),
        )]),
        ..config
    };
    let resized_entry = config_entry(&resized);
    let replacement = module
        .build(
            NullHost.driver_context(DESCRIPTOR.id),
            DriverConfigView {
                driver_id: DESCRIPTOR.id,
                entry: &resized_entry,
            },
        )
        .expect("replacement");
    replacement
        .adopt_device(discovered)
        .expect("adopt existing route");
    tokio::time::timeout(Duration::from_secs(3), replacement.connect(&id))
        .await
        .expect("replacement deadline")
        .expect("new resize policy after cancellation");
    replacement
        .write_colors(&id, &[[1, 2, 3]; 4])
        .await
        .expect("resized output");
    let (resize, update) = tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("server deadline")
        .expect("server");
    assert_eq!(resize.header.packet_id, PacketId::ResizeZone);
    assert_eq!(&update.payload[4..6], &4_u16.to_le_bytes());
    replacement.disconnect(&id).await.expect("disconnect");
}

// ── Session contract ────────────────────────────────────────────────────

/// Fake OpenRGB server that counts LED updates and closed connections.
#[derive(Default)]
struct ContractServer {
    updates: AtomicUsize,
    accepts: AtomicUsize,
    closes: AtomicUsize,
}

async fn run_contract_server(listener: TcpListener, state: Arc<ContractServer>) {
    let controller = controller_payload_v5("Board", "SER123", "hidraw0");
    while let Ok((mut stream, _)) = listener.accept().await {
        state.accepts.fetch_add(1, Ordering::SeqCst);
        let state = Arc::clone(&state);
        let controller = controller.clone();
        tokio::spawn(async move {
            let mut decoder = PacketDecoder::new();
            while let Some(packet) = read_next_packet(&mut stream, &mut decoder).await {
                if packet.header.packet_id == PacketId::UpdateLeds {
                    state.updates.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                answer_standard_client_packet(
                    &mut stream,
                    packet.header.packet_id,
                    &packet,
                    &controller,
                )
                .await;
            }
            state.closes.fetch_add(1, Ordering::SeqCst);
        });
    }
}

struct OpenRgbRig {
    backend: Arc<dyn DeviceBackend>,
    id: DeviceId,
    server: Arc<ContractServer>,
    seen: usize,
}

#[async_trait]
impl SessionRig for OpenRgbRig {
    fn backend(&self) -> &dyn DeviceBackend {
        self.backend.as_ref()
    }

    fn device_id(&self) -> DeviceId {
        self.id
    }

    fn frame(&self, shade: u8) -> Vec<[u8; 3]> {
        vec![[shade, 0, 255], [0, shade, 255]]
    }

    async fn saw_traffic(&mut self, window: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + window;
        while tokio::time::Instant::now() < deadline {
            let count = self.server.updates.load(Ordering::SeqCst);
            if count > self.seen {
                self.seen = count;
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        false
    }

    async fn discard_traffic(&mut self) {
        self.seen = self.server.updates.load(Ordering::SeqCst);
    }

    /// The last session on an endpoint takes the pooled SDK connection with
    /// it, so the server sees every connection it accepted close.
    async fn assert_transport_released(&mut self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let accepts = self.server.accepts.load(Ordering::SeqCst);
            let closes = self.server.closes.load(Ordering::SeqCst);
            if closes == accepts {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a closed session left an SDK connection open: {accepts} accepted, {closes} closed"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The controller leaves the endpoint by dropping the shared link.
    async fn teardowns(&mut self) -> usize {
        self.server.closes.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn openrgb_sessions_keep_the_contract() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let state = Arc::new(ContractServer::default());
    let server = tokio::spawn(run_contract_server(listener, Arc::clone(&state)));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let id = devices[0].info.id;

    let mut rig = OpenRgbRig {
        backend,
        id,
        server: Arc::clone(&state),
        seen: 0,
    };
    assert_session_contract(&mut rig).await;
    server.abort();
}

#[tokio::test]
async fn retiring_during_a_connect_leaves_the_endpoint_unpinned() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("fake OpenRGB server should bind");
    let endpoint = listener
        .local_addr()
        .expect("fake OpenRGB server should expose local addr");
    let state = Arc::new(ContractServer::default());
    let server = tokio::spawn(run_contract_server(listener, Arc::clone(&state)));
    let config = OpenRgbConfig {
        endpoints: vec![endpoint],
        ownership: OpenRgbOwnership {
            mode: OpenRgbOwnershipMode::OpenRgbOwned,
            ..OpenRgbOwnership::default()
        },
        teardown_policy: OpenRgbTeardownPolicy::LeaveLastFrame,
        ..OpenRgbConfig::default()
    };
    let entry = config_entry(&config);
    let view = DriverConfigView {
        driver_id: DESCRIPTOR.id,
        entry: &entry,
    };
    let host = NullHost;
    let module = OpenRgbDriverModule;
    let backend = module
        .build(host.driver_context(DESCRIPTOR.id), view)
        .expect("backend construction should succeed");
    let devices = discover_and_adopt(&module, &backend, &host, view).await;
    let id = devices[0].info.id;

    let mut rig = OpenRgbRig {
        backend,
        id,
        server: Arc::clone(&state),
        seen: 0,
    };
    // Discovery's own connection ending says nothing about this one.
    rig.assert_transport_released().await;

    let (connected, retired) = {
        let backend = rig.backend();
        tokio::join!(backend.connect(&id), async {
            tokio::task::yield_now().await;
            backend.retire().await
        })
    };

    retired.expect("retire");
    connected.expect_err("the connect lost to retirement");
    assert!(
        state.accepts.load(Ordering::SeqCst) > 1,
        "the connect reached the endpoint"
    );
    rig.assert_transport_released().await;
    server.abort();
}
