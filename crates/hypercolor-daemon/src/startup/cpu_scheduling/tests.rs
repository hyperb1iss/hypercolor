//! From a starting class and nice value, through the platform decision on
//! fake threads, to what is attempted and what the daemon logs.

use std::io;
use std::sync::{Arc, Mutex};

use hypercolor_linux_session::{SchedulingCalls, correct_cpu_scheduling_with};
use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingClass};
use tracing_subscriber::fmt::writer::MakeWriter;

use super::{CpuSchedulingReport, log_startup, report};

/// The remedy every warning ends on, for a thread at nice 0.
const REMEDY: &str = "; frame pacing will suffer whenever other work wants the CPU. Start it \
                      from a normal-class session such as the systemd user unit or \
                      `systemd-run --user`, or raise RLIMIT_NICE to at least 20";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    EnterNormalClass,
    SetNice(i32),
}

/// A thread whose scheduling lives in memory and records every change the
/// decision attempts.
#[derive(Clone)]
struct FakeThread {
    scheduling: CpuScheduling,
    nice_limit: Option<u64>,
    refuse_class: bool,
    refuse_nice: bool,
    attempts: Vec<Attempt>,
}

impl SchedulingCalls for FakeThread {
    fn read(&self) -> io::Result<CpuScheduling> {
        Ok(self.scheduling)
    }

    fn nice_limit(&self) -> Option<u64> {
        self.nice_limit
    }

    fn enter_normal_class(&mut self) -> io::Result<()> {
        self.attempts.push(Attempt::EnterNormalClass);
        if self.refuse_class {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Operation not permitted",
            ));
        }
        self.scheduling.class = CpuSchedulingClass::Normal;
        Ok(())
    }

    fn set_nice(&mut self, nice: i32) -> io::Result<()> {
        self.attempts.push(Attempt::SetNice(nice));
        if self.refuse_nice {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Permission denied",
            ));
        }
        self.scheduling.nice = nice;
        Ok(())
    }
}

struct Case {
    class: CpuSchedulingClass,
    nice: i32,
    nice_limit: Option<u64>,
    refuse_class: bool,
    refuse_nice: bool,
    /// Threads that already exist beside the calling one, launched in the
    /// same class at the same nice value.
    other_threads: usize,
    others_refuse_class: bool,
    others_refuse_nice: bool,
    unlisted: bool,
}

impl Case {
    const fn new(class: CpuSchedulingClass, nice: i32) -> Self {
        Self {
            class,
            nice,
            // The usual default: no lowering at all.
            nice_limit: Some(0),
            refuse_class: false,
            refuse_nice: false,
            other_threads: 0,
            others_refuse_class: false,
            others_refuse_nice: false,
            unlisted: false,
        }
    }

    const fn other_threads(mut self, count: usize) -> Self {
        self.other_threads = count;
        self
    }

    const fn others_refusing_class(mut self) -> Self {
        self.others_refuse_class = true;
        self
    }

    const fn others_refusing_nice(mut self) -> Self {
        self.others_refuse_nice = true;
        self
    }

    const fn unlisted(mut self) -> Self {
        self.unlisted = true;
        self
    }

    const fn nice_limit(mut self, limit: Option<u64>) -> Self {
        self.nice_limit = limit;
        self
    }

    const fn refusing_class(mut self) -> Self {
        self.refuse_class = true;
        self
    }

    const fn refusing_nice(mut self) -> Self {
        self.refuse_nice = true;
        self
    }

    /// Run the decision on fake threads, then the daemon's report on it.
    fn run(self) -> (Vec<Attempt>, CpuSchedulingReport, CpuScheduling) {
        let mut thread = FakeThread {
            scheduling: CpuScheduling {
                class: self.class,
                nice: self.nice,
            },
            nice_limit: self.nice_limit,
            refuse_class: self.refuse_class,
            refuse_nice: self.refuse_nice,
            attempts: Vec::new(),
        };
        let other = FakeThread {
            refuse_class: self.others_refuse_class,
            refuse_nice: self.others_refuse_nice,
            ..thread.clone()
        };
        let others = vec![other; self.other_threads];
        let unlisted = self.unlisted;
        let correction = correct_cpu_scheduling_with(&mut thread, move || {
            if unlisted {
                Err(io::Error::new(io::ErrorKind::NotFound, "no /proc"))
            } else {
                Ok(others)
            }
        })
        .expect("a fake thread reads");
        (thread.attempts, report(&correction), correction.current)
    }
}

#[test]
fn a_normal_daemon_is_left_alone_and_says_so() {
    let (attempts, report, current) = Case::new(CpuSchedulingClass::Normal, 0)
        .other_threads(1)
        .run();

    assert!(attempts.is_empty(), "{attempts:?}");
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the normal class, running in the normal class"
    );
    assert_eq!(report.warning, None);
    assert_eq!(current.class, CpuSchedulingClass::Normal);
}

#[test]
fn an_idle_or_batch_daemon_moves_every_thread_to_the_normal_class_without_a_warning() {
    for class in [CpuSchedulingClass::Idle, CpuSchedulingClass::Batch] {
        let (attempts, report, current) = Case::new(class, 0)
            .nice_limit(Some(31))
            .other_threads(2)
            .run();

        assert_eq!(attempts, [Attempt::EnterNormalClass], "{class}");
        assert_eq!(
            report.summary,
            format!(
                "CPU scheduling: started in the {class} class, running in the normal class; \
                 other threads: 2 corrected, 0 refused"
            )
        );
        assert_eq!(report.warning, None, "{class}");
        assert_eq!(current.class, CpuSchedulingClass::Normal);
    }
}

#[test]
fn a_refused_move_warns_once_that_frame_pacing_will_suffer() {
    let (attempts, report, current) = Case::new(CpuSchedulingClass::Idle, 0)
        .refusing_class()
        .other_threads(1)
        .others_refusing_class()
        .run();

    assert_eq!(attempts, [Attempt::EnterNormalClass]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the idle class, running in the idle class; other threads: \
         0 corrected, 1 refused"
    );
    assert_eq!(
        report.warning,
        Some(format!(
            "Daemon is running in the idle CPU scheduling class because the kernel refused \
             to move it to the normal class (Operation not permitted){REMEDY}"
        ))
    );
    assert_eq!(current.class, CpuSchedulingClass::Idle);
}

#[test]
fn a_positive_nice_is_named_and_kept_when_lowering_it_needs_privilege() {
    let (attempts, report, current) = Case::new(CpuSchedulingClass::Batch, 5).run();

    assert_eq!(attempts, [Attempt::EnterNormalClass]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the batch class at nice 5, running in the normal class \
         at nice 5 (lowering nice needs privilege)"
    );
    assert_eq!(report.warning, None);
    assert_eq!(current.nice, 5);
}

#[test]
fn a_positive_nice_is_lowered_as_far_as_the_limit_allows() {
    let (attempts, report, _) = Case::new(CpuSchedulingClass::Idle, 5)
        .nice_limit(Some(20))
        .run();
    assert_eq!(attempts, [Attempt::EnterNormalClass, Attempt::SetNice(0)]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the idle class at nice 5, running in the normal class \
         at nice 0"
    );

    // A limit of 15 allows nice values down to 20 - 15 = 5.
    let (attempts, report, _) = Case::new(CpuSchedulingClass::Normal, 10)
        .nice_limit(Some(15))
        .run();
    assert_eq!(attempts, [Attempt::SetNice(5)]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the normal class at nice 10, running in the normal class \
         at nice 5 (lowering nice further needs privilege)"
    );
}

#[test]
fn a_refused_nice_change_is_named_in_the_summary() {
    let (attempts, report, _) = Case::new(CpuSchedulingClass::Normal, 3)
        .nice_limit(None)
        .refusing_nice()
        .run();

    assert_eq!(attempts, [Attempt::SetNice(0)]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the normal class at nice 3, running in the normal class \
         at nice 3 (the kernel refused to lower nice: Permission denied)"
    );
    assert_eq!(report.warning, None);
}

#[test]
fn zero_and_negative_nice_values_stay_out_of_the_summary() {
    for nice in [0, -5] {
        let (attempts, report, _) = Case::new(CpuSchedulingClass::Normal, nice)
            .nice_limit(None)
            .run();

        assert!(attempts.is_empty(), "nice {nice}: {attempts:?}");
        assert!(!report.summary.contains("nice"), "{}", report.summary);
    }
}

#[test]
fn realtime_daemons_are_left_alone() {
    let (attempts, report, _) = Case::new(CpuSchedulingClass::Realtime, 0).run();

    assert!(attempts.is_empty(), "{attempts:?}");
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the realtime class, running in the realtime class"
    );
    assert_eq!(report.warning, None);
}

#[test]
fn a_refused_other_thread_warns_even_when_the_calling_thread_moved() {
    let (_, report, current) = Case::new(CpuSchedulingClass::Idle, 0)
        .nice_limit(Some(31))
        .other_threads(1)
        .others_refusing_class()
        .run();

    assert_eq!(current.class, CpuSchedulingClass::Normal);
    assert_eq!(
        report.warning,
        Some(format!(
            "1 daemon thread stays in an idle or batch CPU scheduling class because the \
             kernel refused to move it{REMEDY}"
        ))
    );
}

#[test]
fn an_other_thread_that_only_keeps_its_nice_is_counted_without_a_warning() {
    for class in [CpuSchedulingClass::Normal, CpuSchedulingClass::Idle] {
        let (_, report, current) = Case::new(class, 5)
            .nice_limit(Some(20))
            .other_threads(1)
            .others_refusing_nice()
            .run();

        assert_eq!(current.class, CpuSchedulingClass::Normal);
        assert!(
            report
                .summary
                .ends_with("; other threads: 0 corrected, 1 refused"),
            "{}",
            report.summary
        );
        assert_eq!(report.warning, None, "{class}");
    }
}

#[test]
fn unlisted_other_threads_are_named_in_the_summary() {
    let (_, report, _) = Case::new(CpuSchedulingClass::Batch, 0).unlisted().run();

    assert_eq!(
        report.summary,
        "CPU scheduling: started in the batch class, running in the normal class; other \
         threads not checked (no /proc)"
    );
    assert_eq!(report.warning, None);
}

/// Every line a subscriber writes, without colour, timestamps, or the
/// level's padding.
#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn lines(&self) -> Vec<String> {
        let bytes = self.0.lock().expect("captured log lock").clone();
        String::from_utf8(bytes)
            .expect("logs are UTF-8")
            .lines()
            .map(|line| line.trim_start().to_owned())
            .collect()
    }
}

impl io::Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("captured log lock")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// What `log_startup` writes for `outcome`, one line per event.
fn startup_log(
    outcome: Option<&io::Result<hypercolor_types::scheduling::CpuSchedulingCorrection>>,
) -> Vec<String> {
    let logs = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || log_startup(outcome));
    logs.lines()
}

#[test]
fn a_platform_without_scheduling_classes_logs_nothing() {
    assert!(startup_log(None).is_empty());
}

#[test]
fn an_unreadable_class_warns_once() {
    let outcome = Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"));
    let lines = startup_log(Some(&outcome));

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "WARN Could not read the daemon's CPU scheduling class; if it runs in an idle or \
             batch class, frame pacing will suffer under load"
        ),
        "{lines:?}"
    );
    assert!(lines[0].ends_with("error=denied"), "{lines:?}");
}

#[test]
fn a_c_library_without_scheduling_calls_logs_one_debug_line() {
    // ENOSYS, as musl answers, reads as Unsupported.
    let outcome = Err(io::Error::from(io::ErrorKind::Unsupported));
    let lines = startup_log(Some(&outcome));

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "DEBUG This system cannot report CPU scheduling classes; the daemon leaves its \
             class alone"
        ),
        "{lines:?}"
    );
}

#[test]
fn a_correction_logs_its_summary_and_any_warning() {
    let mut thread = FakeThread {
        scheduling: CpuScheduling {
            class: CpuSchedulingClass::Idle,
            nice: 0,
        },
        nice_limit: Some(0),
        refuse_class: true,
        refuse_nice: false,
        attempts: Vec::new(),
    };
    let outcome = correct_cpu_scheduling_with(&mut thread, || Ok(Vec::<FakeThread>::new()));
    let lines = startup_log(Some(&outcome));

    assert_eq!(
        lines,
        [
            "INFO CPU scheduling: started in the idle class, running in the idle class".to_owned(),
            format!(
                "WARN Daemon is running in the idle CPU scheduling class because the kernel \
                 refused to move it to the normal class (Operation not permitted){REMEDY}"
            ),
        ]
    );
}
