# hypercolor-linux-session

*Linux sleep, lock, and screensaver events, plus the process facts the daemon reads from Linux.*

## What It Owns

| Module | What it does |
|---|---|
| `logind` | Sleep, shutdown, and lock events from systemd-logind |
| `screensaver` | Screensaver events from the session bus |
| `systemd` | Readiness and watchdog notifications |
| `parent_death` | Ends a supervised child when its supervisor dies (`PR_SET_PDEATHSIG`) |
| `scheduling` | Moves a daemon that inherited an idle or batch class back to the normal one |
| `procfs` | Resident memory and the running-process list |

The monitors decode into `hypercolor_types::session::SessionEvent` and implement
`SessionMonitor` from `hypercolor-core`. What an event does to the lights is policy, and
policy stays in core and `hypercolor-daemon/src/session.rs`.

`unsafe` is allowed for a few libc calls, and every block needs a `SAFETY` comment.

## Position in the Workspace

- Depends on: `hypercolor-core` (for `SessionMonitor`) and `hypercolor-types`
- Consumed by: `hypercolor-daemon` (monitors, readiness, scheduling), `hypercolor-app` and
  `hypercolor-openrgb-host` (parent-death on children they spawn)

`monitors(&config)` returns an empty list off Linux, and the process readings return `None`,
so callers never branch on the platform.

## Testing

`just test-crate hypercolor-linux-session`. The scheduling decision is tested over the
`SchedulingCalls` seam and runs on any platform. `parent_death_tests.rs` needs Linux and
spawns real child processes. Nothing in the suite puts the machine to sleep.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
