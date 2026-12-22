+++
title = "Event bus"
description = "How HypercolorBus carries discrete events and latest-value streams inside the daemon, and how to publish and subscribe."
weight = 20
+++

`HypercolorBus` is how the daemon's subsystems tell each other what changed. The render loop, scene services, device discovery, and the config manager publish to it. The WebSocket relay, display workers, and background services subscribe. It is defined in `crates/hypercolor-core/src/bus/` and lives entirely inside the daemon process. Clients reach the same information through the [WebSocket API](@/api/websocket.md).

The bus has two kinds of channel, and the choice between them is the main thing to get right:

| You are publishing | Use | What a subscriber gets |
|---|---|---|
| Something that happened: a device connected, a scene changed | A **broadcast** event | Every event, in order, unless it falls more than 256 behind |
| A value that keeps changing: LED colors, a preview image, the spectrum | A **watch** lane | The newest value; anything it was too slow to read is gone |

Events are history and streams are current state. Frame data sent as events would queue sixty copies a second for every slow subscriber.

The bus does not drive hardware. The render loop hands colors straight to the device output queues and publishes the frame afterward, for anyone who wants to watch. See [Device output](@/architecture/render-pipeline.md#device-output).

## Events

`HypercolorEvent` in `crates/hypercolor-types/src/event.rs` lists every event. Each one has a category (`Device`, `Effect`, `Scene`, `Audio`, `System`, `Asset`, `Automation`, `Layout`, `Input`, or `Integration`) and a priority, both decided by the event type and not by whoever publishes it.

```rust
use hypercolor_core::bus::{EventFilter, HypercolorBus};
use hypercolor_types::event::{EventCategory, EventPriority};

// Every event
let mut all = bus.subscribe_all();
let event = all.recv().await?;

// Only device and scene events of normal priority or above
let filter = EventFilter::new()
    .categories(vec![EventCategory::Device, EventCategory::Scene])
    .min_priority(EventPriority::Normal);
let mut filtered = bus.subscribe_filtered(filter);
let event = filtered.recv().await?;
```

Publishing never blocks and never fails. With no subscribers, the event is dropped.

The channel holds 256 events (`EVENT_CHANNEL_CAPACITY`). A subscriber that falls further behind gets `RecvError::Lagged(n)`, meaning `n` events are gone. Read the current state again at that point. Do not try to rebuild it from the events that are left.

### Priorities

| Priority | Examples |
|---|---|
| `Critical` | `DaemonShutdown`, an `Error` with critical severity |
| `High` | `DeviceConnected`, `DeviceDisconnected`, `DeviceError`, a layer or effect that failed |
| `Normal` | Most scene, effect, layout, and config events |
| `Low` | `FrameRendered`, `AudioLevelUpdate`, `InputEventReceived`, `DeviceDiscoveryCompleted` |

Priority is only a label to filter on. Every event travels through the same channel in the order it was published.

### Events that are declared but never sent

Some variants exist in the type, and in the API schema, without anything in the daemon that publishes them. `BeatDetected`, `SceneActivated`, the `SceneTransition*` pair, `CaptureStarted`, `CaptureStopped`, and `TriggerFired` are examples. Before you build on an event, search the daemon for the place that constructs it. For a scene switch, subscribe to `ActiveSceneChanged`. For beats, read the `spectrum` lane.

### Timestamps

The bus stamps each event as it is published:

- `timestamp` is wall-clock time in ISO 8601 with milliseconds. It follows the host clock, including any jump when the clock is corrected.
- `mono_us` is microseconds since the bus was created. It never goes backward, so use it to order events and measure gaps.

The periodic WebSocket snapshots read the same clock, so their stamps are comparable with event stamps. [Clocks and timing](@/api/websocket.md#clocks-and-timing) covers what clients see.

## Streams

Each stream is a `WatchLane<T>`: a Tokio watch channel that also counts what was published.

| Lane | Value | Contents |
|---|---|---|
| `frame` | `FrameData` | LED colors for every output, after sampling |
| `spectrum` | `SpectrumData` | Audio level, bass/mid/treble, beat state, tempo, and 200 frequency bins |
| `canvas` | `CanvasFrame` | The preview canvas |
| `scene_canvas` | `CanvasFrame` | The full composed scene |
| `screen_canvas` | `CanvasFrame` | The captured screen |
| `web_viewport_canvas` | `CanvasFrame` | The web viewport effect's page |
| `screen_zones` | `ScreenZonesFrame` | Average colors for a grid of screen regions, with letterbox information |
| `zone_preview` | `Arc<[ZonePreviewFrame]>` | One preview image per zone |

Every lane has three accessors named after it, such as `frame_lane()` to publish, `frame_receiver()` to subscribe, and `frame_receiver_count()`.

```rust
// Follow LED colors
let mut frames = bus.frame_receiver();
while frames.changed().await.is_ok() {
    let frame = frames.borrow_and_update();
    for output in &frame.zones {
        // output.zone_id, output.colors
    }
}

// Read the latest value once
let level = bus.spectrum_lane().borrow().level;
```

A borrowed value holds a read lock on the lane. Copy what you need and let go of it before you `await` anything.

### Per-display canvases

Images for LCD screens use one watch channel per zone id, created the first time someone asks for it, through `zone_canvas_sender(id)` and `zone_canvas_receiver(id)`. They carry a `DisplayZoneFrame`: RGBA pixels (`Canvas`), planar YUV ready for a JPEG encoder (`Yuv420`), or a zone's canvas that the display worker still has to crop (`Backdrop`). When zones go away, the daemon calls `retain_zone_canvases` to drop their channels.

## Subscribing makes the daemon work

The render loop [stops rendering when nothing consumes its output](@/architecture/render-pipeline.md#rendering-only-what-someone-receives). A receiver on any output lane counts as a consumer, so subscribing wakes a parked loop and dropping the receiver lets it park again. Two things follow:

- Do not keep a receiver you are not reading. It keeps the GPU busy.
- If you read frames without a receiver, for example by borrowing a lane once, take `bus.hold_output_demand()` and keep the returned guard for as long as you need live frames. Otherwise you may read a frame from before the loop parked. The guard only wakes the loop. The canvas and spectrum lanes publish nothing until they have a receiver, so keep one for those.

Publishing any event also wakes a parked loop briefly so it can check whether there is something to render.

## Lifetime

The daemon builds one bus at startup and shares it in an `Arc`. Cloning the bus gives you another handle to the same channels. There is no shutdown call: when the last handle is dropped, event receivers return `RecvError::Closed` and watch receivers report that the sender is gone.

## Related pages

- [Render pipeline](@/architecture/render-pipeline.md): when each stream is published during a frame.
- [WebSocket API](@/api/websocket.md): subscribing from outside the daemon.
- [WebSocket binary frames](@/api/websocket-binary-frames.md): how the streams are encoded on the wire.
