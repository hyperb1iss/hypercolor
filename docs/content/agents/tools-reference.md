+++
title = "Tools reference"
description = "Every Hypercolor MCP tool: its arguments, defaults, and limits, what it returns, and what it changes."
weight = 30
template = "page.html"
+++

Tools are what an assistant calls over [MCP](@/agents/mcp-setup.md). All of them are there as soon as the server is on. This page lists each one with its arguments. Your client can show you the same list with the full schemas.

| To | Use |
|---|---|
| See what is going on | [`get_status`](#get-status), [`get_devices`](#get-devices), [`list_scenes`](#list-scenes), [`capture_canvas`](#capture-canvas) |
| Change what a zone shows | [`list_effects`](#list-effects), [`set_effect`](#set-effect), [`adjust_controls`](#adjust-controls), [`add_layer`](#add-layer), [`set_color`](#set-color), [`clear_zone`](#clear-zone) |
| Dim or switch off | [`set_brightness`](#set-brightness), [`set_output_power`](#set-output-power) |
| Work with scenes | [`create_scene`](#create-scene), [`activate_scene`](#activate-scene) |
| Put a face on a screen | [`set_display_face`](#set-display-face) |
| Write an effect | [`install_effect`](#install-effect), [`get_effect_console`](#get-effect-console), [`capture_canvas`](#capture-canvas) |
| Find a fault | [`diagnose`](#diagnose), [`openrgb_status`](#openrgb-status), [`get_audio_state`](#get-audio-state), [`get_sensor_data`](#get-sensor-data), [`get_layout`](#get-layout) |

Some things have no tool: taking a scene off, saving a snapshot, deleting a scene, creating or renaming zones, editing the layout, scanning for devices, and pairing. Use the [command line](@/agents/cli-scripting.md) or [REST](@/api/rest.md) for those.

## Before you call

**Zones.** A zone is a part of the rig with its own content, brightness, and power. Without a `zone`, effects and colors go to the primary zone, while brightness and power apply to the whole rig.

**Names.** `zone` in `set_effect`, `set_color`, `set_brightness`, and `set_output_power`, and each entry of `zones`, must be an ID or the complete name, in any case. A part of a name is refused with a suggestion. Everything else that names a thing also accepts a part of its name, as long as only one thing matches. If several do, the call fails, lists them, and changes nothing. IDs survive a rename, so store IDs in anything automated.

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

Reads. The same health check as `hypercolor diagnose`. No arguments.

Returns `checks`, each with a `category`, `name`, `status` (`pass`, `warning`, or `fail`), and `detail`; a `summary` that counts them; and a `snapshot` with measurements for rendering, USB, and every device. [Diagnose a dark or slow device](@/agents/workflows.md#workflow-d-diagnose-a-dark-or-slow-device) shows how to read it.

### openrgb_status

Reads. Everything about the [OpenRGB fallback](@/hardware/openrgb-fallback.md): whether it is built in and enabled, what is installed, whether its server answers, missing permissions with remedies, install hints for this system, and which driver covers which device. No arguments.

---

## Effects and layers

### list_effects

Reads. Search the catalog. Each effect comes with its controls and their ranges, and its presets, so this is also how to find out what [`adjust_controls`](#adjust-controls) can change.

| Argument | Type | Default | |
|---|---|---|---|
| `query` | string | | Words to look for in names, descriptions, and tags |
| `category` | string | | `ambient`, `audio`, `generative`, `particle`, `scenic`, `interactive`, `fun`, `source`, `utility`, or `display` |
| `audio_reactive` | boolean | | Only effects that react to sound, or only those that don't |
| `limit` | integer | `20` | 1 to 100 |
| `offset` | integer | `0` | Skip this many |

Returns `effects`, `total`, `has_more`, `limit`, and `offset`. Effects in the `display` category are faces for screens. People can browse the same effects in the [catalog](@/effects/catalog.md).

### set_effect

Replaces. Not safe to repeat. Play an effect in a zone. The zone is switched on, and paused output resumes, as if you had turned on a light.

| Argument | Type | Default | |
|---|---|---|---|
| `query` | string, required | | Effect ID, name, or a part of a name that only one effect has |
| `zone` | string | primary zone | Zone ID or complete name |
| `controls` | object | | Starting values as plain JSON. Out-of-range numbers are brought to the nearest limit |
| `transition` | object | cut | Only `{"type": "cut"}` exists |

```json
{ "query": "Borealis", "zone": "Desk", "controls": { "speed": 3, "palette": "Ice" } }
```

Returns `zone`, with its `layers` and their IDs, `transition`, and `output`. Keep the layer ID for `adjust_controls`. Calling `set_effect` again to tune the effect would put every other control back to its default.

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

```json
{ "name": "Movie Night", "zones": ["Theater"], "transition_ms": 3000 }
```

Returns `activated`, `scene`, and `transition_ms`. All other zones stay as they are. Activating `Default` takes saved scenes off the zones you list, or, without `zones`, **every** saved scene off the whole rig.

### create_scene

Changes. Not safe to repeat. Create an empty scene. It does not save what your lights show now; for that, use `hypercolor scenes snapshot`.

| Argument | Type | Default | |
|---|---|---|---|
| `name` | string, required | | |
| `description` | string | | |
| `zones` | list | every zone | The zones it covers |
| `mutation_mode` | string | `live` | `live` saves changes made while the scene is on. `snapshot` locks it |
| `enabled` | boolean | `true` | |

Returns `scene_id`, `name`, `enabled`, and `mutation_mode`. Activate it, then fill it with `set_effect`. The zones it covers are dark until you do, so name only the ones you mean to fill.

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
| `html` | string, required | | The complete page, up to 1 MiB |
| `file_name` | string | from the title | Such as `ember.html`, up to 128 characters |

The page needs a `<title>`, a `<script>`, and something to draw on: `<canvas id="exCanvas">`, or `<div id="faceContainer">` for a face. If anything is wrong, nothing is installed, and one error lists all the problems.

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

A new effect is only added to the catalog, so apply it with `set_effect` once. After that, installing under the same `file_name` keeps the ID, and every layer that runs the effect loads the new version by itself.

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
| `frames` | integer | `1` | 1 to 8 |
| `interval_ms` | integer | `250` | Pause between frames, 0 to 2000 milliseconds |
| `width` | integer | `320` | 16 to 4096 pixels. Never enlarged beyond the canvas |
| `format` | string | `jpeg` | `png` for exact colors |

Returns the images, plus `frames` with each one's size, time, and `fresh`, and the canvas size as `source_width` and `source_height`.

Keep in mind when looking at one:

- It is the picture before it is reduced to one color per LED, at full brightness. It shows what the effect draws, and cannot tell you whether a light is on.
- With several zones, each zone is drawn only where its lights sit in the layout, and the rest is black. To see the whole picture of one zone, use [`GET /api/v1/scene/zones/{zone}/frame`](@/api/rest.md).
- `fresh: false` means that no new frame came within 1.5 seconds. The series ends there with the last picture available, which can be smaller.
- With nothing drawn yet, the call fails and asks you to apply an effect.
