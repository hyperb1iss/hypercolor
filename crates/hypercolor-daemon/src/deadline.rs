use std::time::{Duration, Instant};

#[cfg(not(windows))]
use hypercolor_linux_session::DeadlineTimer;

/// How far ahead of a deadline a wait on the runtime's millisecond timer
/// ends, so its rounding never carries the wake past the deadline.
#[cfg(not(windows))]
pub(crate) const PRECISE_WAKE_GUARD: Duration = Duration::from_millis(1);
/// How far ahead of a deadline a wait on the kernel's deadline timer ends,
/// so the wake that follows its expiry still lands before the deadline.
#[cfg(not(windows))]
pub(crate) const DEADLINE_TIMER_GUARD: Duration = Duration::from_micros(200);
#[cfg(not(windows))]
const PRECISE_WAKE_SPIN_THRESHOLD: Duration = Duration::from_micros(150);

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

/// Waits out the render loop's frame deadlines.
#[derive(Debug)]
pub(crate) struct DeadlineWaiter {
    /// The kernel's deadline timer, where the platform has one. Without it
    /// a wait sleeps on the runtime's timer and spins the guard band.
    #[cfg(not(windows))]
    timer: Option<DeadlineTimer>,
}

impl DeadlineWaiter {
    /// Must run inside the tokio runtime whose tasks will wait.
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(not(windows))]
            timer: DeadlineTimer::new(),
        }
    }

    #[cfg(windows)]
    pub(crate) async fn wait_until(&mut self, deadline: Instant) {
        spin_sleep::sleep_until(deadline);
    }

    #[cfg(not(windows))]
    pub(crate) async fn wait_until(&mut self, deadline: Instant) {
        if !self.sleep_on_timer(deadline).await
            && let Some(coarse_deadline) = coarse_sleep_deadline(deadline, Instant::now())
        {
            tokio::time::sleep_until(tokio::time::Instant::from_std(coarse_deadline)).await;
        }
        spin_until(deadline);
    }

    /// Sleep on the kernel's deadline timer until just short of `deadline`.
    /// False when there is no timer to sleep on.
    #[cfg(not(windows))]
    async fn sleep_on_timer(&mut self, deadline: Instant) -> bool {
        let Some(timer) = self.timer.as_mut() else {
            return false;
        };
        let Some(wake) = deadline
            .checked_sub(DEADLINE_TIMER_GUARD)
            .filter(|wake| *wake > Instant::now())
        else {
            return true;
        };
        match timer.sleep_until(wake).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the kernel deadline timer failed; frames wait on the runtime timer from now on"
                );
                self.timer = None;
                false
            }
        }
    }
}

#[cfg(not(windows))]
fn spin_until(deadline: Instant) {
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

    use super::advance_deadline;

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

    #[tokio::test]
    async fn deadline_waiter_never_wakes_before_the_deadline() {
        let mut waiter = super::DeadlineWaiter::new();
        for millis in [0, 1, 3, 7] {
            let deadline = Instant::now() + Duration::from_millis(millis);
            waiter.wait_until(deadline).await;
            assert!(Instant::now() >= deadline);
        }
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
