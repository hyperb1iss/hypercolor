//! Linux session-bus screensaver monitor.

use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::StreamExt;
use hypercolor_core::session::SessionMonitor;
use hypercolor_types::session::SessionEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use zbus::{Connection, Proxy};

const RECONNECT_BACKOFF: Duration = Duration::from_secs(1);

const SCREENSAVER_CANDIDATES: &[ScreensaverCandidate] = &[
    ScreensaverCandidate {
        service: "org.freedesktop.ScreenSaver",
        path: "/org/freedesktop/ScreenSaver",
        interface: "org.freedesktop.ScreenSaver",
    },
    ScreensaverCandidate {
        service: "org.gnome.ScreenSaver",
        path: "/org/gnome/ScreenSaver",
        interface: "org.gnome.ScreenSaver",
    },
    ScreensaverCandidate {
        service: "org.mate.ScreenSaver",
        path: "/org/mate/ScreenSaver",
        interface: "org.mate.ScreenSaver",
    },
    ScreensaverCandidate {
        service: "com.canonical.Unity",
        path: "/org/gnome/ScreenSaver",
        interface: "org.gnome.ScreenSaver",
    },
];

#[derive(Clone, Copy)]
struct ScreensaverCandidate {
    service: &'static str,
    path: &'static str,
    interface: &'static str,
}

/// Session-bus monitor for screen blanking/activation signals.
pub struct ScreensaverMonitor;

impl Default for ScreensaverMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreensaverMonitor {
    /// Create a new screensaver monitor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl SessionMonitor for ScreensaverMonitor {
    fn name(&self) -> &'static str {
        "screensaver"
    }

    async fn run(
        self: Box<Self>,
        tx: mpsc::Sender<SessionEvent>,
        cancel: CancellationToken,
    ) -> anyhow::Result<()> {
        let mut connected_once = false;

        loop {
            match run_screensaver_monitor_once(&tx, &cancel).await {
                Ok(RunResult::Cancelled) => break,
                Ok(RunResult::Reconnect) => {
                    connected_once = true;
                    warn!("screensaver monitor connection dropped; rebuilding subscriptions");
                    tokio::select! {
                        () = cancel.cancelled() => break,
                        () = tokio::time::sleep(RECONNECT_BACKOFF) => {}
                    }
                }
                Err(error) => {
                    if !connected_once {
                        return Err(error);
                    }

                    warn!(%error, "screensaver monitor reconnect failed; retrying");
                    tokio::select! {
                        () = cancel.cancelled() => break,
                        () = tokio::time::sleep(RECONNECT_BACKOFF) => {}
                    }
                }
            }
        }

        Ok(())
    }
}

enum RunResult {
    Cancelled,
    Reconnect,
}

async fn run_screensaver_monitor_once(
    tx: &mpsc::Sender<SessionEvent>,
    cancel: &CancellationToken,
) -> anyhow::Result<RunResult> {
    let connection = Connection::session()
        .await
        .context("failed to connect to the session D-Bus")?;
    let (candidate, proxy, active) = connect_screensaver_proxy(&connection).await?;

    debug!(
        service = candidate.service,
        path = candidate.path,
        interface = candidate.interface,
        "screensaver monitor connected"
    );

    if active {
        send_event(tx, SessionEvent::ScreenLocked).await;
    }

    let mut active_stream = proxy
        .receive_signal("ActiveChanged")
        .await
        .with_context(|| {
            format!(
                "failed to subscribe to ActiveChanged on {}",
                candidate.service
            )
        })?;

    loop {
        tokio::select! {
            () = cancel.cancelled() => return Ok(RunResult::Cancelled),
            maybe_signal = active_stream.next() => {
                let Some(signal) = maybe_signal else {
                    warn!(service = candidate.service, "screensaver ActiveChanged stream ended");
                    return Ok(RunResult::Reconnect);
                };

                let active = match signal.body().deserialize::<bool>() {
                    Ok(active) => active,
                    Err(error) => {
                        warn!(
                            service = candidate.service,
                            %error,
                            "failed to decode screensaver ActiveChanged signal; reconnecting monitor"
                        );
                        return Ok(RunResult::Reconnect);
                    }
                };

                let event = if active {
                    SessionEvent::ScreenLocked
                } else {
                    SessionEvent::ScreenUnlocked
                };
                send_event(tx, event).await;
            }
        }
    }
}

/// Finds the first service that tells whether the screen is locked, and its answer.
///
/// Having the name is not enough: GNOME owns `org.freedesktop.ScreenSaver` only to keep the
/// screen on, and answers `GetActive` there with an error.
async fn connect_screensaver_proxy(
    connection: &Connection,
) -> anyhow::Result<(ScreensaverCandidate, Proxy<'_>, bool)> {
    for candidate in SCREENSAVER_CANDIDATES {
        match query_candidate(connection, candidate).await {
            Ok((proxy, active)) => return Ok((*candidate, proxy, active)),
            Err(error) => {
                debug!(
                    service = candidate.service,
                    path = candidate.path,
                    interface = candidate.interface,
                    %error,
                    "screensaver service unavailable"
                );
            }
        }
    }

    bail!("no supported screensaver service is available on the session bus")
}

async fn query_candidate<'a>(
    connection: &'a Connection,
    candidate: &ScreensaverCandidate,
) -> zbus::Result<(Proxy<'a>, bool)> {
    let proxy = Proxy::new(
        connection,
        candidate.service,
        candidate.path,
        candidate.interface,
    )
    .await?;
    let active = proxy.call("GetActive", &()).await?;
    Ok((proxy, active))
}

async fn send_event(tx: &mpsc::Sender<SessionEvent>, event: SessionEvent) {
    let _ = tx.send(event).await;
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use zbus::connection::Builder;

    use super::connect_screensaver_proxy;

    /// What GNOME serves under the freedesktop name.
    struct InhibitOnly;

    #[zbus::interface(name = "org.freedesktop.ScreenSaver")]
    impl InhibitOnly {
        fn get_active(&self) -> zbus::fdo::Result<bool> {
            Err(zbus::fdo::Error::NotSupported("inhibition only".to_owned()))
        }
    }

    struct GnomeScreenSaver;

    #[zbus::interface(name = "org.gnome.ScreenSaver")]
    impl GnomeScreenSaver {
        fn get_active(&self) -> bool {
            true
        }
    }

    async fn connections(server: Builder<'_>, ours: UnixStream) -> [zbus::Connection; 2] {
        let client = Builder::unix_stream(ours).p2p().build();
        let (server, client) =
            tokio::try_join!(server.build(), client).expect("private connection");
        [server, client]
    }

    #[tokio::test]
    async fn a_service_that_only_keeps_the_screen_on_is_passed_over() {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        let server = Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .serve_at("/org/freedesktop/ScreenSaver", InhibitOnly)
            .serve_at("/org/gnome/ScreenSaver", GnomeScreenSaver);
        let [_server, client] = connections(server, ours).await;

        let (candidate, _, active) = connect_screensaver_proxy(&client)
            .await
            .expect("GNOME's own service");
        assert_eq!(candidate.service, "org.gnome.ScreenSaver");
        assert!(active);
    }

    #[tokio::test]
    async fn a_desktop_without_a_lock_service_is_an_error() {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        let server = Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .serve_at("/org/freedesktop/ScreenSaver", InhibitOnly);
        let [_server, client] = connections(server, ours).await;

        assert!(connect_screensaver_proxy(&client).await.is_err());
    }
}
