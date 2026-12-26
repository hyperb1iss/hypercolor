//! The backlight half of a USB display lane.

use std::time::{Duration, Instant};

use hypercolor_hal::protocol::Protocol;
use hypercolor_hal::transport::Transport;
use hypercolor_types::device::DeviceId;
use tracing::{debug, warn};

use super::{UsbBackend, format_error_chain};

/// How long a level the device refused waits before it is tried again.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Keeps a screen's backlight at the level its pictures carry.
///
/// A level goes out after the picture it came with, so a screen that lights
/// up again shows the new picture and never the one it went dark on. A
/// refused level is only logged: the picture was delivered, and the lane
/// goes on.
#[derive(Default)]
pub(super) struct BacklightLane {
    /// The level the device last took this session.
    applied: Option<u8>,
    refused: Option<(u8, Instant)>,
}

impl BacklightLane {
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
        if level != 0 && self.applied == Some(level) {
            return;
        }
        if self
            .refused
            .is_some_and(|(refused, at)| refused == level && at.elapsed() < RETRY_INTERVAL)
        {
            return;
        }
        let Some(commands) = protocol.encode_display_backlight(level) else {
            return;
        };

        match UsbBackend::run_commands(protocol, transport, commands.as_slice()).await {
            Ok(()) => {
                if self.applied != Some(level) {
                    debug!(
                        device_id = %device_id,
                        protocol = protocol.name(),
                        level,
                        "usb display backlight set"
                    );
                }
                self.applied = Some(level);
                self.refused = None;
            }
            Err(error) => {
                // The device may have taken it all the same, so nothing is
                // known to be applied.
                self.applied = None;
                self.refused = Some((level, Instant::now()));
                warn!(
                    device_id = %device_id,
                    protocol = protocol.name(),
                    transport = transport.name(),
                    level,
                    error = %error,
                    error_chain = %format_error_chain(&error),
                    "USB display backlight write failed; display lane will continue"
                );
            }
        }
    }
}
