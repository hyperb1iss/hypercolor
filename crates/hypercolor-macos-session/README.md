# hypercolor-macos-session

*macOS lock, display sleep, and system power events.*

AppKit and IOKit notifications arrive on a run loop thread this crate owns, and
`decode_session_notification` turns each into the shared
`hypercolor_types::session::SessionEvent`. The Linux and Windows session crates do the same
for their systems, so core sees one vocabulary.

## Boundaries

- Decode and deliver, nothing else. What an event does to the lights is policy in
  `hypercolor-core` and `hypercolor-daemon/src/session.rs`.
- No AppKit or IOKit types in the public API.
- `unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Position in the Workspace

- Depends on: `hypercolor-core` (for `SessionMonitor`), `hypercolor-types`,
  `hypercolor-worker-retention`
- Consumed by: `hypercolor-daemon`, which adds `monitors()` to its session watcher

`monitors()` returns an empty list off macOS. The crate also reads the daemon's own memory
use (`process_resident_memory_mb`).

## Testing

`just test-crate hypercolor-macos-session` runs on any platform: the decode table is pure.
Delivery from a real sleep or lock needs a Mac and a person.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
