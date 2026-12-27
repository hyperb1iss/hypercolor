//! The owner's answers about addresses at home, given to a running daemon and
//! kept across its restarts.

#[path = "support/running_daemon.rs"]
mod running_daemon;

use std::path::Path;

use hypercolor_core::config::paths::IsolatedUserDirs;
use hypercolor_core::effect::home_access;
use hypercolor_types::api::effects::WebViewportHomeAddresses;
use hypercolor_types::home_address::HomeAddress;
use reqwest::{Client, StatusCode, Url};
use serde_json::{Value, json};

use running_daemon::{left_behind, unused_address, with_daemon, write_config};

const ROUTE: &str = "/api/v1/web-viewport/home-addresses";
const HOME_ASSISTANT: &str = "homeassistant.lan:8123";

/// Answer as the owner does.
async fn answer(client: &Client, base: &Url, address: &str, allowed: bool) -> (StatusCode, String) {
    let response = client
        .put(base.join(ROUTE).expect("route URL"))
        .bearer_auth(left_behind(base).expose_secret())
        .json(&json!({ "address": address, "allowed": allowed }))
        .send()
        .await
        .expect("the route answers");
    let status = response.status();
    (status, response.text().await.expect("body reads"))
}

async fn known(client: &Client, base: &Url, url: Option<&str>) -> WebViewportHomeAddresses {
    let mut route = base.join(ROUTE).expect("route URL");
    if let Some(url) = url {
        route.query_pairs_mut().append_pair("url", url);
    }
    let mut body: Value = client
        .get(route)
        .send()
        .await
        .expect("the route answers")
        .json()
        .await
        .expect("a JSON body");
    serde_json::from_value(body["data"].take()).expect("home addresses")
}

fn address(text: &str) -> HomeAddress {
    text.parse().expect("test address")
}

async fn answers_are_checked_and_take_effect(client: &Client, base: &Url) {
    let own_port = base.port().expect("the daemon's port");
    for own_api in [
        "192.168.1.5:9420".to_owned(),
        "nas.lan:9420".to_owned(),
        format!("127.0.0.1:{own_port}"),
        format!("localhost:{own_port}"),
        format!("[::1]:{own_port}"),
    ] {
        let (status, body) = answer(client, base, &own_api, true).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{own_api}: {body}"
        );
        assert!(body.contains("belongs to Hypercolor itself"), "{body}");
    }
    for not_an_address in ["homeassistant.lan", "http://homeassistant.lan:8123", "*:80"] {
        let (status, _) = answer(client, base, not_an_address, true).await;
        assert!(status.is_client_error(), "{not_an_address}: {status}");
    }
    assert_eq!(
        known(client, base, None).await,
        WebViewportHomeAddresses::default()
    );

    // The daemon's port on another computer is somebody else's.
    let neighbor = format!("192.0.2.7:{own_port}");
    for allowed in [&neighbor, "HomeAssistant.lan.:8123", "nas.lan:5000"] {
        let (status, body) = answer(client, base, allowed, true).await;
        assert_eq!(status, StatusCode::OK, "{allowed}: {body}");
    }
    assert!(home_access::is_allowed(&address(HOME_ASSISTANT)));
    let (status, body) = answer(client, base, "nas.lan:5000", false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!home_access::is_allowed(&address("nas.lan:5000")));
    let (status, _) = answer(client, base, &neighbor, false).await;
    assert_eq!(status, StatusCode::OK);
}

async fn answers_are_found_by_url(client: &Client, base: &Url) {
    let allowed = known(client, base, Some("http://homeassistant.lan:8123/lovelace")).await;
    assert_eq!(allowed.allowed, [address(HOME_ASSISTANT)]);
    assert_eq!(allowed.refused, None);

    let elsewhere = known(client, base, Some("192.168.1.9:3000")).await;
    assert_eq!(elsewhere.allowed, []);
    let refused = elsewhere.refused.expect("a private address is refused");
    assert_eq!(refused.address, address("192.168.1.9:3000"));
    assert!(refused.can_allow);

    let own_api = known(client, base, Some(base.as_str())).await;
    assert!(!own_api.refused.expect("refused").can_allow);
}

/// Each run is a process of its own, as a restarted daemon is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owners_answers_last_until_they_are_withdrawn() {
    const RUN: &str = "HYPERCOLOR_TEST_HOME_ADDRESS_RUN";
    const ROOT: &str = "HYPERCOLOR_TEST_HOME_ADDRESS_ROOT";

    let Ok(run) = std::env::var(RUN) else {
        let root = tempfile::tempdir().expect("temporary root builds");
        write_config(root.path());
        for run in ["answers", "restarted", "damaged"] {
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "the_owners_answers_last_until_they_are_withdrawn",
                    "--nocapture",
                ])
                .env(RUN, run)
                .env(ROOT, root.path())
                .output()
                .expect("the run starts");
            assert!(
                output.status.success(),
                "{run}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };

    let root = std::env::var_os(ROOT).expect("the run is given its folder");
    let root = Path::new(&root);
    let dirs = IsolatedUserDirs::claim(root);
    let saved =
        hypercolor_core::config::ConfigManager::data_dir().join("web-viewport-home-addresses.json");
    if run == "damaged" {
        std::fs::write(&saved, b"[\"homeassistant.lan:8123\", ").expect("answers are damaged");
    }
    let base = unused_address();
    with_daemon(&dirs, root, &base, async |client| match run.as_str() {
        "answers" => {
            answers_are_checked_and_take_effect(client, &base).await;
            answers_are_found_by_url(client, &base).await;
        }
        "restarted" => {
            assert!(home_access::is_allowed(&address(HOME_ASSISTANT)));
            assert_eq!(
                known(client, &base, None).await.allowed,
                [address(HOME_ASSISTANT)]
            );
        }
        _ => {
            assert!(!home_access::is_allowed(&address(HOME_ASSISTANT)));
            assert_eq!(
                known(client, &base, None).await,
                WebViewportHomeAddresses::default()
            );
        }
    })
    .await;
}
