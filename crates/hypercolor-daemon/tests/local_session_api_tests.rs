//! A desktop app that finds the daemon already running controls it with the
//! credential that daemon run left for its own user.

#[path = "support/running_daemon.rs"]
mod running_daemon;

use std::path::Path;

use hypercolor_core::config::paths::IsolatedUserDirs;
use hypercolor_types::service::ProtectedControlCredential;
use reqwest::{Client, StatusCode, Url};

use running_daemon::{left_behind, unused_address, with_daemon, write_config};

/// Where the app's window says its page comes from.
const APP: &str = "tauri://localhost";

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

/// One daemon run, controlled by the app's window and by nobody else's page.
async fn first_run(root: &Path, base: &Url) {
    let dirs = IsolatedUserDirs::claim(root);
    with_daemon(&dirs, root, base, async |client| {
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
    write_config(root.path());
    let base = unused_address();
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
    with_daemon(&dirs, root.path(), &base, async |client| {
        assert_eq!(
            dim_from(client, &base, APP, Some(&ended)).await,
            StatusCode::FORBIDDEN,
            "a credential ends with the run that left it"
        );
        assert_eq!(
            dim_from(client, &base, APP, Some(&left_behind(&base))).await,
            StatusCode::OK
        );
    })
    .await;
}
