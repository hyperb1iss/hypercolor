//! The daemon's startup report on its own CPU scheduling.
//!
//! The process host corrects the scheduling before any thread exists, which
//! is before tracing is installed, so the outcome travels in the run
//! options and is reported here once logging is up.

use std::io;

use hypercolor_types::scheduling::{CpuScheduling, CpuSchedulingCorrection};
use tracing::{info, warn};

/// What the daemon says about its scheduling at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpuSchedulingReport {
    /// The class the daemon started in and the one it runs in.
    pub(crate) summary: String,
    /// Why frame pacing will suffer, when the daemon is left in an idle or
    /// batch class.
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
    let summary = format!(
        "CPU scheduling: started in {}, running in {}{nice_note}",
        describe(*started, with_nice),
        describe(*current, with_nice),
    );

    let warning = current.class.is_background().then(|| {
        let refusal = class_refusal.as_ref().map_or_else(String::new, |refusal| {
            format!(" because the kernel refused to move it to the normal class ({refusal})")
        });
        format!(
            "Daemon is running in the {} CPU scheduling class{refusal}; frame pacing will \
             suffer whenever other work wants the CPU",
            current.class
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
