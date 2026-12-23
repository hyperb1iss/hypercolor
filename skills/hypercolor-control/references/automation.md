# Schedules and triggers

Hypercolor keeps no schedule and watches for no events. Prepare a scene once, check it with
the owner, then let the machine's own scheduler put it on. Use absolute paths and IDs: a
scheduler has a short `PATH`, and an ID survives a rename.

```bash
command -v hypercolor                                   # the path to use below
hypercolor scenes list -j | jq -r '.items[] | "\(.id)  \(.name)"'
```

Prefer a scene over a list of effect commands. It fades in, it can cover only some zones, and
taking it off restores what was there. Run the exact command by hand before you schedule it.
Show the owner what you installed and how to remove it.

## cron (Linux, macOS)

```text
0 19 * * *  /usr/bin/hypercolor scenes activate "Evening" --transition 5000
0 23 * * *  /usr/bin/hypercolor scenes activate "Night" --transition 10000
```

## systemd timer (Linux)

Better than cron on a laptop, because `Persistent=true` catches up after sleep.
`~/.config/systemd/user/hypercolor-evening.service`:

```ini
[Unit]
Description=Evening lights

[Service]
Type=oneshot
ExecStart=/usr/bin/hypercolor scenes activate "Evening" --transition 5000
```

`~/.config/systemd/user/hypercolor-evening.timer`:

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
systemctl --user start hypercolor-evening.service       # try it now
```

## Task Scheduler (Windows)

The CLI is not on `PATH` and its folder changes with each update, so call REST:

```powershell
$call = "Invoke-RestMethod -Method Post " +
  "-Uri 'http://localhost:9420/api/v1/scenes/Evening/activate'"
$action = New-ScheduledTaskAction -Execute 'powershell.exe' `
  -Argument "-NoProfile -WindowStyle Hidden -Command `"$call`""
$trigger = New-ScheduledTaskTrigger -Daily -At 7pm
Register-ScheduledTask -TaskName 'Hypercolor Evening' -Action $action -Trigger $trigger
```

To set the fade as well, put the call in a `.ps1` file and send
`-ContentType 'application/json' -Body '{"transition_ms":5000}'`. JSON quotes do not survive
inside `-Command`.

## Home Assistant

With the Hypercolor integration (https://github.com/hyperb1iss/hypercolor-hass) every saved
scene is a scene entity, so an ordinary automation covers sunset, arrival, or a film starting:

```yaml
automation:
  - alias: Evening lights
    triggers:
      - trigger: sun
        event: sunset
    actions:
      - action: scene.turn_on
        target:
          entity_id: scene.evening      # pick the real entity in Home Assistant
```

To light Hypercolor zones and ordinary lamps together, integration 0.12 adds
`hypercolor.apply_look` (areas, floors, or an explicit `whole_house: true`). Call it with
`preview: true` first and check `targets` in the response: `skipped` entries carry a reason.
`remember_as` plus `restore_after` (seconds) makes the look temporary, and
`hypercolor.restore_look` undoes it by name. Send both on the first real call: undo returns to
the lighting from just before the call that carried them. A paused rig stays paused.

## A build, a test run, a long command

A signal should leave by itself. Put a scene on, and take that same scene off when it has done
its job. Prepare it once, and note the ID that the first command prints:

```bash
hypercolor scenes create "Build failed" --zone Desk -j | jq -r .id
hypercolor scenes activate <scene-id> --transition 0
hypercolor zones list -j | jq -r '.items[] | select(.name == "Desk") | .scene.id'
```

If the last command prints another ID, a scene with a higher priority is on top, and the next
step would change that one. Otherwise fill the scene and take it off again:

```bash
hypercolor effects activate "Solid Color" --param color=#ff1030 --zone Desk
hypercolor scenes deactivate <scene-id>
```

Then, in the script:

```bash
if make; then
  hypercolor scenes deactivate <scene-id> || true
else
  status=$?
  hypercolor scenes activate <scene-id> --transition 0 || true
  exit "$status"
fi
```

The red stays until the next build succeeds, or until someone takes the scene off.

`|| true` matters: the lights being unreachable must never fail somebody's build.
