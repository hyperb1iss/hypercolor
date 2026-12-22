# hypercolor-app

*The desktop app: starts and supervises the daemon, owns the tray, and shows the web UI.*

This is what the Windows and macOS installers put on a machine, and what Linux users get as
the app entry. It is a Tauri 2 shell around the web UI plus the platform work a browser
cannot do: finding or starting a daemon, a tray menu, single-instance handling, autostart,
elevated Windows setup, and its own part in an update. Closing the window hides it, so the
tray and the lights stay on.

The app never links the daemon. It runs `hypercolor-daemon` as a child process, or adopts one
that is already running or that a service manager owns, and then talks to it over HTTP and
WebSocket like any other client.

## Position in the Workspace

- Depends on: `hypercolor-core` and `hypercolor-types` for paths and shared vocabulary,
  `hypercolor-macos-owner` for daemon ownership, `hypercolor-openrgb-host` for the OpenRGB
  bridge, plus Tauri 2 and its plugins. On Linux also `hypercolor-linux-session`, on macOS
  `hypercolor-macos-input`, on Windows `hypercolor-install`
- Consumed by: nothing. It is a leaf binary and a full workspace member, so `just check`,
  `just lint`, and `just test` cover it
- Must not depend on `hypercolor-daemon`

## Key Modules

| Module | Responsibility |
|---|---|
| `supervisor` | Finds the bundled daemon, UI, and effects; probes for an existing daemon; spawns and watches the child |
| `supervisor::plan` | The pure decision table: adopt, start, spawn, or hold. No OS calls, so test launch behavior here |
| `tray` | Tray icon, menu, and actions |
| `daemon_client` | REST bootstrap, WebSocket subscriptions, mDNS discovery, switching servers |
| `zone_tracker` | Decides which zone news is worth rebuilding the native menu for |
| `window` | Show, hide, hide on close, and the rule that only the bundled app origin loads |
| `first_run` | The marker file behind the welcome overlay |
| `ownership` | macOS: which daemon owns the machine (app, launchd, or Homebrew) and moving between them |
| `helper_client`, `support` | Windows: elevated operations through `hypercolor-windows-helper`, and PawnIO status |
| `autostart` | Windows: keeps "start with Windows" pointed at the stable launcher |
| `macos_update`, `windows_update` | Leaving cleanly when an update replaces the running app |
| `diagnostics` | The support bundle: logs, system identification, PawnIO status |

## Arguments and Environment

| Input | Effect |
|---|---|
| `--minimized`, `--hidden` | Start with the main window hidden |
| `--show` | Bring the running instance forward |
| `--quit` | Meant to stop the running instance. Today it exits without telling it |
| `HYPERCOLOR_URL` | Talk to this daemon instead of `http://127.0.0.1:9420` |

Unknown arguments are ignored, so flags the OS adds do not block startup.

## Platform Notes

- **Linux:** uses `hypercolor.service` when that systemd user unit is active or enabled, and
  spawns a daemon only when it is neither. On NVIDIA under Wayland the app re-executes itself
  with explicit sync disabled, because WebKitGTK needs that before it loads (`linux_webkit`).
- **Windows:** a kill-on-close job object ties the daemon to the app process.
- **macOS:** autostart is a Launch Agent. A translocated copy (one opened straight from the
  disk image) leaves daemons and autostart alone.

## Cargo Features

| Feature | Default | Description |
|---|---|---|
| `managed-update` | no | The app registers its own bundle for updates. Meant for official release builds |

## Running It

`just app` builds the UI, the effects, the daemon, and the shell, then starts it. On Windows
the recipe leaves the daemon out, so run `just daemon` in another terminal, or the app has
nothing to connect to. The daemon drives real hardware either way. `just app-bundle` produces the installable bundle.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
