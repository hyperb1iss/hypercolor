# hypercolor-windows-session

*Windows lock, display, and power events, for a desktop daemon and for a service.*

Windows reports these two ways. A daemon in a user's session gets window messages, and one
running as a service gets Service Control Manager callbacks. Both decode into the shared
`hypercolor_types::session::SessionEvent` before core sees them.

## What It Owns

- `StandaloneSessionMonitor`: a hidden window and its message loop, returned by
  `standalone_monitors()`
- `scm_session_monitor()`: a pair. The adapter goes to the service control handler, the
  monitor to the session watcher
- `decode`: the pure tables both paths use
- `process_resident_memory_mb`

## Boundaries

- The service control handler must return quickly, so the adapter never blocks. Delivery is
  best effort by design.
- No policy. What an event does to the lights is decided in `hypercolor-core` and
  `hypercolor-daemon/src/session.rs`.
- `unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Position in the Workspace

- Depends on: `hypercolor-core` (for `SessionMonitor`) and `hypercolor-types`
- Consumed by: `hypercolor-daemon` (`session.rs` and `windows_service.rs`)

## Testing

`just test-crate hypercolor-windows-session` runs on any platform: decoding and the service
adapter are testable without Windows. `standalone_monitors()` returns an empty list
elsewhere.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
