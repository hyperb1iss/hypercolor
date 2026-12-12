//! CPU scheduling vocabulary: the class a thread runs in and its nice value.
//!
//! A platform session crate reads and corrects the daemon's scheduling in
//! these terms, and the system status carries them so a rig whose frames
//! slip under load can be diagnosed from one status read.

use serde::{Deserialize, Serialize};

/// The CPU scheduling class a thread runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CpuSchedulingClass {
    /// The default time-sharing class, weighted by the nice value.
    Normal,
    /// Time-sharing for throughput work. A waking batch thread never
    /// preempts the running one, so it waits for the next scheduler tick.
    Batch,
    /// Runs only when nothing else on the machine wants the CPU.
    Idle,
    /// A fixed-priority or deadline class that preempts time-sharing work.
    Realtime,
    /// A class the reader does not know, from a newer kernel or daemon.
    #[serde(other)]
    Unknown,
}

impl CpuSchedulingClass {
    /// Whether the class yields the CPU to ordinary work, so frame pacing
    /// suffers whenever anything else on the machine is runnable.
    #[must_use]
    pub const fn is_background(self) -> bool {
        matches!(self, Self::Batch | Self::Idle)
    }

    /// Stable wire name of the class.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Batch => "batch",
            Self::Idle => "idle",
            Self::Realtime => "realtime",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for CpuSchedulingClass {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A thread's CPU scheduling class and nice value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CpuScheduling {
    /// Scheduling class.
    pub class: CpuSchedulingClass,
    /// Nice value, from -20 (most CPU) to 19 (least). The idle class
    /// ignores it.
    pub nice: i32,
}

/// What the startup scheduling correction found, did, and could not do.
///
/// `started`, `current`, and the refusals describe the thread that ran the
/// correction. Threads that already existed beside it are corrected the
/// same way and only counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuSchedulingCorrection {
    /// Scheduling the process started with.
    pub started: CpuScheduling,
    /// Scheduling after the correction, as the kernel reports it.
    pub current: CpuScheduling,
    /// Why the kernel refused to move a batch or idle process to the
    /// normal class, when it did.
    pub class_refusal: Option<String>,
    /// Why lowering a positive nice value failed although the process
    /// limit allowed it, when it did.
    pub nice_refusal: Option<String>,
    /// Other threads that were moved out of an idle or batch class or had
    /// a positive nice value lowered.
    pub other_threads_corrected: usize,
    /// Other threads whose correction the kernel refused, in class or in
    /// nice value, or that could not be read.
    pub other_threads_refused: usize,
    /// The refused threads that are still in an idle or batch class.
    pub other_threads_background: usize,
    /// Why the other threads could not be listed, when they could not.
    pub other_threads_unlisted: Option<String>,
}
