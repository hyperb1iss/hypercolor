+++
title = "CLI scripting for agents"
description = "Drive Hypercolor from a shell: JSON output, exit codes, one zone at a time, undoing a change, schedules on Linux, macOS, and Windows, and another computer."
weight = 25
template = "page.html"
+++

An agent that can run commands can do nearly everything with `hypercolor`, and there is nothing to turn on first. The same goes for your own scripts. This page covers what a script needs to know. The [CLI reference](@/api/cli.md) has every command and flag.

## Find the command

`hypercolor` is on the `PATH` after a Linux install and with the Homebrew formula. The desktop apps keep it inside:

- **macOS app:** `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`
- **Windows:** in a folder whose name changes with every update. This prints the current one in PowerShell:

  ```powershell
  Get-ChildItem "$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe" |
    Sort-Object LastWriteTime | Select-Object -Last 1 -ExpandProperty FullName
  ```

  `Hypercolor.exe` in the folder above is the desktop app, not this command. In scripts on Windows, the [REST API](@/api/rest.md) is easier, because its address never changes.

## JSON and exit codes

Add `-j` to any command to get JSON. The tables are for people, and their layout may change.

```bash
hypercolor status -j
hypercolor zones list -j
```

Lists have their rows in `items`, and a `total`:

```json
{
  "items": [
    {
      "id": "01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e",
      "name": "Desk",
      "role": "primary",
      "enabled": true,
      "brightness": 1.0,
      "effect": { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
      "scene": { "id": "01a24f2e-05b4-7449-819b-822b9d2393e4", "name": "Default", "mutation_mode": "live" }
    }
  ],
  "total": 1
}
```

(Shortened.) Zone brightness is a fraction in JSON, from 0.0 to 1.0, while the arguments of commands are percent, from 0 to 100.

| Exit code | Meaning |
|---|---|
| `0` | It worked |
| `1` | It failed: Hypercolor is not reachable, a name does not exist, or the change was refused. The reason is on standard error |
| `2` | The command line was wrong, or `status --watch` could not connect |

```bash
if ! hypercolor status -j > state.json; then
  echo "Hypercolor is not answering" >&2
fi
```

## Read, change, look

Names have to be complete. Upper and lower case don't matter, and for effects neither do spaces and punctuation: `bubble-garden` is Bubble Garden. A part of a name is an error, so look names up first.

```bash
# What is there?
hypercolor zones list -j | jq -r '.items[] | "\(.name): \(.effect.name // "nothing"), from \(.scene.name)"'

# What fits?
hypercolor effects list --category ambient -j | jq -r '.items[].name'
hypercolor effects list --audio -j | jq -r '.items[].name'          # reacts to sound

# Which controls does it have, and what range?
hypercolor effects info borealis -j | jq '.controls[] | {id, kind, min, max, labels, default_value}'

# Play it in one zone, then tune it while it runs
hypercolor effects activate borealis --zone Desk --param speed=3 --param palette=Ice
hypercolor effects patch --zone Desk --param speed=2

# How does it look?
hypercolor effects capture -o look.png
```

- **Always check the range.** `speed` runs from 1 to 10 in one effect and from 0 to 100 in another. A value beyond the limit is brought back to it without an error.
- **Tune with `patch`.** `activate` puts every control you leave out back to its default.
- **Leave out `--zone`** and the effect goes to the primary zone. `brightness set`, `effects pause`, and `effects stop` then apply to the whole rig.
- **The capture shows what is drawn**, before it is reduced to one color per LED. With several zones, each is drawn where its lights sit in the layout, and the rest is black.
- **Pause, don't stop.** `effects pause` keeps everything for `effects resume`. `effects stop` clears it.

## Put it back

Applying an effect replaces what the zone showed, and there is no undo command. Make one:

```bash
hypercolor scenes snapshot "Before" --zone Desk -j | jq -r .id   # prints the new scene's ID
hypercolor effects activate borealis --zone Desk

# and back
hypercolor scenes activate <scene-id> --zone Desk
```

Use the ID and not the name. Two scenes can have the same name, and then the name finds neither of them.

This brings the look back, but not the scene. If the zone was showing a saved scene that is not locked, the new effect was saved into it. To try things without touching any scene you have, use a scene of your own:

```bash
hypercolor scenes create "Trying out" --zone Desk -j | jq -r .id
hypercolor scenes activate <scene-id> --transition 0
hypercolor zones list -j | jq -r '.items[] | select(.name == "Desk") | .scene.id'
```

The last command should print the same ID. If it prints another one, a scene with a higher priority is on top, and your changes would be saved into that scene. Otherwise try what you like, then delete the scene. The zone goes back to what is underneath:

```bash
hypercolor effects activate borealis --zone Desk
hypercolor scenes delete <scene-id> --yes
```

[Scenes and snapshots](@/guide/scenes-and-snapshots.md) explains how scenes stack.

## Lights on a schedule

Hypercolor does not switch scenes by itself. Save the look as a scene, then let your system put it on. An agent can write any of these for you. Ask it to run the command once first, and to tell you how to remove it.

A scheduler has a shorter `PATH` than your terminal, so use the full path that `command -v hypercolor` prints.

**cron**, on Linux and macOS, with `crontab -e`:

```text
0 19 * * *  /usr/bin/hypercolor scenes activate "Evening" --transition 5000
0 23 * * *  /usr/bin/hypercolor scenes activate "Night" --transition 10000
```

**A systemd timer**, on Linux. Unlike cron, it catches up when the computer was asleep. Save this as `~/.config/systemd/user/hypercolor-evening.service`:

```ini
[Unit]
Description=Evening lights

[Service]
Type=oneshot
ExecStart=/usr/bin/hypercolor scenes activate "Evening" --transition 5000
```

And this as `~/.config/systemd/user/hypercolor-evening.timer`:

```ini
[Unit]
Description=Evening lights at 19:00

[Timer]
OnCalendar=19:00
Persistent=true

[Install]
WantedBy=timers.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now hypercolor-evening.timer
```

**Task Scheduler**, on Windows, in PowerShell:

```powershell
$call = "Invoke-RestMethod -Method Post " +
  "-Uri 'http://localhost:9420/api/v1/scenes/Evening/activate'"
$action = New-ScheduledTaskAction -Execute 'powershell.exe' `
  -Argument "-NoProfile -WindowStyle Hidden -Command `"$call`""
$trigger = New-ScheduledTaskTrigger -Daily -At 7pm
Register-ScheduledTask -TaskName 'Hypercolor Evening' -Action $action -Trigger $trigger
```

**Home Assistant** is the best choice for sunset, arriving home, or a film starting. The [Hypercolor integration](https://github.com/hyperb1iss/hypercolor-hass) turns each saved scene into a scene entity that any automation can use.

If you may rename the scene later, use its ID, which `hypercolor scenes list -j` shows.

## Lights that tell you something

A signal should also go away again. Prepare a scene for it once, and check as [above](#put-it-back) that the zone shows it before you fill it:

```bash
hypercolor scenes create "Build failed" --zone Desk -j | jq -r .id
hypercolor scenes activate <scene-id> --transition 0
hypercolor zones list -j | jq -r '.items[] | select(.name == "Desk") | .scene.id'
```

```bash
hypercolor effects activate "Solid Color" --zone Desk --param color=#ff1030
hypercolor scenes deactivate <scene-id>
```

Then put it on and take it off from your script. The zone returns to what it was showing:

```bash
if make; then
  hypercolor scenes deactivate <scene-id> || true
else
  status=$?
  hypercolor scenes activate <scene-id> --transition 0 || true
  exit "$status"
fi
```

The red stays until the next build succeeds, or until you take the scene off. With `|| true`, a build never fails because the lights could not be reached.

## Find out what is wrong

```bash
hypercolor diagnose -j | jq '.checks[] | select(.status != "pass")'
hypercolor devices list -j | jq -r '.items[] | "\(.status)\t\(.name)"'
hypercolor devices unclaimed                        # USB devices no driver has taken
hypercolor effects console --level error            # what a broken effect printed
hypercolor diagnose --system --report report.json   # a file to attach to a bug report
```

[Troubleshooting](@/troubleshooting/_index.md) starts from what you see. The `hypercolor-control` [skill](@/agents/skills.md) teaches an agent to do the same.

To follow changes, use `hypercolor status --watch` instead of asking again and again.

## Another computer

Hypercolor answers only its own computer until you [open it to your network](@/api/auth-and-security.md). After that, give the command the address and the key:

```bash
export HYPERCOLOR_HOST=192.168.1.50
export HYPERCOLOR_API_KEY="your-key"
hypercolor status
```

`hypercolor servers discover` finds Hypercolor on your network. To switch between several, save each one as a profile and choose it with `--profile`:

```bash
hypercolor config profile add studio --host 192.168.1.50
hypercolor --profile studio status
```

| Variable | Flag | Default |
|---|---|---|
| `HYPERCOLOR_HOST` | `--host` | The profile's, or `localhost` |
| `HYPERCOLOR_PORT` | `--port` | The profile's, or `9420` |
| `HYPERCOLOR_API_KEY` | `--api-key` | None |
| `HYPERCOLOR_PROFILE` | `--profile` | None |

A flag wins over its variable. On the computer Hypercolor runs on, no key is needed.

## Commands that look alike

| Command | What it is about |
|---|---|
| `hypercolor server` | The Hypercolor you are connected to: its version and health |
| `hypercolor servers` | Other Hypercolors on your network |
| `hypercolor service` | Starting and stopping Hypercolor on this computer, on Linux and macOS. On Windows, use the desktop app |
| `bunx hypercolor` | A different program, for [building effects](@/effects/sdk-cli-reference.md) in an SDK workspace |
