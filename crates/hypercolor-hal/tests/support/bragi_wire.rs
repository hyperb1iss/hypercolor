//! Reads a Corsair Bragi lighting write back off the wire: the payload its
//! write packets carry, and the hardware LEDs a planar payload lights.

#![allow(
    dead_code,
    reason = "each test binary uses a different subset of the reader"
)]

use hypercolor_hal::drivers::corsair::peripheral::types::BragiCommand;
use hypercolor_hal::protocol::ProtocolCommand;

/// The lighting payload a frame writes, put back together from its write
/// packets.
pub fn written_payload(commands: &[ProtocolCommand]) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut declared_len = 0;
    for command in commands {
        if command.data[1] == BragiCommand::WriteData as u8 {
            let len: [u8; 4] = command.data[3..7].try_into().expect("four length bytes");
            declared_len = usize::try_from(u32::from_le_bytes(len)).expect("length fits usize");
            payload.extend_from_slice(&command.data[7..]);
        } else if command.data[1] == BragiCommand::ContinueWrite as u8 {
            payload.extend_from_slice(&command.data[3..]);
        }
    }
    payload.truncate(declared_len);
    payload
}

/// Every hardware LED a planar frame lights, with its color.
pub fn lit_leds(commands: &[ProtocolCommand]) -> Vec<(usize, [u8; 3])> {
    let payload = written_payload(commands);
    let led_count = payload.len() / 3;
    (0..led_count)
        .filter_map(|led| {
            let color = [
                payload[led],
                payload[led_count + led],
                payload[2 * led_count + led],
            ];
            (color != [0; 3]).then_some((led, color))
        })
        .collect()
}
