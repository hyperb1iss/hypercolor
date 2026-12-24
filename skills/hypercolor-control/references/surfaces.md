# MCP, CLI, and REST

## MCP

### Selectors

| Argument | Accepts |
|---|---|
| `zone` on `set_effect`, `set_color`, `set_brightness`, `set_output_power`; each entry of `zones` | ID, or the complete name in any case |
| Everything else that names a thing (`query`, `effect`, `effect_id`, `name`, `device`, `layer`, `outputs`, and `zone` on `add_layer`, `clear_zone`, `adjust_controls`) | ID, then complete name in any case, then a part of a name if only one thing matches |

An ambiguous part fails with the `candidates` in the error details; nothing changes. A layer
that `set_effect` or the CLI made has no name, so address it by ID, from the result of
`set_effect` or from `GET /scene`. A screen's zone is refused where a lighting zone is
expected.

### Control values

`set_effect`, `add_layer`, and `set_display_face` take plain JSON:

```json
{ "query": "Borealis", "controls": { "speed": 3, "palette": "Ice" } }
```

`adjust_controls`, `PATCH …/controls`, and layer bodies in REST take tagged values:

```json
{ "zone": "Desk", "layer": "<layer id>", "values": { "speed": { "kind": "float", "value": 3 } } }
```

| The control is a | Send |
|---|---|
| number, hue | `{"kind":"float","value":3}`. Out of range is clamped to the control's limits without an error |
| boolean | `{"kind":"bool","value":true}` |
| combobox | `{"kind":"enum","value":"Ice"}`, one of its `labels` in any case |
| color | `{"kind":"text","value":"#1e90ff"}`. `color_rgb` is refused here; it is for device controls |
| text, sensor | `{"kind":"text","value":"cpu_temp"}` |

`clear_bindings` in the same call detaches a control that a sensor or the audio drives.

### What the server does not tell you

- Input is strict. An unknown argument is an error, not a warning.
- Go by the tool list you were given. A server that reaches Hypercolor from elsewhere can leave out
  tools named here, and the `hypercolor://` resources.
- Nothing is pushed. Resources are read on demand, so read again after a change.
- `transition` on `set_effect` accepts only `{"type":"cut"}`. For a fade, put on a scene with
  `transition_ms`.
- There is no tool for deleting a scene, creating or renaming zones, layouts, pairing,
  discovery, or config.
- `inspect_zone` returns a `revision` and `run_epoch`. Pass both to `activate_scene` or
  `deactivate_scene` and the call is refused if anyone changed a scene or a zone in between. Saving
  a scene is a change too, so take the pair from the latest answer. The power and brightness of the
  whole rig are not covered.
- `inspect_zone` reports `delivery` counters for whole devices: writes that completed, failed, or
  were declined. Completed writes show that frames leave Hypercolor, not that a lamp lit up.
- `set_zone_control {zone, owner:"vendor"}` makes Hypercolor let go of a zone's network devices so
  their own app can use them, until you pass `owner:"hypercolor"` or the daemon restarts. Use it
  only when the owner asks. A device in `pending_devices` has not let go yet; repeat the call. To
  repeat it or to take devices back, name the zone you released them from, even if a device has
  moved to another zone since.

### Turning it on

MCP is off until the owner enables it, in the web UI (Settings, Network, Advanced, then
**AI assistants**) or with the first command here. The change takes effect at the next start. Run
both on the machine whose lights you mean, because `service` always acts on the local one:

```bash
hypercolor --host 127.0.0.1 config set mcp.enabled true
hypercolor service restart        # Linux service or macOS LaunchAgent
```

With the desktop app, quit it from the tray menu and open it again instead. The endpoint is
`http://localhost:9420/mcp`. Then register it, for example
`claude mcp add --transport http hypercolor http://localhost:9420/mcp` or
`codex mcp add hypercolor --url http://localhost:9420/mcp`, and start a new session.

| Symptom | Cause |
|---|---|
| A client gets 404 or 405, or `curl localhost:9420/mcp` returns the web UI's HTML | MCP is off, or the daemon has not restarted since. An enabled server answers that `curl` with 406 |
| `Forbidden: Host header is not allowed` | You reached the daemon by a name or address other than `localhost` or `127.0.0.1`. Use a tunnel (below) |
| 401 or 403 with a key set | MCP needs the control key. A read-only key cannot use it at all |

## CLI

### Where it is

On Linux, and with the Homebrew formula, `hypercolor` is on `PATH`. The macOS app keeps it at
`/Applications/Hypercolor.app/Contents/MacOS/hypercolor`. The Windows installer does not add it
to `PATH`; find the current copy in PowerShell:

```powershell
Get-ChildItem "$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe" |
  Sort-Object LastWriteTime | Select-Object -Last 1 -ExpandProperty FullName
```

`Hypercolor.exe` one level up, in `Hypercolor\` itself, is the desktop app and not the CLI. If
you cannot find it, use REST.

### JSON

`-j` works on every command and prints the REST `data` payload. Any failure exits non-zero
with the reason on stderr.

- Lists are `{"items": [...], "total": N}`.
- `status -j`: `active_effect` and `active_scene` (one name each, or null),
  `global_brightness` (0 to 100), `render_loop.{state,fps_tier,target_fps,delivered_fps}`.
  One name cannot describe a rig with several zones; use `zones list -j` there.
- `zones list -j`: `id`, `name`, `role`, `enabled`, `brightness` (0.0 to 1.0), `member_count`,
  `effect.{id,name}`, `scene.{id,name,mutation_mode}`.
- `devices list -j`: `id`, `name`, `status` (`known`, `connected`, `active`, `reconnecting`,
  `disabled`), `total_leds`, `segments`, `origin.driver_id`.
- `scenes list -j`: `covers` is the zones a scene has a look for, `active_zones` the ones
  showing it now.
- `effects info <name> -j`: `controls[].{id,kind,min,max,labels,default_value}` and `presets`.
  The table view leaves the controls out.

`--param key=value` parses the value as JSON and falls back to a string, so `speed=3`,
`palette=Ice`, `trails=true`, and `color=#1e90ff` all do what they look like. `patch` and
`reset` act on the zone's topmost effect that covers the whole zone. Anything deeper needs
`adjust_controls` or REST with a layer ID.

`hypercolor status --watch` follows live changes. Use it instead of polling in a loop.

## REST

Base `http://localhost:9420/api/v1`. Responses are `{"data": …, "meta": …}`, errors
`{"error": {"code", "message", "details"}}`. In a path, a scene, zone, or effect can be its ID
or its complete name, URL-encoded. A layer is always its ID.

| Job | Request |
|---|---|
| Everything that is on now, with layer IDs | `GET /scene` |
| Zones | `GET /scene/zones`, `PATCH /scene/zones/{zone}` `{"brightness":0.4,"enabled":true,"audio":"none"}` |
| Global power and brightness | `GET /output`, `PATCH /output` `{"power":"paused","brightness":0.5}` |
| Apply an effect | `POST /effects/{id}/apply` `{"zone":"<zone ID>","controls":{…}}` with tagged control values. This and the preset apply refuse a zone name |
| Patch a layer | `PATCH /scene/zones/{zone}/layers/{layer}/controls` `{"values":{…}}`. The zone and layer belong in the path only |
| Put a scene on | `POST /scenes/{id}/activate` `{"zones":["Desk"],"transition_ms":1000}` |
| Take one off | `POST /scene/deactivate` `{"scene":"Movie Night","zones":["Desk"]}` |
| Save the look | `POST /scenes/snapshot` `{"name":"Evening","zones":["Desk"]}` |
| A picture of the rig, or of one zone | `GET /canvas/frame?width=480`, `GET /scene/zones/{zone}/frame?width=320` |
| Screens and faces | `GET /displays`, `PUT /displays/{id}/face`, `GET /displays/{id}/frame` |
| What changed recently, and who did it | `GET /system/audit?limit=20` |

`GET /openapi.json` under the same base is the full contract of the version that is running.

## Keys and other machines

On the daemon's own machine nothing needs a key, with one exception: switching on or
redirecting a microphone, keyboard, mouse, or screen capture is refused without a control
credential. That is the owner's decision to make in the desktop app or the config file. Tell
them; do not look for a way around it.

From another machine the daemon must be opened to the network and usually wants a key:

- CLI: `hypercolor --host <host> --api-key <key> …`, or `HYPERCOLOR_HOST` and
  `HYPERCOLOR_API_KEY`. `hypercolor servers discover` finds daemons on the network.
- REST: `Authorization: Bearer <key>`.
- MCP: tunnel it, because `/mcp` answers only to `localhost`:
  `ssh -o ExitOnForwardFailure=yes -L 19420:127.0.0.1:9420 <host>`, then register
  `http://localhost:19420/mcp`. A port of its own keeps you from reaching a daemon on this
  machine by mistake. The tunnel ends on the daemon's own machine, so no key is needed.

Never print a key, put it in a script you hand over, or commit it.
