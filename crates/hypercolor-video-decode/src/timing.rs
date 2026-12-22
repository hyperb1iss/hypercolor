/// The part of a frame shorter than a microsecond carries into its successor.
/// Each pass starts at zero, including after a rewind.
#[derive(Default)]
pub(super) struct FrameDurations {
    fraction: u128,
}

impl FrameDurations {
    /// Convert a positive duration in the source clock's units. The time
    /// scale can change from one sample to the next.
    pub(super) fn next_us(&mut self, ticks: u64, ticks_per_second: u64) -> u64 {
        // Use a common binary fraction. Round it up so that three frames
        // at 60 fps land on 50,000 µs instead of just below the boundary.
        // Only the remainder is shifted, so every u64 time scale fits.
        const UNIT: u128 = 1 << 64;
        let scaled = u128::from(ticks) * 1_000_000;
        let scale = u128::from(ticks_per_second);
        self.fraction += (scaled % scale * UNIT).div_ceil(scale);
        let micros = scaled / scale + self.fraction / UNIT;
        self.fraction %= UNIT;
        u64::try_from(micros).unwrap_or(u64::MAX).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::FrameDurations;

    #[test]
    fn frame_ends_follow_the_rate_without_accumulating_roundoff() {
        let mut clock = FrameDurations::default();
        assert_eq!(
            std::array::from_fn(|_| clock.next_us(1, 60)),
            [16_666, 16_667, 16_667]
        );
        for (frames, seconds) in [(24, 1), (30, 1), (60, 1), (30_000, 1_001), (60_000, 1_001)] {
            let mut clock = FrameDurations::default();
            let mut elapsed_us = 0;
            for tick in 1..=216_000 {
                elapsed_us += clock.next_us(seconds, frames);
                assert_eq!(elapsed_us, tick * seconds * 1_000_000 / frames);
            }
        }
    }

    #[test]
    fn hundred_nanosecond_samples_keep_their_frame_ends() {
        let mut clock = FrameDurations::default();
        let mut elapsed_us = 0;
        let mut last = 0;
        for frame in 1..=216_000 {
            let end = frame * 10_000_000 / 60;
            elapsed_us += clock.next_us(end - last, 10_000_000);
            assert_eq!(elapsed_us, end / 10);
            last = end;
        }
    }

    #[test]
    fn variable_durations_can_change_time_scale_on_every_sample() {
        let mut clock = FrameDurations::default();
        let samples = [
            (1, 60),
            (1001, 30_000),
            (7, 600),
            (1, 24),
            (5005, 90_000),
            (1, 30),
        ];
        let mut elapsed_us = 0;
        let mut ticks = 0;
        for (value, scale) in samples.into_iter().cycle().take(216_000) {
            ticks += value * (90_000 / scale);
            elapsed_us += clock.next_us(value, scale);
            assert_eq!(elapsed_us, ticks * 1_000_000 / 90_000);
        }
    }

    #[test]
    fn time_components_cover_the_full_range() {
        let mut clock = FrameDurations::default();
        assert_eq!(clock.next_us(u64::MAX, u64::MAX), 1_000_000);
        assert_eq!(clock.next_us(u64::MAX - 1, u64::MAX), 999_999);
        assert_eq!(clock.next_us(u64::MAX, 1), u64::MAX);
        assert_eq!(clock.next_us(1, u64::MAX), 1);
    }
}
