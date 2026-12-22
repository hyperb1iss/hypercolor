# hypercolor-install

*The release installer: one journaled transaction for install, upgrade, rollback, and recovery.*

An installer that dies halfway must leave a machine that still lights up. Every release lands
in its own immutable directory (a *unit*), a pointer names the active one, and a journal
records each step before it happens. After a crash, the next run reads the journal and
either finishes or goes back.

## How It Fits Together

- `InstallCoordinator` drives the transaction and knows nothing about any platform.
- `InstallPlatform` is the seam. An implementation applies one step at a time and proves the
  result, because the coordinator resumes from what it can observe.
- `InstallStore` holds the units, the journal, the pointer, and the lock.

| Platform module | What it installs |
|---|---|
| `linux` | A per-user systemd service, launchers, and desktop files |
| `macos` | A launchd agent over a standalone tree |
| `macos_bundle` | A signed app bundle |
| `windows` | A per-machine installation, its services, and the update service |

The library is hosted by `hypercolor __install-release`, by the desktop app, and by the
Windows launcher.

## Two Companion Crates

`unsafe` is forbidden here, so the Win32 calls that need it live next door, and neither
crate decides anything:

- `hypercolor-windows-install-native`: process handles, service waits, firewall rules,
  the registry flush, and token questions. It is empty on other platforms.
- `hypercolor-windows-launcher`: `Hypercolor.exe` and the recovery bootstrap, the programs
  outside every unit. They choose what runs while an update is in doubt, so an update never
  replaces them. Their decisions are in `src/windows/`, in this crate.

## Rules

- Prove a step; do not trust that it worked. A platform method that returns success without
  observing the result breaks recovery.
- Never delete or change a unit in place. Collection removes units nothing references, under
  the install lock.
- The journal and `installation.json` are read by later releases. Change them additively.
- Refuse a directory another account could write to. `ownership` holds that policy.

## Testing

`just test-crate hypercolor-install`. The Windows decisions run on any platform against an
in-memory machine, and the app bundle executor is tested on Linux too, so most changes need
only the machine you have.

For the real thing: `just linux-guest-proof all` installs into a container with systemd, and CI's
`Rust Windows Update Service` job runs the ignored suites against a real service manager and
firewall. Do not run those ignored tests on your own Windows machine; they change it.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
