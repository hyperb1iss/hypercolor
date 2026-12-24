//! The credential a running daemon leaves for its own user's desktop app.

use hypercolor_core::config::local_session::LocalDaemonSession;
use url::Url;

fn listen(addresses: &[&str]) -> Vec<std::net::SocketAddr> {
    addresses
        .iter()
        .map(|address| address.parse().expect("test address parses"))
        .collect()
}

fn url(value: &str) -> Url {
    Url::parse(value).expect("test URL parses")
}

fn left_at(path: &std::path::Path, addresses: &[&str]) -> LocalDaemonSession {
    let session = LocalDaemonSession::mint(listen(addresses));
    session.save(path).expect("session saves");
    session
}

#[test]
fn every_start_replaces_the_credential_the_last_one_left() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("state/local-session.json");
    assert_eq!(LocalDaemonSession::load(&path), None);

    let first = left_at(&path, &["127.0.0.1:9420"]);
    let second = left_at(&path, &["127.0.0.1:9420"]);

    assert_ne!(first.credential(), second.credential());
    assert_eq!(LocalDaemonSession::load(&path), Some(second));
}

#[cfg(unix)]
#[test]
fn only_its_own_user_can_read_the_credential() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("local-session.json");
    std::fs::write(&path, b"{}").expect("seed a readable file");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("loosen it");

    left_at(&path, &["127.0.0.1:9420"]);

    let mode = std::fs::metadata(&path)
        .expect("session file exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn an_unreadable_session_is_no_session() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("local-session.json");
    for contents in ["", "{}", r#"{"listen":[],"credential":"guess"}"#] {
        std::fs::write(&path, contents).expect("write fixture");
        assert_eq!(LocalDaemonSession::load(&path), None, "{contents:?}");
    }
}

#[test]
fn the_credential_goes_only_to_an_address_its_daemon_holds() {
    let session = |addresses: &[&str]| LocalDaemonSession::mint(listen(addresses));
    let both = session(&["127.0.0.1:9420", "[::1]:9420"]);
    for base in [
        "http://127.0.0.1:9420",
        "http://[::1]:9420/",
        "http://localhost:9420",
    ] {
        assert_eq!(
            both.credential_for(&url(base)),
            Some(both.credential()),
            "{base}"
        );
    }
    for base in [
        "http://127.0.0.1:9421",
        "http://127.0.0.1",
        "http://127.0.0.2:9420",
        "http://192.168.1.20:9420",
        "http://daemon.lan:9420",
        "http://localhost.evil.example:9420",
    ] {
        assert_eq!(both.credential_for(&url(base)), None, "{base}");
    }

    let everywhere = session(&["0.0.0.0:9420"]);
    assert!(
        everywhere
            .credential_for(&url("http://127.0.0.1:9420"))
            .is_some()
    );
    assert!(
        everywhere
            .credential_for(&url("http://192.168.1.20:9420"))
            .is_none(),
        "the credential never leaves this computer"
    );
    assert!(
        everywhere
            .credential_for(&url("http://localhost:9420"))
            .is_none(),
        "localhost may be IPv6, which this daemon does not hold"
    );

    let network_only = session(&["192.168.1.20:9420"]);
    assert!(
        network_only
            .credential_for(&url("http://127.0.0.1:9420"))
            .is_none(),
        "someone else may hold the loopback address"
    );
}
