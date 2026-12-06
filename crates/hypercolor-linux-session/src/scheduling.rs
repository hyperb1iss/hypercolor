//! CPU scheduling of the daemon process.
//!
//! A daemon launched from a shell in the idle or batch class inherits that
//! class on every thread, and its frames then wait behind anything else
//! that wants a core. On Linux the class and the nice value are per-thread
//! attributes that a new thread inherits from the thread that spawns it,
//! so [`correct_cpu_scheduling`] runs once on the main thread before any
//! other thread exists and every later thread starts corrected.
//!
//! The decision lives in [`correct_cpu_scheduling_with`] over the
//! [`SchedulingCalls`] seam, so it can be exercised without touching the
//! scheduling of the process that runs it. Off Linux every reading reports
//! nothing.

use std::io;

use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingCorrection};

/// The nice value a positive one is lowered toward: the normal default.
const DEFAULT_NICE: i32 = 0;

/// The most favored nice value the kernel accepts.
const MIN_NICE: i32 = -20;

/// The kernel lets an unprivileged thread set nice `n` only when
/// `20 - n` is within its soft `RLIMIT_NICE`.
const NICE_RLIMIT_BASE: i64 = 20;

/// The scheduling calls the correction makes on one thread.
pub trait SchedulingCalls {
    /// Read the thread's class and nice value.
    ///
    /// # Errors
    ///
    /// Returns the kernel's error when the thread cannot be read.
    fn read(&self) -> io::Result<CpuScheduling>;

    /// The soft `RLIMIT_NICE`, or `None` when it is unlimited.
    fn nice_limit(&self) -> Option<u64>;

    /// Move the thread to the normal class, keeping its nice value.
    ///
    /// # Errors
    ///
    /// Returns the kernel's refusal.
    fn enter_normal_class(&mut self) -> io::Result<()>;

    /// Set the thread's nice value.
    ///
    /// # Errors
    ///
    /// Returns the kernel's refusal.
    fn set_nice(&mut self, nice: i32) -> io::Result<()>;
}

/// Move the calling thread out of the idle or batch class, and lower a
/// positive nice value as far as the process may without privileges.
///
/// Call it on the main thread before any other thread exists, so every
/// thread spawned afterwards inherits the result. A refusal is reported in
/// the correction, never raised: the daemon runs either way. Returns `None`
/// off Linux, and the read error when the thread's scheduling cannot be
/// read.
#[must_use]
pub fn correct_cpu_scheduling() -> Option<io::Result<CpuSchedulingCorrection>> {
    #[cfg(target_os = "linux")]
    {
        Some(correct_cpu_scheduling_with(&mut native::Thread::calling()))
    }

    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The scheduling of the process's main thread, which every other thread
/// inherited from. Returns `None` off Linux, or when it cannot be read.
#[must_use]
pub fn cpu_scheduling() -> Option<CpuScheduling> {
    #[cfg(target_os = "linux")]
    {
        native::Thread::main().read().ok()
    }

    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The decision behind [`correct_cpu_scheduling`], over any
/// [`SchedulingCalls`].
///
/// A thread in the idle or batch class is moved to the normal class; one in
/// the normal, real-time, or an unknown class is left alone. A positive nice
/// value is lowered toward 0, but only as far as `RLIMIT_NICE` lets an
/// unprivileged thread go, so a privileged daemon never spends its
/// privilege on it. The thread is read again afterwards, so `current`
/// reports what the kernel actually holds.
///
/// # Errors
///
/// Returns the error from reading the thread's scheduling, before or after
/// the correction.
pub fn correct_cpu_scheduling_with(
    calls: &mut impl SchedulingCalls,
) -> io::Result<CpuSchedulingCorrection> {
    let started = calls.read()?;
    let class_refusal = if started.class.is_background() {
        calls
            .enter_normal_class()
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    let nice_refusal = lower_positive_nice(calls, started.nice);
    let current = calls.read()?;
    Ok(CpuSchedulingCorrection {
        started,
        current,
        class_refusal,
        nice_refusal,
    })
}

fn lower_positive_nice(calls: &mut impl SchedulingCalls, nice: i32) -> Option<String> {
    let target = lowest_unprivileged_nice(calls.nice_limit()).max(DEFAULT_NICE);
    if target >= nice {
        return None;
    }
    calls.set_nice(target).err().map(|error| error.to_string())
}

/// The lowest nice value an unprivileged thread may set under the soft
/// `RLIMIT_NICE` `limit`. The usual default limit of 0 allows no lowering at
/// all, which this reports as 20, one past the least favored value.
fn lowest_unprivileged_nice(limit: Option<u64>) -> i32 {
    let Some(limit) = limit else {
        return MIN_NICE;
    };
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let floor = NICE_RLIMIT_BASE
        .saturating_sub(limit)
        .max(i64::from(MIN_NICE));
    i32::try_from(floor).unwrap_or(MIN_NICE)
}

#[cfg(target_os = "linux")]
mod native {
    //! Neither rustix nor nix wraps `sched_getscheduler` or
    //! `sched_setscheduler`, and thread-priority cannot change the class
    //! without also rewriting the nice value, so the class goes through
    //! libc. The nice value and its limit go through rustix.

    use std::io;

    use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingClass};
    use rustix::process::{
        Pid, Resource, getpid, getpriority_process, getrlimit, setpriority_process,
    };

    use super::SchedulingCalls;

    /// One thread of this process, reached through the kernel.
    pub(super) struct Thread {
        /// The thread's task id, or `None` for the calling thread.
        pid: Option<Pid>,
    }

    impl Thread {
        /// The thread making the calls.
        pub(super) const fn calling() -> Self {
            Self { pid: None }
        }

        /// The main thread, whose task id is the process id.
        pub(super) fn main() -> Self {
            Self {
                pid: Some(getpid()),
            }
        }

        /// The raw policy, including the reset-on-fork flag.
        fn policy(&self) -> io::Result<libc::c_int> {
            // SAFETY: sched_getscheduler takes a task id by value, returns
            // an integer, and reads no memory of this process.
            let policy = unsafe { libc::sched_getscheduler(Pid::as_raw(self.pid)) };
            if policy < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(policy)
            }
        }
    }

    impl SchedulingCalls for Thread {
        fn read(&self) -> io::Result<CpuScheduling> {
            Ok(CpuScheduling {
                class: class_of(self.policy()?),
                nice: getpriority_process(self.pid)?,
            })
        }

        fn nice_limit(&self) -> Option<u64> {
            getrlimit(Resource::Nice).current
        }

        fn enter_normal_class(&mut self) -> io::Result<()> {
            // An unprivileged thread may not clear reset-on-fork, so a
            // thread that carries it keeps it.
            let reset_on_fork = self.policy()? & libc::SCHED_RESET_ON_FORK;
            // The normal class runs only at static priority 0.
            let param = libc::sched_param { sched_priority: 0 };
            // SAFETY: `param` is an initialized sched_param that outlives
            // the call, and the kernel only reads it.
            let result = unsafe {
                libc::sched_setscheduler(
                    Pid::as_raw(self.pid),
                    libc::SCHED_OTHER | reset_on_fork,
                    &param,
                )
            };
            if result == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }

        fn set_nice(&mut self, nice: i32) -> io::Result<()> {
            Ok(setpriority_process(self.pid, nice)?)
        }
    }

    fn class_of(policy: libc::c_int) -> CpuSchedulingClass {
        match policy & !libc::SCHED_RESET_ON_FORK {
            libc::SCHED_OTHER => CpuSchedulingClass::Normal,
            libc::SCHED_BATCH => CpuSchedulingClass::Batch,
            libc::SCHED_IDLE => CpuSchedulingClass::Idle,
            libc::SCHED_FIFO | libc::SCHED_RR | libc::SCHED_DEADLINE => {
                CpuSchedulingClass::Realtime
            }
            _ => CpuSchedulingClass::Unknown,
        }
    }
}
