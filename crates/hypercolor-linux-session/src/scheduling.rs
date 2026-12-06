//! CPU scheduling of the daemon process.
//!
//! A daemon launched from a shell in the idle or batch class inherits that
//! class on every thread, and its frames then wait behind anything else
//! that wants a core. On Linux the class and the nice value are per-thread
//! attributes that a new thread inherits from the thread that spawns it.
//! Some threads exist before `main` (jemalloc starts its background thread
//! at the first allocation), so [`correct_cpu_scheduling`] corrects the
//! calling thread and every thread that already exists, and runs before
//! the daemon starts its runtime so every later thread inherits the result.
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
///
/// An error of kind [`io::ErrorKind::NotFound`] means the thread has
/// exited, and one of kind [`io::ErrorKind::Unsupported`] from
/// [`read`](Self::read) means the platform cannot report classes at all.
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

impl<T: SchedulingCalls + ?Sized> SchedulingCalls for &mut T {
    fn read(&self) -> io::Result<CpuScheduling> {
        (**self).read()
    }

    fn nice_limit(&self) -> Option<u64> {
        (**self).nice_limit()
    }

    fn enter_normal_class(&mut self) -> io::Result<()> {
        (**self).enter_normal_class()
    }

    fn set_nice(&mut self, nice: i32) -> io::Result<()> {
        (**self).set_nice(nice)
    }
}

/// Move the calling thread and every other thread that already exists out
/// of the idle or batch class, and lower a positive nice value as far as
/// the process may without privileges.
///
/// The daemon's `process::run` calls it first thing, before it starts its
/// runtime, so every thread spawned afterwards inherits the result. An
/// embedder that starts the daemon without `process::run` must call it
/// itself at the same point. A refusal is reported in the correction,
/// never raised: the daemon runs either way.
///
/// Returns `None` off Linux. Returns the read error when the calling
/// thread's scheduling cannot be read; one of kind
/// [`io::ErrorKind::Unsupported`] means the C library cannot report
/// classes at all (musl stubs the calls), and nothing was attempted.
#[must_use]
pub fn correct_cpu_scheduling() -> Option<io::Result<CpuSchedulingCorrection>> {
    #[cfg(target_os = "linux")]
    {
        Some(correct_cpu_scheduling_with(
            &mut native::Thread::calling(),
            native::Thread::others,
        ))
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
/// privilege on it. The calling thread is read again afterwards, so
/// `current` reports what the kernel actually holds.
///
/// Once the calling thread is done, `other_threads` lists every other
/// thread that already exists, and each gets the same correction and is
/// counted. A thread that exits mid-sweep is skipped, and a listing that
/// fails is reported in the correction.
///
/// # Errors
///
/// Returns the error from reading the calling thread's scheduling, before
/// or after the correction. Nothing is attempted when the first read fails.
pub fn correct_cpu_scheduling_with<C, O>(
    calling: &mut C,
    other_threads: impl FnOnce() -> io::Result<Vec<O>>,
) -> io::Result<CpuSchedulingCorrection>
where
    C: SchedulingCalls,
    O: SchedulingCalls,
{
    let ThreadCorrection {
        started,
        current,
        class_refusal,
        nice_refusal,
    } = correct_thread(calling)?;
    let mut correction = CpuSchedulingCorrection {
        started,
        current,
        class_refusal: class_refusal.map(|error| error.to_string()),
        nice_refusal: nice_refusal.map(|error| error.to_string()),
        other_threads_corrected: 0,
        other_threads_refused: 0,
        other_threads_background: 0,
        other_threads_unlisted: None,
    };
    match other_threads() {
        Ok(threads) => {
            for mut thread in threads {
                match sweep_thread(&mut thread) {
                    Swept::Corrected => correction.other_threads_corrected += 1,
                    Swept::Refused { background } => {
                        correction.other_threads_refused += 1;
                        correction.other_threads_background += usize::from(background);
                    }
                    Swept::Unchanged | Swept::Gone => {}
                }
            }
        }
        Err(error) => correction.other_threads_unlisted = Some(error.to_string()),
    }
    Ok(correction)
}

/// One thread's correction, refusals still carrying their kind.
struct ThreadCorrection {
    started: CpuScheduling,
    current: CpuScheduling,
    class_refusal: Option<io::Error>,
    nice_refusal: Option<io::Error>,
}

fn correct_thread(calls: &mut impl SchedulingCalls) -> io::Result<ThreadCorrection> {
    let started = calls.read()?;
    let class_refusal = if started.class.is_background() {
        calls.enter_normal_class().err()
    } else {
        None
    };
    let nice_refusal = lower_positive_nice(calls, started.nice);
    let current = calls.read()?;
    Ok(ThreadCorrection {
        started,
        current,
        class_refusal,
        nice_refusal,
    })
}

/// What the sweep did to one other thread.
enum Swept {
    Unchanged,
    Corrected,
    Refused {
        /// Whether the thread is still in an idle or batch class.
        background: bool,
    },
    Gone,
}

fn sweep_thread(calls: &mut impl SchedulingCalls) -> Swept {
    let correction = match correct_thread(calls) {
        Ok(correction) => correction,
        Err(error) if exited(&error) => return Swept::Gone,
        Err(_) => return Swept::Refused { background: false },
    };
    let refusals = [
        correction.class_refusal.as_ref(),
        correction.nice_refusal.as_ref(),
    ];
    if refusals.into_iter().flatten().any(exited) {
        Swept::Gone
    } else if refusals.iter().any(Option::is_some) {
        Swept::Refused {
            background: correction.current.class.is_background(),
        }
    } else if correction.current == correction.started {
        Swept::Unchanged
    } else {
        Swept::Corrected
    }
}

fn exited(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

fn lower_positive_nice(calls: &mut impl SchedulingCalls, nice: i32) -> Option<io::Error> {
    let target = lowest_unprivileged_nice(calls.nice_limit()).max(DEFAULT_NICE);
    if target >= nice {
        return None;
    }
    calls.set_nice(target).err()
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
    //! libc. The nice value and its limit go through rustix. A thread that
    //! has exited answers `ESRCH`, which every call reports as
    //! [`io::ErrorKind::NotFound`].

    use std::io;

    use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingClass};
    use rustix::process::{
        Pid, Resource, getpid, getpriority_process, getrlimit, setpriority_process,
    };

    use super::SchedulingCalls;

    /// Where the kernel lists every thread of this process.
    const TASK_DIR: &str = "/proc/self/task";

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

        /// Every other thread of this process, as the kernel lists them now.
        pub(super) fn others() -> io::Result<Vec<Self>> {
            let calling = rustix::thread::gettid();
            let mut threads = Vec::new();
            for entry in std::fs::read_dir(TASK_DIR)? {
                let Some(tid) = entry?
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse().ok())
                    .and_then(Pid::from_raw)
                else {
                    continue;
                };
                if tid != calling {
                    threads.push(Self { pid: Some(tid) });
                }
            }
            Ok(threads)
        }

        /// The raw policy, including the reset-on-fork flag.
        fn policy(&self) -> io::Result<libc::c_int> {
            // SAFETY: sched_getscheduler takes a task id by value, returns
            // an integer, and reads no memory of this process.
            let policy = unsafe { libc::sched_getscheduler(Pid::as_raw(self.pid)) };
            if policy < 0 {
                Err(exited_as_not_found(io::Error::last_os_error()))
            } else {
                Ok(policy)
            }
        }
    }

    fn exited_as_not_found(error: io::Error) -> io::Error {
        if error.raw_os_error() == Some(libc::ESRCH) {
            io::Error::new(io::ErrorKind::NotFound, error)
        } else {
            error
        }
    }

    impl SchedulingCalls for Thread {
        fn read(&self) -> io::Result<CpuScheduling> {
            Ok(CpuScheduling {
                class: class_of(self.policy()?),
                nice: getpriority_process(self.pid)
                    .map_err(|errno| exited_as_not_found(errno.into()))?,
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
                Err(exited_as_not_found(io::Error::last_os_error()))
            }
        }

        fn set_nice(&mut self, nice: i32) -> io::Result<()> {
            setpriority_process(self.pid, nice).map_err(|errno| exited_as_not_found(errno.into()))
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
