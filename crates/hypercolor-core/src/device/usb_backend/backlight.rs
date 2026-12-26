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
    /// The level of the last picture delivered this session.
    wanted: Option<u8>,
    /// Set while the device has yet to take that level.
    retry: Option<Retry>,
}

#[derive(Clone, Copy)]
struct Retry {
    at: Instant,
    delay: Duration,
}

impl BacklightLane {
    /// Bring the backlight to the level of the picture just delivered.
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
        // A dark picture sent again is a held one being reasserted, so off
        // is reasserted with it, for a panel that lit itself meanwhile.
        if self.wanted == Some(level) && (level != 0 || self.retry.is_some()) {
            return;
        }
        self.wanted = Some(level);
        self.retry = None;
        self.send(device_id, protocol, transport).await;
    }

    pub(super) const fn needs_retry(&self) -> bool {
        self.retry.is_some()
    }

    /// Wait until a refused level is due again. Without one this never ends.
    pub(super) async fn retry_due(&self) {
        match self.retry {
            Some(retry) => tokio::time::sleep_until(retry.at).await,
            None => std::future::pending().await,
        }
    }

    /// Send the level of the last delivered picture.
    pub(super) async fn send(
        &mut self,
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
    ) {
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
