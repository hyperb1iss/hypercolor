# Troubleshooting

Read first, change second. These three commands decide most cases, and change nothing:

```bash
hypercolor diagnose -j
hypercolor zones list -j
hypercolor devices list -j
```

`diagnose` over MCP returns the same report. A `warning` on output queues is usually harmless:
slower devices skip frames on purpose. If the CLI cannot reach the daemon at all, try
`curl -s http://localhost:9420/health`, then `hypercolor service status`, or look for the
app's tray icon.

Many fixes are the owner's to make: plugging, permissions, quitting other software. Say which
step you need and why. The public guide is
https://hyperb1iss.github.io/hypercolor/troubleshooting/.

## Everything is dark

Read the detail of the `render_loop` check:

| Detail contains | Cause | Fix |
|---|---|---|
| `a manual pause` | Someone paused output. A pause outlives restarts | `hypercolor effects resume` |
| `the last effect was stopped` | The layers were cleared | Apply an effect or a scene |
| `paused while the session sleeps` | The computer is locked or asleep | Unlock it, or change `[session]` in the config |
| `parked=no_output_consumers` | No connected device wants frames | Go to "A device is missing" |
| only `state=running` | It is drawing | Check brightness, global times zone, then the next section |

## One zone, or one device, is dark

Look at the zone in `zones list -j`: `enabled` false, `brightness` near zero, no `effect`, or
`member_count` 0. A scene that covers the zone but holds nothing for it also makes it dark;
its name is in `scene.name`.

If the zone is fine and one device in it is not, look at the device:

- **`status` is `known`.** It was found but is not in any zone, or could not be opened. In
  `GET /scene`, look for its `layout_device_id` among the `members` of the zones. If it is
  missing there, it is waiting for someone to assign it; see `zones-and-scenes.md`.
- **`reconnecting`.** The connection drops. Cable, power, Wi-Fi, or another program.
- **`disabled`.** Switched off by the owner.
- **`connected` or `active`.** It is open. `hypercolor devices identify <device>` flashes it.
  If it flashes, the wiring works and the zone, layout, or effect is the problem.

## A device is missing

`hypercolor devices unclaimed` lists USB hardware no enabled driver has taken.

- **"Claimable By" names a driver.** Supported, but switched off. Ask, then run
  `hypercolor config set drivers.<id>.enabled true` and
  `hypercolor devices discover --target usb`.
- **"no native protocol".** No driver. OpenRGB may cover it (below).
- **Not listed at all.** The computer does not see it either: cable, port, or power.

When a device is listed but will not open, check in this order:

1. The `competing_software` check. Two programs cannot drive one device. On macOS Hypercolor
   cannot detect them, so ask.
2. Linux permissions: `70-hypercolor.rules` in `/etc/udev/rules.d` or `/usr/lib/udev/rules.d`,
   and the device replugged since. Someone logged in at the computer needs no group. Their user
   must be in the group `users` if the daemon runs without a local login, or if the file is still
   `99-hypercolor.rules` from 0.11.0 or older.
3. The daemon log, for `lifecycle connect action failed`: `hypercolor service logs --lines 200`.
   With the desktop app, the tray menu has "Open Logs Folder".

A network light must be on the same network, awake, and often paired
(`hypercolor devices pair <device>`; some want a button press on the hardware within seconds).

## Wrong colors

- **Red and green swapped, everywhere on one strip.** Color order. `hypercolor devices controls
  <device>` shows whether the driver has the setting. The Adalight and pixel-controller drivers
  take `color_order` in their config section. Set it here or in the controller's own firmware,
  not in both.
- **Every light shows one flat color.** The outputs are stacked on one spot in the layout, or
  the effect really is one color. Try Borealis to tell them apart, then fix it in Studio.
- **Washed out or white.** The effect's saturation and brightness controls, before the
  hardware. `capture_canvas` shows what the effect intended.
- **The pattern runs backwards or in the wrong place.** The layout. For a PC build, the
  `rig-setup` skill does this properly.

## Stutter and low frame rate

`hypercolor status` shows the render tier. The daemon steps down by itself under load and back
up when there is room. Do not lower the target frame rate, canvas size, or any cap to "fix" it.

**The tier is low: the whole rig is slow.** Apply Rainbow for ten seconds. If the tier recovers,
that effect is too heavy, or shown in too many zones at once. If not, the machine is the limit:

```bash
hypercolor status -j | jq '.compositor_acceleration'
```

A `fallback_reason` there means the graphics card is not being used. A daemon started by hand
from a low-priority shell also paces badly on Linux; use the service.

**The tier is full: one device is slow.** Read `snapshot.device_output.items[]` from
`hypercolor diagnose -j`:

| Field | Reading |
|---|---|
| `fps_sent` near `fps_target` | Healthy, whatever `frames_dropped` says |
| `fps_sent` far below `fps_target`, high `avg_write_ms` | Slow transport: a shared USB hub, or Wi-Fi |
| high `avg_queue_wait_ms` on several devices at once | A shared bus, or load upstream of all of them |
| `errors_total` rising, `last_error` set | That device or its cable |
| `worker_finished` true | It stopped receiving frames. Replug it, and report the bug if it recurs |

**Previews are smooth and the lights are not.** Compare
`snapshot.render.latest_frame.output_frame_source`: `current_frame` is normal. A steady
`published_frame` with `gpu_sample_stale` true means the lights are repeating old samples.

## An effect froze or shows nothing

Run `hypercolor effects console --level error`, or call `get_effect_console`. Then apply a
different effect.

- The other one works: the first is broken. The `effect-livecoding` skill covers fixing it.
- Every HTML effect fails: the embedded browser engine is down. Restart the daemon.
- "cooling down after repeated failures": wait for the time it names, then apply again.

## No reaction to audio, keys, or the screen

Screen and input capture stay off until the owner allows them, and any capture runs only
while something asks for it. Apply an effect that uses the input, in a zone that is on,
before you judge. `hypercolor diagnose --check input` reports the
state.

- **Audio.** Test with Audio Pulse. `hypercolor audio devices` stars the active source, which
  should be the system monitor and not a microphone. One zone alone ignoring music has its
  own switch: `PATCH /scene/zones/{zone}` `{"audio":"rig"}`.
- **Screen or keys.** They are switched on in the desktop app's Settings. On macOS the owner
  must also grant the permission, and these commands make the system ask:
  `hypercolor access authorize-screen-recording`,
  `hypercolor access authorize-input-monitoring`. Each answer names the process that holds the
  grant, which may be the app and not the daemon you are talking to.

## Someone or something changed my lights

```bash
curl -s 'http://localhost:9420/api/v1/system/audit?limit=20'
```

Newest first: when, which call, which program and address, which files it touched. For going
back further than a scene can, `hypercolor-daemon history list` shows earlier versions of each
stored file, and `history restore` puts one back while the daemon is stopped. Ask before you do
that; it rolls back everything in the file.

## OpenRGB as a fallback

For hardware without a native driver only. `openrgb_status` or `hypercolor openrgb status`
reports the installation, permissions, and which devices native drivers already own;
`hypercolor openrgb hints` prints the next steps for this system. The MCP prompt
`openrgb_setup` walks through it.

- A native driver keeps its device until the owner disables that driver.
- `partition`, `start`, and `stop` work only on the daemon's own machine.
- A hub usually cannot report how many LEDs hang on it. Ask the owner for the count, then
  `hypercolor openrgb resize <device> <zone> <count>`.
- Saved is not the same as lit. Confirm with the owner's eyes.
