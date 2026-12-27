//! The backlight half of a USB display lane.

use std::time::Duration;

use hypercolor_hal::protocol::Protocol;
use hypercolor_hal::transport::Transport;
use hypercolor_types::device::DeviceId;
use tokio::time::Instant;
use tracing::{debug, warn};

use super::{UsbBackend, format_error_chain};

/// How long a refused level waits before it is tried again. The wait doubles
/// with each refusal, up to [`MAX_RETRY_DELAY`].
const FIRST_RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);

/// Keeps a screen's backlight at the level its pictures carry.
///
/// A level goes out after the picture it came with, so a screen that lights
/// up again shows the new picture and never the one it went dark on. The
/// picture counts as delivered whatever becomes of its level, and a still
/// picture is not sent twice, so the lane retries a refused level by itself:
/// nothing else would come along to put a screen out, or to light it.
#[derive(Default)]
pub(super) struct BacklightLane {
    /// The level the screen should be at.
    wanted: Option<u8>,
    /// Set while the device has yet to take that level.
    retry: Option<Retry>,
    /// The session is over, and what it leaves the backlight at is settled.
    closed: bool,
}

#[derive(Clone, Copy)]
struct Retry {
    at: Instant,
    delay: Duration,
}

impl BacklightLane {
    /// Bring the backlight to `level`, which came with the last picture.
    pub(super) async fn follow(
        &mut self,
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        level: Option<u8>,
    ) {
        let Some(level) = level else {
            return;
        };
        if self.wanted == Some(level) {
            let settled = match self.retry {
                // Pictures may come without a gap for the retry to run in,
                // so one that is due goes out behind the next of them.
                Some(retry) => Instant::now() < retry.at,
                // A dark picture sent again is a held one being reasserted,
                // so off is reasserted with it, for a panel that lit itself
                // meanwhile.
                None => level != 0,
            };
            if settled {
                return;
            }
        } else {
            self.wanted = Some(level);
            self.retry = None;
        }
        self.send(device_id, protocol, transport).await;
    }

    /// When a refused level is due again.
    pub(super) fn retry_at(&self) -> Option<Instant> {
        self.retry.map(|retry| retry.at)
    }

    /// Send no level from here on: the shutdown sequence decides what the
    /// backlight is left at.
    pub(super) fn close(&mut self) {
        self.closed = true;
        self.retry = None;
    }

    /// Send the level the screen should be at.
    pub(super) async fn send(
        &mut self,
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
    ) {
        if self.closed {
            return;
        }
        let Some(level) = self.wanted else {
            return;
        };
        let Some(commands) = protocol.encode_display_backlight(level) else {
            self.retry = None;
            return;
        };

        match UsbBackend::run_commands(protocol, transport, commands.as_slice()).await {
            Ok(()) => {
                debug!(
                    device_id = %device_id,
                    protocol = protocol.name(),
                    level,
                    "usb display backlight set"
                );
                self.retry = None;
            }
            Err(error) => {
                let delay = match self.retry {
                    Some(retry) => (retry.delay * 2).min(MAX_RETRY_DELAY),
                    None => FIRST_RETRY_DELAY,
                };
                if self.retry.is_none() {
                    warn!(
                        device_id = %device_id,
                        protocol = protocol.name(),
                        transport = transport.name(),
                        level,
                        error = %error,
                        error_chain = %format_error_chain(&error),
                        "USB display backlight write failed; retrying until the device takes it"
                    );
                } else {
                    debug!(
                        device_id = %device_id,
                        level,
                        error = %error,
                        next_retry_ms = delay.as_millis(),
                        "USB display backlight write failed again"
                    );
                }
                self.retry = Some(Retry {
                    at: Instant::now() + delay,
                    delay,
                });
            }
        }
    }
}

/// Wait until `due`. Without a time this never ends.
pub(super) async fn retry_due(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}
