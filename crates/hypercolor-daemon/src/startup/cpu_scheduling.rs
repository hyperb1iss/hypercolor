//! The daemon's startup report on its own CPU scheduling.
//!
//! The process host corrects the scheduling of every thread that exists
//! before it starts the runtime, which is before tracing is installed, so
//! the outcome travels in the run options and is reported here once logging
//! is up.

use std::io;

use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingCorrection};
use tracing::{debug, info, warn};

/// What the daemon says about its scheduling at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpuSchedulingReport {
    /// The class the daemon started in and the one it runs in.
    pub(crate) summary: String,
    /// Why frame pacing will suffer and how to fix it, when any daemon
    /// thread is left in an idle or batch class.
    pub(crate) warning: Option<String>,
}

/// Log the startup correction. Nothing is logged where the platform has
/// no scheduling classes to correct.
pub(crate) fn log_startup(outcome: Option<&io::Result<CpuSchedulingCorrection>>) {
    match outcome {
        None => {}
        Some(Ok(correction)) => {
            let CpuSchedulingReport { summary, warning } = report(correction);
            info!("{summary}");
            if let Some(warning) = warning {
                warn!("{warning}");
            }
        }
        Some(Err(error)) if error.kind() == io::ErrorKind::Unsupported => debug!(
            %error,
            "This system cannot report CPU scheduling classes; the daemon leaves its class alone"
        ),
        Some(Err(error)) => warn!(
            %error,
            "Could not read the daemon's CPU scheduling class; if it runs in an idle or batch \
             class, frame pacing will suffer under load"
        ),
    }
}

/// Describe a startup correction: one summary line, and a warning when the
/// daemon is left in a class that yields to ordinary work.
pub(crate) fn report(correction: &CpuSchedulingCorrection) -> CpuSchedulingReport {
    let CpuSchedulingCorrection {
        started,
        current,
        class_refusal,
        nice_refusal,
        other_threads_corrected,
        other_threads_refused,
        other_threads_background,
        other_threads_unlisted,
    } = correction;
    let with_nice = started.nice > 0;
    let nice_note = if !with_nice {
        String::new()
    } else if let Some(refusal) = nice_refusal {
        format!(" (the kernel refused to lower nice: {refusal})")
    } else if current.nice >= started.nice {
        " (lowering nice needs privilege)".to_owned()
    } else if current.nice > 0 {
        " (lowering nice further needs privilege)".to_owned()
    } else {
        String::new()
    };
    let others_note = if let Some(error) = other_threads_unlisted {
        format!("; other threads not checked ({error})")
    } else if other_threads_corrected + other_threads_refused > 0 {
        format!(
            "; other threads: {other_threads_corrected} corrected, {other_threads_refused} refused"
        )
    } else {
        String::new()
    };
    let summary = format!(
        "CPU scheduling: started in {}, running in {}{nice_note}{others_note}",
        describe(*started, with_nice),
        describe(*current, with_nice),
    );

    let stuck = if current.class.is_background() {
        let refusal = class_refusal.as_ref().map_or_else(String::new, |refusal| {
            format!(" because the kernel refused to move it to the normal class ({refusal})")
        });
        Some(format!(
            "Daemon is running in the {} CPU scheduling class{refusal}",
            current.class
        ))
    } else if *other_threads_background > 0 {
        let (threads, them) = if *other_threads_background == 1 {
            ("thread stays", "it")
        } else {
            ("threads stay", "them")
        };
        Some(format!(
            "{other_threads_background} daemon {threads} in an idle or batch CPU scheduling \
             class because the kernel refused to move {them}"
        ))
    } else {
        None
    };
    // Leaving the idle class unprivileged needs RLIMIT_NICE >= 20 - nice.
    let nice_limit = (20 - current.nice).max(1);
    let warning = stuck.map(|stuck| {
        format!(
            "{stuck}; frame pacing will suffer whenever other work wants the CPU. Start it \
             from a normal-class session such as the systemd user unit or `systemd-run \
             --user`, or raise RLIMIT_NICE to at least {nice_limit}"
        )
    });

    CpuSchedulingReport { summary, warning }
}

fn describe(scheduling: CpuScheduling, with_nice: bool) -> String {
    if with_nice {
        format!("the {} class at nice {}", scheduling.class, scheduling.nice)
    } else {
        format!("the {} class", scheduling.class)
    }
}

#[cfg(test)]
mod tests;
