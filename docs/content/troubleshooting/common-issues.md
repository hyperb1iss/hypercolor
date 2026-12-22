+++
title = "Common issues"
description = "Every light is dark, one zone is dark, the daemon will not start or does not come back after a reboot, the preview is black, or something changed and you want it back."
weight = 50
+++

Each section starts from something you can see, gives you one check, and then the fix. If you have not run `hypercolor diagnose` yet, [start there](@/troubleshooting/_index.md#run-one-check-first): it often names the section you need.

## Everything is dark

The app says Hypercolor is running, but no light is on.

```bash
hypercolor diagnose --check render
```

Look at the first row, `render loop`:

| It says | What happened | Fix |
|---|---|---|
| `paused by output power: a manual pause` | Someone, or something such as Home Assistant, paused all output. A pause outlives restarts on purpose. | Press the play button (**Resume all output**) in the sidebar, or run `hypercolor effects resume`. |
| `paused by output power: the last effect was stopped` | The effect was stopped and nothing replaced it. | Apply an effect. |
| `paused while the session sleeps` | Your session is locked or suspended, and Hypercolor is set to go dark then. | Unlock it. To change that, open **Settings > Startup, sleep, and lock**. |
| `parked=no_output_consumers` | No connected device wants frames. | Your devices are the problem: see [Devices not found](@/troubleshooting/devices-not-found.md). |
| `state=running`, and nothing after the tier | Hypercolor is drawing. | Check for unassigned devices, then the brightness, below. |

If it is running and still dark, open Studio and look at the bottom of the device pane. A device Hypercolor has just found waits under **Unassigned**, and stays dark until you add it to a zone. Click **+** on its card. This is the usual reason on a new setup, and after you plug in something new. [Device assignment](@/studio/device-assignment.md) has more.

If your devices are already in a zone, the brightness may be at zero. There is one level for the whole rig and one for each zone, and they multiply:

```bash
hypercolor brightness get
hypercolor zones list
```

## One zone is dark

Part of the rig is dark and the rest is fine. Look at that zone's row:

```bash
hypercolor zones list
```

- **Power is off.** Turn it on from the **Zone options** menu on its tab in **Studio**, or run `hypercolor zones on "Desk"` with your zone's name.
- **Brightness is low.** It multiplies with the rig's brightness, so a zone at 20% while the rig is at 50% is close to dark. Raise it in the same menu, or run `hypercolor zones set "Desk" --brightness 100`.
- **There is no effect.** Open the zone in Studio and give it a layer, or apply an effect to it.
- **It has no members.** Its devices belong to another zone or to none. See [Assigning devices](@/studio/device-assignment.md).

If the row looks right, the device itself is not lighting: see [Devices not found](@/troubleshooting/devices-not-found.md).

## The daemon will not start

The web UI does not load, and the CLI says it cannot connect. Run the daemon in a terminal and read the last line it prints:

```bash
hypercolor-daemon
```

On Windows and macOS the desktop app starts the daemon for you, so read the end of `daemon-supervised.log` instead (tray menu, **Open Logs Folder**).

| Last line | What it means | Fix |
|---|---|---|
| `hypercolor-daemon is already running; exiting` | It *is* running, probably on another port or address. | See [Running, but not where you expect](#running-but-not-where-you-expect). |
| `failed to bind API server to 127.0.0.1:9420` | Another program owns the port. | See [Another program owns port 9420](#another-program-owns-port-9420). |
| `failed to load config from` a path | The config file has a mistake in it. | The rest of the message says where. Fix it, or rename the file and Hypercolor starts with defaults. |
| A schema `newer Hypercolor` wrote | You went back to an older release. | See [An older release will not start](#an-older-release-will-not-start). |
| Nothing: it keeps running | It works. The service is what does not start. | See [The service does not start on its own](#the-service-does-not-start-on-its-own-linux). Press `Ctrl+C` first. |

### Running, but not where you expect

Only one daemon runs at a time. If you changed its port, tell the CLI:

```bash
export HYPERCOLOR_PORT=9421
hypercolor status
```

If you cannot tell what started the running one, stop it and start the one you want. `hypercolor service stop` stops the service. A daemon that came from a terminal stops with `Ctrl+C` there. One that came from the desktop app stops when you quit the app from its tray menu.

### Another program owns port 9420

Find out which:

```bash
ss -tlnp | grep 9420                      # Linux
lsof -nP -iTCP:9420 -sTCP:LISTEN          # macOS
Get-NetTCPConnection -LocalPort 9420      # Windows PowerShell
```

Stop that program, or move Hypercolor. In [the config file](@/guide/configuration.md#config-file-location):

```toml
[daemon]
port = 9421
```

Start the daemon again and set `HYPERCOLOR_PORT=9421` wherever you use the CLI.

### Check that it is healthy

```bash
curl -i http://localhost:9420/health
```

Use your own port if you changed it. `200` means the daemon is up and healthy. `503` means it is still starting, or that a part of it is in trouble: the body lists which, and `hypercolor diagnose` explains it.

## The service does not start on its own (Linux)

The lights work once you run `hypercolor service start`, but not after a reboot. Ask whether the service is enabled:

```bash
systemctl --user is-enabled hypercolor
```

**It says `disabled`.** Enable it, and it starts each time you log in:

```bash
hypercolor service enable
```

**It says `enabled`, and nobody logs in to this machine.** Hypercolor runs as a service of your user account, and Linux starts those at your first login and stops them after your last logout. On a headless machine, or one you only reach over SSH, let them run without a login:

```bash
sudo loginctl enable-linger "$USER"
```

**It says `enabled` and it failed.** The reason is in the log:

```bash
hypercolor service logs --lines 50
```

## The daemon cannot reach your desktop session (Linux)

USB lighting works, but music, screen capture, and album art do not. This happens when the daemon starts outside your login session: from cron, from a root service, or over SSH on a machine where you are not logged in. Those features live in your session, and the daemon finds them through a variable called `XDG_RUNTIME_DIR`.

Check whether the running daemon has it:

```bash
tr '\0' '\n' < "/proc/$(pidof hypercolor-daemon)/environ" | grep XDG_RUNTIME_DIR
```

You should see `XDG_RUNTIME_DIR=/run/user/` and your user number. If nothing prints, stop that daemon and start the user service, which always has it:

```bash
hypercolor service start
```

On a headless machine, [enable lingering](#the-service-does-not-start-on-its-own-linux) as well, so that the directory exists before anyone logs in. For sound you also need an audio server there:

```bash
systemctl --user enable --now pipewire.socket pipewire-pulse.socket
```

Screen capture needs a desktop to capture, so it does not work on a headless machine.

## The preview is black but the lights work

The preview reaches your browser over a WebSocket, a connection that stays open so the daemon can send frames. The lights do not depend on it. Open the same page in a private window at `http://localhost:9420`, on the machine that runs the daemon.

**It works there.** Something between your browser and the daemon blocks the connection:

- **A browser extension.** Ad blockers and privacy extensions sometimes do this. Allow the Hypercolor address.
- **A reverse proxy.** The proxy has to forward WebSocket upgrades to `/api/v1/ws`. See [Behind a reverse proxy](@/api/auth-and-security.md#behind-a-reverse-proxy).
- **A page served from another address**, such as a dashboard that embeds Hypercolor. A daemon without an API key refuses those. See [WebSocket authentication](@/api/auth-and-security.md#websocket-authentication).

**It is black there too.** The effect may be drawing nothing. Apply another one. If that works, see [An effect froze or crashed](@/troubleshooting/performance.md#an-effect-froze-or-crashed).

## 403: "not a name this daemon answers to"

The web UI loads from a name like `http://lights.home:9420`, but every action fails with `403`.

Without an API key, the daemon only answers to an IP address, `localhost`, the machine's own host names, and the name it announces on your network. That stops a malicious web page from reaching it. A name from your router is none of those.

Browse to the daemon's IP address instead, or add the name and restart the daemon:

```toml
[network]
allowed_hosts = ["lights.home"]
```

If the name belongs to a reverse proxy, set an API key instead. See [Host names](@/api/auth-and-security.md#host-names) and [Behind a reverse proxy](@/api/auth-and-security.md#behind-a-reverse-proxy).

## Settings do not survive a restart

A setting works until the daemon restarts, then goes back.

```bash
hypercolor diagnose --check config
```

If `config persistence` is a warning, the daemon could not write the file. The row names the file and the error, which is usually a full disk, a read-only folder, or a file that belongs to root because the daemon once ran with `sudo`. Fix that and the daemon saves on its own; it keeps retrying.

If the row passes, the setting may only take effect at startup, or something else may be writing it. See [Undoing an unwanted change](#undoing-an-unwanted-change) to find out what.

If it is a Studio edit that vanished, see [Changes vanish after a daemon restart](@/troubleshooting/studio.md#changes-vanish-after-a-daemon-restart).

## An older release will not start

You went back to 0.10, and it stops with `failed to load scenes from`. Release 0.11 changed how scenes are stored, and 0.10 refuses the new files instead of damaging them. The upgrade kept a copy of the old ones: [Go back to 0.10](@/guide/installation.md#go-back-to-0-10) shows where they are and how to restore them.

## Windows: motherboard and RAM lighting stays dark

USB and network lights work, but the motherboard and memory do not. In the desktop app, open **Settings > Finding devices** and look at **Motherboard and memory lighting**. Memory and many motherboards need a driver called PawnIO and a small background service, and the installer can finish without them. Boards with a USB lighting controller, such as NZXT's, need neither: see [Devices not found](@/troubleshooting/devices-not-found.md#motherboard-graphics-card-and-memory).

- **The button says Install.** Press it, and restart Windows if it asks you to.
- **The button says Installed.** The support is in place, so the cause is elsewhere. Close other lighting software, then check [SMBus and I2C](@/hardware/smbus-i2c.md) for the hardware Hypercolor can drive.
- **There is no card.** Hypercolor recognized a motherboard whose lighting it cannot drive over this path.

## Windows: key-reactive effects do nothing

You installed the daemon as a Windows service. Windows keeps services apart from your desktop, so they never see your keyboard or mouse, and `hypercolor diagnose --check input` reports that it needs an interactive desktop session. Let the desktop app run the daemon instead. See [Input capture](@/guide/input-capture.md).

## Windows Firewall asks about Hypercolor

The installer already adds the rules for the copy it installs. You only see the prompt for a copy that runs from somewhere else, such as one you built yourself. Allow it on private networks, or Hypercolor cannot find lights on your network.

## Undoing an unwanted change

A scene, a layout, or a setting is not what you left, and you did not change it.

### Find out what changed it

The daemon records every request that changes something, whether it came from the web UI, a script, or an AI agent. Ask for the newest:

```bash
curl -s 'http://localhost:9420/api/v1/system/audit?limit=20'
```

Each entry has the time, what was called, the program and address it came from, and which files it changed. It never contains passwords or the content of the request.

The same entries are on disk, so they outlast a restart. Look for `api-audit.jsonl` under the daemon's state directory, with the newest entry last:

```text
~/.local/state/hypercolor/logs/                      Linux
~/Library/Application Support/hypercolor/logs/       macOS
%LOCALAPPDATA%\hypercolor\logs\                      Windows
```

### Put it back

If you saved a backup file, **Settings > Backup files > Import backup** restores the whole setup from it.

Otherwise, the daemon keeps earlier versions of each file it stores ([`state_history_generations`](@/guide/configuration.md#daemon) sets how many). List them:

```bash
hypercolor-daemon history list                  # everything
hypercolor-daemon history list scenes           # your zones and saved scenes
hypercolor-daemon history list runtime-state    # which scenes are on, and unsaved looks
```

Each version has a number and the time it was saved. Stop the daemon, restore the one you want, and start it again:

```bash
hypercolor service stop
hypercolor-daemon history restore scenes 12
hypercolor service start
```

The restore first saves what it replaces as a new version and prints that number, so you can undo it the same way. It refuses to run while the daemon is up, because the daemon would write over the result.

Run it as the same user as the daemon, and add `--config <path>` if your daemon uses a config file somewhere else. API keys and pairing credentials have no history, so a restore never brings an old key back.
