use std::time::{Duration, Instant};

#[cfg(not(windows))]
pub(crate) const PRECISE_WAKE_GUARD: Duration = Duration::from_millis(1);
#[cfg(not(windows))]
const PRECISE_WAKE_SPIN_THRESHOLD: Duration = Duration::from_micros(150);

/// Render deadlines stay on the frame grid that started at the last rate
/// change. Rounding each interval separately loses 144 µs an hour at 60 Hz.
#[derive(Clone, Copy)]
pub(crate) struct FrameDeadline {
    pub(crate) at: Instant,
    origin: Instant,
    fps: u32,
}

impl FrameDeadline {
    pub(crate) const fn new(at: Instant) -> Self {
        Self {
            at,
            origin: at,
            fps: 0,
        }
    }

    /// The first frame strictly after both this deadline and `now`.
    pub(crate) fn next(self, fps: u32, now: Instant) -> Self {
        self.frame_window(fps, now).1
    }

    /// The most recent presentation slot and the deadline that follows it.
    /// A busy preview can start immediately with fresh media when it wakes late.
    pub(crate) fn frame_window(self, fps: u32, now: Instant) -> (Instant, Self) {
        const SECOND: u64 = 1_000_000_000;
        let origin = if fps == self.fps {
            self.origin
        } else {
            self.at
        };
        let elapsed = now.max(self.at).duration_since(origin);
        let rate = u64::from(fps.max(1));
        // Whole seconds contain whole frames. Round each slot up to the
        // first nanosecond it is due.
        let current = u64::from(elapsed.subsec_nanos()) * rate / SECOND;
        let at_slot = |slot: u64| {
            let offset = Duration::from_secs(elapsed.as_secs())
                .saturating_add(Duration::from_nanos((slot * SECOND).div_ceil(rate)));
            origin.checked_add(offset).unwrap_or(now)
        };
        let at = at_slot(current + 1);
        (at_slot(current), Self { at, origin, fps })
    }
}

pub(crate) fn advance_deadline(
    previous_deadline: Instant,
    interval: Duration,
    now: Instant,
) -> Instant {
    if interval.is_zero() {
        return now;
    }

    let Some(next_deadline) = previous_deadline.checked_add(interval) else {
        return now;
    };
    if next_deadline > now {
        return next_deadline;
    }

    let interval_nanos = interval.as_nanos();
    if interval_nanos == 0 {
        return now;
    }

    let elapsed_nanos = now.saturating_duration_since(previous_deadline).as_nanos();
    let intervals_to_advance = elapsed_nanos
        .checked_div(interval_nanos)
        .unwrap_or_default()
        .saturating_add(1);
    let advance_intervals = u32::try_from(intervals_to_advance).unwrap_or(u32::MAX);
    let advance = interval.saturating_mul(advance_intervals);

    previous_deadline
        .checked_add(advance)
        .filter(|deadline| *deadline > now)
        .or_else(|| now.checked_add(interval))
        .unwrap_or(now)
}

#[cfg(not(windows))]
pub(crate) fn coarse_sleep_deadline(deadline: Instant, now: Instant) -> Option<Instant> {
    deadline
        .checked_sub(PRECISE_WAKE_GUARD)
        .filter(|coarse_deadline| *coarse_deadline > now)
}

#[cfg(windows)]
pub(crate) async fn wait_until_deadline(deadline: Instant) {
    spin_sleep::sleep_until(deadline);
}

#[cfg(not(windows))]
pub(crate) async fn wait_until_deadline(deadline: Instant) {
    let now = Instant::now();
    if let Some(coarse_deadline) = coarse_sleep_deadline(deadline, now) {
        tokio::time::sleep_until(tokio::time::Instant::from_std(coarse_deadline)).await;
    }

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }

        if deadline.duration_since(now) > PRECISE_WAKE_SPIN_THRESHOLD {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{FrameDeadline, advance_deadline};

    #[test]
    fn render_deadlines_stay_within_one_nanosecond_for_an_hour() {
        let start = Instant::now();
        for fps in [10, 20, 30, 45, 59, 60] {
            let mut deadline = FrameDeadline::new(start);
            for frame in 1..=fps * 3600 {
                deadline = deadline.next(fps, deadline.at);
                let actual = (deadline.at - start).as_nanos() * u128::from(fps);
                let due = u128::from(frame) * 1_000_000_000;
                assert!(
                    (due..due + u128::from(fps)).contains(&actual),
                    "{fps} Hz, frame {frame}"
                );
            }
            assert_eq!(deadline.at, start + Duration::from_hours(1));
        }
    }

    #[test]
    fn render_deadlines_skip_missed_frames_and_rebase_on_rate_changes() {
        let mut deadline = FrameDeadline::new(Instant::now());
        for fps in [60, 45, 30, 20, 10, 59] {
            let start = deadline.at;
            deadline = deadline.next(fps, start);
            let hour = start + Duration::from_hours(1);
            let just_before = hour
                .checked_sub(Duration::from_nanos(1))
                .expect("inside the hour");
            assert_eq!(deadline.next(fps, just_before).at, hour);
            let interval = deadline.at - start;
            deadline = deadline.next(fps, hour);
            assert_eq!(deadline.at, hour + interval);
        }
    }

    #[test]
    fn advance_deadline_preserves_phase_when_scheduler_wakes_late() {
        let start = Instant::now();
        let late_now = start + Duration::from_millis(18);

        let next = advance_deadline(start, Duration::from_millis(16), late_now);

        assert_eq!(next, start + Duration::from_millis(32));
    }

    #[test]
    fn advance_deadline_keeps_regular_cadence_when_on_time() {
        let start = Instant::now();
        let now = start + Duration::from_millis(8);

        let next = advance_deadline(start, Duration::from_millis(16), now);

        assert_eq!(next, start + Duration::from_millis(16));
    }

    #[test]
    fn advance_deadline_skips_missed_intervals_without_bursting() {
        let start = Instant::now();
        let late_now = start + Duration::from_millis(51);

        let next = advance_deadline(start, Duration::from_millis(16), late_now);

        assert_eq!(next, start + Duration::from_millis(64));
    }

    #[test]
    #[cfg(not(windows))]
    fn coarse_sleep_deadline_uses_guard_band_when_there_is_headroom() {
        use super::{PRECISE_WAKE_GUARD, coarse_sleep_deadline};

        let now = Instant::now();
        let deadline = now + Duration::from_millis(16);

        let coarse = coarse_sleep_deadline(deadline, now).expect("guard band should apply");

        assert_eq!(
            coarse,
            deadline
                .checked_sub(PRECISE_WAKE_GUARD)
                .expect("guard band should fit within deadline")
        );
    }

    #[test]
    #[cfg(not(windows))]
    fn coarse_sleep_deadline_skips_sleep_when_deadline_is_inside_guard_band() {
        use super::{PRECISE_WAKE_GUARD, coarse_sleep_deadline};

        let now = Instant::now();
        let deadline = now + PRECISE_WAKE_GUARD / 2;

        assert!(coarse_sleep_deadline(deadline, now).is_none());
    }
}
