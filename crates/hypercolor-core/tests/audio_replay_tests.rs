//! The same samples must produce the same attacks across capture fragment sizes.

#[path = "support/kick_track.rs"]
mod kick_track;

use hypercolor_core::input::audio::AudioAnalyzer;
use hypercolor_core::input::audio::beat::TempoTracker;
use hypercolor_types::audio::AudioPipelineConfig;
use hypercolor_types::config::AudioConfig;
use kick_track::kick_track;

fn replay(rate: u32, track: &[f32], chunk_sizes: &[usize]) -> Vec<u64> {
    let config = AudioPipelineConfig::from(&AudioConfig::default());
    let mut analyzer = AudioAnalyzer::with_sample_rate(&config, rate);
    let mut beats = Vec::new();
    let mut onsets = Vec::new();
    let mut min_bpm = f32::MAX;
    let mut max_bpm = 0.0_f32;
    let mut expected = config.fft_size as u64;
    let hop = u64::from(rate / 100);
    let mut pos = 0;
    for &chunk in chunk_sizes.iter().cycle() {
        if pos >= track.len() {
            break;
        }
        let end = (pos + chunk).min(track.len());
        analyzer
            .process_samples(&track[pos..end], |index, data| {
                assert_eq!(index, expected);
                expected += hop;
                if data.beat_detected {
                    beats.push(index);
                }
                if data.onset_detected {
                    onsets.push(index);
                }
                if index >= 4 * u64::from(rate) {
                    min_bpm = min_bpm.min(data.bpm);
                    max_bpm = max_bpm.max(data.bpm);
                }
            })
            .expect("replay");
        pos = end;
    }
    assert!(expected > track.len() as u64);
    assert_eq!(beats.len(), 20, "at {rate} Hz: {beats:?}");
    assert_eq!(beats, onsets, "every kick is one transient");
    for (i, &index) in beats.iter().enumerate() {
        let truth = i as u64 * u64::from(rate / 2);
        assert!(
            (truth..=truth + 7 * hop).contains(&index),
            "kick {i}: {index} vs {truth}"
        );
    }
    assert!(
        min_bpm >= 119.0 && max_bpm <= 121.0,
        "at {rate} Hz: {min_bpm} to {max_bpm} BPM"
    );
    beats
}

#[test]
fn every_kick_has_one_sample_timestamp_across_capture_fragment_sizes() {
    let mut seed = 0x971e_318f_u32;
    let random = std::array::from_fn::<_, 83, _>(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        1 + (seed as usize % 4_096)
    });
    for rate in [44_100, 48_000] {
        let track = kick_track(rate, 20);
        let baseline = replay(rate, &track, &[track.len()]);
        for chunks in [&[128][..], &[240], &[480], &[1024], &random] {
            assert_eq!(replay(rate, &track, chunks), baseline);
        }
    }
}

#[test]
fn tempo_coasts_then_expires_without_evidence() {
    let mut tracker = TempoTracker::new();
    for i in 0..10 {
        tracker.record_onset(f64::from(i) * 0.5);
    }
    tracker.update_phase(5.25);
    assert!(tracker.confidence() > 0.8);
    tracker.update_phase(9.5);
    assert!(tracker.confidence() < 0.2);
    tracker.record_onset(10.0);
    assert_eq!(tracker.bpm(), 0.0);
    for i in 1..8 {
        tracker.record_onset(10.0 + f64::from(i) * 0.4);
    }
    assert!((tracker.bpm() - 150.0).abs() < 1.0);
}

#[test]
fn reset_discards_residual_samples_and_restarts_the_clock_in_silence() {
    let mut analyzer = AudioAnalyzer::new(&AudioPipelineConfig::default());
    let mut bpm = 0.0;
    analyzer
        .process_samples(&kick_track(48_000, 10), |_, audio| bpm = audio.bpm)
        .expect("signal");
    assert!((bpm - 120.0).abs() < 1.0);
    analyzer.reset();
    analyzer
        .process_samples(&[0.0; 1023], |_, _| panic!("incomplete FFT"))
        .expect("partial");
    let mut first = None;
    analyzer
        .process_samples(&[0.0; 4096], |sample, audio| {
            first.get_or_insert(sample);
            assert_eq!(audio, hypercolor_types::audio::AudioData::silence());
        })
        .expect("silence");
    assert_eq!(first, Some(1024));
}

#[test]
fn one_capture_fragment_retains_a_beat_from_an_earlier_hop() {
    use hypercolor_core::input::audio::AudioInput;
    use hypercolor_core::input::{InputData, ManagedSource};
    use hypercolor_types::audio::AudioSourceType;

    let config = AudioPipelineConfig {
        source: AudioSourceType::None,
        ..AudioPipelineConfig::default()
    };
    let mut source = AudioInput::new(&config);
    source.start().expect("start manual source");
    source
        .set_capture_active(true)
        .expect("activate manual source");
    let track = kick_track(48_000, 1);
    source.push_samples(&track[..2048]);
    let InputData::Audio(audio) = source.sample().expect("sample") else {
        panic!("no audio")
    };
    assert!(audio.beat_detected && audio.onset_detected);
    assert!(audio.beat_pulse > 0.0 && audio.beat_pulse < 1.0);
    source.push_samples(&track[2048..3072]);
    let InputData::Audio(later) = source.sample().expect("sample") else {
        panic!("no audio")
    };
    assert!(!later.beat_detected && !later.onset_detected);
    assert!(later.beat_pulse < audio.beat_pulse);
}

#[test]
fn tempo_between_hops_survives_quantization_and_a_missed_attack() {
    let mut tracker = TempoTracker::new();
    for n in 0..23 {
        if n != 8 {
            let seconds = f64::from(n) * (60.0 / 138.0);
            tracker.record_onset((seconds * 100.0).round() / 100.0);
        }
    }
    assert!((tracker.bpm() - 138.0).abs() < 0.5, "{} BPM", tracker.bpm());
}

#[test]
fn a_short_kick_survives_the_noise_gate_until_its_pulse_expires() {
    use hypercolor_core::input::audio::AudioInput;
    use hypercolor_core::input::{InputData, ManagedSource};
    use hypercolor_types::audio::{AudioData, AudioSourceType};

    let mut source = AudioInput::new(&AudioPipelineConfig {
        source: AudioSourceType::None,
        ..AudioPipelineConfig::from(&AudioConfig::default())
    });
    source.start().expect("manual source");
    source.set_capture_active(true).expect("activate");
    let mut packet = [0.0; 4096];
    for (i, value) in (0u16..960).zip(&mut packet) {
        *value = 0.5 * (std::f32::consts::TAU * f32::from(i) / 480.0).sin();
    }
    source.push_samples(&packet);
    let InputData::Audio(hit) = source.sample().expect("snapshot") else {
        panic!("missing hit")
    };
    assert!(hit.beat_detected && hit.onset_detected);
    assert!(hit.beat_pulse > 0.5 && hit.rms_level > 0.0);
    assert_eq!(hit.spectrum, AudioData::silence().spectrum);
    source.push_samples(&[0.0; 480]);
    let InputData::Audio(tail) = source.sample().expect("tail") else {
        panic!("missing tail")
    };
    assert!(!tail.beat_detected && !tail.onset_detected);
    assert!(tail.beat_pulse > 0.0 && tail.beat_pulse < hit.beat_pulse);
    source.push_samples(&vec![0.0; 9600]);
    let InputData::Audio(rest) = source.sample().expect("rest") else {
        panic!("missing rest")
    };
    assert_eq!(rest, AudioData::silence());
}

#[test]
fn silent_offbeats_keep_the_grid_until_tempo_expires() {
    use hypercolor_types::audio::AudioData;

    let mut analyzer = AudioAnalyzer::with_sample_rate(&AudioPipelineConfig::default(), 48_000);
    let mut drum = vec![0.0; 24_000];
    for (i, value) in (0u16..960).zip(&mut drum) {
        *value = 0.5 * (std::f32::consts::TAU * f32::from(i) / 480.0).sin();
    }
    let mut snapshot = AudioData::silence();
    for _ in 0..5 {
        analyzer.process_samples(&drum, |_, _| {}).expect("kick");
    }
    analyzer
        .process_samples(&drum[..12_480], |_, data| snapshot = data)
        .expect("sixth offbeat");
    assert!((snapshot.beat_phase - 0.5).abs() < 0.03);
    assert!(snapshot.beat_confidence > 0.9);
    assert!((snapshot.bpm - 120.0).abs() < 1.0);
    assert!(!snapshot.beat_detected && !snapshot.onset_detected);
    assert!(snapshot.beat_pulse == 0.0 && snapshot.rms_level == 0.0);
    analyzer
        .process_samples(&vec![0.0; 192_000], |_, data| snapshot = data)
        .expect("long rest");
    assert_eq!(snapshot, AudioData::silence());
}
