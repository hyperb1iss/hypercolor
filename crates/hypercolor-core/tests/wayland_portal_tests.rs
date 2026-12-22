//! A Wayland capture worker owns its Tokio runtime until demand stops.
#![cfg(target_os = "linux")]

use std::process::Command;
use std::time::Duration;

use hypercolor_pipewire_interop::{PortalError, PortalRequest, open_portal_session};

#[test]
fn a_restarted_capture_worker_can_contact_the_portal() {
    const ADDRESS: &str = "HYPERCOLOR_TEST_PRIVATE_BUS";
    let Ok(expected) = std::env::var(ADDRESS) else {
        // No service directories means no portal activation or desktop picker.
        let dir = tempfile::tempdir_in("/tmp").expect("private bus directory");
        let address = format!("unix:path={}/bus", dir.path().display());
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<busconfig>
                    <type>session</type><listen>{address}</listen>
                    <policy context="default">
                        <allow send_destination="*"/><allow receive_sender="*"/>
                    </policy>
                </busconfig>"#
            ),
        )
        .expect("write isolated session configuration");
        let status = Command::new("dbus-run-session")
            .arg(format!("--config-file={}", config.display()))
            .arg("--")
            .arg(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "a_restarted_capture_worker_can_contact_the_portal",
            ])
            .env_clear()
            .env(ADDRESS, address)
            .status()
            .expect("launch private session bus");
        assert!(status.success(), "private portal probe failed");
        return;
    };
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("private session bus");
    assert_eq!(bus.split(',').next(), Some(expected.as_str()));

    for worker in 1..=2 {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("worker runtime");
        runtime.block_on(async {
            let result = tokio::time::timeout(
                Duration::from_secs(3),
                open_portal_session(&PortalRequest::default()),
            )
            .await
            .unwrap_or_else(|_| panic!("worker {worker} never received a bus reply"));
            let Err(PortalError::Operation { operation, detail }) = result else {
                panic!("the isolated bus has no desktop portal");
            };
            assert_eq!(
                operation, "failed to create ScreenCast portal session",
                "worker {worker} must reach CreateSession: {detail}"
            );
        });
    }
}
