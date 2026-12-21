//! The kernel deadline timer never ends a wait before its deadline, returns
//! at once for a deadline already past, and is not fooled by what an
//! abandoned wait left armed.
#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use hypercolor_linux_session::DeadlineTimer;

const GENEROUS: Duration = Duration::from_secs(5);

#[tokio::test]
async fn deadline_timer_never_wakes_before_its_deadline() {
    let mut timer = DeadlineTimer::new().expect("Linux has a deadline timer");
    for millis in [1, 3, 7] {
        let deadline = Instant::now() + Duration::from_millis(millis);
        tokio::time::timeout(GENEROUS, timer.sleep_until(deadline))
            .await
            .expect("the wait should end")
            .expect("the timer should arm");
        assert!(Instant::now() >= deadline);
    }
}

#[tokio::test]
async fn a_deadline_already_past_returns_at_once() {
    let mut timer = DeadlineTimer::new().expect("Linux has a deadline timer");
    tokio::time::timeout(GENEROUS, timer.sleep_until(Instant::now()))
        .await
        .expect("a past deadline should not wait")
        .expect("a past deadline arms nothing");
}

#[tokio::test]
async fn an_abandoned_wait_does_not_end_the_next_one_early() {
    let mut timer = DeadlineTimer::new().expect("Linux has a deadline timer");
    let abandoned = tokio::time::timeout(
        Duration::ZERO,
        timer.sleep_until(Instant::now() + Duration::from_millis(1)),
    )
    .await;
    assert!(abandoned.is_err(), "the first wait is dropped before it ends");
    // Let the abandoned expiry fire with nobody reading it.
    std::thread::sleep(Duration::from_millis(5));

    let deadline = Instant::now() + Duration::from_millis(20);
    tokio::time::timeout(GENEROUS, timer.sleep_until(deadline))
        .await
        .expect("the next wait should still end")
        .expect("the timer should rearm");
    assert!(Instant::now() >= deadline);
}
