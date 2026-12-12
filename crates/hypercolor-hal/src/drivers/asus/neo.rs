//! ROG Strix B850-F Gaming WiFi7 NEO onboard logo (spec 24).

use std::sync::Mutex;
use std::time::Duration;

use hypercolor_types::device::{
    DeviceCapabilities, DeviceColorFormat, DeviceTopologyHint, SegmentInfo,
};
use zerocopy::{FromZeros, Immutable, IntoBytes};

use crate::protocol::{
    CommandBuffer, FrameBatch, FrameToken, Protocol, ProtocolCommand, ProtocolError,
    ProtocolResponse, TransferType,
};

// HIDAPI prefixes report ID 0x41. All offsets in the capture include it.
#[derive(FromZeros, IntoBytes, Immutable)]
#[repr(C)]
struct LogoReport {
    command: u8,
    onboard: u8,
    reserved_3: [u8; 3],
    output: u8,
    reserved_7: u8,
    setup: u8,
    reserved_9: [u8; 7],
    count_le: [u8; 2],
    grb: [u8; 3],
    padding: [u8; 43],
}

const _: () = assert!(size_of::<LogoReport>() == 63);

impl LogoReport {
    fn onboard(output: u8) -> Self {
        Self {
            command: 0x05,
            onboard: 1,
            output,
            ..Self::new_zeroed()
        }
    }
}

fn prepare_logo(buffer: &mut CommandBuffer<'_>) {
    for output in [0, 1] {
        let report = LogoReport {
            setup: 1,
            ..LogoReport::onboard(output)
        };
        let wait = if output == 1 {
            Duration::from_millis(2200)
        } else {
            Duration::ZERO
        };
        buffer.push_struct(&report, false, Duration::ZERO, wait, TransferType::Primary);
    }

    // Captured activation follows both setup reports. Its effect on other
    // controller state is unknown, so never send it during discovery.
    let mut activate = [0; 63];
    activate[..3].copy_from_slice(&[0x21, 0, 1]);
    buffer.push_slice(
        &activate,
        false,
        Duration::ZERO,
        Duration::from_secs(1),
        TransferType::Primary,
    );
}

#[derive(Default)]
enum Phase {
    #[default]
    Cold,
    InFlight(FrameToken),
    Ready,
}

#[derive(Default)]
struct Session {
    phase: Phase,
    sequence: u64,
}

#[derive(Default)]
pub(super) struct NeoLogo(Mutex<Session>);

impl Protocol for NeoLogo {
    fn name(&self) -> &'static str {
        "ASUS Aura NEO Logo"
    }

    fn init_sequence(&self) -> Vec<ProtocolCommand> {
        self.0.lock().expect("NEO session").phase = Phase::Cold;
        Vec::new()
    }

    fn shutdown_sequence(&self) -> Vec<ProtocolCommand> {
        self.0.lock().expect("NEO session").phase = Phase::Cold;
        Vec::new()
    }

    fn clear_on_shutdown(&self) -> bool {
        matches!(self.0.lock().expect("NEO session").phase, Phase::Ready)
    }

    fn encode_frame(&self, colors: &[[u8; 3]]) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        self.encode_frame_into(colors, &mut commands);
        commands
    }

    fn encode_frame_into(
        &self,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> FrameBatch {
        let Some(&[red, green, blue]) = colors.first() else {
            commands.clear();
            return FrameBatch::Unchanged;
        };
        let mut session = self.0.lock().expect("NEO session");
        let mut buffer = CommandBuffer::new(commands);
        // A missing completion is a failed batch, even after a steady frame.
        if !matches!(session.phase, Phase::Ready) {
            prepare_logo(&mut buffer);
        }
        for output in [0, 1] {
            let report = LogoReport {
                count_le: 1_u16.to_le_bytes(),
                grb: [green, red, blue],
                ..LogoReport::onboard(output)
            };
            buffer.push_struct(
                &report,
                false,
                Duration::ZERO,
                Duration::ZERO,
                TransferType::Primary,
            );
        }
        buffer.finish();
        session.sequence = session.sequence.wrapping_add(1);
        let token = FrameToken::new(session.sequence);
        session.phase = Phase::InFlight(token);
        FrameBatch::Write {
            pixel_bytes: None,
            completion: Some(token),
        }
    }

    fn frame_write_finished(&self, token: FrameToken, succeeded: bool) {
        let mut session = self.0.lock().expect("NEO session");
        if matches!(session.phase, Phase::InFlight(current) if current == token) {
            session.phase = if succeeded { Phase::Ready } else { Phase::Cold };
        }
    }

    fn parse_response(&self, _: &[u8]) -> Result<ProtocolResponse, ProtocolError> {
        Err(ProtocolError::MalformedResponse {
            detail: "ASUS Aura NEO logo is write-only".to_owned(),
        })
    }

    fn zones(&self) -> Vec<SegmentInfo> {
        vec![SegmentInfo {
            name: "Logo".to_owned(),
            led_count: 1,
            topology: DeviceTopologyHint::Point,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }]
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            led_count: 1,
            ..DeviceCapabilities::default()
        }
    }

    fn total_leds(&self) -> u32 {
        1
    }

    fn frame_interval(&self) -> Duration {
        Duration::from_millis(16)
    }
}
