//! A deadline timer the kernel fires at the instant it was asked for.
//!
//! tokio's timer wheel rounds a sleep up to its next millisecond tick and
//! parks its driver in whole milliseconds, so a wait on it can end most of
//! a millisecond after its deadline. On Linux this timer is a `timerfd`
//! armed with an absolute `CLOCK_MONOTONIC` expiry on the kernel's
//! high-resolution timers, and the tokio reactor wakes the waiting task as
//! soon as the kernel fires it. Off Linux there is none, and callers keep
//! their own wait.

use std::io;
use std::time::Instant;

/// A one-shot deadline timer on the current tokio runtime.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct DeadlineTimer {
    fd: tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>,
}

/// A one-shot deadline timer, which no platform but Linux has: there is
/// never one to hold.
#[cfg(not(target_os = "linux"))]
#[derive(Debug)]
pub struct DeadlineTimer {
    _none: (),
}

#[cfg(target_os = "linux")]
impl DeadlineTimer {
    /// A timer watched by the current tokio runtime, or `None` when the
    /// kernel or the runtime cannot provide one.
    ///
    /// Must run inside a tokio runtime with I/O enabled.
    #[must_use]
    pub fn new() -> Option<Self> {
        use rustix::time::{TimerfdClockId, TimerfdFlags, timerfd_create};

        let fd = timerfd_create(
            TimerfdClockId::Monotonic,
            TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC,
        )
        .ok()?;
        tokio::io::unix::AsyncFd::with_interest(fd, tokio::io::Interest::READABLE)
            .ok()
            .map(|fd| Self { fd })
    }

    /// Wait until `deadline`, returning at once for one already past.
    ///
    /// Arming the timer replaces whatever an earlier, abandoned wait left
    /// armed, so a wait dropped before its deadline costs nothing later.
    pub async fn sleep_until(&mut self, deadline: Instant) -> io::Result<()> {
        use rustix::io::Errno;
        use rustix::time::{
            ClockId, Itimerspec, Timespec, TimerfdTimerFlags, clock_gettime, timerfd_settime,
        };

        let Some(remaining) = deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
        else {
            return Ok(());
        };
        // `Instant` reads CLOCK_MONOTONIC on Linux, so the deadline carries
        // over as its distance from a reading of that clock taken now.
        let expiry = Timespec::try_from(remaining)
            .ok()
            .and_then(|remaining| clock_gettime(ClockId::Monotonic).checked_add(remaining))
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let once = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: expiry,
        };
        timerfd_settime(self.fd.get_ref(), TimerfdTimerFlags::ABSTIME, &once)?;

        loop {
            let mut ready = self.fd.readable().await?;
            let mut expirations = [0_u8; 8];
            match rustix::io::read(ready.get_inner(), &mut expirations) {
                Ok(_) => return Ok(()),
                // Readiness left over from an earlier expiry: rearming
                // cleared its count, so wait for the new one.
                Err(Errno::AGAIN) => ready.clear_ready(),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl DeadlineTimer {
    /// There is no timer here: always `None`.
    #[must_use]
    pub fn new() -> Option<Self> {
        None
    }

    /// Never called: there is no timer to wait on.
    pub fn sleep_until(
        &mut self,
        _deadline: Instant,
    ) -> impl std::future::Future<Output = io::Result<()>> {
        std::future::ready(Ok(()))
    }
}
