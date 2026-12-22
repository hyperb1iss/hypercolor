# hypercolor-worker-retention

*One process-wide place for threads that outlive the code that started them.*

Native work can block where nobody can interrupt it: a driver call, a run loop, a USB
transfer. Shutdown has a deadline anyway. Dropping the `JoinHandle` at that point detaches
the thread and loses it. This crate keeps it instead: the handle goes to a cleanup thread
that joins it when it finally ends and logs what it was.

## Using It

```rust
let worker = spawn_worker(std::thread::Builder::new().name("capture".into()), run)?;
// later, when a bounded stop gives up waiting
retain_worker(worker, "screen capture stop timed out");
```

Start any thread that may need this with `spawn_worker`, not `std::thread::spawn`. It
guarantees the cleanup service exists before the worker runs, so handing the thread over
later cannot fail. `retain_worker` panics if a caller skipped that and the service cannot
be started.

Retaining a worker is the last resort after a stop signal and a bounded wait. A worker
that lands here on an ordinary shutdown is a bug in its stop path.

## Position in the Workspace

- Depends on: `tracing`. A leaf crate, so that every input and session crate, HAL
  transport, and core source can share one service
- Consumed by: `hypercolor-core`, `hypercolor-hal`, `hypercolor-linux-input`,
  `hypercolor-macos-input`, `hypercolor-windows-input`, and `hypercolor-macos-session`

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
