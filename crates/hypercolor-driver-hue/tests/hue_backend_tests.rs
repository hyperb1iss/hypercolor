use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hypercolor_driver_api::DeviceLifecyclePolicy;
use hypercolor_driver_api::DiscoveryConnectBehavior;
use hypercolor_driver_api::{DeliveryResult, DeviceBackend, Frame, SkipReason};
use hypercolor_driver_hue::{
    GAMUT_C, HueBackend, HueConfig, HueDiscoveredBridge, build_device_info, rgb_to_cie_xyb,
};
use hypercolor_driver_support::CredentialStore;
use hypercolor_types::device::DeviceId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use webrtc_dtls::cipher_suite::CipherSuiteId;
use webrtc_dtls::config::Config as DtlsConfig;
use webrtc_dtls::conn::DTLSConn;
use webrtc_util::conn::Listener;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn backend_connects_streams_and_disconnects() -> TestResult {
    let config = HueConfig::default();
    assert!(config.use_cie_xy);
    backend_refreshes_topology(config.use_cie_xy).await
}

#[tokio::test]
async fn rgb_backend_connects_streams_and_refreshes_topology() -> TestResult {
    backend_refreshes_topology(false).await
}

#[expect(
    clippy::too_many_lines,
    reason = "mock HTTP and DTLS exercise topology and output together"
)]
async fn backend_refreshes_topology(use_cie_xy: bool) -> TestResult {
    // Separate address families keep the fixed Hue port isolated under nextest.
    let bridge_ip = if use_cie_xy {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    };
    let http_listener = TcpListener::bind(SocketAddr::new(bridge_ip, 0)).await?;
    let dtls_listener =
        webrtc_util::conn::conn_udp_listener::listen(SocketAddr::new(bridge_ip, 2_100)).await?;
    let api_port = http_listener.local_addr()?.port();
    let actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let actions_for_server = Arc::clone(&actions);
    let topology = Arc::new(AtomicU8::new(0));
    let topology_for_server = Arc::clone(&topology);
    let config_id = "12345678-1234-1234-1234-123456789abc";
    let http_task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = http_listener.accept().await.expect("accept request");
            let request = read_http_request(&mut stream)
                .await
                .expect("read HTTP request");
            let response = if request.starts_with("GET /api/config HTTP/1.1") {
                json_response(
                    r#"{"bridgeid":"test-bridge","name":"Living Room Bridge","modelid":"BSB002","swversion":"1968096020"}"#,
                )
            } else if request.starts_with("GET /clip/v2/resource/light HTTP/1.1") {
                json_response(
                    r#"{"data":[{"id":"light-left","metadata":{"name":"Left Bulb"},"product_data":{"model_id":"LCA001"},"color":{"gamut_type":"C"}},{"id":"light-right","metadata":{"name":"Right Bulb"},"product_data":{"model_id":"LCA001"},"color":{"gamut_type":"C"}}]}"#,
                )
            } else if request
                .starts_with("GET /clip/v2/resource/entertainment_configuration HTTP/1.1")
            {
                match topology_for_server.load(Ordering::Acquire) {
                    1 => json_response(&format!(
                        r#"{{"data":[{{"id":"{config_id}","metadata":{{"name":"Living Room"}},"configuration_type":"screen","channels":[{{"channel_id":7,"members":[{{"service":{{"rid":"light-right","rtype":"light"}}}}]}},{{"channel_id":3,"members":[{{"service":{{"rid":"light-left","rtype":"light"}}}}]}},{{"channel_id":9,"members":[{{"service":{{"rid":"light-right","rtype":"light"}}}}]}}]}}]}}"#
                    )),
                    2 => json_response(&format!(
                        r#"{{"data":[{{"id":"{config_id}","metadata":{{"name":"Living Room"}},"configuration_type":"screen","channels":[{{"channel_id":3,"members":[{{"service":{{"rid":"light-left","rtype":"light"}}}}]}}]}}]}}"#
                    )),
                    3 => json_response(r#"{"data":[]}"#),
                    _ => json_response(&format!(
                        r#"{{"data":[{{"id":"{config_id}","metadata":{{"name":"Living Room"}},"configuration_type":"screen","channels":[{{"channel_id":1,"position":{{"x":-0.5,"y":0.0,"z":0.0}},"members":[{{"service":{{"rid":"light-left","rtype":"light"}}}}]}},{{"channel_id":2,"position":{{"x":0.5,"y":0.0,"z":0.0}},"members":[{{"service":{{"rid":"light-right","rtype":"light"}}}}]}}]}}]}}"#
                    )),
                }
            } else if request.starts_with(&format!(
                "PUT /clip/v2/resource/entertainment_configuration/{config_id} HTTP/1.1"
            )) {
                let action = if request.contains(r#""action":"start""#) {
                    "start"
                } else if request.contains(r#""action":"stop""#) {
                    "stop"
                } else {
                    "unknown"
                };
                actions_for_server
                    .lock()
                    .expect("lock actions")
                    .push(action.to_owned());
                json_response(r#"{"data":[{"success":true}]}"#)
            } else {
                not_found_response()
            };

            stream
                .write_all(response.as_slice())
                .await
                .expect("write HTTP response");
        }
    });

    let (packets_tx, mut packets_rx) = tokio::sync::mpsc::channel(4);
    let dtls_task = tokio::spawn(async move {
        let (conn, _) = dtls_listener
            .accept()
            .await
            .expect("accept DTLS connection");
        let psk = Arc::new(hex_decode("00112233445566778899aabbccddeeff"));
        let config = DtlsConfig {
            psk: Some(Arc::new(move |_| Ok(psk.as_ref().clone()))),
            cipher_suites: vec![CipherSuiteId::Tls_Psk_With_Aes_128_Gcm_Sha256],
            ..Default::default()
        };
        let dtls = DTLSConn::new(conn, config, false, None)
            .await
            .expect("handshake DTLS");
        let mut buf = [0_u8; 256];
        for _ in 0..4 {
            let len = dtls
                .read(&mut buf, Some(Duration::from_secs(5)))
                .await
                .expect("read HueStream packet");
            packets_tx
                .send(buf[..len].to_vec())
                .await
                .expect("send packet");
        }
        dtls.close().await.expect("close DTLS server");
    });

    let tempdir = tempfile::tempdir()?;
    let store = Arc::new(CredentialStore::open(tempdir.path()).await?);
    store
        .store_driver_json(
            "hue",
            "test-bridge",
            serde_json::json!({
                "api_key": "test-api-key",
                "client_key": "00112233445566778899aabbccddeeff",
            }),
        )
        .await?;

    let backend = HueBackend::new(
        HueConfig {
            use_cie_xy,
            ..HueConfig::default()
        },
        Arc::clone(&store),
    );
    let discovered = HueDiscoveredBridge {
        bridge_id: "test-bridge".to_owned(),
        ip: bridge_ip,
        api_port,
        info: build_device_info(
            "test-bridge",
            "Living Room Bridge",
            Some("BSB002"),
            None,
            None,
            &[],
        ),
        entertainment_config: None,
        lights: Vec::new(),
        connect_behavior: DiscoveryConnectBehavior::AutoConnect,
        metadata: HashMap::from([
            ("bridge_id".to_owned(), "test-bridge".to_owned()),
            ("ip".to_owned(), bridge_ip.to_string()),
            ("api_port".to_owned(), api_port.to_string()),
        ]),
    };
    let device_id = discovered.info.id;
    backend.adopt_device(&discovered.into_discovered())?;

    backend.connect(&device_id).await?;
    let info = backend
        .connected_device_info(&device_id)
        .await?
        .expect("connected device info");
    assert_eq!(info.total_led_count(), 2);
    assert_eq!(info.segments.len(), 2);

    backend
        .write_colors(&device_id, &[[255, 0, 0], [0, 0, 255]])
        .await?;

    let packet = timeout(Duration::from_secs(10), packets_rx.recv())
        .await?
        .expect("initial packet");
    assert_eq!(&packet[..9], b"HueStream");
    assert_eq!(packet[9], 0x02);
    assert_eq!(packet[10], 0x00);
    assert_eq!(packet[11], 0);
    assert_eq!(&packet[16..52], config_id.as_bytes());
    assert_eq!(packet[14], u8::from(use_cie_xy));

    let red = rgb_to_cie_xyb(255, 0, 0, &GAMUT_C);
    let blue = rgb_to_cie_xyb(0, 0, 255, &GAMUT_C);
    assert_eq!(packet[52], 1);
    if use_cie_xy {
        assert_eq!(&packet[53..55], &encode_unit(red.x).to_be_bytes());
        assert_eq!(&packet[55..57], &encode_unit(red.y).to_be_bytes());
        assert_eq!(&packet[57..59], &encode_unit(red.brightness).to_be_bytes());
        assert_eq!(packet[59], 2);
        assert_eq!(&packet[60..62], &encode_unit(blue.x).to_be_bytes());
        assert_eq!(&packet[62..64], &encode_unit(blue.y).to_be_bytes());
        assert_eq!(&packet[64..66], &encode_unit(blue.brightness).to_be_bytes());
    } else {
        assert_eq!(&packet[53..59], &[255, 255, 0, 0, 0, 0]);
        assert_eq!(&packet[60..66], &[0, 0, 0, 0, 255, 255]);
    }

    topology.store(1, Ordering::Release);
    let info = backend
        .connected_device_info(&device_id)
        .await?
        .expect("refreshed info");
    assert_eq!(info.total_led_count(), 3);
    // A frame already queued before refresh must pad new channels without panicking.
    backend
        .write_colors(&device_id, &[[0, 0, 255], [255, 0, 0]])
        .await?;
    let packet = timeout(Duration::from_secs(10), packets_rx.recv())
        .await?
        .expect("expanded packet");
    assert_eq!(packet.len(), 73);
    assert_eq!([packet[52], packet[59], packet[66]], [7, 3, 9]);
    if use_cie_xy {
        assert_eq!(&packet[53..55], &encode_unit(blue.x).to_be_bytes());
        assert_eq!(&packet[60..62], &encode_unit(red.x).to_be_bytes());
    } else {
        assert_eq!(&packet[53..59], &[0, 0, 0, 0, 255, 255]);
        assert_eq!(&packet[60..66], &[255, 255, 0, 0, 0, 0]);
    }
    assert_eq!(&packet[71..73], &[0, 0]);

    topology.store(2, Ordering::Release);
    assert_eq!(
        backend
            .connected_device_info(&device_id)
            .await?
            .expect("shrunk info")
            .total_led_count(),
        1
    );
    backend.write_colors(&device_id, &[[255, 0, 0]]).await?;
    let packet = timeout(Duration::from_secs(10), packets_rx.recv())
        .await?
        .expect("shrunk packet");
    assert_eq!(packet.len(), 59);
    assert_eq!(packet[52], 3);

    topology.store(3, Ordering::Release);
    assert_eq!(
        backend
            .connected_device_info(&device_id)
            .await?
            .expect("retained info")
            .total_led_count(),
        1
    );
    backend.write_colors(&device_id, &[[255, 0, 0]]).await?;
    let packet = timeout(Duration::from_secs(10), packets_rx.recv())
        .await?
        .expect("retained packet");
    assert_eq!(packet.len(), 59);
    assert_eq!(packet[52], 3);
    timeout(Duration::from_secs(10), dtls_task).await??;
    backend.disconnect(&device_id).await?;
    assert_eq!(
        actions.lock().expect("lock actions").as_slice(),
        &["start".to_owned(), "stop".to_owned()]
    );

    http_task.abort();
    Ok(())
}

#[tokio::test]
async fn lifecycle_policy_outlasts_the_bridge_handshake_round_trips() -> TestResult {
    let tempdir = tempfile::tempdir()?;
    let store = Arc::new(CredentialStore::open(tempdir.path()).await?);
    let backend = HueBackend::new(HueConfig::default(), store);
    let info = build_device_info("test-bridge", "Living Room Bridge", None, None, None, &[]);

    let policy = backend.lifecycle_policy(&info);

    assert!(
        policy.connect_timeout() >= DeviceLifecyclePolicy::DEFAULT_CONNECT_TIMEOUT * 3,
        "connect budget must outlast several sequential bridge requests, not one, got {:?}",
        policy.connect_timeout()
    );
    assert!(
        !policy.connect_execution().is_background(),
        "connects stay inline until background ones are tracked and cancellable"
    );
    assert!(policy.retry_on_connect_timeout());
    let cadence = backend
        .output_policy(&info.id)
        .expect("Hue should declare its entertainment stream cadence");
    assert_eq!(cadence.display_fps(), 50);
    assert_eq!(cadence.replay_after(), Some(Duration::from_secs(1)));
    Ok(())
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "Hue wire assertions quantize unit floats into u16 values"
)]
fn encode_unit(value: f64) -> u16 {
    ((value.clamp(0.0, 1.0) * f64::from(u16::MAX)).round()) as u16
}

fn hex_decode(raw: &str) -> Vec<u8> {
    raw.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let pair = std::str::from_utf8(pair).expect("valid hex");
            u8::from_str_radix(pair, 16).expect("parse hex")
        })
        .collect()
}

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

fn not_found_response() -> Vec<u8> {
    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buf = vec![0_u8; 4096];
    let mut total = 0_usize;
    let mut header_end = None;

    loop {
        let read = stream.read(&mut buf[total..]).await?;
        if read == 0 {
            break;
        }
        total += read;

        if header_end.is_none() {
            header_end = buf[..total]
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|index| index + 4);
        }

        if let Some(header_end) = header_end {
            let headers = String::from_utf8_lossy(&buf[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if total >= header_end + content_length {
                break;
            }
        }

        if total == buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
    }

    Ok(String::from_utf8_lossy(&buf[..total]).into_owned())
}

type LightWrite = (String, serde_json::Value);

#[derive(Default)]
struct Room {
    writes: Mutex<Vec<LightWrite>>,
    state: AtomicU8,
}

impl Room {
    fn reply(&self, request: &str) -> Vec<u8> {
        let state = self.state.load(Ordering::Acquire);
        if request.starts_with("GET /api/config ") {
            json_response(r#"{"bridgeid":"house","name":"House"}"#)
        } else if request.starts_with("GET /clip/v2/resource/entertainment_configuration ") {
            json_response(r#"{"data":[]}"#)
        } else if request.starts_with("GET /clip/v2/resource/light ") {
            let mut lights = vec![
                serde_json::json!({"id":"native","metadata":{"name":"Lamp"}}),
                serde_json::json!({"id":"busy","mode":"streaming"}),
                serde_json::json!({"id":"dim","metadata":{"name":"Lamp"},"dimming":{}}),
                serde_json::json!({"id":"plug","on":{"on":true}}),
            ];
            if state != 1 {
                lights.push(serde_json::json!({"id":"white","metadata":{"name":"Lamp"},"dimming":{},
                    "color_temperature":{"mirek_schema":{"mirek_minimum":240,"mirek_maximum":320}}}));
            }
            json_response(&serde_json::json!({"data":lights}).to_string())
        } else if let Some(path) = request.strip_prefix("PUT /clip/v2/resource/light/") {
            let id = path.split_once(' ').expect("id").0;
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("hue-application-key: test-api-key")
            );
            let body = serde_json::from_str(request.split_once("\r\n\r\n").expect("body").1)
                .expect("json");
            self.writes.lock().expect("writes").push((id.into(), body));
            if state == 3 && id == "white" {
                not_found_response()
            } else if state == 4 {
                let body = serde_json::json!({"errors":[{"description":"advisory"}],"data":[{"rid":id,"rtype":"light"}]}).to_string();
                format!("HTTP/1.1 207 Multi-Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
            } else if state == 2 {
                json_response(r#"{"errors":[{"description":"unreachable"}],"data":[]}"#)
            } else {
                json_response(
                    &serde_json::json!({"errors":[],"data":[{"rid":id,"rtype":"light"}]})
                        .to_string(),
                )
            }
        } else {
            not_found_response()
        }
    }

    fn drain(&self) -> Vec<LightWrite> {
        std::mem::take(&mut *self.writes.lock().expect("writes"))
    }
}

struct RoomRig {
    room: Arc<Room>,
    id: DeviceId,
    backend: HueBackend,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RoomRig {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn connected_room() -> TestResult<RoomRig> {
    use hypercolor_driver_hue::{HueKnownBridge, HueScanner};
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let room = Arc::new(Room::default());
    let server = Arc::clone(&room);
    let api_port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let request = read_http_request(&mut stream).await.expect("read");
            stream
                .write_all(&server.reply(&request))
                .await
                .expect("respond");
        }
    });
    let tempdir = tempfile::tempdir()?;
    let store = Arc::new(CredentialStore::open(tempdir.path()).await?);
    store
        .store_driver_json(
            "hue",
            "house",
            serde_json::json!({
                "api_key":"test-api-key", "client_key":"unused"
            }),
        )
        .await?;
    let config = HueConfig {
        paced_lights: ["white", "dim", "busy", "plug"].map(str::to_owned).to_vec(),
        ..HueConfig::default()
    };
    let mut scanner = HueScanner::with_options(
        vec![HueKnownBridge {
            bridge_id: "house".into(),
            ip: "127.0.0.1".parse()?,
            api_port,
            name: String::new(),
            model_id: String::new(),
            sw_version: String::new(),
        }],
        Arc::clone(&store),
        Duration::from_secs(1),
        false,
        None,
    )
    .with_nupnp_url("http://127.0.0.1:9");
    let default = scanner.scan_bridges().await?.found.remove(0);
    assert!(default.info.segments.is_empty());
    assert_eq!(default.connect_behavior, DiscoveryConnectBehavior::Deferred);
    assert!(default.metadata["light_inventory"].contains("Lamp (native)"));
    let bridge = scanner
        .with_paced_lights(config.paced_lights.clone())
        .scan_bridges()
        .await?
        .found
        .remove(0);
    assert_eq!(
        bridge.connect_behavior,
        DiscoveryConnectBehavior::AutoConnect
    );
    let id = bridge.info.id;
    let backend = HueBackend::new(config, store);
    backend.adopt_device(&bridge.into_discovered())?;
    backend.connect(&id).await?;
    Ok(RoomRig {
        room,
        id,
        backend,
        task,
    })
}

#[tokio::test]
async fn paced_lights_work_without_an_area_and_never_shift_a_stale_frame() -> TestResult {
    let rig = connected_room().await?;
    let room = &rig.room;
    let backend = &rig.backend;
    let id = rig.id;
    let info = backend
        .connected_device_info(&id)
        .await?
        .expect("connected");
    assert_eq!(info.total_led_count(), 3);
    assert_eq!(info.segments[1].name, "Lamp (dim)");
    assert!(room.drain().is_empty());
    let frame = [[255; 3], [0, 128, 0], [255; 3]];
    backend.write_colors(&id, &frame).await?;
    let writes = room.drain();
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0].0, "white");
    assert_eq!(writes[0].1["color_temperature"]["mirek"], 320);
    assert_eq!(writes[1].0, "dim");
    assert!(writes[1].1.get("color").is_none());
    assert!(writes[1].1.get("color_temperature").is_none());
    assert!(
        (writes[1].1["dimming"]["brightness"]
            .as_f64()
            .expect("brightness")
            - 50.2)
            .abs()
            < 0.1
    );
    assert_eq!(
        writes[2],
        ("plug".into(), serde_json::json!({"on":{"on":true}}))
    );
    backend.write_colors(&id, &frame).await?;
    assert!(room.drain().is_empty());
    room.state.store(1, Ordering::Release);
    let refreshed = backend
        .connected_device_info(&id)
        .await?
        .expect("refreshed");
    assert_eq!(refreshed.segments[0], info.segments[1]);
    backend.write_colors(&id, &[[0; 3]; 3]).await?;
    assert!(room.drain().is_empty());
    room.state.store(2, Ordering::Release);
    let mut frame = Frame::direct(id, Arc::new(vec![[0; 3]; 2]));
    let reply = frame.wait_for_receipt();
    let _ = backend.frame_sink(&id).expect("sink").submit(frame).await;
    assert!(matches!(
        reply.received().await.expect("declined").result(),
        DeliveryResult::Written {
            peer: Some(hypercolor_driver_api::PeerDisposition::Declined),
            ..
        }
    ));
    assert_eq!(room.drain().len(), 2);
    room.state.store(1, Ordering::Release);
    tokio::time::sleep(Duration::from_millis(1050)).await;
    backend.write_colors(&id, &[[0; 3]; 2]).await?;
    let writes = room.drain();
    assert_eq!(writes.len(), 2);
    assert!(writes.iter().all(|(_, body)| body["on"]["on"] == false));
    backend.disconnect(&id).await?;
    Ok(())
}

#[tokio::test]
async fn paced_lights_send_the_latest_frame_at_the_bridge_budget() -> TestResult {
    let rig = connected_room().await?;
    let sink = rig.backend.frame_sink(&rig.id).expect("sink");
    let start = tokio::time::Instant::now();
    let mut old = Frame::direct(rig.id, Arc::new(vec![[0; 3]; 3]));
    let discarded = old.wait_for_receipt();
    let _ = sink.submit(old).await;
    let mut new = Frame::direct(rig.id, Arc::new(vec![[255; 3]; 3]));
    let applied = new.wait_for_receipt();
    let _ = sink.submit(new).await;
    assert!(matches!(
        discarded.received().await.expect("discarded").result(),
        DeliveryResult::NotWritten(SkipReason::Superseded)
    ));
    timeout(Duration::from_secs(5), applied.received())
        .await?
        .expect("applied")
        .into_result()?;
    assert!(start.elapsed() >= Duration::from_millis(200));
    let writes = rig.room.drain();
    assert_eq!(writes.len(), 3);
    assert!(writes.iter().all(|(_, body)| body["on"]["on"] == true));
    assert_eq!(writes[0].1["dynamics"]["duration"], 300);
    rig.backend.disconnect(&rig.id).await?;
    assert!(sink.is_closed());
    Ok(())
}

#[tokio::test]
async fn paced_only_frame_waiting_for_one_lamp_reports_its_retry_deadline() -> TestResult {
    let rig = connected_room().await?;
    let sink = rig.backend.frame_sink(&rig.id).expect("sink");
    rig.backend.write_colors(&rig.id, &[[255; 3]; 3]).await?;
    assert_eq!(rig.room.drain().len(), 3);

    // Only the white light changes. Refuse it once, leaving the two
    // acknowledged siblings cached and no other work for the next frame.
    rig.room.state.store(2, Ordering::Release);
    let colors = Arc::new(vec![[0; 3], [255; 3], [255; 3]]);
    let mut frame = Frame::direct(rig.id, Arc::clone(&colors));
    let declined = frame.wait_for_receipt();
    let before = std::time::Instant::now();
    let _ = sink.submit(frame).await;
    assert!(matches!(
        declined.received().await.expect("declined").result(),
        DeliveryResult::Written {
            peer: Some(hypercolor_driver_api::PeerDisposition::Declined),
            ..
        }
    ));
    let after = std::time::Instant::now();
    assert_eq!(rig.room.drain().len(), 1);

    let mut frame = Frame::direct(rig.id, colors);
    let deferred = frame.wait_for_receipt();
    let _ = sink.submit(frame).await;
    let receipt = deferred.received().await.expect("deferred");
    let backoff = Duration::from_secs(1);
    assert!(matches!(
        receipt.result(),
        DeliveryResult::NotWritten(SkipReason::Deferred { retry_at })
            if (before + backoff..=after + backoff).contains(retry_at)
    ));
    assert!(rig.room.drain().is_empty());
    rig.backend.disconnect(&rig.id).await?;
    Ok(())
}

#[tokio::test]
async fn paced_lights_isolate_a_missing_lamp_and_cache_acknowledged_warnings() -> TestResult {
    let rig = connected_room().await?;
    rig.room.state.store(3, Ordering::Release);
    rig.backend.write_colors(&rig.id, &[[255; 3]; 3]).await?;
    assert_eq!(rig.room.drain().len(), 3);
    rig.backend.write_colors(&rig.id, &[[0; 3]; 3]).await?;
    let writes = rig.room.drain();
    assert_eq!(writes.len(), 2);
    assert!(writes.iter().all(|(id, _)| id != "white"));
    rig.room.state.store(4, Ordering::Release);
    tokio::time::sleep(Duration::from_millis(1050)).await;
    rig.backend.write_colors(&rig.id, &[[255; 3]; 3]).await?;
    assert_eq!(rig.room.drain().len(), 3);
    rig.backend.write_colors(&rig.id, &[[255; 3]; 3]).await?;
    assert!(rig.room.drain().is_empty());
    rig.backend.disconnect(&rig.id).await?;
    Ok(())
}
