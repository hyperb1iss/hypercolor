# Live Data in the UI

How the UI's WebSocket client behaves and how a component gets data from it.
Paths are relative to `crates/hypercolor-ui/`.

The protocol itself is documented once, for every client:

- `docs/content/api/websocket.md` covers the handshake, the topics and their
  settings, and every JSON message.
- `docs/content/api/websocket-binary-frames.md` covers byte layouts.

Never decode a frame by hand. `hypercolor-leptos-ext::ws` defines every binary
frame the UI receives, shared with the daemon and the TUI.

## Contents

- Where things are
- Connecting
- Asking for a stream
- Preview frames
- Events and hints
- Reconnecting
- Drawing a preview
- Adding something new

## Where things are

| File in `src/ws/` | Owns |
| ----------------- | ---- |
| `connection.rs` | `WsManager`: the socket, the signals, the subscription effects |
| `messages.rs` | JSON messages, the event name lists, the hint types |
| `preview.rs` | Which preview to follow, at what rate and size |
| `telemetry.rs` | `use_telemetry`, demand for metrics and sensors |
| `interactive_preview.rs`, `input.rs` | Previews that take pointer and key input |
| `effect_registry.rs` | The signal that the effect library changed |
| `fps.rs` | The engine's target frame rate |
| `transport.rs` | The seam a host replaces to carry the socket itself |

`WsManager` is built once in `src/app.rs`. Components read `WsContext`.

## Connecting

The first message subscribes to `events` and nothing else. The state becomes
`ConnectionState::Connected` when the daemon acknowledges that subscription, not
when the socket opens, and `connection_generation` moves at the same moment. If
no acknowledgment arrives in five seconds, the client closes the socket and
tries again.

Sending on a socket that is still connecting throws. An effect that sends must
gate on `Connected`, record what it asked for, and forget that record when the
connection drops. Unsubscribe only from what was requested.

A `subscribed` message restates the whole live set, not just the topics you
added.

## Asking for a stream

Streams run only while something shows them, so a view states its demand and
takes it back when it unmounts:

| Data | How a view asks |
| ---- | --------------- |
| Render metrics, sensors | `use_telemetry(TelemetryTopic::Metrics)` or `Sensors` |
| Per-device output rates | `WsContext::set_device_metrics_consumers` |
| The main preview | `set_preview_consumers` |
| Screen capture, web viewport | `set_screen_preview_consumers`, `set_web_viewport_preview_consumers` |
| Ambilight zone colors | `set_screen_zones_consumers` |
| A display's picture | `set_display_preview_devices` |
| A preview you can click in | `open_interactive_preview`, then `close_interactive_preview` |

The `*_consumers` setters are counts. Add one on mount and subtract one in
`on_cleanup`, with `try_update`. A missed decrement keeps the stream running for
the rest of the session. If your panel reads `metrics` and shows nothing, you
forgot `use_telemetry`.

A hidden tab or window drops every preview stream and asks again when it is
shown.

## Preview frames

`canvas_frame` carries one zone or the whole scene canvas, and
`PreviewZoneContext::zone` says which. Every preview on the page follows the
shared zone selection. With one zone in the scene, the scene canvas is that zone.

The main preview waits up to two seconds for the zone to be known before it
first subscribes, so a multi-zone scene does not open on the wrong picture.

The requested rate is the lowest of the engine's target, the page's cap, and any
cap from backpressure. These caps are product contracts: the main preview is
allowed 60 fps, screen and web viewport previews 15. Do not lower one to quiet a
profile.

Local browsers ask for raw RGBA. Remote ones ask for JPEG when the browser can
decode bitmaps in a worker, and for raw RGB when it can't, with a width cap that
tightens as the rate falls. Under a remote bridge no canvas topics are
subscribed at all, and video arrives another way (`RemotePreviewContext`).

`PreviewBinaryDecoder` handles whole and chunked frames. Pixel payloads stay in
JavaScript buffers and are uploaded from there; turning one into a `Vec<u8>`
copies the full frame across the WASM boundary.

## Events and hints

The page subscribes to the `events` topic, which carries every bus event but two
as `{ "type": "event", "event": "...", "data": {} }`. `frame_rendered` arrives only
on `frame_events` and `input_event_received` only on `input_events`, so using
either takes a subscription to its topic. `src/ws/messages.rs` sorts the events the
UI uses into lists, and each list feeds one signal on `WsContext`:

| List | Signal | What a consumer does |
| ---- | ------ | -------------------- |
| `SCENE_EVENTS` | `last_scene_event` | Handled for you by `ZonesContext`, `ScenesContext`, and `EffectsContext` |
| `DEVICE_LIFECYCLE_EVENTS` | `last_device_event` | Refetch devices if `should_refetch_devices_for_event` agrees; this list also carries conflict, unclaimed hardware, and config events |
| `CONTROL_SURFACE_EVENTS` | `last_control_surface_event` | Refetch the control surface |
| `LAYER_HEALTH_EVENTS` | `layer_health` | Read the map, keyed `scene/zone/layer` |
| `LAYOUT_EVENTS` | `layout_generation` | Refetch layouts |
| `EFFECT_ERROR_EVENTS` | `last_effect_error` | Show the failure |

Other signals come from single events: `output_paused`, `audio_level`,
`last_extension_event`, `last_input_source_status_event`, and
`last_service_identity_event`.

The hint says that something changed. The REST document says what it is now. Do
not build state out of event payloads.

`layer_health` starts empty on every connection and is not replayed. A layer with
no entry reads as healthy, even if it failed before the page opened.

## Reconnecting

Retries start at 500 ms, double each time with jitter, and stop growing at 15
seconds. The counter resets on a successful connection. A `resync_required` event
makes the client reconnect on purpose, because it missed something.

`run_epoch` names the daemon run from the latest `hello`. When it changes, the
daemon restarted, and scene revisions and idempotency keys from before mean
nothing.

## Drawing a preview

`src/components/preview_runtime/` picks a backend for each stream: a worker or
main-thread decode for JPEG, WebGL for raw pixels, and Canvas 2D when WebGL stays
unavailable. A component uses `CanvasPreview`
(`src/components/canvas_preview.rs`) and leaves that choice alone.

A frame counts as shown only once the backend presents it. The counters in
`preview_counters` depend on that, so a new backend has to report it.

## Adding something new

- **A new event**: add its name to the right list in `src/ws/messages.rs`, and
  carry only what a consumer needs to decide whether to refetch.
- **A new binary topic**: define it in `hypercolor-leptos-ext::ws` first, run
  `just ws-manifest` to regenerate `protocol/websocket-v1.json`, and describe the
  bytes in `docs/content/api/websocket-binary-frames.md`.
- **A new stream**: gate it on demand like the ones above. Nothing beyond
  `events` belongs in the first subscribe.
- **Socket callbacks** live as long as the socket. `WebSocketEventHandlers` in
  `src/ws/transport.rs` keeps them; never call `.forget()`, which leaks one set
  per reconnect.
