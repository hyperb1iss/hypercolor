//! From a starting class and nice value, through the platform decision on a
//! fake thread, to what is attempted and what the daemon logs.

use std::io;

use hypercolor_linux_session::{SchedulingCalls, correct_cpu_scheduling_with};
use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingClass};

use super::{CpuSchedulingReport, report};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    EnterNormalClass,
    SetNice(i32),
}

/// A thread whose scheduling lives in memory and records every change the
/// decision attempts.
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
        }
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

    /// Run the decision on a fake thread, then the daemon's report on it.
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
        let correction = correct_cpu_scheduling_with(&mut thread).expect("a fake thread reads");
        (thread.attempts, report(&correction), correction.current)
    }
}

#[test]
fn a_normal_daemon_is_left_alone_and_says_so() {
    let (attempts, report, current) = Case::new(CpuSchedulingClass::Normal, 0).run();

    assert!(attempts.is_empty(), "{attempts:?}");
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the normal class, running in the normal class"
    );
    assert_eq!(report.warning, None);
    assert_eq!(current.class, CpuSchedulingClass::Normal);
}

#[test]
fn an_idle_or_batch_daemon_moves_to_the_normal_class_without_a_warning() {
    for class in [CpuSchedulingClass::Idle, CpuSchedulingClass::Batch] {
        let (attempts, report, current) = Case::new(class, 0).nice_limit(Some(31)).run();

        assert_eq!(attempts, [Attempt::EnterNormalClass], "{class}");
        assert_eq!(
            report.summary,
            format!("CPU scheduling: started in the {class} class, running in the normal class")
        );
        assert_eq!(report.warning, None, "{class}");
        assert_eq!(current.class, CpuSchedulingClass::Normal);
    }
}

#[test]
fn a_refused_move_warns_once_that_frame_pacing_will_suffer() {
    let (attempts, report, current) = Case::new(CpuSchedulingClass::Idle, 0)
        .refusing_class()
        .run();

    assert_eq!(attempts, [Attempt::EnterNormalClass]);
    assert_eq!(
        report.summary,
        "CPU scheduling: started in the idle class, running in the idle class"
    );
    assert_eq!(
        report.warning.as_deref(),
        Some(
            "Daemon is running in the idle CPU scheduling class because the kernel refused \
             to move it to the normal class (Operation not permitted); frame pacing will \
             suffer whenever other work wants the CPU"
        )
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
