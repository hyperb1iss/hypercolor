+++
title = "Desktop app"
description = "The Hypercolor window and tray icon: what each menu item does, starting at sign-in, logs, and exporting diagnostics."
weight = 150
template = "page.html"
+++

The desktop app, `hypercolor-app`, puts Hypercolor in a window and in your system tray. On Windows and macOS it also runs the daemon for you, and restarts it if it crashes. On Linux the daemon usually runs as a [user service](@/guide/installation.md#linux-systemd-user-service) and the app connects to that one.

{{< img path="img/ui/dashboard.webp" alt="The Hypercolor window on the Dashboard page, with a live preview of the Bubble Garden effect, a grid of favorite effects, and a panel of zones and devices below" />}}

---

## The window

The window shows the same web UI you get at `http://localhost:9420`. Links to other sites open in your browser.

Closing the window hides it. Hypercolor keeps running in the tray, and your lights stay on. To quit for real, choose **Quit** in the tray menu.

Click the tray icon to show or hide the window. On macOS a click opens the menu instead, so use **Show Window** there or click the Dock icon.

---

## Tray icon ⚡

The icon changes when output is running, paused, or disconnected, and when something went wrong. Hover over it to see the current effect and scene, for example `Hypercolor - Borealis [Movie Night]`. A scene marked `snap` is a locked snapshot.

### Tray menu

| Item | What it does |
|---|---|
| **Restart Hypercolor** | Starts the daemon again. Shown only after it has failed several times in a row |
| `▶ <effect>` and `Scene: <name>` | Show what is running now |
| **Effects** | Applies the effect you pick |
| **Scenes** | Switches to the saved scene you pick |
| **Servers** | Switches the app to another Hypercolor on your network. See [Other servers](#other-servers) |
| **Brightness** | Sets the brightness of the whole rig |
| **Zones** | Turns single zones on or off and sets their brightness. See [Zones](#zones) |
| **Pause** or **Resume** | Turns your lights off without losing the effect, and brings them back |
| **Stop Effect** | Clears the current effect |
| **Show Window** | Brings the window to the front |
| **Open Web UI** | Opens the web UI in your browser |
| **Open Logs Folder** | See [Logs](#logs) |
| **Open User Effects Folder** | See [Your own effects](#your-own-effects) |
| **Export Diagnostics** | See [Export diagnostics](#export-diagnostics) |
| **Settings** | Opens the window on the Settings page |
| **Quit** | Closes the app, and stops the daemon if the app started it |

Items that do not apply right now are left out. When the app cannot reach the daemon, the menu says `Hypercolor isn't responding` and keeps only **Servers** and the items from **Show Window** down.

On Linux, **Quit** leaves a daemon that runs as a service alone. Stop that one with `hypercolor service stop`.

### Zones

The **Zones** menu appears when your rig has two or more LED zones. Click a zone's name to turn it on or off; a check mark means it is on. Below the names, each zone has its own brightness menu, which dims that zone on top of the whole-rig brightness. Zones that drive screens are not listed.

### Other servers

The **Servers** menu appears when the app finds other Hypercolor daemons on your network. Pick one to control it from this app, or **Default Server** to come back. `(Key required)` after a name means that daemon wants an API key the app does not have. Choose **Refresh Servers** to search again.

---

## Start at sign-in

The welcome screen asks about this on first launch. To change it later, open **Settings → Startup, sleep, and lock → Start at sign in**. When Hypercolor starts this way, only the tray icon appears.

On macOS, move the app into **Applications** first. A copy that runs from the disk image cannot register itself.

If you want to look at the entry, or remove it by hand:

| System | Where it is |
|---|---|
| Windows | A value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
| macOS | `~/Library/LaunchAgents/Hypercolor.plist` |
| Linux | A `.desktop` file in `~/.config/autostart/` |

This setting starts the app. On Linux, the daemon's own service starts separately, so your lights come on at login even without the app.

---

## Logs

**Open Logs Folder** opens the folder where the app writes its log. The log of a daemon the app started is there too.

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\hypercolor\logs` |
| macOS | `~/Library/Application Support/hypercolor/logs` |
| Linux | `~/.local/share/hypercolor/logs` |

When the daemon runs as a Linux service, its log is in the system journal instead. Read it with `hypercolor service logs --follow`.

---

## Export diagnostics

**Export Diagnostics** collects what a bug report needs into one zip file, saves it to your Desktop, and opens the folder. If you have no Desktop folder, it goes to your home folder. On Linux and macOS this needs the `zip` command.

The zip contains:

- The most recent log files from the logs folder
- The app version, operating system, processor architecture, and motherboard model
- On Windows, the hardware support logs and a system check: motherboard lighting support, the devices Hypercolor found, other RGB software that is running, and which driver Windows uses for each USB device

Look through it before you post it anywhere public. Logs can contain device names and network addresses.

If a device shows up but never lights, record more detail first:

1. Set **Settings → Developer → Log detail** to **Detailed**.
2. Quit Hypercolor and open it again. If the daemon runs as a Linux service, run `hypercolor service restart` instead.
3. Make the problem happen, then export.
4. Set it back to **Normal**.

On Linux, add the daemon's log yourself, because the zip does not include the journal:

```bash
hypercolor service logs --since today --lines 5000 > hypercolor.log
```

---

## Your own effects

**Open User Effects Folder** opens the folder for effects you add yourself. Put an `.html` effect file in it, then rescan:

```bash
hypercolor effects rescan
```

[Creating effects](@/effects/creating-effects.md) shows how to make one.

---

## Command line options

| Option | What it does |
|---|---|
| `--minimized` or `--hidden` | Starts with only the tray icon |
| `--show` | Brings the window of the running app to the front |

Only one copy of the app runs at a time. Starting it again shows the window of the copy that is already open. To stop it, choose **Quit** in the tray menu.

---

## If something is wrong

**The tray says Hypercolor isn't responding.** Right after a start this is normal for a few seconds. If it stays, choose **Restart Hypercolor** if the menu offers it. Hovering over the icon then tells you which startup step failed. [Common issues](@/troubleshooting/common-issues.md) has more.

**The window does not appear.** It may have opened on a screen that is no longer connected. Quit and start the app again, which puts the window back in its default place.

**No zip appears after an export.** The app writes the reason to its log, so choose **Open Logs Folder**. On Linux and macOS, check that `zip` is installed.
