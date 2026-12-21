---
name: hypercolor-control
description: >-
  Use this skill when an agent needs to inspect or control a running
  Hypercolor daemon, browse or activate effects, patch live controls, adjust
  brightness, manage scenes and snapshots, or install built HTML effects from an
  authoring workspace. Triggers on "hypercolor", "list effects", "apply
  effect", "patch controls", "install effect", "rescan effects", "brightness",
  "scene", "snapshot scene", or any request to control the daemon from Claude Code.
---

# Hypercolor Control

Hypercolor exposes three control surfaces. Choose the right one before acting.

- **MCP tools** are the canonical agent surface: twenty-seven typed tools the daemon serves directly, reachable in Claude Code as `mcp__hypercolor__<tool>`. Prefer them when they are connected.
- **Bare `hypercolor`** is the Rust system CLI for the daemon on `localhost:9420`. It covers everything MCP does not: devices, driver and device control surfaces, layouts, library, audio, permissions, config, and daemon lifecycle.
- **`bunx hypercolor`** inside an effect workspace is the Bun authoring CLI for building, validating, and installing HTML effects.

## MCP tools

The daemon mounts its MCP server over Streamable HTTP at `/mcp`, and only when the
daemon config carries `[mcp] enabled = true`. Until that flag is set the endpoint 404s
and the CLI is the only route in.

Twenty-seven tools, six resources, four prompt templates. Selector arguments (`query`,
`name`, `zone`, `layer`, `device`, `effect`, `effect_id`, and each entry of `outputs`)
all resolve in one fixed order: exact serialized ID, then exact case-insensitive name,
then a unique case-insensitive name substring. An ambiguous substring fails with the
candidate list instead of guessing. Use IDs or exact names for zones on
`inspect_zone`, `set_zone_control`, `set_effect`, `set_color`, `set_brightness`, `set_output_power`, and
all scene tools. The scene on `deactivate_scene` and effects on `compose_scene`
also require an ID or exact name.

Both `activate_scene` and `deactivate_scene` accept an optional `revision` and
`run_epoch` pair. Pass both from `inspect_zone` to avoid overwriting later
edits. When activating a new scene, pass the pair from the `compose_scene`
save response. Saving advances the revision. On conflict, inspect the
affected zones again and check for manual changes before retrying.

Read-only:

- `get_status` (no arguments): active effect, brightness, the lighting `zones`, connected device count, FPS metrics, audio and screen input status, uptime
- `inspect_zone` (required `zone`, optional `outputs`) returns members, layers, the owner scene, and global output. Brightness values here range from 0 to 1. Preview `add_layer` targets with the same output selectors. The result lists resolved member IDs in `selected_outputs`. Device transport counters in `delivery` cover the whole device. Check `sampled_at_ms` and `unobserved_outputs` before reporting delivery. A completed send cannot confirm that a lamp lit up.
- `get_devices` (`status` one of `all`, `connected`, `disconnected`; `driver_id`; `backend_id`)
- `list_effects` (`category`, `audio_reactive`, `query`, `limit` default 20, `offset` default 0)
- `list_scenes` (`enabled_only`)
- `get_layout` (no arguments): device positions, zones, topology
- `get_audio_state` (no arguments): levels, beat detection, spectrum
- `get_sensor_data` (`label` optional): CPU, GPU, memory, raw component temperatures
- `diagnose` (no arguments): canonical checks, summary counts, captured status snapshot
- `openrgb_status` (no arguments): host installation, SDK probes, permissions, ownership, and native-first coverage
- `capture_canvas` (`frames` 1-8 default 1, `interval_ms` default 250, `width` default 320, `format` one of `jpeg`, `png`): the composed canvas as image content blocks, one per frame, plus frame metadata. `fresh: false` means no new full-size frame arrived during the wait
- `get_effect_console` (`after`, `limit` default 100, `effect`, `level` one of `debug`, `log`, `warn`, `error`): what HTML effect pages printed, including uncaught script errors with lines in the author's file, after a cursor

Mutating, not destructive:

- `set_brightness` (`brightness` 0-100, required, plus `zone`) sets global brightness, or one zone's with `zone`
- `set_zone_control` (required `zone` by ID or exact name, and `owner` of `vendor` or `hypercolor`) releases or reclaims whole network controllers for this daemon run. Use it only for an explicit handoff. Shared controllers or unassigned outputs prevent release. USB and disabled devices stay untouched. Check `released_devices` and `pending_devices` in `inspect_zone`. If a disconnect failed, retry with `vendor` on the original zone. Never report pending controllers as released. Release cannot prove the vendor app took over or restored any previous state. Reclaim the original zone with `hypercolor` to respect global pause.
- `set_output_power` (`state` one of `running`, `paused`, required, plus `zone`) pauses or resumes all output without discarding the active effect, controls, preset provenance, or scene state. With `zone` it switches only that zone on or off, and the result's `global_state` shows whether output is running at all
- `adjust_controls` (`zone` and `layer` required, plus `values` and `clear_bindings`) atomically patches one live layer
- `create_scene` (`name` required, plus `description`, `enabled`, `mutation_mode` one of `live`, `snapshot`, and `zones`, the zones it covers by ID or exact name, every zone when omitted) creates a scene with nothing in its zones yet
- `compose_scene` (required `name` and `zones`) previews a look by default. Each entry takes a `zone` ID or exact name, optional `brightness` (0 to 100) and `enabled`, and one of `color` (hex RGB), `effect` (ID or exact name) or `role` (key in the optional `palette` map of hex colors). Omit content to keep the layers. Check the resolved targets, then repeat with `preview: false` and the preview's `revision` and `run_epoch` to save a locked scene. Activate the returned `scene_id` separately.
- `snapshot_scene` (required `name`, optional `description` and `zones`) saves the current look as a locked scene without activating it. Omitting `zones` captures the whole rig.
- `deactivate_scene` (required `name`, optional `zones`) removes only the scene with that ID or exact name. Omit `zones` to take it off everywhere. Newer scenes stay on.
- `add_layer` (`effect` required, plus `zone`, `outputs`, `blend`, `opacity`, `controls`) stacks one effect on top of a zone's layers without replacing anything. `zone` defaults to the primary zone. `outputs` limits the layer to part of the zone: each entry names one output, or a device for every output of it the zone holds. Leave it out for the whole zone. Every call adds another layer

Destructive. These six are the ones the tool definitions flag `destructive`, because
each replaces or clears state that no single-field undo restores. Read current state
before calling them:

- `set_effect` (`query` required, plus `zone`, `brightness` (0 to 100), `enabled`, `controls`, and `transition`) replaces one zone's whole-zone layers with one effect, the primary zone's when `zone` is omitted. The zone switches on by default. Pass `enabled: false` to stage it while off. Layers that `add_layer` limited to some outputs stay on top. `transition` is an object, `{"type": "cut"}`, never the bare string.
- `set_color` (`color` required, plus `zone`, `brightness`, `zone_brightness` and `enabled`) sets a solid color on one zone. Power and targeting follow `set_effect`. Use `brightness` for the layer and `zone_brightness` for the zone (both 0 to 100). `color` accepts CSS names, hex, `rgb()`, `hsl()`, or a natural-language description.
- `clear_zone` (`zone` optional) clears one non-display zone's layer stack, scoped layers included, except a layer scoped only to screens. Omitting `zone` clears every non-display zone and quiesces output.
- `activate_scene` (`name` required, plus `transition_ms` default 1000 and `zones`, to put it on in some of the zones it covers; `Default` takes saved scenes off)
- `set_display_face` (`device` required, plus `effect_id`, `clear`, `scope` one of `default`, `scene`, and `controls`)
- `install_effect` (`html` required, plus `file_name`) validates and installs one HTML page, replacing an installed effect with the same file name in place. It returns `console_after`, the console cursor to read the new page's output from. Writing or debugging an effect is its own loop: follow the `effect-livecoding` skill

Resources: `hypercolor://state`, `hypercolor://zones`, `hypercolor://devices`,
`hypercolor://effects`, `hypercolor://scenes`, `hypercolor://audio`. Prompt templates:
`mood_lighting`, `troubleshoot`, `setup_automation`, `openrgb_setup`.

### Control values have two wire forms

They are not interchangeable, and sending the wrong one is a hard parse failure.

`adjust_controls` takes canonical typed control values, adjacently tagged as
`{"kind": ..., "value": ...}`. Its own arguments wrap them alongside the two
selectors it needs:

```json
{
  "zone": "Desk",
  "layer": "1f0a7c2e-4b91-4f0e-9a6d-2c8f5b31d7e4",
  "values": { "speed": { "kind": "float", "value": 0.5 }, "trails": { "kind": "bool", "value": true } },
  "clear_bindings": ["speed"]
}
```

`layer` resolves by ID, exact name, or unique name substring, but layers that
`set_effect`, `hypercolor effects activate`, and `POST /effects/{id}/apply`
create carry no name at all, and the selector admits unnamed candidates only at
the ID stage. So read `inspect_zone` or `GET /api/v1/scene` and pass the layer's
UUID. A name works only for a layer somebody explicitly named.

The REST route `PATCH /api/v1/scene/zones/{zone}/layers/{layer}/controls` takes
the same control values but a **different body**. `PatchControlsRequest` is
`deny_unknown_fields` over exactly `values` and `clear_bindings`; the zone and
layer live in the path, so including them in the body is a hard parse failure,
not an ignored extra:

```json
{
  "values": { "speed": { "kind": "float", "value": 0.5 } },
  "clear_bindings": ["speed"]
}
```

Kinds are `null`, `bool`, `int`, `float`, `text`, `secret_ref`, `ip`, `mac`, `duration`,
`color_rgb`, `color_rgba`, `color_linear`, `gradient`, `rect`, `enum`, `flags`, `list`,
`map`, and `unknown`. The deserializer denies unknown fields, so a bare number where a
tagged object belongs fails outright rather than falling back.

`set_effect` and `set_display_face` take the other form: raw effect JSON, bare values
admitted against the addressed control's own schema.

```json
{ "query": "Aurora", "controls": { "speed": 0.5, "palette": "Ocean" } }
```

## Scene and zone model

There is no single global "active effect". Zones are partitions of the rig: each has an
ID, a name, a role (`primary`, `display`, or `custom`), the device segments assigned to
it, and a layout, and all of that stays the same under every scene. A scene is what zones
show: an ordered bottom-to-top layer stack, a brightness, and an enabled flag for each
zone it covers, which may be one zone or all of them. A layer is the addressable unit: it
has a stable ID, an optional name, a source (an effect with its controls and control
bindings, among others), blend mode, opacity, transform, and enabled flag.

Activating a scene changes the zones it covers and nothing else, so several can be on at
once. The live scene (`GET /api/v1/scene`) is every zone with what it shows, and each
zone's `scene` names where that comes from. Activating it for some zones leaves the rest
alone, even where it is already on. Deactivating gives zones back to the scene beneath;
name the scene to take off that one and not one somebody put on since. When a zone's `scene.mutation_mode` is `snapshot`, the saved scene is locked:
`adjust_controls`, `add_layer`, and `clear_zone` are refused there, while power,
brightness, `set_effect`, and `set_color` always work and never change the saved scene.

Owners often run one lighting zone per space ("Default zone" for the desk, "Theater"
next door), so "make the theater blue" means one zone, not the rig. List the zones
before acting on one: `get_status` (its `zones`), `hypercolor://zones`, or
`hypercolor zones list`. Each row has the name, ID, role, `enabled`, brightness (0-100
over MCP, 0.0-1.0 in CLI JSON), effect, member count, and the scene it shows. Pass a zone's ID or exact
name (any case) as `zone` (MCP) or `--zone` (CLI). A part of a name is refused with a
suggestion, so "Bed" never lands on "Bedroom"; an automation should store the ID,
which survives renames. Screens' `display` zones are left out of these lists and
refused as a zone; a screen's content goes through `set_display_face`.

| Change one zone | MCP                                     | CLI                                                  |
| --------------- | --------------------------------------- | ---------------------------------------------------- |
| Effect          | `set_effect` or `set_color` with `zone` | `hypercolor effects activate Aurora --zone Theater`  |
| Brightness      | `set_brightness` with `zone`            | `hypercolor zones set Theater --brightness 40`       |
| Power           | `set_output_power` with `zone`          | `hypercolor zones off Theater`, `zones on Theater`   |
| Clear           | `clear_zone` with `zone`                | `hypercolor effects stop --zone Theater`             |

Omit the zone and content (`set_effect`, `set_color`, `effects activate`, `patch`,
`reset`) goes to the primary zone, while brightness and
power (`set_brightness`, `set_output_power`, `brightness`, `effects pause`) cover the
whole rig and `effects stop` clears every zone. A zone's brightness scales beneath the
global level, and a zone that is on stays dark while global output is paused. Giving
`set_effect` or `set_color` a zone preserves global pause. Check `global_state` in
the reply. Omitting the zone resumes all enabled zones unless `enabled` is false.
Only resume global output when the user wants the whole rig running.

- `adjust_controls` needs both a zone and a layer, because a zone can stack several effect layers.
- `hypercolor effects patch` and `hypercolor effects reset` resolve the layer for you: the topmost whole-zone effect layer of `--zone`, or of the primary zone (or the first zone). When a zone stacks more than one effect, address the layer explicitly through `adjust_controls` or the REST route.

Read the live document with `hypercolor effects list -j` for the catalog and
`GET /api/v1/scene` for the zone and layer tree, whose layer IDs are what the patch
routes expect.

## Default workflow

Start with state discovery before changing anything:

```bash
hypercolor status
hypercolor effects list
hypercolor scenes active
```

When parsing output in automation, prefer JSON:

```bash
hypercolor status -j
hypercolor effects list -j
hypercolor library presets list -j
```

`--json` and its `-j` shorthand are global flags, so they work on every subcommand.

## Daemon control

Core runtime commands:

```bash
hypercolor status
hypercolor status --watch
hypercolor status --watch --interval 2
hypercolor effects list --search aurora
hypercolor effects info "Aurora"
hypercolor effects activate "Aurora" --param speed=6 --param palette=\"Ocean\"
hypercolor effects patch --param speed=8
hypercolor effects reset
hypercolor effects pause
hypercolor effects resume
hypercolor effects stop
hypercolor effects rescan
hypercolor brightness get
hypercolor brightness set 45
hypercolor zones list
hypercolor zones show Theater
hypercolor brightness set 40 --zone Theater
hypercolor scenes list
hypercolor scenes snapshot "Evening"
hypercolor scenes activate "Movie Night"
hypercolor scenes activate "Movie Night" --zone Theater
hypercolor scenes deactivate --zone Theater
hypercolor scenes deactivate "Movie Night" --zone Theater
hypercolor scenes activate default
hypercolor diagnose --system
```

`hypercolor status --watch` subscribes to the daemon's event WebSocket and re-renders on
state change, rate-limited to one render per `--interval` seconds (default 1). It is the right way to observe a
change landing; do not poll `hypercolor status` in a loop.

`effects pause` and `effects resume` patch global output power and are the
non-destructive alternative to `effects stop`; `zones off` and `zones on` are the same
for one zone. Pausing holds the active effect, its controls, and the scene exactly as
they are, so resuming needs no re-apply. `effects stop` clears the live scene and
cannot be undone that way.

The twelve `effects` subcommands are `list`, `activate`, `stop`, `pause`, `resume`,
`info`, `patch`, `reset`, `rescan`, `install`, `console`, and `capture`. The last
three are the effect authoring loop, covered by the `effect-livecoding` skill:
`install` uploads one HTML file (`--activate` applies it), `console` prints effect
script output after a cursor, and `capture` saves the composed canvas as an image.
Spatial layout work is a separate top-level command tree:

```bash
hypercolor layouts list
hypercolor layouts active
hypercolor layouts show "Desk"
hypercolor layouts preview "Desk"
hypercolor layouts apply "Desk"
```

Beyond effects, zones, scenes, and brightness, the CLI also carries `devices`, `controls`,
`drivers`, `layouts`, `audio`, `access`, `library`, `server`, `servers`, `service`,
`config`, `diagnose`, `completions`, and `tui`. Run `hypercolor <command> --help` before
guessing at a subcommand or flag.

### OpenRGB fallback setup

Call `openrgb_status` or use the `openrgb_setup` prompt before recommending the
bridge. The CLI exposes `hypercolor openrgb status`, `hints`, `partition`,
`start`, `stop`, and `resize <device> <zone> <size>`. Native drivers retain
ownership until the user disables them. Ask for hub LED counts before resizing.

Partition, start, and stop verify the daemon instance on the local filesystem;
a forwarded remote daemon cannot authorize local process control. Resize saves
a single zone without overwriting concurrent updates to other zones. A saved
change may await bridge reconciliation; do not report physical output as
verified until it has been checked.

### Host-input and screen-capture permissions

Screen-reactive and keyboard-reactive effects need OS-level authorization that the
daemon cannot grant itself. When those inputs stay dark, request them explicitly rather
than restarting anything:

```bash
hypercolor access authorize-input-monitoring
hypercolor access authorize-screen-recording
hypercolor access choose-screen-source
```

The three map onto `POST /api/v1/input/authorize`, `POST /api/v1/capture/authorize`, and
`PUT /api/v1/capture/source`. Nothing prompts for them implicitly at startup, so the
request has to be explicit. Each reports the grant owner that actually holds the
permission, which
is the fastest way to see that a grant landed on the app sidecar or a launchd service
rather than the daemon you are talking to. `choose-screen-source` presents the platform
picker, so it needs an owner that can show UI and returns the daemon's typed refusal when
that owner is headless.

## Diagnostics workflow

When diagnosing a running daemon, query telemetry before asking for pasted logs:

```bash
just diagnose
just diagnose -- --json
hypercolor diagnose --system -j
curl -s -X POST http://127.0.0.1:9420/api/v1/diagnose \
  -H 'content-type: application/json' -d '{"system":true}'
```

Use `just windows-diagnose` only when Windows service/PawnIO/SMBus environment state matters; the daemon render/output telemetry itself is cross-platform.

Read these fields first for LED jank:

- `snapshot.render.latest_frame.output_frame_source` is `current_frame`, `published_frame`, or `routed_reuse`
- `gpu_sample_stale`, `gpu_sample_deferred`, `gpu_sample_retry_hit`, `gpu_sample_queue_saturated`, `gpu_sample_wait_blocked`
- `sample_us`, `push_us`, `publish_us`, `devices_written`, `total_leds`
- `snapshot.device_output.items[]`: `backend_id`, `fps_sent`, `fps_queued`, `frames_dropped`, `avg_queue_wait_ms`, `avg_write_ms`, `last_error`
- `snapshot.usb`: USB actor display-lane wait counters

Interpretation:

- Smooth display previews with LED jank usually means LED sampling/output freshness, not effect rendering.
- `gpu_sample_stale=true` with `output_frame_source=published_frame` means LEDs reused older LED data while the visual path may still be smooth.
- `output_frame_source=current_frame` with `gpu_sample_retry_hit=true`, low sample/push times, and `wake_late` warnings usually means the app is ready but the OS woke the render thread late. On Windows, inspect active compiler/linker jobs before changing rendering or device code.
- `fps_queued` above `fps_sent`, rising `frames_dropped`, or high queue/write time points to device-output pressure.
- Drops on queues capped below render FPS are normal latest-frame replacement when `fps_sent` is near that queue's target and write latency/errors are clean.
- Multiple USB devices janking together points upstream or shared queue pressure; one device with errors points at that driver/transport.

## Effect authoring commands

The Bun authoring CLI has exactly four commands: `build`, `validate`, `install`, and
`add`. Anything else prints the help text and exits 1.

```bash
bunx hypercolor build --all
bunx hypercolor build --all --watch
bunx hypercolor build effects/aurora.ts --minify
bunx hypercolor validate dist/aurora.html
bunx hypercolor validate dist/aurora.html --strict --json
bunx hypercolor install dist/aurora.html
bunx hypercolor install dist/aurora.html --daemon
bunx hypercolor add ember --template canvas
```

There is no dev server and no watch-mode preview. `build --all --watch` is the iteration
loop: it rebuilds on every `.ts` or `.glsl` change under the entry roots and runs until
interrupted. Preview the result in the real daemon after installing it:
`hypercolor effects capture` shows what it draws and `hypercolor effects console`
shows what it throws.

Scaffolded TypeScript workspaces expose the same flow through package scripts:

```bash
bun run build
bun run validate
bun run ship
bun run ship:daemon
```

`bun run ship` copies validated artifacts into the user effects directory.
`bun run ship:daemon` uploads through `POST /api/v1/effects/install`. The plain-HTML
workspace template ships only `validate`, `ship`, and `ship:daemon`, since its effects
are hand-authored HTML with nothing to bundle.

## Install workflow

Preferred install sequence for built HTML effects:

```bash
bunx hypercolor validate dist/aurora.html
hypercolor effects install dist/aurora.html --activate
```

`hypercolor effects install` uploads through `POST /api/v1/effects/install`, which
registers the effect immediately, so no rescan is needed. Reinstalling the same
file name updates that effect in place and keeps its id. `bunx hypercolor install
dist/aurora.html --daemon` takes the same route from a Bun workspace.

If no daemon is running yet, local install still works:

```bash
bunx hypercolor install dist/aurora.html
```

That writes into `$XDG_DATA_HOME/hypercolor/effects/user/`, which the daemon
will pick up on boot or via `hypercolor effects rescan`.

## Behavioral guidance

- Inspect first. Do not guess the active scene, its zones, or brightness.
- Reach for the MCP tools when they are connected, and the CLI when they are not or when the work is outside their twenty-seven.
- After a visual change, look before you report: `capture_canvas` or `hypercolor effects capture` for the picture, `get_effect_console` or `hypercolor effects console --level warn` for script errors.
- Prefer targeted actions over restarting the daemon.
- Prefer `pause` over `stop`, and `clear_zone` over a whole-scene clear, whenever the narrower action does the job.
- Validate HTML artifacts before installing them.
- Use JSON output when another tool or script needs to consume the result.
- After installing a new effect, confirm it appears in `hypercolor effects list` before applying it.
- If a control patch fails, read the control definitions from `hypercolor effects info <name> -j` (the table view omits them) and retry with values that match the declared types and the right wire form.

## Example playbooks

### List and activate an effect

```bash
hypercolor effects list -j
hypercolor effects activate "Aurora" --param speed=7
hypercolor status
```

### Tweak a running effect

```bash
hypercolor effects info "Aurora"
hypercolor effects patch --param speed=4 --param brightness=80
hypercolor status
```

### Save one zone's look and bring it back later

Name the zone, and the rest of the rig stays as it is. Use the scene ID when taking it off so a
newer scene stays on.

```json
{ "name": "snapshot_scene", "arguments": { "name": "Movie Night", "zones": ["Theater"] } }
```

Pass the returned `id` as `name` to `activate_scene` and later to
`deactivate_scene`. The equivalent CLI and REST calls follow.

```bash
hypercolor scenes snapshot "Movie Night" --zone Theater
hypercolor scenes activate "Movie Night"
hypercolor scenes deactivate "Movie Night"
curl -s -X POST http://127.0.0.1:9420/api/v1/scene/deactivate \
  -H 'Content-Type: application/json' -d '{"scene":"Movie Night","zones":["Theater"]}'
```

### Tweak one layer in a multi-zone rig

Read the zone and layer IDs first, then patch the layer you actually mean.

```bash
curl -s http://127.0.0.1:9420/api/v1/scene | jq '.data.zones[] | {id, name, role, layers: [.layers[] | {id, name}]}'
```

Then call `adjust_controls` with that zone and layer, or the equivalent REST route with
canonical tagged values.

### Install a fresh artifact from an SDK workspace

```bash
cd /path/to/effect-workspace
bun run build
bunx hypercolor validate dist/aurora.html
bunx hypercolor install dist/aurora.html --daemon
hypercolor effects list --search aurora
```

### Recover after a manual file copy

```bash
cp dist/aurora.html ~/.local/share/hypercolor/effects/user/
hypercolor effects rescan
hypercolor effects info "Aurora"
```
