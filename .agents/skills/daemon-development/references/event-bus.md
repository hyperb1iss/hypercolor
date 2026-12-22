# Event bus

`HypercolorBus` is in `hypercolor-core/src/bus/mod.rs`, and events are in
`hypercolor-types/src/event.rs`. `docs/content/architecture/event-bus.md` describes the
model: the lanes, priorities, filters, and timestamps. This page is what goes wrong.

## Choosing broadcast or watch

A fact that happened is a broadcast event. A value that changes many times a second is a
watch lane. Publishing frames or levels as events fills the 256-entry channel, and every
subscriber then loses real events with them.

`AudioLevelUpdate`, `FrameRendered`, and `InputEventReceived` are the existing high-rate
events. The WebSocket keeps the last two on topics of their own, `frame_events` and
`input_events`, so `events` stays quiet. Do the same for any new one.

## A receiver is demand

The render loop parks when nobody wants its output, and it counts receivers to decide.

- Holding a `watch::Receiver` from a preview lane keeps the pipeline producing that
  preview. Take it when a client subscribes and drop it when the client leaves.
- Do not subscribe "just in case" in a long-lived task. The daemon will never park.
- To keep frames coming without reading a lane, hold the guard from
  `bus.hold_output_demand()`.
- To look at the last value once, `borrow()` the lane. It takes no receiver.

## Publishing

- Publish from the service that owns the commit, once the change is real. Scene events are
  queued on the `SceneMutation` and released in revision order.
- Publishing never blocks and never fails, including with no subscribers. Each publish also
  wakes a parked render loop to check for work, so a steady stream of events costs power on
  an idle machine.
- Carry IDs, not content. A subscriber that lagged has to read current state anyway.
- `TimestampedEvent` is added for you. `mono_us` counts microseconds from the bus clock.
  Input events carry their own capture time, which is the one to use for latency.

## Subscribing

- Handle `RecvError::Lagged` by reading current state again. Continuing as if nothing
  happened leaves the subscriber wrong until the next event of the same kind.
- Read state after subscribing, not before, or a change in between is lost.
- The WebSocket relay tells a lagging client with a `resync_required` event. A client that
  reconnects gets no such notice and no replay, so it reads state again on every open.

## Variants nobody publishes

These are declared, serialize, and appear in the vocabulary, but no production code
constructs them. Subscribing to one waits forever:

- Scenes: `SceneActivated`, `SceneTransitionStarted`, `SceneTransitionComplete`,
  `SceneEnabled`. Use `ActiveSceneChanged`.
- Layouts: `LayoutUpdated`, `LayoutZoneAdded`, `LayoutZoneRemoved`. Use `LayoutChanged`
  or `ZoneChanged`.
- Audio and capture: `BeatDetected`, `AudioSourceChanged`, `AudioStarted`,
  `AudioStopped`, `CaptureStarted`, `CaptureStopped`. Beats are in the spectrum lane.
- Automation: `TriggerFired`, `ScheduleActivated`, `ContextChanged`, `WebhookReceived`.
- Others: `DeviceFirmwareInfo`, `ShutdownRequested`. Use `DaemonShutdown`.

Before relying on any event, check that something sends it:

```bash
rg -n "HypercolorEvent::ActiveSceneChanged \{" crates/*/src
```

A match in a relay or an `impl` in `event.rs` reads the event; look for the one that
builds it.
