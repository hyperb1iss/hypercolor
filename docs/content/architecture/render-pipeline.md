+++
title = "Render pipeline"
description = "What the render thread does in one frame: scene snapshot, effect producers, the SparkleFlinger compositor, LED sampling, device output, and the adaptive FPS controller."
weight = 10
+++

One dedicated OS thread turns effects into LED colors. This page follows a frame through that thread in the order the code runs it, then covers the machinery around the frame: input capture, frame pacing, parking when nobody is watching, and live layout or canvas changes.

You need this page to work on the engine, to read the daemon's timing metrics, or to understand why an effect looks the way it does on hardware. If you only want your rig to run faster, start with [Low FPS and stuttering](@/troubleshooting/performance.md).

## Where the loop runs

The thread is named `hypercolor-render` and owns its own Tokio runtime, separate from the one that serves the API. A slow request cannot delay a frame. The loop lives in `crates/hypercolor-daemon/src/render_thread/`: `pipeline_driver.rs` paces it and `frame_executor.rs` runs one frame.

The loop reads scenes from a published snapshot rather than locking the scene manager. When an API call commits a scene change, the scene service swaps in a new immutable plan, and the next frame picks it up. Only changes that need render resources prepared in advance (a new layout, a new canvas size, a backup restore) go through a queue that the loop drains between frames.

## One frame, in order

{% <mermaid> %}
flowchart TD
    A[Wait for the deadline] --> B[Apply queued layout and canvas changes]
    B --> C{Does anything consume frames?}
    C -- no --> P[Park until something does]
    P --> A
    C -- yes --> D[Snapshot the scene and read the latest inputs]
    D --> E[Render each layer]
    E --> F[SparkleFlinger composes the zones and the scene canvas]
    F --> G[Sample LED colors]
    G --> H[Hand colors to the device output queues]
    H --> I[Publish frame, previews, and metrics on the event bus]
    I --> J[Report the frame time to the FPS controller]
    J --> A
{% </mermaid> %}

Two details in that order are easy to get wrong:

- **Devices come before the bus.** Colors go to the device queues first, and the event bus gets the frame afterward. Nothing on the bus drives hardware.
- **The frame does not capture input.** It announces which sources it needs and at what rate, then reads whatever was captured last.

## Input capture

Audio analysis, screen capture, keyboard and pointer state, now-playing media, network throughput, and system sensors are sampled by a separate worker, the input publication pump (`render_thread/input_publication.rs`). It wakes when demand changes or when a source is due, samples only the sources that are due, and writes each result into a slot that readers can take without waiting. With no demand it samples nothing.

This split is why a stalled microphone or screen capture never stalls the lights: the frame keeps reading the last published value. Sources are also independent of one another, so one that fails is reported through its own status and the others carry on.

What an effect finds in its input each frame is described in [Renderer internals](@/architecture/renderer-internals.md#what-a-renderer-receives).

## Rendering the layers

A scene shows a stack of layers in each zone. Every layer that needs a renderer gets its own slot in the render thread's effect pool, so two zones running the same effect run two instances. HTML effects draw in Servo on another thread and hand back their most recent finished frame. Built-in Rust effects draw during the call. Screen and media layers bring in frames captured or decoded elsewhere.

Producers therefore run at different speeds. The compositor keeps the newest finished frame from each one and never waits for a slow one, so a page that takes 40 ms to draw never holds up a frame. It does slow the other web pages, because they all share one Servo thread.

### The canvas

A `Canvas` is a grid of RGBA pixels, one byte per channel, stored with the sRGB curve applied. It defaults to 640×480 and follows `daemon.canvas_width` and `daemon.canvas_height`. Positions are expressed from `0.0` to `1.0`, so an effect written for one canvas size works at any other.

### Composition

**SparkleFlinger** is the compositor (`render_thread/sparkleflinger/`). It blends each zone's layers from bottom to top, then assembles the zones into one scene canvas for previews. It runs on the GPU when a suitable adapter is present and on the CPU otherwise. [Renderer internals](@/architecture/renderer-internals.md#gpu-compositor) covers how it chooses.

Each layer has a blend mode, defined by `BlendMode` in `hypercolor-types/src/layer.rs`:

| Mode | Result |
|---|---|
| `Replace` | Ignores what is below and writes the layer |
| `Alpha` | Normal transparency; the default |
| `Add`, `Screen`, `ColorDodge` | Brighten what is below |
| `Multiply` | Darkens what is below |
| `Overlay`, `SoftLight` | Raise contrast |
| `Difference` | Absolute difference between the two |
| `Tint` | Recolors what is below |
| `LumaReveal` | Uses the layer's brightness to reveal what is below |

Blending happens in linear light, where adding two colors behaves the way adding two lamps does.

A layer can also be limited to some of its zone's outputs. Outputs that see the same set of layers form a group, and each group is composed into its own texture. An output samples only its own group's texture, so a limited layer cannot bleed onto a neighbor whose box overlaps it on the canvas. The layer itself still renders once.

## Sampling LEDs

Every output in a layout has a shape (a strip, a matrix, a ring, and so on) and a place on the canvas. When a layout is applied, the spatial engine works out where each LED falls and keeps the result as a sampling plan. A frame then only has to read colors at known positions.

How each LED reads the canvas is a per-output setting, `SamplingMode` in `hypercolor-types/src/spatial.rs`:

| Mode | What it reads | Use it for |
|---|---|---|
| `Nearest` | One pixel | Dense LEDs, hard edges |
| `Bilinear` | The four surrounding pixels, weighted by distance; the default | Most outputs |
| `AreaAverage` | The average of a rectangle around the LED | Sparse LEDs that each stand for a large patch of canvas |
| `GaussianArea` | A weighted average that favors the center | Soft ambient falloff |

`EdgeBehavior` in the same file decides what an LED placed outside the canvas sees: the nearest edge (`Clamp`), the opposite side (`Wrap`), a mirrored copy (`Mirror`), or a fade to black (`FadeToBlack`).

What the LEDs read depends on how many zones the scene has:

- **One zone:** LEDs sample the composed canvas.
- **Several zones on the GPU:** each zone stays in its own texture, and one GPU dispatch samples every zone with its own plan. Zones that overlap never read each other's pixels, and the composed scene canvas is only a preview.
- **Several zones on the CPU:** each zone's LEDs sample that zone's own canvas.

Colors come back from the GPU asynchronously. If a result is not ready when the frame needs it, the LEDs keep the previous colors for that frame, and the late result is used as soon as it lands, including on frames that otherwise reuse the last canvas. When you switch scenes, the fade is computed on the LED colors themselves, so it stays correct even when the two scenes divide the rig into different zones.

## Device output

`BackendManager` groups the colors by device and drops each device's newest frame into that device's output queue. The queue holds one frame. A device that is still busy with the previous one skips straight to the newest when it catches up, so a slow bridge falls behind by itself without holding up the render thread or any other device. Drivers translate colors into whatever the hardware expects, such as channel order or a separate white channel.

If nothing about the colors, brightness, or routing has changed, the loop can reuse the previous output instead of writing it again.

## Publishing

After the devices have their colors, the loop publishes the frame on the [event bus](@/architecture/event-bus.md): LED colors, preview canvases, the audio spectrum, and a `FrameRendered` event with timings. It produces a preview only while someone is subscribed to it. Preview rates are counted in frames that were actually rendered, so a preview capped below the render rate stays evenly spaced when the loop slows down.

## Adaptive FPS

The loop aims for `daemon.target_fps` (60 by default) and steps down when frames take too long. `FpsController` in `hypercolor-core/src/engine/fps.rs` moves between these tiers:

| Tier | FPS | Frame budget |
|---|---|---|
| `Minimal` | 10 | 100 ms |
| `Low` | 20 | 50 ms |
| `Medium` | 30 | 33.3 ms |
| `High` | 45 | 22.2 ms |
| `Full` | 60 | 16.6 ms |

- **Stepping down is fast.** Two frames in a row over budget drop the loop one tier.
- **Stepping up is slow.** For five seconds, the smoothed frame time has to stay at or under 70% of the current budget and also under the budget of the next tier up. Going from 10 to 20 FPS, for example, takes frames under 50 ms, not 70 ms.

The configured target is also the ceiling: automatic upshifts never go past it. A target between two tiers uses the nearer one, and the higher one when it is halfway, so 25 becomes 30. Every tier change publishes an `FpsChanged` event. A separate admission check can hold the ceiling at `High` while the machine is under sustained pressure and lifts it after a run of healthy frames.

{% <callout type="warning" title="Baselines stay where they are"> %}
Do not lower tier ceilings, canvas size, preview rates, or device output rates to make a slow frame fit. Find what is slow and fix that.
{% </callout> %}

### Keeping pace with the GPU

GPU work is batched. The loop records composition, sampling, and preview passes together and submits them in as few batches as it can, with LED sampling ahead of preview work. At most two frames may be on the GPU at once. When the GPU falls behind, the loop waits for the older frame before starting another. That shows up as longer frames, and the FPS controller steps down, instead of a growing backlog that would add latency.

## Rendering only what someone receives

A frame costs the same whether or not anything uses it. Before each one, the loop counts who would receive the result:

- connected devices that take frames (a simulated display counts only while someone is previewing it);
- subscribers to any output stream on the bus, which covers WebSocket previews, display backdrops, and canvas captures;
- subscribers to host input events, which the loop republishes;
- explicit holds, taken by code that reads published frames without subscribing.

With none of those, the loop **parks**. It renders nothing, stops asking for audio, screen, and interaction capture, drops live media streams, and slows HTML effect pages so their `requestAnimationFrame` loops stop. Timers inside a page keep running, so an effect that animates from `setInterval` keeps working while parked. The bundled effects all use `requestAnimationFrame`.

Subscribing, taking a hold, connecting a device, or queuing a layout change wakes the loop at once, and it resumes at the tier it left. A check every second catches anything that arrived without signalling.

Before parking, the loop lets the picture settle. After a change to the scene, an effect, or the canvas, it keeps rendering until every producer has shown its new content and any transition is done, for up to ten seconds. An effect applied while nobody is watching is therefore already loaded when somebody looks. Effect time stops while parked and continues from the same point, with no jump and no catch-up frames.

`GET /api/v1/system` reports all of this under `status.render_loop.output_demand`, and `POST /api/v1/diagnose` carries the same object under `snapshot.render.output_demand`. A rig with a connected device never parks.

## Changing the layout or canvas while running

Both changes happen between frames, in two steps. First the loop builds everything the new state needs: sampling plans, GPU buffers, resized canvases, replacement renderers. Then it switches over in one go. If any part cannot be built, the change is refused and the running picture is left alone, so you never see a half-applied layout.

Effects need no special handling for a canvas resize because their coordinates are normalized. An effect that allocates by pixel size should read the dimensions from its input every frame instead of remembering them.

## When rendering fails

The render thread is supervised. After a panic or an error it is restarted inside the running daemon, with a growing delay, and the failure is written to `render-failure.json` in the daemon's state directory. If it keeps failing, or the GPU device is lost, the daemon exits so the service manager can start it fresh. `POST /api/v1/diagnose` reports the restart history under `snapshot.render.supervision`.

## Color through the pipeline

1. Effects write sRGB bytes into a canvas.
2. The compositor decodes to linear light, blends, and encodes back.
3. The sampler decodes the pixels it reads, averages them in linear light, and encodes the result as one RGB value per LED. Both conversions use lookup tables, so they are cheap.
4. The output stage scales that value by the output's own brightness, decodes it to linear light, lifts dim saturated colors slightly, and applies zone, device, and master brightness. Most devices get the linear result. Devices that apply their own curve get it encoded back to sRGB.
5. The driver converts the result to the device's wire format.

For choosing colors that look right on LEDs, see [Color science](@/effects/color-science.md).

## Related pages

- [Event bus](@/architecture/event-bus.md): the streams and events the loop publishes.
- [Renderer internals](@/architecture/renderer-internals.md): the renderer trait, Servo sessions, media decoding, and the GPU compositor.
- [Layouts](@/studio/layouts.md): placing outputs on the canvas.
- [Low FPS and stuttering](@/troubleshooting/performance.md): reading the timing metrics.
