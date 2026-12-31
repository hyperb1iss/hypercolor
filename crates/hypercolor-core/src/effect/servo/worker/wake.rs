//! Wakeups for the worker thread.
//!
//! Servo calls [`EventLoopWaker::wake`] from its own threads whenever it
//! queues a message for the embedder: script results, load status, paint
//! frames. The worker blocks on [`ServoWakeSignal::wait_until`] between
//! `spin_event_loop` calls, so it resumes the moment Servo has work instead
//! of polling on a fixed sleep. While it has nothing to do but wait for a page
//! to load, it blocks on [`ServoWakeSignal::wait_for_work`], which a command
//! ends too.

use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use servo::EventLoopWaker;

/// Latched wakeups shared between the worker and the threads it hears from.
#[derive(Debug, Default)]
pub(in crate::effect::servo) struct ServoWakeSignal {
    latches: Mutex<WakeLatches>,
    condvar: Condvar,
}

#[derive(Debug, Default)]
struct WakeLatches {
    servo: bool,
    command: bool,
    /// The worker is in [`ServoWakeSignal::wait_for_work`].
    takes_commands: bool,
}

impl ServoWakeSignal {
    /// Latch a wakeup from Servo and release any waiter.
    pub(in crate::effect::servo) fn wake(&self) {
        self.lock().servo = true;
        self.condvar.notify_one();
    }

    /// Latch that a command is in the channel. This leaves a worker alone that
    /// waits for a page to answer: other pages send commands all the time, and
    /// each one would cost that wait a spin of Servo's event loop.
    pub(in crate::effect::servo) fn wake_for_command(&self) {
        let mut latches = self.lock();
        latches.command = true;
        if latches.takes_commands {
            self.condvar.notify_one();
        }
    }

    /// Block until Servo's wakeup is latched or `deadline` passes, consuming
    /// the latch when one arrived. A wakeup raised before this call (for
    /// example while the caller was spinning Servo's event loop) returns
    /// immediately, so no message can slip between a spin and the wait.
    ///
    /// Callers must check their completion condition after each spin and
    /// before waiting: once the latch is consumed, the next return may be a
    /// long way off.
    pub(super) fn wait_until(&self, deadline: Instant) {
        self.wait(deadline, false);
    }

    /// Like [`Self::wait_until`], and a command ends the wait too. The caller
    /// must have drained the command channel before.
    pub(in crate::effect::servo) fn wait_for_work(&self, deadline: Instant) {
        self.wait(deadline, true);
    }

    fn wait(&self, deadline: Instant, takes_commands: bool) {
        let mut latches = self.lock();
        latches.takes_commands = takes_commands;
        while !(latches.servo || takes_commands && latches.command) {
            let Some(remaining) = deadline
                .checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
            else {
                latches.takes_commands = false;
                return;
            };
            latches = self
                .condvar
                .wait_timeout(latches, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *latches = WakeLatches {
            command: latches.command && !takes_commands,
            ..WakeLatches::default()
        };
    }

    fn lock(&self) -> MutexGuard<'_, WakeLatches> {
        self.latches.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A reply channel for callbacks Servo invokes outside its embedder
/// channels. It wakes the worker when it delivers, and when it is dropped
/// undelivered (after disconnecting), so the worker never waits out a
/// deadline for a reply that can no longer arrive.
#[derive(Debug)]
pub(super) struct WakingSender<T> {
    sender: Option<SyncSender<T>>,
    signal: Arc<ServoWakeSignal>,
}

impl<T> WakingSender<T> {
    pub(super) fn new(sender: SyncSender<T>, signal: Arc<ServoWakeSignal>) -> Self {
        Self {
            sender: Some(sender),
            signal,
        }
    }

    pub(super) fn send(&self, value: T) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(value);
        }
        self.signal.wake();
    }
}

impl<T> Drop for WakingSender<T> {
    fn drop(&mut self) {
        // Disconnect before waking so the woken worker observes it.
        drop(self.sender.take());
        self.signal.wake();
    }
}

/// The [`EventLoopWaker`] handed to `ServoBuilder`.
#[derive(Clone, Debug)]
pub(super) struct ServoEventLoopWaker {
    signal: Arc<ServoWakeSignal>,
}

impl ServoEventLoopWaker {
    pub(super) fn new(signal: Arc<ServoWakeSignal>) -> Self {
        Self { signal }
    }
}

impl EventLoopWaker for ServoEventLoopWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        self.signal.wake();
    }
}
