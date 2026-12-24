+++
title = "Resources reference"
description = "The hypercolor:// resources an MCP client can read: live state, zones, devices, effects, scenes, and audio, with the shape of each."
weight = 40
+++

Resources are state that an MCP client can read without a tool call. Many clients let you attach one to a message, so the assistant already knows what your lights are doing when it reads your request. In Claude Code, type `@` and choose one, for example `@hypercolor:hypercolor://zones`.

The ones below are JSON, and all are read-only.

| Resource | What it holds |
|---|---|
| [`hypercolor://state`](#hypercolor-state) | Power, brightness, frame rate, zones, and counts. Read this one first |
| [`hypercolor://zones`](#hypercolor-zones) | What each zone shows, and which scene it belongs to |
| [`hypercolor://devices`](#hypercolor-devices) | Every known device |
| [`hypercolor://effects`](#hypercolor-effects) | The catalog, without controls |
| [`hypercolor://scenes`](#hypercolor-scenes) | Saved scenes, and where each one is on |
| [`hypercolor://audio`](#hypercolor-audio) | The sound Hypercolor hears |

The list also names the `SKILL.md` of each of [Hypercolor's skills](@/agents/skills.md#over-mcp), under `skill://`. Those are Markdown.

A resource is a snapshot from the moment it is read. Hypercolor does not notify clients when one changes, so an assistant should read it again after a change.

Not every client offers resources to its model. The [tools](@/agents/tools-reference.md) `get_status`, `get_devices`, `list_effects`, `list_scenes`, and `get_audio_state` return the same information.

## hypercolor://state

The same answer as the `get_status` tool.

```json
{
  "running": true,
  "paused": false,
  "brightness": 70,
  "fps": { "target": 60, "capacity": 59.4, "delivered": 58.7, "actual": 59.4 },
  "effect": { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
  "effect_count": 72,
  "scene_count": 4,
  "devices": { "connected": 3, "total": 4, "total_leds": 412 },
  "inputs": {
    "audio": "enabled",
    "screen": "disabled",
    "input": "enabled",
    "input_devices_opened": 2,
    "input_devices_denied": 0,
    "input_degraded": null,
    "source_graph_generation": 7,
    "sources": []
  },
  "zones": [],
  "uptime_seconds": 8123,
  "version": "0.11.0"
}
```

- `running` is false while the computer's session sleeps. `paused` is true when output is paused or was stopped.
- `brightness` is the level of the whole rig, 0 to 100.
- `fps.target` is the speed Hypercolor aims for at the moment: 60, 45, 30, 20, or 10. `fps.delivered` is what it measured. `fps.capacity` estimates what it could reach, and `fps.actual` repeats that estimate.
- `effect` is the one in the primary zone, or `null`. `zones` lists them all, as in the next section; it is left empty here.
- `inputs` says whether sound, screen, and keyboard and mouse capture are switched on. `blocked_permissions` for `input` means the operating system refused.

## hypercolor://zones

The zones that hold lights, in the order the web UI shows them. The zones that Hypercolor keeps for screens are left out.

```json
{
  "zones": [
    {
      "id": "01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e",
      "name": "Theater",
      "role": "custom",
      "enabled": true,
      "brightness": 60,
      "effect": { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
      "member_count": 23,
      "scene": {
        "id": "01a24f2e-05b4-7449-819b-822b9d2393e4",
        "name": "Movie Night",
        "mutation_mode": "snapshot"
      }
    }
  ],
  "total": 1
}
```

- `role` is `primary` for the zone that gets an effect or color when a call names none.
- `brightness` is the zone's own level, 0 to 100, on top of the rig's. `enabled` is its power switch.
- `member_count` is how many lights, such as fans, strips, or panels, are in it.
- `scene` is the scene the zone shows, which is where changes go. With `mutation_mode` `live`, they are saved into it. With `snapshot` it is locked: layers and controls cannot be changed, while power, brightness, and a new effect can.

For the lights and layers of one zone, and whether its devices are receiving colors, call [`inspect_zone`](@/agents/tools-reference.md#inspect-zone).

## hypercolor://devices

The same answer as `get_devices` without arguments.

```json
{
  "devices": [
    {
      "id": "0197a2f4-6c1e-7d3a-9b02-4f8e1c5a7d90",
      "name": "Shelf Strip",
      "vendor": "WLED",
      "family": "WLED",
      "transport": "network",
      "state": "Connected",
      "led_count": 90,
      "segments": 1
    }
  ],
  "summary": { "total": 1, "connected": 1, "total_leds": 90 }
}
```

Each device also has `origin`, which names its driver, and `presentation`, which is how the web UI labels it. `state` is one of:

| State | Meaning |
|---|---|
| `Known` | Found, but not open. Usually it is in no zone yet, or it could not be opened |
| `Connected`, `Active` | Open and ready |
| `Reconnecting` | The connection dropped, and Hypercolor is trying again |
| `Disabled` | You switched it off |

The command line and REST call this field `status` and write the values in lower case.

## hypercolor://effects

Every effect this Hypercolor has, including your own.

```json
{
  "effects": [
    {
      "id": "08d75535-1bd9-48e1-a970-2ef5406bf561",
      "name": "Color Wave",
      "description": "Traveling light bands across curated palettes",
      "author": "Hypercolor",
      "category": "ambient",
      "source": "html",
      "runnable": true,
      "tags": ["ambient", "canvas2d", "html"],
      "version": "0.1.0",
      "audio_reactive": false,
      "input_reactive": false
    }
  ],
  "total": 1
}
```

It is long. An assistant with a small context does better with the `list_effects` tool, which searches, returns a page at a time, and adds controls and presets when asked. Effects in the `display` category are faces for screens and go with `set_display_face`.

## hypercolor://scenes

```json
{
  "scenes": [
    {
      "id": "01a24f2e-05b4-7449-819b-822b9d2393e4",
      "name": "Movie Night",
      "description": "Dim blue behind the TV",
      "enabled": true,
      "mutation_mode": "snapshot",
      "covers": ["01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e"],
      "active_zones": ["01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e"],
      "active": true
    }
  ],
  "total": 1
}
```

- `covers` lists the zones the scene has a look for, and `active_zones` the ones that show it now.
- `active` marks the scene that was put on last. Others can be on as well, in other zones or underneath.
- A scene may also have `layout_id` and `activation_brightness`, which it sets when it is put on.

## hypercolor://audio

```json
{
  "enabled": true,
  "source": "default",
  "fft_size": 1024,
  "levels": { "overall": 0.61, "bass": 0.78, "mid": 0.42, "treble": 0.19 },
  "beat": { "detected": true, "confidence": 0.83, "bpm_estimate": 128.0 },
  "spectrum_summary": { "bins": 64 }
}
```

- `enabled`, `source`, and `fft_size` come from the [`[audio]` settings](@/guide/audio-setup.md). They say what is configured, not that sound is arriving.
- `levels` run from 0 to 1. Hypercolor listens only [while something asks for sound](@/guide/input-capture.md#when-capture-runs), so zeros can simply mean that nothing does.
- `bpm_estimate` is `null` until a tempo is found.

One reading says little about music. For a continuous signal, subscribe to the `spectrum` channel of the [WebSocket](@/api/websocket.md).
