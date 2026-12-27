//! A whole daemon, listening on a loopback port and kept in a folder of its
//! own.

use std::path::Path;
use std::time::Duration;

use hypercolor_core::config::local_session::LocalDaemonSession;
use hypercolor_core::config::paths::IsolatedUserDirs;
use hypercolor_daemon::daemon::{DaemonRunOptions, run_with_extensions};
use hypercolor_daemon::startup::HostPorts;
use hypercolor_types::config::RenderAccelerationMode;
use hypercolor_types::service::ProtectedControlCredential;
use reqwest::{Client, StatusCode, Url};
use tokio::sync::watch;

const STARTUP_WAIT: Duration = Duration::from_mins(2);
const CONFIG_FILE: &str = "hypercolor.toml";

/// Write the config of a daemon that touches nothing outside `root`.
pub fn write_config(root: &Path) {
    std::fs::write(
        root.join(CONFIG_FILE),
        "schema_version = 5\n\n\
         [network]\nmdns_publish = false\n\n\
         [discovery]\nbackground_enabled = false\n\n\
         [effect_engine]\nwatch_effects = false\n",
    )
    .expect("config writes");
}

/// A loopback address nothing listens on.
pub fn unused_address() -> Url {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("ephemeral port resolves")
        .port();
    Url::parse(&format!("http://127.0.0.1:{port}")).expect("base URL")
}

/// Run a daemon with the config in `root` until `probe` is done with it.
pub async fn with_daemon<T>(
    dirs: &std::sync::Arc<IsolatedUserDirs>,
    root: &Path,
    base: &Url,
    probe: impl AsyncFnOnce(&Client) -> T,
) -> T {
    let options = DaemonRunOptions {
        config: Some(root.join(CONFIG_FILE)),
        bind: Some(base.authority().to_owned()),
        compositor_acceleration_mode: Some(RenderAccelerationMode::Cpu),
        ..DaemonRunOptions::default()
    };
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let daemon = Box::pin(run_with_extensions(
        options,
        HostPorts::isolated(dirs),
        shutdown_rx,
        &[],
    ));
    let client = Client::new();
    let probe = async {
        let health = base.join("/health").expect("health URL");
        while !client
            .get(health.clone())
            .send()
            .await
            .is_ok_and(|response| response.status() == StatusCode::OK)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let outcome = probe(&client).await;
        shutdown_tx.send(true).expect("shutdown signal sends");
        outcome
    };
    let (result, outcome) =
        tokio::time::timeout(STARTUP_WAIT * 2, async { tokio::join!(daemon, probe) })
            .await
            .expect("daemon starts, serves, and stops");
    result.expect("daemon exits cleanly");
    outcome
}

/// The credential the daemon at `base` left for the current user.
pub fn left_behind(base: &Url) -> ProtectedControlCredential {
    LocalDaemonSession::load(&LocalDaemonSession::path())
        .and_then(|session| session.credential_for(base).cloned())
        .expect("a daemon leaves a credential for its address")
}
