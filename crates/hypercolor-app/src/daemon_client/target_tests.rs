use super::*;

fn client(target: &str) -> DaemonClient {
    DaemonClient::with_target(mpsc::channel().0, target, Vec::new()).expect("valid daemon target")
}

fn peer(host: &str, port: u16) -> DiscoveredServer {
    DiscoveredServer {
        identity: ServerIdentity {
            instance_id: "desk".to_owned(),
            instance_name: "Desk".to_owned(),
            version: "1.0.0".to_owned(),
        },
        host: host.parse().expect("test IP address"),
        port,
        device_count: None,
        auth_required: true,
    }
}

fn key(server: &DiscoveredServer) -> StoredServerApiKey {
    StoredServerApiKey {
        instance_id: server.identity.instance_id.clone(),
        host: server.host,
        port: server.port,
        api_key: "test#key".to_owned(),
    }
}

#[test]
fn a_lone_advertisement_never_moves_the_app_to_a_different_server() {
    for target in [crate::DEFAULT_DAEMON_URL, "http://127.0.0.1:19420"] {
        let mut client = client(target);
        let remote = peer("2001:db8::7", 9420);
        client.stored_api_keys.push(key(&remote));
        assert!(!client.apply_discovery(vec![remote.clone()]));
        client.active_server_id = Some("desk".to_owned());
        assert!(!client.apply_discovery(vec![remote]));
        assert_eq!(client.base_url, target);
        assert_eq!(client.active_api_key, None);
    }
}

#[tokio::test]
async fn manual_selection_preserves_ipv6_and_returning_drops_remote_credentials() {
    let mut client = client("http://127.0.0.1:19420/");
    let remote = peer("2001:db8::7", 9420);
    client.stored_api_keys.push(key(&remote));
    client.apply_discovery(vec![remote]);
    assert!(!client.handle_command(TrayCommand::SwitchServer(2)).await);
    assert!(client.handle_command(TrayCommand::SwitchServer(0)).await);
    assert_eq!(client.base_url, "http://[2001:db8::7]:9420");
    assert_eq!(
        client.ws_url().expect("remote socket"),
        "ws://[2001:db8::7]:9420/api/v1/ws?token=test%23key"
    );
    assert!(!client.apply_discovery(vec![]));
    assert_eq!(client.active_peer_index(), Some(0));
    assert!(client.handle_command(TrayCommand::UseDefaultServer).await);
    assert_eq!(client.active_api_key, None);
    assert_eq!(client.active_peer_index(), None);
    assert_eq!(
        client.ws_url().expect("app socket"),
        "ws://127.0.0.1:19420/api/v1/ws"
    );
}

#[tokio::test]
async fn disconnected_commands_can_return_home_without_replaying_effects() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("test socket");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let port = listener.local_addr().expect("loopback address").port();
    let mut client = client(crate::DEFAULT_DAEMON_URL);
    client.apply_discovery(vec![peer("127.0.0.1", port)]);
    assert!(client.switch_server(0));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for command in [
        TrayCommand::SetBrightness(10),
        TrayCommand::UseDefaultServer,
        TrayCommand::Quit,
    ] {
        tx.send(command).expect("queue offline command");
    }
    client.run_connections(&mut rx).await;
    assert_eq!(client.base_url, crate::DEFAULT_DAEMON_URL);
    assert!(rx.is_empty());
    assert_eq!(
        listener.accept().expect_err("no stale request").kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn explicit_https_target_cannot_be_downgraded_by_discovery() {
    let mut client = client("https://[2001:db8::1]:19420/");
    let plain_http = peer("2001:db8::1", 19420);
    client.stored_api_keys.push(key(&plain_http));
    assert!(!client.apply_discovery(vec![plain_http]));
    assert_eq!(
        client.ws_url().expect("secure socket"),
        "wss://[2001:db8::1]:19420/api/v1/ws"
    );
}

#[test]
fn explicit_target_accepts_only_a_bound_credential() {
    let mut client = client("http://[2001:db8::1]:19420");
    let server = peer("2001:db8::1", 19420);
    assert!(!client.apply_discovery(vec![server.clone()]));
    assert_eq!(client.active_server_id, None);
    client.stored_api_keys.push(key(&server));
    assert!(client.apply_discovery(vec![server]));
    assert!(client.known_servers.is_empty());
    assert_eq!(client.active_api_key.as_deref(), Some("test#key"));
    assert_eq!(
        client.ws_url().expect("remote socket"),
        "ws://[2001:db8::1]:19420/api/v1/ws?token=test%23key"
    );
}

#[test]
fn unsupported_daemon_schemes_return_an_error() {
    for url in ["localhost:19420", "ftp://desk.local", "not a url"] {
        assert!(DaemonClient::with_target(mpsc::channel().0, url, Vec::new()).is_err());
    }
}

#[test]
fn a_conflicting_identity_revokes_the_app_key_even_while_away() {
    let app = peer("192.0.2.1", 19420);
    let mut replacement = app.clone();
    replacement.identity.instance_id = "replacement".to_owned();
    for away in [false, true] {
        for conflicting in [
            vec![replacement.clone()],
            vec![replacement.clone(), app.clone()],
        ] {
            let mut client = client("http://192.0.2.1:19420");
            client.stored_api_keys.push(key(&app));
            assert!(client.apply_discovery(vec![app.clone(), peer("192.0.2.2", 9420)]));
            assert!(client.active_api_key.is_some());
            if away {
                assert!(client.switch_server(0));
            }
            assert_eq!(client.apply_discovery(conflicting), !away);
            if away {
                assert!(client.use_default_server());
            }
            assert!(client.active_api_key.is_none());
            assert_eq!(
                client.ws_url().expect("app socket"),
                "ws://192.0.2.1:19420/api/v1/ws"
            );
        }
    }
}
