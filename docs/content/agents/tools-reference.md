+++
title = "Tools reference"
description = "Every Hypercolor MCP tool: its arguments, defaults, and limits, what it returns, and what it changes."
weight = 30
template = "page.html"
+++

Tools are what an assistant calls over [MCP](@/agents/mcp-setup.md). All of them are there as soon as the server is on. This page lists each one with its arguments. Your client can show you the same list with the full schemas.

| To | Use |
|---|---|
| See what is going on | [`get_status`](#get-status), [`inspect_zone`](#inspect-zone), [`get_devices`](#get-devices), [`list_scenes`](#list-scenes), [`capture_canvas`](#capture-canvas), [`capture_leds`](#capture-leds) |
| Change what a zone shows | [`list_effects`](#list-effects), [`set_effect`](#set-effect), [`adjust_controls`](#adjust-controls), [`add_layer`](#add-layer), [`set_color`](#set-color), [`clear_zone`](#clear-zone) |
| Dim or switch off | [`set_brightness`](#set-brightness), [`set_output_power`](#set-output-power) |
| Work with scenes | [`snapshot_scene`](#snapshot-scene), [`compose_scene`](#compose-scene), [`create_scene`](#create-scene), [`activate_scene`](#activate-scene), [`deactivate_scene`](#deactivate-scene), [`cleanup`](#cleanup) |
| Put a face on a screen | [`set_display_face`](#set-display-face) |
| Hand lights to another app | [`set_zone_control`](#set-zone-control) |
| Write an effect | [`install_effect`](#install-effect), [`get_effect_console`](#get-effect-console), [`capture_canvas`](#capture-canvas) |
| Find a fault | [`diagnose`](#diagnose), [`openrgb_status`](#openrgb-status), [`get_audio_state`](#get-audio-state), [`get_sensor_data`](#get-sensor-data), [`get_layout`](#get-layout) |

Some things have no tool: deleting a scene, creating or renaming zones, editing the layout, scanning for devices, and pairing. Use the [command line](@/agents/cli-scripting.md) or [REST](@/api/rest.md) for those.

## Before you call

**Zones.** A zone is a part of the rig with its own content, brightness, and power. Without a `zone`, effects and colors go to the primary zone, while brightness and power apply to the whole rig.

**Names.** A zone must be given by its ID or its complete name, in any case, except in `add_layer`, `adjust_controls`, and `clear_zone`. So must the scene in `deactivate_scene` and the effect in `compose_scene`. A part of a name is refused there. Everything else that names a thing also accepts a part of its name, as long as only one thing matches. If several do, the call fails, lists them, and changes nothing. IDs survive a rename, so store IDs in anything automated.

**Control values** come in two forms. [`adjust_controls`](#adjust-controls) needs a type with each value: `{"speed": {"kind": "float", "value": 3}}`. The tools that take `controls` need plain JSON: `{"speed": 3}`.

**What a call changes.** Each tool tells the client whether it only reads, whether it replaces something, and whether it is safe to repeat. Those marks appear below as **Reads**, **Changes**, or **Replaces**. *Replaces* means that something is discarded which the tool cannot bring back. A call that is *not safe to repeat* does something new each time, so check the state before you retry one that timed out.

**Errors** come back as a result with a code, a message, and details. See [Errors](@/api/mcp.md#errors).

---

## State

### get_status

Reads. The best first call: power, brightness, frame rate, what every zone shows, counts, and input health. No arguments.

```json
{
  "running": true,
  "paused": false,
  "brightness": 70,
  "fps": { "target": 60, "capacity": 59.4, "delivered": 58.7, "actual": 59.4 },
  "effect": { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
  "devices": { "connected": 3, "total": 4, "total_leds": 412 },
  "zones": [
    {
      "id": "01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e",
      "name": "Desk",
      "role": "primary",
      "enabled": true,
      "brightness": 100,
      "effect": { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
      "member_count": 5,
      "scene": { "id": "01a24f2e-05b4-7449-819b-822b9d2393e4", "name": "Default", "mutation_mode": "live" }
    }
  ]
}
```

The example is shortened. The answer is the same as [`hypercolor://state`](@/agents/resources-reference.md#hypercolor-state), which explains the fields. `effect` is the one in the primary zone; look at `zones` for the rest of the rig.

### inspect_zone

Reads. One zone in full: its lights, its layers with their control values, the scene it shows, and whether its devices are receiving colors.

| Argument | Type | Default | |
|---|---|---|---|
| `zone` | string, required | | Zone ID or complete name |
| `outputs` | list | every light in the zone | The same names as in [`add_layer`](#add-layer), to see which lights they would select |

```json
{ "zone": "Theater", "outputs": ["Shelf Strip"] }
```

- `zone` is the zone with its layers and lights. Here `brightness` runs from 0 to 1, as it does in `global_output`.
- `global_output` holds the power and brightness of the whole rig. While it is `paused`, a zone that is on stays dark.
- `selected_outputs` lists the lights that your `outputs` matched.
- `delivery` counts what each device was sent, failed to take, or declined. Compare two calls to see whether frames are flowing. The counts are for the whole device, and lights without one are in `unobserved_outputs`. They cannot tell you that a lamp lit up.
- `released_devices` and `pending_devices` belong to [`set_zone_control`](#set-zone-control).
- `revision` and `run_epoch` identify the scenes and zones as they are now. Pass both to [`activate_scene`](#activate-scene) or [`deactivate_scene`](#deactivate-scene), and the call is refused if a scene or a zone has changed since. They do not cover `global_output`.

### get_devices

Reads. Every known device with its state, LED count, and driver.

| Argument | Type | Default | |
|---|---|---|---|
| `status` | string | `all` | `all`, `connected`, or `disconnected` |
| `driver_id` | string | | Only devices of this driver, such as `wled` |
| `backend_id` | string | | Only devices that this output backend drives |

Returns `devices` and a `summary` with `total`, `connected`, and `total_leds`. Without arguments it equals [`hypercolor://devices`](@/agents/resources-reference.md#hypercolor-devices).

### get_layout

Reads. A summary of the active layout. No arguments.

Returns `layout` (`id`, `name`, `canvas_width`, `canvas_height`, `zone_count`), `zones`, `total_devices`, and `total_leds`. These `zones` are not the zones of your rig. Each is one light in the layout, with an `id`, `name`, `device_id`, and `led_count`. Positions are not included; [`GET /api/v1/layouts/active`](@/api/rest.md) has them.

### get_audio_state

Reads. The sound Hypercolor hears now. No arguments.

Returns `enabled`, `levels` (`overall`, `bass`, `mid`, `treble`), `beat` (`detected`, `confidence`, `bpm_estimate`), and `spectrum_bins`. Hypercolor listens only [while something asks for sound](@/guide/input-capture.md#when-capture-runs), so silence can mean that nothing does.

### get_sensor_data

Reads. Processor, graphics card, memory, and temperatures of the computer.

| Argument | Type | Default | |
|---|---|---|---|
| `label` | string | | One sensor, such as `cpu_temp`, `gpu_load`, or `ram_used` |

Returns the whole `snapshot`, and `reading` when you asked for one sensor.

### diagnose

Reads. Omit arguments for routine checks. Set `memory` to `true` to profile Servo memory too.
Profiling can interrupt HTML rendering, so leave it off when measuring frame timing.

Each device output includes its name and zones. Compare counter changes within one queue generation.
`backend_suppressed` counts frames the driver skipped after queue admission. The broader
`frames_suppressed` also counts duplicates caught before admission. A keepalive can reuse
a cached payload. Normal pacing appears under `coalesced_target_cadence`.

Returns `checks`, each with a `category`, `name`, `status` (`pass`, `warning`, or `fail`), and `detail`; a `summary` that counts them; and a `snapshot` with measurements for rendering, USB, and every device. [Diagnose a dark or slow device](@/agents/workflows.md#workflow-d-diagnose-a-dark-or-slow-device) shows how to read it.

### openrgb_status

Reads. Everything about the [OpenRGB fallback](@/hardware/openrgb-fallback.md): whether it is built in and enabled, what is installed, whether its server answers, missing permissions with remedies, install hints for this system, and which driver covers which device. No arguments.

---

## Effects and layers

### list_effects

Reads. Search the catalog. Each effect comes with its name, description, category, and tags. Add `include` to find out what [`adjust_controls`](#adjust-controls) can change and which presets there are.

| Argument | Type | Default | |
|---|---|---|---|
| `query` | string | | Words to look for in names, descriptions, and tags |
| `category` | string | | `ambient`, `audio`, `generative`, `particle`, `scenic`, `interactive`, `fun`, `source`, `utility`, or `display` |
| `audio_reactive` | boolean | | Only effects that react to sound, or only those that don't |
| `include` | array of strings | none | `controls` adds each effect's controls with their ranges, `presets` the looks its author tuned. Both are long, so narrow the search first |
| `limit` | integer | `20` | 1 to 100 |
| `offset` | integer | `0` | Skip this many |

Returns `effects`, `total`, `has_more`, `limit`, and `offset`. Effects in the `display` category are faces for screens. People can browse the same effects in the [catalog](@/effects/catalog.md).

### set_effect

The replies to `set_effect`, `set_color`, `adjust_controls` and `add_layer` include the
zone's layers, revision and run epoch. For rig details pass `"include":["members","layout"]`,
either of those entries alone, or read `inspect_zone` separately.

Replaces. Not safe to repeat. Play an effect in a zone, and switch that zone on. If the whole rig is paused, it stays paused when you name a zone. Without `zone`, it resumes, and every zone that is on lights up.

| Argument | Type | Default | |
|---|---|---|---|
| `query` | string, required | | Effect ID, name, or a part of a name that only one effect has |
| `zone` | string | primary zone | Zone ID or complete name |
| `controls` | object | | Starting values as plain JSON. Out-of-range numbers are brought to the nearest limit |
| `brightness` | integer | unchanged | 0 to 100, the zone's own level |
| `enabled` | boolean | `true` | `false` prepares the effect with the zone switched off |
| `transition` | object | cut | Only `{"type": "cut"}` exists |

```json
{ "query": "Borealis", "zone": "Desk", "controls": { "speed": 3, "palette": "Ice" } }
```

Returns `zone`, with its `layers` and their IDs, `transition`, and `output`. When you named a zone, it also returns `global_state`: `paused` means that nothing shines until the rig resumes. Keep the layer ID for `adjust_controls`. Calling `set_effect` again to tune the effect would put every other control back to its default.

It replaces the layers that cover the whole zone. A layer limited to some of the zone's lights stays on top. When the zone shows a live scene, the new effect is saved into that scene. When it shows a locked one, that scene comes off the zone and stays as it was saved. Faces are refused: use [`set_display_face`](#set-display-face).

### adjust_controls

Changes. Safe to repeat. Tune a running layer without restarting it.

| Argument | Type | Default | |
|---|---|---|---|
| `zone` | string, required | | |
| `layer` | string, required | | A layer from `set_effect` has no name, so use its ID |
| `values` | object | `{}` | New values by control ID, each with a `kind` |
| `clear_bindings` | list | `[]` | Controls to detach from the sensor or audio signal that drives them |

```json
{
  "zone": "Desk",
  "layer": "01a24f31-7b9d-7c02-8e55-1f2a3b4c5d6e",
  "values": {
    "speed": { "kind": "float", "value": 2 },
    "palette": { "kind": "enum", "value": "Ice" }
  }
}
```

Give at least one value or binding. The kinds that effects use are `float` for numbers, `bool`, `enum` for a choice from a list, and `text` for text and for colors written as `#1e90ff`. A control that a sensor or sound drives is refused until its binding is cleared, which the same call may do. In a zone that shows a locked scene the call is refused.

Returns the updated `zone` and the `revision`.

### add_layer

Changes. Not safe to repeat: every call adds another layer. Put an effect on top of a zone's layers, over the whole zone or only some of its lights.

| Argument | Type | Default | |
|---|---|---|---|
| `effect` | string, required | | Effect ID, name, or unique part of a name |
| `name` | string | unnamed | Layer name for later edits |
| `adjust` | object | unchanged colors | Layer adjustments such as `{"brightness":1.05}` |
| `transform` | object | identity | Placement such as `{"scale":[0.5,1]}` |
| `zone` | string | primary zone | |
| `outputs` | list | the whole zone | The lights it is limited to. A device stands for all of its lights in the zone |
| `blend` | string | `alpha` | `replace`, `alpha`, `add`, `screen`, `multiply`, `overlay`, `soft_light`, `color_dodge`, `difference`, `tint`, or `luma_reveal` |
| `opacity` | number | `1.0` | 0 to 1 |
| `controls` | object | | Starting values as plain JSON |

```json
{ "effect": "Touch Ripple", "zone": "Desk", "outputs": ["Keyboard"], "blend": "screen" }
```

Returns the zone with the new layer last in `layers`, which means on top. A face is accepted only when every output is a screen.

### set_color

Replaces. Not safe to repeat. One plain color for a zone. It applies the Solid Color effect, so everything said about [`set_effect`](#set-effect) holds here too.

| Argument | Type | Default | |
|---|---|---|---|
| `color` | string, required | | A name such as `coral`, `#ff6ac1`, `rgb(…)`, `hsl(…)`, or a description such as `warm sunset orange` |
| `zone` | string | primary zone | Zone ID or complete name |
| `brightness` | integer | | 0 to 100, for this color's layer only |
| `zone_brightness` | integer | unchanged | 0 to 100, the zone's own level |
| `enabled` | boolean | `true` | `false` prepares the color with the zone switched off |

Returns the same as `set_effect`.

### clear_zone

Replaces. Safe to repeat. Remove every layer of a zone, so that it goes dark. Faces on screens stay.

| Argument | Type | Default | |
|---|---|---|---|
| `zone` | string | every zone | |

Returns the complete live scene. Without `zone` it clears the whole rig and stops output. To turn lights off and keep what they show, use [`set_output_power`](#set-output-power).

---

## Brightness and power

### set_brightness

Changes. Safe to repeat.

| Argument | Type | Default | |
|---|---|---|---|
| `brightness` | integer, required | | 0 to 100 percent |
| `zone` | string | the whole rig | Zone ID or complete name |

Returns the new `brightness`, the `scope` (`global` or `zone`), and `previous_brightness`, which is what you need to undo it. The two levels multiply: a zone at 50 under a global 50 shines at a quarter.

### set_output_power

Changes. Safe to repeat. Turn lights off without losing what they show, and on again.

| Argument | Type | Default | |
|---|---|---|---|
| `state` | string, required | | `paused` or `running` |
| `zone` | string | the whole rig | Zone ID or complete name |

Returns the `state`. For a zone it also returns `global_state`, because a zone that is on stays dark while the whole rig is paused.

---

## Sharing lights with other apps

### set_zone_control

Changes. Safe to repeat. Let go of a zone's network devices so that their own app can use them, or take them back. A release lasts until you take them back or Hypercolor restarts.

| Argument | Type | Default | |
|---|---|---|---|
| `zone` | string, required | | Zone ID or complete name |
| `owner` | string, required | | `vendor` to let go, `hypercolor` to take back |

```json
{ "zone": "Theater", "owner": "vendor" }
```

A whole controller is released at a time. If one also has lights in another zone, or in none, the call is refused. USB devices and disabled devices stay as they are.

Returns `changed_devices`, `released_devices`, and `global_output`. If a device does not disconnect in time, the call fails and names it. [`inspect_zone`](#inspect-zone) then lists it in `pending_devices`, and repeating the call with the same zone finishes the job. To take devices back, name the zone you released them from, even if they have moved to another one since.

A release says only that Hypercolor has stepped aside. The other app may still have to reconnect.

---

## Scenes

A scene says what the zones it covers show. Several can be on at once, and each zone shows the topmost one that covers it. [Scenes and snapshots](@/guide/scenes-and-snapshots.md) explains the model.

### list_scenes

Reads.

| Argument | Type | Default | |
|---|---|---|---|
| `enabled_only` | boolean | `false` | Leave out scenes that are disabled |

Returns `scenes`. `covers` holds the zones a scene has a look for, `active_zones` the zones that show it now, and `active` marks the one put on last.

### activate_scene

Replaces. Safe to repeat. Put a scene on.

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | Scene ID, name, or unique part of a name |
| `transition_ms` | integer | `1000` | Fade, 0 to 10000 milliseconds |
| `zones` | list | every zone it covers | Only these of the zones it covers |
| `revision`, `run_epoch` | integer, string | | Refuse if a scene or a zone changed since you read them. Pass both, from [`inspect_zone`](#inspect-zone) or from saving with [`compose_scene`](#compose-scene) |

```json
{ "name": "Movie Night", "zones": ["Theater"], "transition_ms": 3000 }
```

Returns `activated`, `scene`, and `transition_ms`. All other zones stay as they are. Activating `Default` takes saved scenes off the zones you list, or, without `zones`, **every** saved scene off the whole rig. To take off just one, use [`deactivate_scene`](#deactivate-scene).

### deactivate_scene

Changes. Safe to repeat. Take one scene off. Its zones go back to the scene beneath, and scenes on top of it stay.

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | Scene ID or complete name |
| `zones` | list | everywhere it is on | Take it off only in these zones |
| `revision`, `run_epoch` | integer, string | | Refuse if a scene or a zone changed since you read them. Pass both, from [`inspect_zone`](#inspect-zone) |

```json
{ "name": "01a24f2e-05b4-7449-819b-822b9d2393e4", "zones": ["Kitchen"] }
```

Returns the complete live scene. The scene stays in your list, and it keeps what was saved into it. Use its ID: two scenes can share a name, and then the name is refused.

### snapshot_scene

Changes. Not safe to repeat: every call saves another scene. Save what your lights show now as a locked scene, without putting it on.

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | |
| `description` | string | | |
| `zones` | list | every zone | The zones to save |

```json
{ "name": "Before dinner", "zones": ["Kitchen"] }
```

Returns the new scene with its `id` and the zones it `covers`. Keep the ID for `activate_scene`.

If the primary zone is among them, the scene also holds the faces on your screens and which layout was active, and putting it on brings those back too. For the lights alone, use [`compose_scene`](#compose-scene) and give each zone no color, effect, or role.

### compose_scene

Changes. Not safe to repeat once you save. Design a look for several zones without touching the lights. Omit the effect to copy the zone's current layers. A new effect replaces whole-zone layers and keeps scoped overlays. The zone retains its brightness and power unless you change them.

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | Must not be in use |
| `zones` | list, required | | One entry for each zone, as below |
| `palette` | object | | Colors by a name you choose, such as `{"reading": "#ffaa65"}` |
| `preview` | boolean | `true` | `false` saves the scene |
| `mutation_mode` | string | `snapshot` | Choose `live` to edit the new scene once active |
| `revision`, `run_epoch` | integer, string | | From the preview. Refuses to save if a scene or a zone changed since |

Each zone takes a `zone` (ID or complete name) and at most one of `color` (`#rrggbb`), `effect` (ID or complete name), or `role` (a name from `palette`). With none of them it keeps its layers. `brightness` (0 to 100) and `enabled` are optional.

```json
{
  "name": "Last chapter",
  "palette": { "reading": "#ffaa65" },
  "zones": [
    { "zone": "Library", "role": "reading", "brightness": 35, "enabled": true },
    { "zone": "Hall", "brightness": 10 }
  ]
}
```

Returns each zone with its number of lights, level, and power, plus `revision` and `run_epoch`. To save, repeat the call with `"preview": false` and both of those. The answer then has a `scene_id`, which you pass to `activate_scene`.

### create_scene

Changes. Not safe to repeat. Create an empty scene. It does not save what your lights show now; for that, use [`snapshot_scene`](#snapshot-scene).

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | |
| `description` | string | | |
| `zones` | list | every zone | The zones it covers |
| `mutation_mode` | string | `live` | `live` saves changes made while the scene is on. `snapshot` locks it |
| `enabled` | boolean | `true` | |

Returns `scene_id`, `name`, `enabled`, and `mutation_mode`. Its empty zones inherit current power and brightness. Activating them blanks their lighting.
Use `compose_scene` to stage a look before activation.

### cleanup

Deletes one experiment. Pass the private `cleanup_token` returned by `create_scene`,
`snapshot_scene`, a saved `compose_scene` or a new `install_effect`. Tokens expire on
daemon restart. Deactivate the scene first. Remove scenes before their effects.
The call refuses a scene you have renamed or edited since the agent last changed it. It also
refuses an effect whose file changed or that a scene, playlist, favorite or preset still uses.
Hypercolor can't tell two local agents apart, so one's edits count as the other's.
A successful call returns `removed_id` and consumes the token.

---

## Screens

### set_display_face

Replaces. Not safe to repeat. Show a face, such as a clock or a sensor gauge, on a device's screen, or take it off.

| Argument | Type | Default | |
|---|---|---|---|
| `device` | string, required | | The device with the screen |
| `effect_id` | string | | A face from the `display` category, by ID or name. Leave it out when clearing |
| `clear` | boolean | `false` | Remove the face of the chosen scope |
| `scope` | string | `default` | `scene` for a face that belongs to the active scene. `default` is a face the screen keeps under every scene that has none for it; it is deprecated and stays through 1.x |
| `controls` | object | | The face's settings as plain JSON |

```json
{ "device": "AIO Screen", "effect_id": "Pulse Temp", "scope": "scene" }
```

Returns the `device`, the `effect`, and `rendering`: whether the screen now shows the face of the `scene`, the `default` one, or `none`. See [Display faces](@/effects/display-faces.md) for writing one.

---

## Writing effects

[Write an effect live](@/agents/workflows.md#workflow-c-write-an-effect-live) shows these working together.

### install_effect

Replaces. Not safe to repeat. Install an HTML effect, or replace one with the same file name.

| Argument | Type | Default | |
|---|---|---|---|
| `html` | string | required unless editing | The complete page, up to 1 MiB |
| `cleanup_token` | string | | Your latest token, in place of a file name |
| `edits` | list | | With a token, replace `html` with up to 64 ordered pairs like `[{"old":"rate=3","new":"rate=2"}]` |
| `file_name` | string | from the title | Such as `ember.html`, up to 128 characters |

The page needs a `<title>`, a `<script>`, and something to draw on: `<canvas id="exCanvas">`, or `<div id="faceContainer">` for a face. If anything is wrong, nothing is installed, and one error lists all the problems.

Pages have no network access. One that shows live data can [name the sites it needs](@/effects/raw-html.md#using-the-network). The result then has a `network` object, and the page stays offline until you allow it in the app. An agent cannot allow it for you.

```json
{
  "id": "e77d0339-0967-495f-bf5c-b57fcfbc5faf",
  "name": "Ember Rise",
  "path": "/home/you/.local/share/hypercolor/effects/user/ember.html",
  "controls": 2,
  "presets": 0,
  "replaced_existing": false,
  "console_after": 6
}
```

A new file returns a private `cleanup_token`. Keep the latest token after each edit.
Each `old` must occur exactly once when its turn comes. The whole page is validated
before any change lands. Reinstalling by name alone updates the page without granting
cleanup rights. Running layers reload automatically.

### get_effect_console

Reads. What effects printed, and the errors their scripts threw, oldest first.

| Argument | Type | Default | |
|---|---|---|---|
| `after` | integer | `0` | Only messages after this cursor. Pass `console_after` from an install, or `next_seq` from the last read |
| `level` | string | `debug` | The lowest level to include: `debug`, `log`, `warn`, or `error` |
| `effect` | string | | Only this effect |
| `limit` | integer | `100` | 1 to 500 |

```json
{
  "entries": [
    {
      "seq": 7,
      "timestamp_ms": 1791817200123,
      "level": "error",
      "message": "Error at file:///home/you/.local/share/hypercolor/effects/user/ember.html:19:5 drawEmbr is not defined",
      "effect_name": "Ember Rise",
      "effect_id": "e77d0339-0967-495f-bf5c-b57fcfbc5faf",
      "source_file": "ember.html",
      "line": 19
    }
  ],
  "next_seq": 7,
  "truncated": false
}
```

Lines point into your own file. Hypercolor keeps the last 512 messages of all effects together. `truncated` is true when some after your cursor are already gone.

### capture_canvas

Reads. A picture of what Hypercolor is drawing, or a short series to judge motion.

| Argument | Type | Default | |
|---|---|---|---|
| `zone` | string | composite | ID or exact name of the zone to capture |
| `frames` | integer | `1` | 1 to 8 |
| `interval_ms` | integer | `250` | Pause between frames, 0 to 2000 milliseconds |
| `width` | integer | `320` | 16 to 4096 pixels. Never enlarged beyond the canvas |
| `format` | string | `jpeg` | `png` for exact colors |

Returns the images, plus `frames` with each one's size, time, and `fresh`, and the canvas size as `source_width` and `source_height`.

Keep in mind when looking at one:

- It is the picture before it is reduced to one color per LED, at full brightness. It shows what the effect draws, and cannot tell you whether a light is on.
- With several zones, each zone is drawn only where its lights sit in the layout, and the rest is black. For one zone, pass `zone` or use [`GET /api/v1/scene/zones/{zone}/frame`](@/api/rest.md).
- `fresh: false` means that no new frame came within 1.5 seconds. The series ends there with the last picture available, which can be smaller.
- With nothing drawn yet, the call fails and asks you to apply an effect.

### capture_leds

Reads. Pass `device` (ID, name or unique substring) and optionally `frames` (1 to 8).
Each frame lists RGB bytes in LED order after sampling and brightness. Compare
`min_rgb`, `max_rgb` and `toggles` per LED. A toggle crosses between black and lit.

The burst starts with the last queued frame. It can miss intermediate updates and ends
early if the queue stays quiet. Check sequence numbers and ages. Driver encoding,
suppression and delivery happen later, so even changing bytes cannot confirm a lamp lit.
