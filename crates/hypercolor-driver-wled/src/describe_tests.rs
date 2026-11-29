//! Describing a controller from `/json/info` and `/json/cfg`: a served
//! config lists its outputs, a refused one leaves one strip, and a failing
//! one leaves the outputs unread so the scan keeps what it verified.

use std::net::Ipv4Addr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{BoundedHttpClient, Duration, WLED_INFO_TIMEOUT, describe_controller};

const INFO: &str =
    r#"{"ver":"0.15.1","mac":"0070077d22f0","name":"WLED-Gledopto","leds":{"count":207}}"#;
const CFG: &str = r#"{"hw":{"led":{"total":207,"ins":[{"start":0,"len":88},{"start":88,"len":26},{"start":114,"len":63},{"start":177,"len":30}]}}}"#;

/// How the fake controller treats `/json/cfg`.
#[derive(Clone)]
enum Cfg {
    Reply(String),
    Hang,
}

/// A controller on loopback answering `/json/info` with [`INFO`] and
/// `/json/cfg` as `cfg` says. Returns its origin.
async fn controller(cfg: Cfg) -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let cfg = cfg.clone();
            tokio::spawn(async move {
                let mut request = [0_u8; 2048];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]);
                let reply = if request.starts_with("GET /json/info ") {
                    ok(INFO)
                } else if request.starts_with("GET /json/cfg ") {
                    match cfg {
                        Cfg::Reply(reply) => reply,
                        Cfg::Hang => {
                            std::future::pending::<()>().await;
                            unreachable!("a hung reply never resolves")
                        }
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                };
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn ok(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn client() -> BoundedHttpClient {
    BoundedHttpClient::new().expect("HTTP client")
}

fn run_lengths(info: &crate::backend::WledDeviceInfo) -> Option<Vec<u16>> {
    info.output_runs()
        .map(|runs| runs.into_iter().map(|run| run.led_count).collect())
}

#[tokio::test]
async fn a_served_config_describes_each_output() {
    let origin = controller(Cfg::Reply(ok(CFG))).await;
    let described = describe_controller(&client(), &origin, WLED_INFO_TIMEOUT)
        .await
        .expect("controller described");
    assert!(!described.outputs_unread);
    assert_eq!(described.info.led_count, 207);
    assert_eq!(run_lengths(&described.info), Some(vec![88, 26, 63, 30]));
}

#[tokio::test]
async fn a_refused_config_describes_one_strip() {
    for refusal in [
        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let origin = controller(Cfg::Reply(refusal.to_owned())).await;
        let described = describe_controller(&client(), &origin, WLED_INFO_TIMEOUT)
            .await
            .expect("a refused config still describes the controller");
        assert!(!described.outputs_unread, "{refusal:?}");
        assert_eq!(described.info.outputs, None, "{refusal:?}");
        assert_eq!(run_lengths(&described.info), None, "{refusal:?}");
    }
}

#[tokio::test]
async fn a_failing_config_leaves_the_outputs_unread() {
    for failure in [
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope",
    ] {
        let origin = controller(Cfg::Reply(failure.to_owned())).await;
        let described = describe_controller(&client(), &origin, WLED_INFO_TIMEOUT)
            .await
            .expect("the controller answered /json/info");
        assert!(described.outputs_unread, "{failure:?}");
        assert_eq!(described.info.mac, "0070077d22f0", "{failure:?}");
    }
}

#[tokio::test]
async fn a_config_that_never_arrives_costs_only_the_probe_budget() {
    let origin = controller(Cfg::Hang).await;
    let started = std::time::Instant::now();
    let described = describe_controller(&client(), &origin, Duration::from_millis(200))
        .await
        .expect("the controller answered /json/info");
    assert!(described.outputs_unread);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(450) && elapsed < Duration::from_millis(1500),
        "the config read gets the 500 ms floor and no more: {elapsed:?}"
    );
}
