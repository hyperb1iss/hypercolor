use super::*;

fn client(target: Option<&str>) -> DaemonClient {
    DaemonClient::with_target(
        mpsc::channel().0,
        tokio::sync::mpsc::unbounded_channel().1,
        target,
        Vec::new(),
    )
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

#[tokio::test]
async fn explicit_target_survives_discovery_until_the_user_selects_another_server() {
    let mut client = client(Some("http://127.0.0.1:19420/"));
    let remote = peer("2001:db8::7", 9420);
    client.stored_api_keys.push(key(&remote));
    assert!(!client.apply_discovery(vec![remote.clone()], true));
    assert_eq!(client.base_url, "http://127.0.0.1:19420");
    assert_eq!(client.ws_url, "ws://127.0.0.1:19420/api/v1/ws");
    assert_eq!(client.active_api_key, None);

    client.active_server_id = Some("desk".to_owned());
    assert!(!client.handle_command(TrayCommand::SwitchServer(2)).await);
    assert!(!client.apply_discovery(vec![remote], false));

    assert!(client.handle_command(TrayCommand::SwitchServer(0)).await);
    assert_eq!(client.base_url, "http://[2001:db8::7]:9420");
    assert_eq!(
        client.ws_url,
        "ws://[2001:db8::7]:9420/api/v1/ws?token=test%23key"
    );
    assert!(client.apply_discovery(vec![peer("192.0.2.7", 9420)], false));
    assert_eq!(client.active_api_key, None);
    assert_eq!(client.ws_url, "ws://192.0.2.7:9420/api/v1/ws");
}

#[test]
fn explicit_https_target_cannot_be_downgraded_by_discovery() {
    let mut client = client(Some("https://[2001:db8::1]:19420/"));
    let plain_http = peer("2001:db8::1", 19420);
    client.stored_api_keys.push(key(&plain_http));
    assert!(!client.apply_discovery(vec![plain_http], true));
    assert_eq!(client.ws_url, "wss://[2001:db8::1]:19420/api/v1/ws");
}

#[test]
fn explicit_target_accepts_only_a_bound_credential() {
    let mut client = client(Some("http://[2001:db8::1]:19420"));
    let server = peer("2001:db8::1", 19420);
    assert!(!client.apply_discovery(vec![server.clone()], true));
    assert_eq!(client.active_server_id, None);
    client.stored_api_keys.push(key(&server));
    assert!(client.apply_discovery(vec![server], true));
    assert_eq!(client.active_api_key.as_deref(), Some("test#key"));
    assert_eq!(
        client.ws_url,
        "ws://[2001:db8::1]:19420/api/v1/ws?token=test%23key"
    );
}

#[test]
fn ordinary_startup_auto_selects_only_a_single_advertisement() {
    let mut client = client(None);
    let first = peer("192.0.2.1", 9420);
    let mut second = peer("192.0.2.2", 9420);
    second.identity.instance_id = "studio".to_owned();
    assert!(!client.apply_discovery(vec![], true));
    assert!(!client.apply_discovery(vec![first.clone(), second], true));
    assert!(!client.apply_discovery(vec![first.clone()], false));
    assert!(client.apply_discovery(vec![first], true));
    assert_eq!(client.base_url, "http://192.0.2.1:9420");
}
