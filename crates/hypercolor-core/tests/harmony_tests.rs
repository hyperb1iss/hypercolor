//! Spectral measurements use generated audio, without opening a capture device.

use std::f32::consts::TAU;

use hypercolor_core::input::audio::AudioAnalyzer;
use hypercolor_core::input::audio::fft::FftPipeline;
use hypercolor_types::audio::{AudioData, AudioPipelineConfig};

#[test]
fn fft_exposes_linear_amplitude_without_changing_the_display_scale() {
    let mut fft = FftPipeline::new(1024, 48_000);
    for amplitude in [1.0, 0.1, 0.01, 0.0] {
        let samples: Vec<_> = (0..1024_u16)
            .map(|i| amplitude * (TAU * f32::from(i) / 64.0).sin())
            .collect();
        let bins = fft.process(&samples).expect("window");
        assert!((bins.linear_magnitudes[16] - amplitude).abs() < 1e-5);
        let expected = (1.0 + amplitude.max(1e-4).log10() / 4.0).max(0.0);
        assert!((bins.raw_magnitudes[16] - expected).abs() < 1e-5);
    }
}

fn analyze(analyzer: &mut AudioAnalyzer, samples: &[f32]) -> AudioData {
    let mut latest = None;
    analyzer
        .process_samples(samples, |_, audio| latest = Some(audio))
        .expect("audio analysis");
    latest.expect("at least one analysis window")
}

fn chord(rate: u32, notes: &[u8]) -> Vec<f32> {
    // Detuned partials exercise pitches that fall between FFT bins.
    let mut audio = vec![0.0; 12_000];
    for &note in notes {
        let hz = 440.0 * 2.0_f64.powf((f64::from(note) - 69.0 + 0.15) / 12.0);
        for (i, sample) in (0_u32..).zip(&mut audio) {
            let phase = std::f64::consts::TAU * hz * f64::from(i) / f64::from(rate);
            #[expect(clippy::cast_possible_truncation, clippy::as_conversions)]
            let tone = (0.15
                * (phase.sin() + 0.36 * (phase * 2.0).sin() + 0.2 * (phase * 3.0).sin()))
                as f32;
            *sample += tone;
        }
    }
    audio
}

#[test]
fn pitch_classes_survive_detuning_and_overlapping_harmonics() {
    for rate in [44_100, 48_000] {
        for intervals in [&[0_u8][..], &[0, 4, 7], &[0, 3, 7]] {
            let mut matches = 0;
            let mut analyzer =
                AudioAnalyzer::with_sample_rate(&AudioPipelineConfig::default(), rate);
            for root in 48..84 {
                analyzer.reset();
                let notes: Vec<_> = intervals.iter().map(|i| root + i).collect();
                let audio = analyze(&mut analyzer, &chord(rate, &notes));
                let mut classes = [0_u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
                classes.sort_by(|&a, &b| {
                    audio.chromagram[usize::from(b)].total_cmp(&audio.chromagram[usize::from(a)])
                });
                if notes
                    .iter()
                    .all(|note| classes[..notes.len()].contains(&(note % 12)))
                {
                    matches += 1;
                }
            }
            eprintln!("{rate} Hz {intervals:?}: {matches}/36");
            assert!(matches >= 34, "{rate} Hz {intervals:?}: {matches}/36");
        }
    }
}

#[test]
fn a_gate_or_source_change_clears_pitch_history_without_delaying_attacks() {
    let mut analyzer = AudioAnalyzer::new(&AudioPipelineConfig::default());
    let samples = chord(48_000, &[69]);
    let first = analyze(&mut analyzer, &samples[..1024]);
    assert!(first.rms_level > 0.0);
    assert!(first.chromagram.iter().all(|&value| value == 0.0));
    assert!(analyze(&mut analyzer, &samples).chromagram[9] > 0.8);
    analyze(&mut analyzer, &[0.0; 2048]);
    let resumed = analyze(&mut analyzer, &samples[..1024]);
    assert!(resumed.chromagram.iter().all(|&value| value == 0.0));
    analyzer.reset();
    assert!(
        analyze(&mut analyzer, &samples[..1024])
            .chromagram
            .iter()
            .all(|&value| value == 0.0)
    );
}

#[test]
fn broadband_noise_does_not_pick_a_key() {
    let mut analyzer = AudioAnalyzer::new(&AudioPipelineConfig::default());
    let mut seed = 913_u32;
    let noise: Vec<_> = (0..48_000)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f32::from(seed.to_be_bytes()[0]) / 256.0 - 0.5
        })
        .collect();
    let audio = analyze(&mut analyzer, &noise);
    assert!(audio.rms_level > 0.1);
    assert!(audio.chromagram.iter().all(|&bin| bin == 0.0));
}
