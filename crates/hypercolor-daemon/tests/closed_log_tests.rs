//! The daemon outlives whatever reads its log, such as a terminal or a
//! service manager that goes away.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use tracing_subscriber::EnvFilter;

const CHILD: &str = "HYPERCOLOR_TEST_CLOSED_LOG_CHILD";
const READY: &str = "ready to lose the log";
const SURVIVED: i32 = 42;

#[test]
fn losing_both_log_streams_does_not_stop_the_process() {
    if std::env::var_os(CHILD).is_some() {
        log_after_the_reader_is_gone();
    }

    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "losing_both_log_streams_does_not_stop_the_process",
            // Captured output never reaches the closed streams.
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the logging process");

    let stdout = child.stdout.take().expect("stdout");
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr"));
    let mut line = String::new();
    while !line.contains(READY) {
        line.clear();
        let read = stderr.read_line(&mut line).expect("read stderr");
        assert_ne!(read, 0, "the logging process ended before it was ready");
    }
    drop(stdout);
    drop(stderr);
    drop(child.stdin.take());

    let status = child.wait().expect("wait for the logging process");
    assert_eq!(status.code(), Some(SURVIVED), "{status}");
}

fn log_after_the_reader_is_gone() -> ! {
    hypercolor_daemon::startup::logging::install(EnvFilter::new("info"));
    writeln!(std::io::stderr(), "{READY}").expect("say it is ready");
    // The parent closes stdin last, after both log streams.
    std::io::stdin()
        .read_to_end(&mut Vec::new())
        .expect("wait for the parent");
    tracing::info!("nobody can read this");
    std::process::exit(SURVIVED);
}
