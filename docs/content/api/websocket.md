+++
title = "WebSocket protocol"
description = "The /api/v1/ws protocol: subprotocol token, JSON client/server messages, every subscription topic, and the events the daemon sends."
weight = 30
template = "page.html"
+++

One WebSocket carries everything Hypercolor does live. Open `/api/v1/ws`, read
the `hello` message, subscribe to the topics you want, and the daemon streams
those: JSON for events, metrics, and sensors, and binary frames for LED colors,
the audio spectrum, and preview images. The web UI and the TUI both run on this
protocol, so anything they show live, your client can show too, without polling.

Looking for something specific?

- [Topics](#topics): what you can subscribe to, and what arrives.
- [Events](#events): every event name with its payload.
- [Topic configuration](#topic-configuration): frame rates, formats, and sizes.
- [Binary frame formats](@/api/websocket-binary-frames.md): byte layouts.
- [Errors](#error): the codes a refused message comes back with.

## Connect

```
ws://localhost:9420/api/v1/ws
```

Request the subprotocol `hypercolor-v1`. From the same machine a daemon without
API keys needs no credential. Once keys are configured, native clients send
`Authorization: Bearer <your-api-key>`, exactly as they do for REST. Browsers
can't set that header on a `WebSocket`, so this one route also takes the key in
the URL:

```
ws://localhost:9420/api/v1/ws?token=<your-api-key>
```

[Auth and security](@/api/auth-and-security.md) explains keys and tiers.

{% <callout type="warning"> %}
Browsers are held to an origin check when the socket opens. Clients that send no
`Origin` header, loopback origins, the Hypercolor desktop app, and pages served
by the daemon itself always pass, and so does any connection that presents an
accepted credential. Any other web page is refused with `403` unless its origin
is listed in `web.cors_origins` and auth is enabled. On a keyed daemon, a
connection from another machine without a credential gets `401` first.
{% </callout> %}

To see it work, use [websocat](https://github.com/vi/websocat):

```bash
websocat --protocol hypercolor-v1 ws://localhost:9420/api/v1/ws
```

You get one `hello` message right away. After that, events appear as things
change on your rig.

## How a session goes

{% <mermaid> %}
sequenceDiagram
  participant C as Client
  participant D as Daemon
  C->>D: GET /api/v1/ws (upgrade, hypercolor-v1)
  D-->>C: hello
  Note over C,D: events are already live
  C->>D: subscribe { topics }
  D-->>C: subscribed { topics }
  loop while subscribed
    D-->>C: binary frames
    D-->>C: event, metrics, sensors
  end
  C->>D: unsubscribe { topics }
  D-->>C: unsubscribed { topics }
{% </mermaid> %}

Text messages are JSON objects with a `type` field. Binary messages start with a
tag byte that says what they are. The two arrive interleaved, so check which
kind you have before you parse. Apart from the `events` topic, which is live
from the start, the daemon only sends what you subscribed to.

A minimal browser client:

```javascript
const ws = new WebSocket("ws://localhost:9420/api/v1/ws", "hypercolor-v1");
ws.binaryType = "arraybuffer";

ws.onmessage = (message) => {
  if (message.data instanceof ArrayBuffer) {
    const view = new DataView(message.data);
    if (view.getUint8(0) === 0x01) drawLedFrame(view);
    return;
  }

  const msg = JSON.parse(message.data);
  if (msg.type === "hello") {
    ws.send(JSON.stringify({
      type: "subscribe",
      topics: [{ topic: "frames", config: { fps: 30, zones: ["all"] } }],
    }));
  }
};
```

## Topics

Subscribe to a topic by name. A keyed topic also needs a `key`, and one
connection can hold several keys of it at once.

| Topic | Arrives as | What you get |
| --- | --- | --- |
| `events` | JSON `event` | Everything that changes on the rig, listed under [Events](#events). On by default. |
| `frame_events` | JSON `event` | `frame_rendered` for every frame, with per-stage timing. For diagnostics. |
| `input_events` (control key) | JSON `event` | `input_event_received` for each key, pointer, MIDI, and touch edge. |
| `metrics` | JSON `metrics` | How the render loop is doing. |
| `device_metrics` | JSON `device_metrics` | How output to each device is doing. |
| `sensors` | JSON `sensors` | CPU, GPU, and memory readings, once a second. |
| `frames` | binary `0x01` | The colors sent to each output's LEDs. |
| `spectrum` | binary `0x02` | Audio levels, beat flag, and frequency bins. |
| `canvas` | binary `0x03` | The composed picture your effects paint. |
| `screen_canvas` (control key) | binary `0x05` | The captured screen. When capture stops, you get one black frame, then nothing until it runs again. |
| `web_viewport_canvas` | binary `0x06` | The page a web viewport effect is showing. |
| `display_preview` | binary `0x07` | What one LCD is showing, as JPEG. Keyed by device ID. |
| `zone_preview` | binary `0x08` | Each zone's own picture. |
| `screen_zones` (control key) | binary `0x09` | The grid of screen colors that screen-reactive effects sample. |
| `interactive_preview` (control key) | binary `0x0A` | A preview you can click and type into. Keyed by an ID you choose. |

The topics marked "control key" show what is on your screen or what you type, or
steer the rig. They need a control key even from the same machine, like the
other [protected controls](@/api/auth-and-security.md#the-loopback-exemption). Without one the whole `subscribe` is refused with `forbidden`, and
`details` names the topics and the tier they need.

Large previews use other tags, and very large ones are split into chunks. The
[binary frame page](@/api/websocket-binary-frames.md) covers both.

### When a client can't keep up

- **Events are never skipped quietly.** For `events`, `frame_events`, and
  `input_events`, a subscriber that falls too far behind gets a
  `resync_required` event saying how many it missed.
- **Previews and sensors skip to the newest.** `canvas`, `screen_canvas`,
  `web_viewport_canvas`, `zone_preview`, `screen_zones`, `display_preview`,
  `interactive_preview`, and `sensors` drop stale values and send the latest.
- **Frames and telemetry drop and tell you.** `frames`, `spectrum`, `metrics`,
  and `device_metrics` send a [`backpressure`](#backpressure) message so you can
  ask for less.

## Messages you send

### subscribe

```json
{
  "type": "subscribe",
  "topics": [
    { "topic": "frames", "config": { "fps": 30, "zones": ["all"] } },
    { "topic": "metrics", "config": { "fps": 1.0 } },
    { "topic": "display_preview", "key": "3f2504e0-4f89-11d3-9a0c-0305e82c3301", "config": { "fps": 15 } }
  ]
}
```

Each entry names a `topic`, its `key` if it has one, and optionally a `config`
with the settings to change. Topics you leave out keep running as they were. The
message is all or nothing: if one entry is refused, nothing changes.

The daemon answers with every subscription the connection now holds, not only
the ones you just named:

```json
{
  "type": "subscribed",
  "topics": [
    { "topic": "frames", "config": { "fps": 30, "zones": ["all"] } },
    { "topic": "events" },
    { "topic": "metrics", "config": { "fps": 1.0 } },
    { "topic": "display_preview", "key": "3f2504e0-4f89-11d3-9a0c-0305e82c3301", "config": { "fps": 15 } }
  ]
}
```

If your request named `events`, the reply also has
`"fps": { "target": 60, "revision": 0 }`: the current render target, read after
your events went live. Later changes arrive as `fps_changed` events counting the
same `revision`. Keep the first one you see, then accept only higher numbers,
and start over when you reconnect.

An `interactive_preview` entry also has a `publication_id`, covered under
[Interactive previews](#interactive-previews).

### unsubscribe

```json
{
  "type": "unsubscribe",
  "topics": [
    { "topic": "frames" },
    { "topic": "display_preview", "key": "3f2504e0-4f89-11d3-9a0c-0305e82c3301" }
  ]
}
```

The reply is `unsubscribed`, with the subscriptions that remain. The daemon
remembers a topic's config for the life of the connection, so subscribing again
without a `config` picks up where you left off.

### command

Make a REST call over the open socket. Pick any `id` you like; it comes back on
the answer.

```json
{
  "type": "command",
  "id": "cmd-001",
  "method": "POST",
  "path": "/api/v1/effects/borealis/apply",
  "body": { "controls": { "speed": { "kind": "float", "value": 7.0 } } }
}
```

The answer carries the HTTP status and the route's `data`, without the envelope
that REST wraps around it:

```json
{
  "type": "response",
  "id": "cmd-001",
  "status": 200,
  "mono_us": 81250442,
  "data": {
    "zone": { "id": "018f5f8f-20f8-7e69-a6a0-5c0fc23e7481", "name": "Desk", "...": "..." },
    "transition": { "type": "cut" },
    "output": { "applied": true }
  }
}
```

A failed command has the real HTTP status and the same `error` object REST uses:

```json
{
  "type": "response",
  "id": "cmd-002",
  "status": 422,
  "mono_us": 81252907,
  "error": {
    "code": "validation_error",
    "message": "Failed to deserialize the JSON body into the target type: ...",
    "details": { "field": "frobnicate" }
  }
}
```

- `method` is `GET`, `POST`, `PUT`, `PATCH`, or `DELETE`. The `/api/v1` prefix on
  `path` is optional.
- Commands run one at a time, in the order you sent them.
- A read key can only read, as over REST.
- There is nowhere to put headers, so a command can't send `If-Match` or
  `Idempotency-Key`. Use REST when you need them.
- A message can be at most 1 MiB, and so can an answer. A larger answer comes
  back as status `502`.

[The REST reference](@/api/rest.md) lists every route.

### zone_layout_preview

Try out positions for one zone's outputs without saving them, the way Studio
does while you drag. From the same machine it needs no key. Over the network it
needs a control key, and a connection opened with a read key is refused.

```json
{
  "type": "zone_layout_preview",
  "zone_id": "0197495b-3513-72f6-9c42-a278a8b6d90f",
  "layout": {
    "id": "preview",
    "name": "Desk",
    "canvas_width": 640,
    "canvas_height": 480,
    "zones": [],
    "default_sampling_mode": { "type": "bilinear" },
    "default_edge_behavior": "clamp",
    "version": 1
  }
}
```

Start from the layout [`GET /api/v1/scene`](@/api/rest.md) returns for the zone,
and move things. `zones` has to list exactly the outputs the zone has now, each
once; only their placement, shape, sampling, and brightness are taken from your
message. There is no reply when it works, and an `error` when it doesn't.

The preview lasts through a scene switch. It ends when you clear it, when the
socket closes, or when the zone's saved layout changes:

```json
{ "type": "zone_layout_preview_clear", "zone_id": "0197495b-3513-72f6-9c42-a278a8b6d90f" }
```

### Interactive previews

An interactive preview is a picture of the running effect that you can also send
clicks, keys, and scrolling to. Subscribing opens it, unsubscribing closes it,
and the key is a name you make up (up to 128 bytes, no control characters).

```json
{
  "type": "subscribe",
  "topics": [{
    "topic": "interactive_preview",
    "key": "main",
    "config": { "target": "active_scene", "fps": 30, "width": 640, "height": 480, "format": "jpeg" }
  }]
}
```

`"active_scene"` shows the whole rig. To work with one zone, use
`"target": { "zone": "<zone ID>" }`: you see that zone's picture, and your
pointer lands at the same spot in that zone's effects. A zone that is paused or
has nothing on it shows black. If the ID doesn't match a zone, the preview opens
and stays silent until one with that ID appears.

Subscribe again with the same key to resize or point somewhere else. Each entry
in the reply has a `publication_id`, which changes when you close a preview and open
it again under the same key. Frames don't carry it, and you have nothing to filter:
the daemon sends no more frames of the old preview once it answers the new
subscription. The `publication_id` in a
[chunk header](@/api/websocket-binary-frames.md#preview-chunk-envelope-0x0f) is a
separate number that ties the chunks of one frame together.

Send input to it by name:

```json
{
  "type": "input_inject",
  "preview_id": "main",
  "events": [
    { "kind": "move", "nx": 0.5, "ny": 0.25 },
    { "kind": "button", "button": "left", "state": "pressed" },
    { "kind": "key", "key": "a", "state": "pressed" },
    { "kind": "scroll", "delta_x_q16_16": 0, "delta_y_q16_16": -7864320, "unit": "line120" }
  ]
}
```

| `kind` | Fields |
| --- | --- |
| `move` | `nx`, `ny`: position in the preview, `0.0` to `1.0` |
| `button` | `button`: `left`, `right`, `middle`; `state` |
| `key` | `key`: a browser-style name such as `a` or `Space`; `state` |
| `scroll` | `delta_x_q16_16`, `delta_y_q16_16`: the distance times 65536; `unit`: `line120` (120 per wheel notch) or `pixels`; optional `phase` and `momentum_phase` |

`state` is `pressed`, `released`, or `repeated`. Scroll phases are `none`,
`may_begin`, `began`, `changed`, `stationary`, `ended`, and `cancelled`. A
message holds up to 256 events. The reply is
`{ "type": "input_injected", "preview_id": "main", "accepted_events": 4 }`.

Your input normally affects only the preview. To let it drive the real lights,
send `interactive_preview_claim_authoritative` with the `preview_id`; the daemon
answers `interactive_preview_authoritative_claimed`. The pointer then reaches
every zone, even if the preview shows one. Only one preview can hold the claim,
so a second one gets a `conflict` error. Give it back with
`interactive_preview_release_authoritative`, answered by
`interactive_preview_authoritative_released`. Closing the socket releases the
claim and anything still held down.

## Messages you receive

`subscribed`, `unsubscribed`, `response`, and the interactive preview replies are
shown above, next to the message each one answers.

### hello

Sent once, as soon as the socket opens.

```json
{
  "type": "hello",
  "version": "1.0",
  "server": {
    "instance_id": "8b1f6a52-0f0e-4a53-9d0c-3f1f5f2f7c10",
    "instance_name": "studio-pc",
    "version": "0.11.0"
  },
  "clock_epoch": "6f1d3c1e-9a4b-4e0c-8a51-2b7f0c9d4e21",
  "mono_us": 81234567,
  "state": {
    "running": true,
    "paused": false,
    "brightness": 100,
    "fps": { "target": 60, "capacity": 60.0, "delivered": 59.8 },
    "scene": {
      "id": "019b2eb9-4083-7e5a-b6f1-82a2e735b798",
      "name": "Late Night",
      "snapshot_locked": false,
      "revision": 1798012345678901,
      "run_epoch": "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10"
    },
    "layout": null,
    "device_count": 3,
    "total_leds": 432
  },
  "capabilities": ["frames", "spectrum", "events", "...", "commands", "fps_events"],
  "subscriptions": [{ "topic": "events" }]
}
```

| Field | Meaning |
| --- | --- |
| `version` | The protocol version. `server.version` is the daemon's. |
| `clock_epoch`, `mono_us` | The daemon's clock; see [Clocks and timing](#clocks-and-timing). |
| `state.brightness` | Overall brightness, 0 to 100. |
| `state.scene` | The active scene, or `null`. `snapshot_locked` is true while that scene refuses changes. |
| `state.scene.run_epoch`, `revision` | Together, the fence a guarded write sends. A new `run_epoch` after a reconnect means the daemon restarted, so read `/scene` again before you write. See [Revisions across daemon restarts](@/studio/zone-api-and-concurrency.md#revisions-across-daemon-restarts). |
| `state.layout` | Always `null` today. |
| `state.device_count`, `total_leds` | Every device the daemon knows, connected or not. |
| `capabilities` | Every topic name, plus the feature names `commands`, `canvas_format_jpeg`, `interactive_previews`, `wide_preview_frames`, `preview_chunking`, and `fps_events`. |
| `subscriptions` | What is live already. |

`hello` doesn't say what is playing. Read
[`GET /api/v1/scene`](@/api/rest.md) for that and keep it current with events.

### event

```json
{
  "type": "event",
  "event": "effect_started",
  "timestamp": "2026-12-21T18:03:11.482Z",
  "mono_us": 81240113,
  "data": {
    "effect": { "id": "019a7c1e-5d2b-7b10-8f43-0c9f1f6f2a55", "name": "Borealis", "engine": "servo" },
    "trigger": "api",
    "previous": null,
    "transition": null,
    "zone_id": "018f5f8f-20f8-7e69-a6a0-5c0fc23e7481",
    "zone_name": "Desk"
  }
}
```

`event` is the name and `data` is its payload, both listed under
[Events](#events). New versions can add events and fields, so ignore the ones
you don't know.

### metrics

How the render loop is doing, at the `fps` you subscribed with (once a second by
default; `0.5` means every two seconds).

```json
{
  "type": "metrics",
  "timestamp": "2026-12-21T18:03:11.482Z",
  "mono_us": 81240113,
  "data": {
    "fps": { "target": 60, "ceiling": 60, "capacity": 59.8, "delivered": 59.2, "dropped": 0 },
    "frame_time": { "avg_ms": 4.2, "p95_ms": 5.1, "p99_ms": 6.0, "max_ms": 8.3 },
    "devices": { "connected": 3, "total_leds": 432, "output_errors": 0 }
  }
}
```

That is a small part of it. The groups in `data` are `fps`, `frame_time`,
`input_latency`, `stages`, `pacing`, `effect_health`, `timeline`,
`render_surfaces`, `preview`, `display_output`, `copies`, `memory`, `devices`,
and `websocket`. This is diagnostic data, not a stable contract: read the fields
you need and expect others to come and go.

### device_metrics

How output to each device is doing, also at the `fps` you subscribed with. The
daemon takes a new reading every half second. `data` is
`{ "taken_at_ms": ..., "items": [...] }` with one item per device, including:

| Field | Meaning |
| --- | --- |
| `id`, `backend_id` | The device and the driver family sending to it |
| `fps_target`, `delivered_fps`, `accepted_fps` | The rate asked for, the rate that reached the device, and the rate its queue accepted |
| `avg_latency_ms`, `avg_queue_wait_ms`, `avg_write_ms` | Where the time goes |
| `frames_sent`, `frames_suppressed`, `frames_dropped` | Running totals |
| `backend_suppressed` | Portion of `frames_suppressed` skipped after queue admission |
| `cached_payload_reassertions` | Cached frames queued to keep the device active |
| `lagging` | Worker fell behind in the last sample interval, accounting for cadence and intentional skips |
| `errors_total`, `last_error` | Write failures |

### sensors

Readings from the computer, once a second.

```json
{
  "type": "sensors",
  "timestamp": "2026-12-21T18:03:11.482Z",
  "mono_us": 81240113,
  "data": {
    "cpu_load_percent": 18.4,
    "cpu_loads": [12.0, 31.5, 9.8, 20.3],
    "cpu_temp_celsius": 54.0,
    "gpu_temp_celsius": 47.0,
    "gpu_load_percent": 22.0,
    "gpu_vram_used_mb": 3120.0,
    "ram_used_percent": 41.2,
    "ram_used_mb": 13180.0,
    "ram_total_mb": 31990.0,
    "components": [],
    "polled_at_ms": 1798012991482
  }
}
```

A reading your hardware doesn't offer is `null`. `components` holds the
individual sensors by name.

### backpressure

Sent when the daemon had to drop `frames`, `spectrum`, `metrics`, or
`device_metrics` messages because you weren't reading fast enough.

```json
{
  "type": "backpressure",
  "dropped_frames": 12,
  "topic": "frames",
  "recommendation": "reduce_fps",
  "suggested_fps": 15
}
```

Subscribe to the topic again with `suggested_fps` as your `fps`. It is about half
your current rate, never below the topic's minimum. For `metrics` and
`device_metrics` it can be a fraction.

### error

Sent when a message of yours is refused.

```json
{
  "type": "error",
  "code": "validation_error",
  "message": "Invalid configuration for config.frames.fps: expected 1..=60",
  "details": { "field": "config.frames.fps", "reason": "expected 1..=60" }
}
```

| `code` | You sent |
| --- | --- |
| `malformed_request` | Bad JSON, an unknown field or topic, an empty `topics` list, a missing or unwanted `key`, the same subscription twice, input for an interactive preview that isn't open, or a layout preview that doesn't fit the zone |
| `validation_error` | A config value out of range; `details.field` and `details.reason` say which |
| `forbidden` | Something your credential doesn't allow |
| `conflict` | A claim another preview already holds |
| `service_unavailable` | A request for something the daemon can't provide right now |

These are the same codes REST uses. An error about an interactive preview may name
it in `details.preview_id`; the `message` always does when the preview isn't open.
A failed `command` comes back as a `response` instead.

## Events

These arrive on the `events` topic unless noted. IDs are strings. `origin` says
which driver a device belongs to, and `trigger` is what caused a change: `user`,
`scene`, `api`, `cli`, `mcp`, `dbus`, `webhook`, or `system`.

### Devices

| Event | When | `data` |
| --- | --- | --- |
| `device_discovery_started` | A scan began | `targets` |
| `device_discovery_completed` | A scan ended | `found` (list of `id`, `name`, `origin`, `led_count`), `duration_ms` |
| `device_discovered` | A device was found but isn't connected yet | `device_id`, `name`, `origin`, `led_count`, `address` |
| `device_connected` | A device is ready for colors | `device_id`, `name`, `origin`, `led_count`, `zones` |
| `device_disconnected` | A device went away | `device_id`, `reason` (`removed`, `error`, `timeout`, `shutdown`, `user`), `will_retry` |
| `device_error` | Talking to a device failed | `device_id`, `error`, `recoverable` |
| `device_state_changed` | Something about a device changed, such as its name or pairing | `device_id`, `changes` |
| `device_settings_changed` | A saved output setting changed | `key`, or `null` when it isn't about one device |
| `control_surface_changed` | A device's or driver's own settings changed | `kind` (such as `values_changed`), `surface_id`, `revision`, and what changed |
| `unclaimed_devices_changed` | The list of USB devices without a driver changed | `count` |
| `software_conflicts_changed` | Another RGB program started or stopped | `count` |

### Effects

| Event | When | `data` |
| --- | --- | --- |
| `effect_started` | An effect began in a zone | `effect` (`id`, `name`, `engine`), `trigger`, `previous`, `transition`, `zone_id`, `zone_name` |
| `effect_stopped` | An effect ended in a zone | `effect`, `reason` (`replaced`, `stopped`, `error`, `paused`, `shutdown`), `zone_id`, `zone_name` |
| `effect_control_changed` | A control moved | `effect_id`, `control_id`, `old_value`, `new_value`, `zone_id`, `layer_id`, `trigger` |
| `effect_registry_updated` | Effects were installed, edited, or removed | `added`, `removed`, `updated` |
| `effect_error` | An effect failed | `effect_id`, `error`, `fallback` |
| `effect_degraded` | An effect fell behind or recovered | `effect_id`, `zone_id`, `zone_name`, `state` (`loading`, `late`, `failed`, `retiring`, `recovered`), `reason` |

### Scenes, zones, and layers

| Event | When | `data` |
| --- | --- | --- |
| `active_scene_changed` | A different scene is active | `previous`, `current`, `current_name`, `current_kind`, `current_mutation_mode`, `current_snapshot_locked`, `reason` (`user_activate`, `user_deactivate`, `effect_applied`, `daemon_start`) |
| `scene_library_changed` | A saved scene was created, updated, or deleted | `scene_id`, `kind`, `name` |
| `scene_settings_changed` | A setting of the whole scene changed | `scene_id`, `revision`, `kind` |
| `zone_changed` | A zone was created, updated, or removed, or its controls changed | `scene_id`, `zone_id`, `role` (`primary`, `custom`, `display`), `kind` (`created`, `updated`, `removed`, `controls_patched`) |
| `layer_stack_changed` | A zone's layers changed | `scene_id`, `zone_id`, `revision`, `kind` (the `zone_changed` kinds, plus `reordered`) |
| `layer_health_changed` | A layer started, stalled, or failed | `scene_id`, `zone_id`, `layer_id`, `health` (`loading`, `active`, `stalled`, `asset_missing`, or `{"failed": {"reason": "..."}}`) |
| `layout_changed` | A saved layout changed, or a different one is active | `current`, and `previous` when the active one moved |

To guard a write with the `revision` from `scene_settings_changed`, send
`"<run_epoch>:<revision>"` using the `run_epoch` from `hello`.

### Library, assets, and configuration

| Event | When | `data` |
| --- | --- | --- |
| `library_store_changed` | A favorite, preset, or playlist changed | `collection` (`favorites`, `presets`, `playlists`), `entry_id`, `kind` (`upserted`, `removed`) |
| `asset_changed` | An uploaded image or video changed | `asset_id`, `kind` (`added`, `modified`, `removed`) |
| `config_changed` | A setting was saved | `key`, `old_value`, `new_value`. If several changed at once, `key` is what they have in common and both values are `null`: read that part again |

### Output, audio, and input

| Event | When | `data` |
| --- | --- | --- |
| `brightness_changed` | Overall brightness changed | `old`, `new_value` |
| `paused`, `resumed` | Output was paused or resumed | none |
| `fps_changed` | The render target changed | `old_target`, `new_target`, `measured`, `revision` |
| `audio_level_update` | About ten times a second while audio is in use | `level`, `bass`, `mid`, `treble`, `beat` |
| `input_source_status_changed` | An input such as audio or the keyboard started, stopped, or went stale | `source_id`, `kind`, `state`, `freshness`, and more. Never what was typed or captured |
| `frame_rendered` | Every frame, on `frame_events` only | `frame_number`, `timing` in microseconds |
| `input_event_received` | Each key, pointer, MIDI, or touch edge, on `input_events` only | `event`, `at_ms`, `seq`, `repeat_count`, and sometimes `physical_code` |

### The daemon and this connection

| Event | When | `data` |
| --- | --- | --- |
| `daemon_started` | Startup finished | `version`, `pid`, `device_count`, `effect_count` |
| `daemon_shutdown` | The daemon is about to stop | `reason` |
| `session_changed` | The screen locked, the computer went to sleep or idled, a lid closed, or the reverse | `event`, such as `screen_locked` or `suspending` |
| `service_identity_changed` | What runs the daemon changed, or a second daemon appeared | `identity`, `owner_epoch`, `conflict`, `recovery_required` |
| `extension_state_changed` | Something built on the daemon has news | `source`, `kind`, `payload`. Release notifications arrive as source `oss-updates`, kind `status` |
| `error` | Something went wrong in the daemon | `code`, `message`, `severity` (`warning`, `error`, `critical`) |
| `resync_required` | You fell behind and missed events | `dropped_events` |

### Names nothing sends yet

The protocol manifest also reserves these. No current daemon sends them, so
don't wait for one: `audio_source_changed`, `audio_started`, `audio_stopped`,
`beat_detected`, `capture_started`, `capture_stopped`, `context_changed`,
`device_firmware_info`, `layout_updated`, `layout_zone_added`,
`layout_zone_removed`, `scene_activated`, `scene_enabled`,
`scene_transition_complete`, `scene_transition_started`, `schedule_activated`,
`shutdown_requested`, `trigger_fired`, and `webhook_received`.

For scene changes use `active_scene_changed`, for layouts `layout_changed`, and
for beats the `beat` flag in `audio_level_update` or the `spectrum` topic.

### Missed events are not sent again

If your connection drops, whatever happened meanwhile is gone. After every
connect, wait for the first `subscribed` reply, then read the things you keep a
copy of over REST. In that order, anything that changes while you read still
reaches you as an event. Do the same when `resync_required` arrives.

## Topic configuration

Send these in the `config` of a `subscribe` entry. Name only what you want to
change. A value out of range or a field the topic doesn't have refuses the whole
message. `events`, `frame_events`, `input_events`, and `sensors` have no
settings.

| Topic | Field | Default | Allowed |
| --- | --- | --- | --- |
| `frames` | `fps` | `30` | 1 to 60 |
| | `zones` | `["all"]` | output IDs from the layout, or `"all"` |
| `spectrum` | `fps` | `30` | 1 to 60 |
| | `bins` | `64` | 8, 16, 32, 64, or 128 |
| `canvas`, `screen_canvas`, `web_viewport_canvas`, `zone_preview` | `fps` | `15` | 1 to 60 |
| | `format` | `"rgb"` | `"rgb"`, `"rgba"`, `"jpeg"` |
| | `width`, `height` | `0` | pixels; `0` means automatic |
| `zone_preview` | `zones` | `["all"]` | zone IDs, or `"all"` |
| `screen_zones` | `fps` | `15` | 1 to 60 |
| `display_preview` | `fps` | `15` | 1 to 30 |
| `interactive_preview` | `target` | `"active_scene"` | `"active_scene"` or `{"zone": "<zone ID>"}` |
| | `fps` | `30` | 1 to 60 |
| | `width`, `height` | `640`, `480` | pixels, not `0` |
| | `format` | `"jpeg"` | `"rgb"`, `"rgba"`, `"jpeg"` |
| `metrics`, `device_metrics` | `fps` | `1.0` | 0.1 to 10 |

**Sizes.** With both `width` and `height` at `0` you get the source size. With
one at `0`, it follows from the other and the source's shape. The canvas is
640×480 unless `daemon.canvas_width` and `daemon.canvas_height` say otherwise, so
read the size from each frame. A preview can be up to 512 MiB decoded, counted
at four bytes a pixel, and a JPEG up to 65,535 pixels a side. Anything larger is
refused rather than shrunk.

**Zones.** An ID that matches nothing selects nothing and is not an error, so you
can name a zone before it exists. For `zone_preview`, the daemon only does the
work for zones somebody is watching, so name the ones you show.

{% <callout type="info"> %}
The two `zones` settings take different IDs. `frames` selects **outputs**, the
entries placed in a layout. `zone_preview` selects the rig's **zones**.
{% </callout> %}

## Time and connections

### Clocks and timing

Every server message that reports when it was published (`event`, `metrics`,
`device_metrics`, and `sensors`) carries two stamps at the top level:

| Field | Clock | Use it for |
| --- | --- | --- |
| `timestamp` | Host wall clock, ISO 8601 UTC, millisecond precision | Showing a time to a person or matching logs |
| `mono_us` | Daemon monotonic clock, microseconds | Ordering, intervals, latency, and frame pacing |

The wall clock follows NTP slews and manual steps, so two `timestamp` values
can run backwards or stretch. `mono_us` never moves backwards and does not jump
when the wall clock is stepped, and its microsecond resolution leaves room to
measure jitter inside a 16.7 ms frame. It is not guaranteed a steady rate: on
Linux it reads `CLOCK_MONOTONIC`, which follows NTP frequency corrections, and
the protocol sets no limit on how far its rate can differ from a client's
clock. A long session should repeat the round-trip calibration below rather
than assume a fixed rate.

Events are stamped when they are published on the daemon's internal bus,
before any relay queueing, so `frame_rendered` stamps on the `frame_events`
topic follow the render thread rather than socket delivery. The snapshot
topics stamp a message when the daemon assembles it. Events from different
producers are stamped independently and can arrive out of stamp order, with
no fixed bound on how far, and a resync notice is stamped when it is built,
so it can arrive ahead of retained events that carry older stamps. Sort by
`mono_us` when order matters.

Stamps are comparable only within one `clock_epoch`. The `hello` announces the
epoch and the clock's current reading, which lets a client estimate the offset
between the daemon clock and its own monotonic clock (the estimate includes the
hello's one-way delivery delay). A reconnect to the same daemon run sees the
same `clock_epoch`; a restarted daemon announces a new one, and stamps from the
previous run no longer line up with the new ones.

Command `response` messages carry `mono_us` without a wall `timestamp`. The
daemon reads the clock after the command finishes and immediately before it
hands the response to the socket, so the reading falls inside the client's
round trip. A client that sent the command at its own monotonic time `t0` and
received the response at `t1` (both in microseconds) knows
`t0 - mono_us <= offset <= t1 - mono_us`, where `offset` is client time minus
daemon time. Repeating that measurement through a long session, rather than
relying on the `hello` alone, lets a client track a rate difference between
the two clocks before it accumulates.

The manifest's `clock` block lists the stamped messages, the round-trip
messages, and their field names for generated clients.

### Keepalive and reconnecting

The daemon pings every 30 seconds. Browsers and most libraries answer by
themselves; a client that doesn't is disconnected at the next ping. When the
daemon restarts, the socket closes and reconnecting is up to you:

```javascript
function connect() {
  const ws = new WebSocket("ws://localhost:9420/api/v1/ws", "hypercolor-v1");
  ws.binaryType = "arraybuffer";
  let firstReply = true;

  ws.onmessage = (message) => {
    if (typeof message.data !== "string") return;
    const msg = JSON.parse(message.data);
    if (msg.type === "hello") sendSubscriptions(ws);
    if (msg.type === "subscribed" && firstReply) {
      firstReply = false;
      reloadOverRest();
    }
  };

  ws.onclose = () => setTimeout(connect, backoff.next());
  return ws;
}
```

Each connection has its own subscriptions, and you can open several.

## Generating a client

`protocol/websocket-v1.json` in the source tree describes the same protocol for
machines: topics, limits, event names, and binary layouts, generated from the
daemon. The Python client is built from it. For AI agents, see
[the agent docs](@/agents/_index.md).
