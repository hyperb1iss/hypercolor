//! A desktop app that finds the daemon already running controls it with the
//! credential that daemon run left for its own user.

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
/// Where the app's window says its page comes from.
const APP: &str = "tauri://localhost";

/// Run a daemon until `probe` is done with it.
async fn with_daemon<T>(
    dirs: &std::sync::Arc<IsolatedUserDirs>,
    config: &Path,
    base: &Url,
    probe: impl AsyncFnOnce(&Client) -> T,
) -> T {
    let options = DaemonRunOptions {
        config: Some(config.to_owned()),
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

/// Change the brightness the way a web page on `origin` would.
async fn dim_from(
    client: &Client,
    base: &Url,
    origin: &str,
    credential: Option<&ProtectedControlCredential>,
) -> StatusCode {
    let mut request = client
        .patch(base.join("/api/v1/output").expect("output URL"))
        .header("origin", origin)
        .header("sec-fetch-site", "cross-site")
        .json(&serde_json::json!({ "brightness": 0.5 }));
    if let Some(credential) = credential {
        request = request.bearer_auth(credential.expose_secret());
    }
    request.send().await.expect("output route answers").status()
}

/// The credential the daemon at `base` left for the current user.
fn left_behind(base: &Url) -> ProtectedControlCredential {
    LocalDaemonSession::load(&LocalDaemonSession::path())
        .and_then(|session| session.credential_for(base).cloned())
        .expect("a daemon leaves a credential for its address")
}

/// One daemon run, controlled by the app's window and by nobody else's page.
async fn first_run(root: &Path, base: &Url) {
    let dirs = IsolatedUserDirs::claim(root);
    with_daemon(&dirs, &root.join(CONFIG_FILE), base, async |client| {
        let credential = left_behind(base);
        assert_eq!(
            dim_from(client, base, APP, Some(&credential)).await,
            StatusCode::OK
        );
        assert_eq!(
            dim_from(client, base, APP, None).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            dim_from(client, base, "https://attacker.example", Some(&credential)).await,
            StatusCode::FORBIDDEN,
            "another site's page cannot write, even with the credential"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_app_window_controls_a_daemon_that_was_already_running() {
    const FIRST_RUN_ROOT: &str = "HYPERCOLOR_TEST_FIRST_RUN_ROOT";
    const FIRST_RUN_BASE: &str = "HYPERCOLOR_TEST_FIRST_RUN_BASE";

    // A restarted daemon is a new process, so its first run gets one too.
    if let Some(root) = std::env::var_os(FIRST_RUN_ROOT) {
        let base = std::env::var(FIRST_RUN_BASE).expect("the first run is given its address");
        first_run(Path::new(&root), &Url::parse(&base).expect("base URL")).await;
        return;
    }

    let root = tempfile::tempdir().expect("temporary root builds");
    std::fs::write(
        root.path().join(CONFIG_FILE),
        "schema_version = 5\n\n\
         [network]\nmdns_publish = false\n\n\
         [discovery]\nbackground_enabled = false\n\n\
         [effect_engine]\nwatch_effects = false\n",
    )
    .expect("config writes");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("ephemeral port resolves")
        .port();
    let base = Url::parse(&format!("http://127.0.0.1:{port}")).expect("base URL");
    let earlier = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "the_app_window_controls_a_daemon_that_was_already_running",
        ])
        .env(FIRST_RUN_ROOT, root.path())
        .env(FIRST_RUN_BASE, base.as_str())
        .output()
        .expect("the first run starts");
    assert!(
        earlier.status.success(),
        "{}",
        String::from_utf8_lossy(&earlier.stdout)
    );

    let dirs = IsolatedUserDirs::claim(root.path());
    let ended = left_behind(&base);
    with_daemon(
        &dirs,
        &root.path().join(CONFIG_FILE),
        &base,
        async |client| {
            assert_eq!(
                dim_from(client, &base, APP, Some(&ended)).await,
                StatusCode::FORBIDDEN,
                "a credential ends with the run that left it"
            );
            assert_eq!(
                dim_from(client, &base, APP, Some(&left_behind(&base))).await,
                StatusCode::OK
            );
        },
    )
    .await;
}
