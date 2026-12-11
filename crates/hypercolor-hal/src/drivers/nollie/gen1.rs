use std::time::{Duration, Instant};

use zerocopy::{FromZeros, Immutable, IntoBytes, KnownLayout};

use crate::protocol::{CommandBuffer, FrameBatch, ProtocolCommand, TransferType};

use super::protocol::{
    CHANNELS_NOLLIE_1, CHANNELS_NOLLIE_8, CHANNELS_NOLLIE_28_12, GEN1_HID_REPORT_SIZE,
    GEN1_LEDS_PER_PACKET, LEDS_NOLLIE_1, LEDS_NOLLIE_8, LEDS_NOLLIE_28_12, NollieModel,
    NollieProtocol, command_from_packet, encode_color,
};

/// Polling cadence for Modern Gen-1 direct-drive keepalive.
///
/// Nollie 8 OS2_1 firmware falls back to its built-in hardware rainbow after
/// ~500 ms without receiving a color data packet (`0xFF` commit alone does not
/// reset the watchdog). Sending packet 0 + commit every 200 ms while idle
/// keeps all channels locked in direct mode (including static effects and
/// all-black frames).
pub(super) const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(200);

/// Suppress keepalive ticks while animated frames are already writing packet 0
/// at >= 10 FPS, so active animations pay zero extra USB traffic while idle
/// transitions refresh within at most `KEEPALIVE_IDLE_THRESHOLD + KEEPALIVE_INTERVAL`
/// (~300 ms, safely below the ~500 ms firmware watchdog).
pub(super) const KEEPALIVE_IDLE_THRESHOLD: Duration = Duration::from_millis(100);

const _: () = assert!(
    std::mem::size_of::<Gen1DataPacket>() == GEN1_HID_REPORT_SIZE,
    "Gen1DataPacket must match GEN1_HID_REPORT_SIZE (65 bytes)"
);

#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
struct Gen1DataPacket {
    report_id: u8,
    packet_id: u8,
    colors: [u8; 63],
}

pub(super) fn init_sequence() -> Vec<ProtocolCommand> {
    let mut firmware = vec![0_u8; GEN1_HID_REPORT_SIZE];
    firmware[1] = 0xFC;
    firmware[2] = 0x01;

    let mut channels = vec![0_u8; GEN1_HID_REPORT_SIZE];
    channels[1] = 0xFC;
    channels[2] = 0x03;

    let hardware_effect = hardware_effect_packet();

    vec![
        command_from_packet(firmware, true, Duration::ZERO, Duration::ZERO),
        command_from_packet(channels, true, Duration::ZERO, Duration::ZERO),
        command_from_packet(hardware_effect, false, Duration::ZERO, Duration::ZERO),
    ]
}

pub(super) fn shutdown_sequence(model: NollieModel) -> Vec<ProtocolCommand> {
    let mut commands = Vec::new();
    if matches!(model, NollieModel::Nollie1) {
        let mut commit = vec![0_u8; GEN1_HID_REPORT_SIZE];
        commit[1] = 0xFF;
        commands.push(command_from_packet(
            commit,
            false,
            Duration::ZERO,
            Duration::ZERO,
        ));
    }

    commands.push(command_from_packet(
        hardware_effect_packet(),
        false,
        Duration::ZERO,
        Duration::ZERO,
    ));

    let mut hardware_mode = vec![0_u8; GEN1_HID_REPORT_SIZE];
    hardware_mode[1] = 0xFE;
    hardware_mode[2] = 0x01;
    commands.push(command_from_packet(
        hardware_mode,
        false,
        Duration::ZERO,
        Duration::ZERO,
    ));

    commands
}

pub(super) fn encode_frame_into(
    protocol: &NollieProtocol,
    colors: &[[u8; 3]],
    commands: &mut Vec<ProtocolCommand>,
) -> FrameBatch {
    let normalized = protocol.normalize_colors(colors);
    let normalized = normalized.as_ref();
    let model = protocol.model();
    let channel_count = channel_count(model);
    let leds_per_channel = leds_per_channel(model);
    let packet_interval = packet_interval(model);

    let known_nonzero = protocol.begin_gen1_frame();
    let mut next_nonzero = [false; 64];
    let mut packet0_colors = [0_u8; 63];
    let mut emitted_packet0 = false;
    let mut command_buffer = CommandBuffer::new(commands);

    for channel in 0..channel_count {
        let start = channel * leds_per_channel;
        let end = start + leds_per_channel;
        for (packet_index, chunk) in normalized[start..end]
            .chunks(GEN1_LEDS_PER_PACKET)
            .enumerate()
        {
            let packet_id =
                u8::try_from(packet_index + channel * packet_interval).unwrap_or(u8::MAX);
            let is_nonzero = chunk.iter().any(|c| *c != [0, 0, 0]);
            let idx = usize::from(packet_id);
            let should_emit = if idx < next_nonzero.len() {
                next_nonzero[idx] = is_nonzero;
                is_nonzero || known_nonzero[idx]
            } else {
                true
            };
            if !should_emit {
                continue;
            }
            let mut packet = Gen1DataPacket::new_zeroed();
            packet.packet_id = packet_id;

            for (index, color) in chunk.iter().enumerate() {
                let encoded = encode_color(*color, model.brightness_scale(), model.color_format());
                let offset = index * 3;
                packet.colors[offset..offset + 3].copy_from_slice(&encoded);
            }

            if packet_id == 0 {
                packet0_colors = packet.colors;
                emitted_packet0 = true;
            }

            command_buffer.push_struct(
                &packet,
                false,
                Duration::ZERO,
                Duration::ZERO,
                TransferType::Primary,
            );
        }
    }

    if emits_render_commit(model) {
        let mut commit = Gen1DataPacket::new_zeroed();
        commit.packet_id = 0xFF;
        command_buffer.push_struct(
            &commit,
            false,
            Duration::ZERO,
            Duration::ZERO,
            TransferType::Primary,
        );
    }

    command_buffer.finish();
    if commands.is_empty() {
        FrameBatch::Unchanged
    } else {
        FrameBatch::Write {
            pixel_bytes: None,
            completion: Some(protocol.stage_gen1_frame(
                next_nonzero,
                packet0_colors,
                emitted_packet0,
            )),
        }
    }
}

pub(super) fn keepalive_commands_at(
    protocol: &NollieProtocol,
    now: Instant,
) -> Vec<ProtocolCommand> {
    let Some(packet0_colors) = protocol.due_gen1_keepalive_packet0(now, KEEPALIVE_IDLE_THRESHOLD)
    else {
        return Vec::new();
    };

    let mut packet = Gen1DataPacket::new_zeroed();
    packet.packet_id = 0;
    packet.colors = packet0_colors;

    let with_commit = emits_render_commit(protocol.model());
    let mut commands = Vec::with_capacity(if with_commit { 2 } else { 1 });
    let mut command_buffer = CommandBuffer::new(&mut commands);
    command_buffer.push_struct(
        &packet,
        false,
        Duration::ZERO,
        Duration::ZERO,
        TransferType::Primary,
    );

    if with_commit {
        let mut commit = Gen1DataPacket::new_zeroed();
        commit.packet_id = 0xFF;
        command_buffer.push_struct(
            &commit,
            false,
            Duration::ZERO,
            Duration::ZERO,
            TransferType::Primary,
        );
    }

    command_buffer.finish();
    commands
}

fn hardware_effect_packet() -> Vec<u8> {
    let mut hardware_effect = vec![0_u8; GEN1_HID_REPORT_SIZE];
    hardware_effect[1] = 0xFE;
    hardware_effect[2] = 0x02;
    hardware_effect[7] = 0x64;
    hardware_effect[8] = 0x0A;
    hardware_effect[10] = 0x01;
    hardware_effect
}

const fn channel_count(model: NollieModel) -> usize {
    match model {
        NollieModel::Nollie1 => CHANNELS_NOLLIE_1,
        NollieModel::Nollie8 | NollieModel::Prism8 => CHANNELS_NOLLIE_8,
        NollieModel::Nollie28_12 => CHANNELS_NOLLIE_28_12,
        NollieModel::Nollie16v3
        | NollieModel::Nollie32 { .. }
        | NollieModel::Nollie1Cdc
        | NollieModel::Nollie8Cdc
        | NollieModel::Nollie16v3Nos2
        | NollieModel::Nollie32Nos2
        | NollieModel::NollieMatrix
        | NollieModel::NollieLegacy8
        | NollieModel::NollieLegacy2
        | NollieModel::NollieLegacyTt
        | NollieModel::NollieLegacy16_1
        | NollieModel::NollieLegacy16_2
        | NollieModel::NollieLegacy28_12
        | NollieModel::NollieLegacy28L1
        | NollieModel::NollieLegacy28L2
        | NollieModel::Nollie8V12
        | NollieModel::Nollie16_1V12
        | NollieModel::Nollie16_2V12
        | NollieModel::NollieL1V12
        | NollieModel::NollieL2V12
        | NollieModel::Nollie4
        | NollieModel::Nollie8Youth => 0,
    }
}

const fn leds_per_channel(model: NollieModel) -> usize {
    match model {
        NollieModel::Nollie1 => LEDS_NOLLIE_1,
        NollieModel::Nollie8 | NollieModel::Prism8 => LEDS_NOLLIE_8,
        NollieModel::Nollie28_12 => LEDS_NOLLIE_28_12,
        NollieModel::Nollie16v3
        | NollieModel::Nollie32 { .. }
        | NollieModel::Nollie1Cdc
        | NollieModel::Nollie8Cdc
        | NollieModel::Nollie16v3Nos2
        | NollieModel::Nollie32Nos2
        | NollieModel::NollieMatrix
        | NollieModel::NollieLegacy8
        | NollieModel::NollieLegacy2
        | NollieModel::NollieLegacyTt
        | NollieModel::NollieLegacy16_1
        | NollieModel::NollieLegacy16_2
        | NollieModel::NollieLegacy28_12
        | NollieModel::NollieLegacy28L1
        | NollieModel::NollieLegacy28L2
        | NollieModel::Nollie8V12
        | NollieModel::Nollie16_1V12
        | NollieModel::Nollie16_2V12
        | NollieModel::NollieL1V12
        | NollieModel::NollieL2V12
        | NollieModel::Nollie4
        | NollieModel::Nollie8Youth => 0,
    }
}

const fn packet_interval(model: NollieModel) -> usize {
    match model {
        NollieModel::Nollie1 => 30,
        NollieModel::Nollie8 | NollieModel::Prism8 => 6,
        NollieModel::Nollie28_12 => 2,
        NollieModel::Nollie16v3
        | NollieModel::Nollie32 { .. }
        | NollieModel::Nollie1Cdc
        | NollieModel::Nollie8Cdc
        | NollieModel::Nollie16v3Nos2
        | NollieModel::Nollie32Nos2
        | NollieModel::NollieMatrix
        | NollieModel::NollieLegacy8
        | NollieModel::NollieLegacy2
        | NollieModel::NollieLegacyTt
        | NollieModel::NollieLegacy16_1
        | NollieModel::NollieLegacy16_2
        | NollieModel::NollieLegacy28_12
        | NollieModel::NollieLegacy28L1
        | NollieModel::NollieLegacy28L2
        | NollieModel::Nollie8V12
        | NollieModel::Nollie16_1V12
        | NollieModel::Nollie16_2V12
        | NollieModel::NollieL1V12
        | NollieModel::NollieL2V12
        | NollieModel::Nollie4
        | NollieModel::Nollie8Youth => 0,
    }
}

const fn emits_render_commit(model: NollieModel) -> bool {
    matches!(model, NollieModel::Nollie8 | NollieModel::Prism8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Protocol;

    #[test]
    fn keepalive_skips_before_confirmed_frame_and_during_active_stream() {
        let protocol = NollieProtocol::new(NollieModel::Nollie8);
        let t0 = Instant::now();
        assert!(keepalive_commands_at(&protocol, t0).is_empty());

        let mut colors = vec![[0_u8, 0_u8, 0_u8]; 1_008];
        colors[0] = [100, 40, 20]; // GRB -> [40, 100, 20]
        let mut commands = Vec::new();
        let FrameBatch::Write {
            completion: Some(tok),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };

        // Unconfirmed frame must not trigger keepalive yet.
        assert!(
            keepalive_commands_at(&protocol, Instant::now() + Duration::from_secs(1)).is_empty()
        );

        protocol.frame_write_finished(tok, true);

        // Immediately after a confirmed packet-0 write, keepalive is suppressed.
        let just_now = Instant::now();
        assert!(keepalive_commands_at(&protocol, just_now).is_empty());

        // Once idle threshold elapses, keepalive replays packet 0 + commit (0xFF).
        let after_idle = just_now + KEEPALIVE_IDLE_THRESHOLD;
        let ka = keepalive_commands_at(&protocol, after_idle);
        assert_eq!(ka.len(), 2);
        assert!(ka.iter().all(|c| c.data.len() == GEN1_HID_REPORT_SIZE));
        assert_eq!(ka[0].data[0], 0x00);
        assert_eq!(ka[0].data[1], 0x00);
        assert_eq!(&ka[0].data[2..5], &[40, 100, 20]);
        assert_eq!(ka[1].data[0], 0x00);
        assert_eq!(ka[1].data[1], 0xFF);

        // Calling again immediately is suppressed, then fires again after the next interval.
        assert!(
            keepalive_commands_at(&protocol, after_idle + Duration::from_millis(50)).is_empty()
        );
        let next_tick = after_idle + KEEPALIVE_INTERVAL;
        assert_eq!(keepalive_commands_at(&protocol, next_tick).len(), 2);

        // Re-initializing resets confirmed state until a new frame is confirmed.
        let _ = protocol.init_sequence();
        assert!(keepalive_commands_at(&protocol, next_tick + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn keepalive_preserves_blackout_and_ignores_failed_frame_colors() {
        let protocol = NollieProtocol::new(NollieModel::Nollie8);
        let mut colors = vec![[0_u8, 0_u8, 0_u8]; 1_008];
        let mut commands = Vec::new();

        // Confirm an all-black frame.
        let FrameBatch::Write {
            completion: Some(tok1),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };
        protocol.frame_write_finished(tok1, true);

        // Attempt a lit frame on channel 1, but report write failure.
        colors[0] = [10, 20, 30];
        let FrameBatch::Write {
            completion: Some(tok2),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };
        protocol.frame_write_finished(tok2, false);

        // Keepalive must replay the last *confirmed* packet 0 (all zeros), not failed colors.
        let after_idle = Instant::now() + KEEPALIVE_IDLE_THRESHOLD;
        let ka = keepalive_commands_at(&protocol, after_idle);
        assert_eq!(ka.len(), 2);
        assert_eq!(ka[0].data[1], 0x00);
        assert!(ka[0].data[2..].iter().all(|&b| b == 0));
        assert_eq!(ka[1].data[1], 0xFF);
    }

    #[test]
    fn keepalive_still_fires_when_only_non_zero_channel_animates() {
        let protocol = NollieProtocol::new(NollieModel::Nollie8);
        let mut colors = vec![[0_u8, 0_u8, 0_u8]; 1_008];
        colors[126] = [10, 20, 30]; // Channel 2 only; packet 0 is all black.
        let mut commands = Vec::new();

        // Frame 1 confirms all-zero packet 0.
        let FrameBatch::Write {
            completion: Some(tok1),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };
        protocol.frame_write_finished(tok1, true);

        // Frame 2 skips packet 0 (unchanged black) and only writes packet 6 + commit.
        colors[126] = [40, 50, 60];
        let FrameBatch::Write {
            completion: Some(tok2),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };
        assert_eq!(
            commands.iter().map(|c| c.data[1]).collect::<Vec<_>>(),
            vec![6, 0xFF]
        );
        protocol.frame_write_finished(tok2, true);

        // Because packet 0 was not sent in Frame 2, keepalive still fires after idle threshold.
        let ka = keepalive_commands_at(&protocol, Instant::now() + KEEPALIVE_IDLE_THRESHOLD);
        assert_eq!(ka.len(), 2);
        assert_eq!(ka[0].data[1], 0x00);
        assert!(ka[0].data[2..].iter().all(|&b| b == 0));
        assert_eq!(ka[1].data[1], 0xFF);
    }

    #[test]
    fn nollie1_keepalive_omits_render_commit() {
        let protocol = NollieProtocol::new(NollieModel::Nollie1);
        let mut colors = vec![[0_u8, 0_u8, 0_u8]; 630];
        colors[0] = [10, 20, 30]; // GRB -> [20, 10, 30]
        let mut commands = Vec::new();

        let FrameBatch::Write {
            completion: Some(tok),
            ..
        } = protocol.encode_frame_into(&colors, &mut commands)
        else {
            panic!("expected Write batch with completion token");
        };
        protocol.frame_write_finished(tok, true);

        let ka = keepalive_commands_at(&protocol, Instant::now() + KEEPALIVE_IDLE_THRESHOLD);
        assert_eq!(ka.len(), 1);
        assert_eq!(ka[0].data.len(), GEN1_HID_REPORT_SIZE);
        assert_eq!(ka[0].data[1], 0x00);
        assert_eq!(&ka[0].data[2..5], &[20, 10, 30]);
    }
}
