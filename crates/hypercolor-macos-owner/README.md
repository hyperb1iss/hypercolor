# hypercolor-macos-owner

*Which program runs the daemon on a Mac, and how that changes hands.*

On macOS the daemon can be started by the desktop app, by a launchd agent, or by Homebrew
services. Two at once would fight over the same hardware, and a permission granted to one
does not carry to another. This crate records the chosen owner durably and moves between
owners without a moment when two run, even if the move is interrupted.

## What It Owns

- The owner record and handover journal (`MacosOwnerStore`, `MacosHandoverJournal`), and
  recovery of a handover that stopped halfway
- `choose_daemon_owner`: the coordinator behind `hypercolor service choose-owner` and the
  app's settings
- The per-user daemon guard, which only one daemon can hold
- `LaunchdAdapter`: every launchd call in the app, the CLI, and the installer goes through
  it, using modern `launchctl` verbs only
- Process exit watches built on kqueue, so a supervised child dies with its supervisor
- The app's control socket during an update of its own bundle

## Rules

- A standalone daemon that nobody registered is reported with a remedy. It is never
  terminated from here.
- An owner is proven, not assumed: the executable, the launchd job, and the published
  session all have to agree before a handover commits.
- No second launchd wrapper. Extend `LaunchdAdapter`.

## Position in the Workspace

- Depends on: `hypercolor-platform-fs`, `hypercolor-types`
- Consumed by: `hypercolor-daemon`, `hypercolor-app`, and on macOS `hypercolor-cli` and
  `hypercolor-install`

## Testing

`just test-crate hypercolor-macos-owner` runs the coordinator, journal, launchd parsing, and
app control suites on Linux over a fake executor. The guard, process lifetime, code
identity, and real launchd job suites need macOS.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
