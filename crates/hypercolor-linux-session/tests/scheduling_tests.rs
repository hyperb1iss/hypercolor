//! CPU scheduling correction: the decision over fake threads, and on
//! glibc Linux the real startup hook in child processes that start in the
//! batch and idle classes with a second thread already running.

use std::io;

use hypercolor_linux_session::{SchedulingCalls, correct_cpu_scheduling_with};
use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    EnterNormalClass,
    SetNice(i32),
}

/// A thread whose scheduling lives in memory and records every change the
/// correction attempts.
struct FakeThread {
    scheduling: CpuScheduling,
    nice_limit: Option<u64>,
    refuse_class: bool,
    refuse_nice: bool,
    /// Exits before it can be read.
    exited: bool,
    /// Exits while its class is being changed.
    exits_on_change: bool,
    attempts: Vec<Attempt>,
}

impl FakeThread {
    fn new(class: CpuSchedulingClass, nice: i32) -> Self {
        Self {
            scheduling: CpuScheduling { class, nice },
            nice_limit: Some(0),
            refuse_class: false,
            refuse_nice: false,
            exited: false,
            exits_on_change: false,
            attempts: Vec::new(),
        }
    }

    fn exited(mut self) -> Self {
        self.exited = true;
        self
    }

    fn exiting_on_change(mut self) -> Self {
        self.exits_on_change = true;
        self
    }

    fn with_nice_limit(mut self, limit: Option<u64>) -> Self {
        self.nice_limit = limit;
        self
    }

    fn refusing_class(mut self) -> Self {
        self.refuse_class = true;
        self
    }

    fn refusing_nice(mut self) -> Self {
        self.refuse_nice = true;
        self
    }
}

impl SchedulingCalls for FakeThread {
    fn read(&self) -> io::Result<CpuScheduling> {
        if self.exited {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        Ok(self.scheduling)
    }

    fn nice_limit(&self) -> Option<u64> {
        self.nice_limit
    }

    fn enter_normal_class(&mut self) -> io::Result<()> {
        self.attempts.push(Attempt::EnterNormalClass);
        if self.exits_on_change {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        if self.refuse_class {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.scheduling.class = CpuSchedulingClass::Normal;
        Ok(())
    }

    fn set_nice(&mut self, nice: i32) -> io::Result<()> {
        self.attempts.push(Attempt::SetNice(nice));
        if self.refuse_nice {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.scheduling.nice = nice;
        Ok(())
    }
}

/// A thread whose reads fail with one kind of error.
struct UnreadableThread(io::ErrorKind);

impl SchedulingCalls for UnreadableThread {
    fn read(&self) -> io::Result<CpuScheduling> {
        Err(io::Error::from(self.0))
    }

    fn nice_limit(&self) -> Option<u64> {
        None
    }

    fn enter_normal_class(&mut self) -> io::Result<()> {
        panic!("an unreadable thread is never changed");
    }

    fn set_nice(&mut self, _nice: i32) -> io::Result<()> {
        panic!("an unreadable thread is never changed");
    }
}

const fn scheduling(class: CpuSchedulingClass, nice: i32) -> CpuScheduling {
    CpuScheduling { class, nice }
}

/// A process whose only thread is the calling one.
fn alone() -> io::Result<Vec<FakeThread>> {
    Ok(Vec::new())
}

#[test]
fn idle_and_batch_threads_move_to_the_normal_class() {
    for class in [CpuSchedulingClass::Idle, CpuSchedulingClass::Batch] {
        let mut thread = FakeThread::new(class, 0);
        let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

        assert_eq!(thread.attempts, [Attempt::EnterNormalClass], "{class}");
        assert_eq!(correction.started, scheduling(class, 0));
        assert_eq!(
            correction.current,
            scheduling(CpuSchedulingClass::Normal, 0)
        );
        assert_eq!(correction.class_refusal, None);
        assert_eq!(correction.nice_refusal, None);
    }
}

#[test]
fn normal_realtime_and_unknown_classes_are_left_alone() {
    for class in [
        CpuSchedulingClass::Normal,
        CpuSchedulingClass::Realtime,
        CpuSchedulingClass::Unknown,
    ] {
        let mut thread = FakeThread::new(class, 0);
        let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

        assert!(thread.attempts.is_empty(), "{class}: {:?}", thread.attempts);
        assert_eq!(correction.started, correction.current);
        assert_eq!(correction.class_refusal, None);
    }
}

#[test]
fn a_refused_class_change_is_reported_and_the_thread_stays_idle() {
    let mut thread = FakeThread::new(CpuSchedulingClass::Idle, 0).refusing_class();
    let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

    assert_eq!(thread.attempts, [Attempt::EnterNormalClass]);
    assert_eq!(correction.current.class, CpuSchedulingClass::Idle);
    assert!(
        correction
            .class_refusal
            .as_deref()
            .is_some_and(|refusal| refusal.contains("permission denied")),
        "{:?}",
        correction.class_refusal
    );
}

#[test]
fn a_positive_nice_is_left_alone_when_the_limit_allows_no_lowering() {
    // The usual default RLIMIT_NICE of 0 permits no reduction at all.
    let mut thread = FakeThread::new(CpuSchedulingClass::Normal, 5).with_nice_limit(Some(0));
    let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

    assert!(thread.attempts.is_empty(), "{:?}", thread.attempts);
    assert_eq!(correction.started.nice, 5);
    assert_eq!(correction.current.nice, 5);
    assert_eq!(correction.nice_refusal, None);
}

#[test]
fn a_positive_nice_is_lowered_to_zero_when_the_limit_allows_it() {
    for limit in [Some(20), Some(31), None] {
        let mut thread = FakeThread::new(CpuSchedulingClass::Idle, 5).with_nice_limit(limit);
        let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

        assert_eq!(
            thread.attempts,
            [Attempt::EnterNormalClass, Attempt::SetNice(0)],
            "limit {limit:?}"
        );
        assert_eq!(
            correction.current,
            scheduling(CpuSchedulingClass::Normal, 0)
        );
    }
}

#[test]
fn a_positive_nice_is_lowered_only_as_far_as_the_limit_allows() {
    // A limit of 15 permits nice values down to 20 - 15 = 5.
    let mut thread = FakeThread::new(CpuSchedulingClass::Normal, 10).with_nice_limit(Some(15));
    let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

    assert_eq!(thread.attempts, [Attempt::SetNice(5)]);
    assert_eq!(correction.current.nice, 5);

    // A nice value already at the limit's floor is not touched.
    let mut thread = FakeThread::new(CpuSchedulingClass::Normal, 5).with_nice_limit(Some(15));
    correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");
    assert!(thread.attempts.is_empty(), "{:?}", thread.attempts);
}

#[test]
fn zero_and_negative_nice_values_are_never_raised_or_lowered() {
    for nice in [0, -5] {
        let mut thread = FakeThread::new(CpuSchedulingClass::Normal, nice).with_nice_limit(None);
        let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

        assert!(
            thread.attempts.is_empty(),
            "nice {nice}: {:?}",
            thread.attempts
        );
        assert_eq!(correction.current.nice, nice);
    }
}

#[test]
fn a_refused_nice_change_is_reported_without_undoing_the_class_change() {
    let mut thread = FakeThread::new(CpuSchedulingClass::Batch, 3)
        .with_nice_limit(Some(20))
        .refusing_nice();
    let correction = correct_cpu_scheduling_with(&mut thread, alone).expect("fake reads");

    assert_eq!(
        thread.attempts,
        [Attempt::EnterNormalClass, Attempt::SetNice(0)]
    );
    assert_eq!(
        correction.current,
        scheduling(CpuSchedulingClass::Normal, 3)
    );
    assert_eq!(correction.class_refusal, None);
    assert!(correction.nice_refusal.is_some());
}

#[test]
fn an_unreadable_thread_is_an_error_and_is_never_changed() {
    let error = correct_cpu_scheduling_with(
        &mut UnreadableThread(io::ErrorKind::PermissionDenied),
        unlisted,
    )
    .expect_err("an unreadable thread cannot be corrected");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn readings_exist_only_where_the_c_library_reports_classes() {
    // musl stubs sched_getscheduler with ENOSYS, so it reads nothing.
    let main = hypercolor_linux_session::cpu_scheduling();
    assert_eq!(
        main.is_some(),
        cfg!(all(target_os = "linux", not(target_env = "musl"))),
        "{main:?}"
    );
}

/// A process whose other threads must never be listed.
fn unlisted() -> io::Result<Vec<FakeThread>> {
    panic!("other threads are listed only after the calling thread reads");
}

#[test]
fn a_platform_that_cannot_report_classes_attempts_nothing() {
    // ENOSYS, as musl answers, reads as Unsupported.
    let error =
        correct_cpu_scheduling_with(&mut UnreadableThread(io::ErrorKind::Unsupported), unlisted)
            .expect_err("nothing to correct without a reading");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn existing_threads_get_the_same_correction_and_are_counted() {
    let mut calling = FakeThread::new(CpuSchedulingClass::Idle, 5).with_nice_limit(Some(20));
    let mut idle = FakeThread::new(CpuSchedulingClass::Idle, 5).with_nice_limit(Some(20));
    let mut batch = FakeThread::new(CpuSchedulingClass::Batch, 0);
    let mut normal = FakeThread::new(CpuSchedulingClass::Normal, 0);
    let correction = correct_cpu_scheduling_with(&mut calling, || {
        Ok(vec![&mut idle, &mut batch, &mut normal])
    })
    .expect("fake reads");

    assert_eq!(
        calling.attempts,
        [Attempt::EnterNormalClass, Attempt::SetNice(0)]
    );
    assert_eq!(
        idle.attempts,
        [Attempt::EnterNormalClass, Attempt::SetNice(0)]
    );
    assert_eq!(idle.scheduling, scheduling(CpuSchedulingClass::Normal, 0));
    assert_eq!(batch.attempts, [Attempt::EnterNormalClass]);
    assert_eq!(batch.scheduling.class, CpuSchedulingClass::Normal);
    assert!(normal.attempts.is_empty(), "{:?}", normal.attempts);
    assert_eq!(correction.other_threads_corrected, 2);
    assert_eq!(correction.other_threads_refused, 0);
    assert_eq!(correction.other_threads_unlisted, None);
}

#[test]
fn refused_and_unreadable_threads_are_counted_as_refused() {
    let mut calling = FakeThread::new(CpuSchedulingClass::Idle, 0).refusing_class();
    let mut refusing = FakeThread::new(CpuSchedulingClass::Idle, 0).refusing_class();
    let mut unreadable = UnreadableThread(io::ErrorKind::PermissionDenied);
    let correction = correct_cpu_scheduling_with(&mut calling, || {
        Ok(vec![
            &mut refusing as &mut dyn SchedulingCalls,
            &mut unreadable,
        ])
    })
    .expect("fake reads");

    assert_eq!(refusing.attempts, [Attempt::EnterNormalClass]);
    assert_eq!(correction.other_threads_corrected, 0);
    assert_eq!(correction.other_threads_refused, 2);
    // Nothing is known about the class of a thread that cannot be read.
    assert_eq!(correction.other_threads_background, 1);
}

#[test]
fn a_thread_refused_only_its_nice_change_is_not_counted_as_background() {
    let mut calling = FakeThread::new(CpuSchedulingClass::Normal, 0);
    let mut normal = FakeThread::new(CpuSchedulingClass::Normal, 3)
        .with_nice_limit(None)
        .refusing_nice();
    let mut idle = FakeThread::new(CpuSchedulingClass::Idle, 3)
        .with_nice_limit(None)
        .refusing_nice();
    let correction = correct_cpu_scheduling_with(&mut calling, || Ok(vec![&mut normal, &mut idle]))
        .expect("fake reads");

    assert_eq!(normal.attempts, [Attempt::SetNice(0)]);
    assert_eq!(
        idle.attempts,
        [Attempt::EnterNormalClass, Attempt::SetNice(0)]
    );
    assert_eq!(idle.scheduling.class, CpuSchedulingClass::Normal);
    assert_eq!(correction.other_threads_refused, 2);
    assert_eq!(correction.other_threads_background, 0);
}

#[test]
fn a_thread_that_exits_mid_sweep_is_skipped_without_an_error() {
    let mut calling = FakeThread::new(CpuSchedulingClass::Batch, 0);
    let mut gone = FakeThread::new(CpuSchedulingClass::Idle, 0).exited();
    let mut exiting = FakeThread::new(CpuSchedulingClass::Idle, 0).exiting_on_change();
    let mut idle = FakeThread::new(CpuSchedulingClass::Idle, 0).with_nice_limit(None);
    let correction = correct_cpu_scheduling_with(&mut calling, || {
        Ok(vec![&mut gone, &mut exiting, &mut idle])
    })
    .expect("an exited thread is not an error");

    assert!(gone.attempts.is_empty(), "{:?}", gone.attempts);
    assert_eq!(exiting.attempts, [Attempt::EnterNormalClass]);
    assert_eq!(correction.current.class, CpuSchedulingClass::Normal);
    assert_eq!(correction.other_threads_corrected, 1);
    assert_eq!(correction.other_threads_refused, 0);
}

#[test]
fn a_failed_listing_is_reported_and_the_calling_thread_is_still_corrected() {
    let mut calling = FakeThread::new(CpuSchedulingClass::Idle, 0).with_nice_limit(None);
    let correction =
        correct_cpu_scheduling_with(&mut calling, || -> io::Result<Vec<FakeThread>> {
            Err(io::Error::new(io::ErrorKind::NotFound, "no /proc"))
        })
        .expect("fake reads");

    assert_eq!(correction.current.class, CpuSchedulingClass::Normal);
    assert_eq!(
        correction.other_threads_unlisted.as_deref(),
        Some("no /proc")
    );
    assert_eq!(correction.other_threads_corrected, 0);
}

/// Marks the child process the startup hook test spawns.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
const HOOK_CHILD_ENV: &str = "HYPERCOLOR_SCHEDULING_HOOK_CHILD";

/// Marks the report a hook child prints.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
const HOOK_REPORT: &str = "scheduling-hook-report:";

/// The child half of the startup hook test. An ordinary run returns at
/// once. Spawned with [`HOOK_CHILD_ENV`], it parks a second thread, runs
/// the real hook in its own process, which nothing else shares, and prints
/// what the hook saw and left behind on both threads.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
#[test]
fn startup_hook_child() {
    if std::env::var_os(HOOK_CHILD_ENV).is_none() {
        return;
    }
    // Spawned before the hook, like jemalloc's background thread, so it
    // starts in whatever class the process was launched in.
    let (wake, woken) = std::sync::mpsc::channel::<()>();
    let parked = std::thread::spawn(move || {
        woken
            .recv()
            .expect("the hook child wakes the parked thread");
        calling_thread_policy()
    });
    let correction = hypercolor_linux_session::correct_cpu_scheduling()
        .expect("Linux runs the startup hook")
        .expect("a process reads its own scheduling");
    wake.send(()).expect("the parked thread waits");
    let parked_policy = parked.join().expect("the parked thread reports");
    println!(
        "{HOOK_REPORT}{} {} {} {} {} {} {}",
        correction.started.class,
        correction.started.nice,
        correction.current.class,
        correction.class_refusal.is_some(),
        parked_policy == libc::SCHED_OTHER,
        correction.other_threads_corrected,
        correction.other_threads_refused,
    );
}

/// The calling thread's policy, without the reset-on-fork flag.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
fn calling_thread_policy() -> libc::c_int {
    // SAFETY: sched_getscheduler takes a task id by value, pid 0 names the
    // calling thread, and it reads no memory of this process.
    let policy = unsafe { libc::sched_getscheduler(0) };
    assert!(policy >= 0, "{}", io::Error::last_os_error());
    policy & !libc::SCHED_RESET_ON_FORK
}

/// What a hook child reported.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
#[derive(Debug)]
struct HookReport {
    started: String,
    started_nice: i32,
    current: String,
    refused: bool,
    /// Whether the thread parked before the hook ended in the normal class.
    parked_normal: bool,
    others_corrected: usize,
    others_refused: usize,
}

/// Run [`startup_hook_child`] in a new process that enters `policy` before
/// it execs, the way a daemon inherits its launcher's class. Returns `None`
/// when this runner may not enter `policy` itself.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
fn run_hook_child(policy: libc::c_int) -> Option<HookReport> {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let mut command = Command::new(std::env::current_exe().expect("test binary path"));
    command
        .args([
            "--exact",
            "startup_hook_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HOOK_CHILD_ENV, "1")
        .stdin(Stdio::null());
    // SAFETY: the closure runs in the forked child before exec and makes
    // one sched_setscheduler call, which is async-signal-safe, on the
    // child's own thread.
    unsafe {
        command.pre_exec(move || enter_class(policy));
    }
    let output = match command.output() {
        Ok(output) => output,
        Err(error) if error.raw_os_error() == Some(libc::EPERM) => {
            eprintln!("skipped policy {policy}: this runner may not enter it ({error})");
            return None;
        }
        Err(error) => panic!("hook child should spawn: {error}"),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "hook child failed: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // libtest prints the test's name on the same line, ahead of the report.
    let line = stdout
        .lines()
        .find_map(|line| line.split_once(HOOK_REPORT).map(|(_, report)| report))
        .unwrap_or_else(|| panic!("hook child printed no report: {stdout}"));
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [
        started,
        started_nice,
        current,
        refused,
        parked_normal,
        others_corrected,
        others_refused,
    ] = fields.as_slice()
    else {
        panic!("malformed hook report: {line}");
    };
    Some(HookReport {
        started: (*started).to_owned(),
        started_nice: started_nice.parse().expect("nice is an integer"),
        current: (*current).to_owned(),
        refused: refused.parse().expect("refusal is a bool"),
        parked_normal: parked_normal.parse().expect("parked class is a bool"),
        others_corrected: others_corrected.parse().expect("a count"),
        others_refused: others_refused.parse().expect("a count"),
    })
}

/// Move the calling thread to `policy`, at the static priority 0 that every
/// time-sharing class requires.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
fn enter_class(policy: libc::c_int) -> io::Result<()> {
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: `param` is an initialized sched_param that outlives the call,
    // the kernel only reads it, and pid 0 names the calling thread.
    if unsafe { libc::sched_setscheduler(0, policy, &param) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Each class is entered in a child process before it execs, and the hook
/// runs there with a second thread already parked, so nothing about the
/// class can reach this runner: the runner's own main thread is read
/// before and after to show it.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
#[test]
fn processes_started_in_the_batch_or_idle_class_leave_it_on_every_thread() {
    let runner_before = hypercolor_linux_session::cpu_scheduling().expect("runner reads");

    // Leaving batch for normal keeps the nice value, so it needs no
    // privilege at all.
    if let Some(report) = run_hook_child(libc::SCHED_BATCH) {
        assert_eq!(report.started, "batch", "{report:?}");
        assert_eq!(report.current, "normal", "{report:?}");
        assert!(!report.refused, "{report:?}");
        assert!(report.parked_normal, "{report:?}");
        assert!(report.others_corrected >= 1, "{report:?}");
        assert_eq!(report.others_refused, 0, "{report:?}");
    }

    // Leaving idle unprivileged needs RLIMIT_NICE to cover the nice value;
    // a privileged runner may leave regardless.
    if let Some(report) = run_hook_child(libc::SCHED_IDLE) {
        assert_eq!(report.started, "idle", "{report:?}");
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nice).current;
        let permitted = limit.is_none_or(|limit| {
            i64::try_from(limit).unwrap_or(i64::MAX) >= 20 - i64::from(report.started_nice)
        });
        if permitted {
            assert_eq!(report.current, "normal", "{report:?}");
            assert!(!report.refused, "{report:?}");
            assert!(report.parked_normal, "{report:?}");
            assert!(report.others_corrected >= 1, "{report:?}");
            assert_eq!(report.others_refused, 0, "{report:?}");
        } else {
            assert_eq!(report.current == "normal", !report.refused, "{report:?}");
            assert_eq!(report.parked_normal, !report.refused, "{report:?}");
        }
    }

    let runner_after = hypercolor_linux_session::cpu_scheduling().expect("runner reads");
    assert_eq!(runner_after, runner_before);
}
