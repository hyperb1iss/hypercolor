//! Pitch needs several periods of a low note. Keep its longer window off the attack path.

use hypercolor_types::audio::CHROMA_BINS;

use super::fft::{RingBuffer, WindowedFft};

pub(super) struct Harmony {
    fft: WindowedFft,
    window: Vec<f32>,
    bin_hz: f32,
    hop: usize,
    until_update: usize,
    chroma: [f32; CHROMA_BINS],
}

impl Harmony {
    pub(super) fn new(rate: u32) -> Self {
        // At most 12 Hz per bin at ordinary playback rates (4096 at 44.1/48 kHz).
        let size = usize::try_from(rate.div_ceil(12).clamp(1024, 16384))
            .expect("bounded FFT size")
            .next_power_of_two();
        #[expect(clippy::as_conversions, clippy::cast_precision_loss)]
        let bin_hz = rate as f32 / size as f32;
        Self {
            fft: WindowedFft::new(size),
            window: vec![0.0; size],
            bin_hz,
            hop: size / 4,
            until_update: size,
            chroma: [0.0; CHROMA_BINS],
        }
    }

    pub(super) fn window_size(&self) -> usize {
        self.window.len()
    }

    pub(super) fn advance(&mut self, frames: usize) {
        self.until_update = self.until_update.saturating_sub(frames);
    }

    pub(super) fn clear(&mut self) {
        self.until_update = self.window_size();
        self.chroma.fill(0.0);
    }

    pub(super) fn analyze(
        &mut self,
        ring: &RingBuffer,
        fast_bins: &[f32],
    ) -> anyhow::Result<&[f32]> {
        if self.until_update == 0 {
            let bins = if fast_bins.len() == self.window_size() / 2 + 1 {
                fast_bins
            } else {
                ring.read_last(&mut self.window);
                self.fft.process(&self.window)?
            };
            self.chroma = pitch_classes(bins, self.bin_hz);
            self.until_update = self.hop;
        }
        Ok(&self.chroma)
    }
}

/// Fit the peak in log amplitude to recover frequencies between adjacent bins.
fn pitch_classes(bins: &[f32], bin_hz: f32) -> [f32; CHROMA_BINS] {
    let mut chroma = [0.0_f32; CHROMA_BINS];
    let peak = bins.iter().copied().fold(0.0_f32, f32::max);
    let power = bins.iter().map(|x| x * x).sum::<f32>();
    // A diffuse spectrum has no trustworthy pitch, even if one bin wins.
    if peak <= 0.0 || peak * peak < 0.02 * power {
        return chroma;
    }
    for (i, triple) in bins.windows(3).enumerate() {
        let [a, b, c] = [triple[0], triple[1], triple[2]];
        if b <= a || b < c || b < 0.04 * peak {
            continue;
        }
        let [left, center, right] = [a, b, c].map(|value| value.max(1e-12).ln());
        let curvature = (left - center) + (right - center);
        if curvature >= 0.0 {
            continue;
        }
        let offset = 0.5 * (left - right) / curvature;
        #[expect(clippy::as_conversions, clippy::cast_precision_loss)]
        let hz = (i as f32 + 1.0 + offset) * bin_hz;
        if !(20.0..=10_000.0).contains(&hz) {
            continue;
        }
        let note = (69.0 + 12.0 * (hz / 440.0).log2()).round();
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let class = note as usize % CHROMA_BINS;
        let log_amplitude = center - 0.25 * (left - right) * offset;
        chroma[class] += (2.0 * log_amplitude).exp();
    }
    let strongest = chroma.iter().copied().fold(0.0_f32, f32::max);
    if strongest > 0.0 {
        for value in &mut chroma {
            *value /= strongest;
        }
    }
    chroma
}
