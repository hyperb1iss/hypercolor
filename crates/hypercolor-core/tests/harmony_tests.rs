//! Spectral measurements use generated audio, without opening a capture device.

use std::f32::consts::TAU;

use hypercolor_core::input::audio::fft::FftPipeline;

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
