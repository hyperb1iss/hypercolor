+++
title = "Renderer internals"
description = "The EffectRenderer trait, how an effect becomes a running renderer, Servo sessions, media decoding, and the GPU compositor."
weight = 30
+++

This page covers the code that draws a layer: how the daemon picks a renderer for an effect, what that renderer receives each frame, how HTML pages run inside Servo, how media is decoded, and how the GPU compositor puts the results together. For where these steps sit in a frame, read [Render pipeline](@/architecture/render-pipeline.md) first.

If you want to write an effect, start with [Creating effects](@/effects/creating-effects.md) instead. This page is for people changing the engine.

## How an effect gets a renderer

An effect's metadata has an `EffectSource`, defined in `crates/hypercolor-types/src/effect.rs`. The factory in `crates/hypercolor-core/src/effect/factory.rs` turns it into a renderer:

| Source | Renderer | Notes |
|---|---|---|
| `Html { path }` | `ServoRenderer` | Runs the page in Servo. Covers TypeScript canvas effects, raw HTML, and GLSL effects, which the SDK ships as WebGL2. Needs the `servo` build feature |
| `Native { path }` | A Rust type in `effect/builtin/` | Compiled in and drawn on the CPU. The path is not a file on disk; its stem (`solid_color`, for example) is the name looked up by `create_builtin_renderer` |
| `Shader { path }` | None | Reserved. The factory returns an error: `shader effect '<name>' is not runnable yet` |

There is no native GPU shader renderer. If you have a fragment shader, ship it through the SDK as described in [GLSL effects](@/effects/glsl-effects.md). The compositor does run on the GPU, but that is a separate piece of code with its own setting, covered [below](#gpu-compositor).

An HTML effect in the `Display` category is a face for an LCD screen. The factory builds it with `ServoRenderer::new_display_face()`, which runs at a fixed cadence and is told the screen's shape and safe area before the page loads. See [Display faces](@/effects/display-faces.md).

## The renderer trait

Every renderer implements `EffectRenderer` from `crates/hypercolor-core/src/effect/traits.rs`. Three methods do the work, and the rest have defaults:

| Method | When it is called |
|---|---|
| `init_with_canvas_size` (defaults to `init`) | Once, before the first frame |
| `apply_controls` | When control values change, with one ordered batch |
| `render_into` | Every frame, with a canvas to draw into |

The optional ones matter when a renderer does work outside those calls:

| Method | Override it when |
|---|---|
| `render_output`, `render_cpu_output`, `advance_output` | Frames can stay on the GPU, or may not be ready yet |
| `initialize_controls` | Loading a full set of controls differs from applying a change |
| `set_display_descriptor`, `bind_asset_library` | The renderer needs to know its screen, or reads uploaded assets |
| `is_warming` | It has nothing real to show yet, such as a page that is still loading. The render loop will not park while anything is warming |
| `park` | It keeps working between frames. Called when the loop stops asking for frames; the next render call resumes it |
| `has_failed` | It has given up on its content and only a rebuild will help |
| `preview_canvas` | It has a second picture worth previewing |
| `destroy` | It holds resources to release. This one is required, even if empty |

`render_output` returns an `EffectRenderOutput`: a CPU canvas, a GPU texture (`Gpu`, with the `servo-gpu-import` feature), or `Pending` when no finished frame exists yet. A renderer that returns `Pending` contributes nothing to that frame.

The trait is `Send` but not `Sync`, because Servo is tied to one thread. A renderer belongs to exactly one owner at a time, and in the daemon that owner is the render thread.

### What a renderer receives

`render_into` gets a `FrameInput`:

| Field | Contents |
|---|---|
| `time_secs`, `delta_secs` | Seconds since the effect started, and since the previous frame |
| `frame_number` | A counter from 0 |
| `canvas_width`, `canvas_height` | The current canvas size, which can change while running |
| `audio` | The latest audio analysis; silence when no source is active |
| `interaction` | Keyboard, pointer, MIDI, and device touch state |
| `screen` | The latest screen capture, if any. A capture that lives on the GPU has no pixels for a CPU renderer to read |
| `sensors` | System sensor readings |
| `sources` | Now-playing media, network throughput, what the rig is showing, and where device touch surfaces sit on the canvas |

Animate from `time_secs` or `delta_secs`. The frame rate adapts, so `frame_number` does not advance at a steady pace. [Native Rust effects](@/effects/native-rust-effects.md) works through a complete renderer.

## The effect pool

`EffectPool` (`effect/pool.rs`) keeps the live renderers, one per layer per zone. When the scene plan, the canvas, or the effect catalog changes, the pool is reconciled with what the scene now needs:

1. **Prepare.** Controls are checked first, then replacement renderers are built. If anything fails, the live pool has not been touched.
2. **Commit.** The new renderers go live, and the ones no longer needed are destroyed.

Layers whose effect did not change keep their renderer and receive only the control values that differ. When a layer is replaced by another one with the same effect and controls in the same zone, the new layer takes over the existing renderer, so the page, its clock, and its last frame survive and nothing flashes. A renderer that has failed is never handed on this way, which is why applying an effect again is enough to restart a broken page.

A layer can point at an effect that is not installed. The pool marks it unavailable, and it starts drawing once the effect appears in the catalog.

Controls bound to a sensor are evaluated every frame, smoothed, and sent to the renderer only when the mapped value has moved.

## The effect catalog

`EffectRegistry` (`effect/registry.rs`) holds the metadata of every known effect. It scans the effect directories at startup, watches them for changes, and reloads a single file when that is all that changed. Each structural change advances a generation number, which tells the render loop to reconcile its pool.

Effect ids are derived, not random, so they are the same after a restart:

- a bundled HTML effect's id comes from its file name without the extension, so it is the same on every install. A few bundled effects replace a built-in one: they name it in a `builtin-id` meta tag (the SDK's `builtinId` option) and take over its id;
- any other HTML file's id comes from its path;
- a built-in Rust effect's id is fixed in code.

Renaming or moving your own HTML effect therefore gives it a new id, and scenes that used the old id no longer find it. When you need an id, read it from `GET /api/v1/effects` instead of deriving it.

## Servo

HTML effects run in [Servo](https://servo.org), a browser engine built into the daemon. All pages share one Servo worker thread. Each layer has its own session with that worker: its own page, its own size, and at most one frame being drawn at a time.

### A frame from a page

`ServoRenderer` never waits for the browser. On each call it:

1. checks whether the page has finished loading;
2. records this frame's inputs, merging them with any that have not been sent yet;
3. collects the previous request if the worker has finished it;
4. sends the recorded inputs as a new request if the page is free;
5. returns the most recent finished frame.

A page's picture is therefore always slightly behind its input, by a frame or more. A slow page shows older frames without delaying anyone else's.

Pages are given only the data they ask for. Media, network, lighting, and sensor data are sent when the effect's metadata calls for them, so a plain canvas effect does not pay for a stream it never reads.

### Who drives the animation

A page tagged `canvas2d` or `webgl` animates itself with `requestAnimationFrame`, and the daemon reads back what it has painted. The metadata parser adds those tags automatically from what the page uses. A page with neither tag is driven by the host, which calls its render function once per frame. On macOS every page is host-driven.

### Getting the pixels out

With the `servo-gpu-import` feature, a finished page stays on the GPU and the compositor reads it as a texture. The mechanism differs by platform (shared GL and Vulkan memory on Linux, IOSurface on macOS, shared D3D11 textures on Windows), and each lives in its own interop crate. `rendering.servo_gpu_import.mode` controls it:

| Mode | Behavior |
|---|---|
| `auto` (default) | Uses import when the startup check says it will work, otherwise copies pixels through the CPU |
| `on` | Requires import, and reports an error for a frame that cannot use it |
| `off` | Always copies through the CPU |

### When a page misbehaves

- **It fails to load, or stops responding.** The renderer marks itself failed and draws nothing more. Reapplying the effect builds a new session. The error reaches the API as an `EffectError` event, and `GET /api/v1/effects/console` shows what the page logged.
- **The Servo worker cannot be reached.** A circuit breaker guards access to the shared worker. After three failures in a row it refuses new attempts for 30 seconds, and doubles that wait up to five minutes while failures continue.
- **It is removed.** Closing a page is queued on the worker, so a slow close never holds up the lights.

Servo's timings and failure counts are in the system status under `status.effect_health`.

## Media layers

Images, animations, and video are decoded on a worker thread and never on the render thread (`effect/media/`). A clip that fits the decode budget is decoded once and kept in memory. A longer one is streamed, with a few frames ready ahead of the playback position, so memory use depends on the window and not on the length of the clip.

Video goes through `hypercolor-video-decode`, which uses what the platform already has: Media Foundation on Windows, AVFoundation on macOS, and an `ffmpeg` process on Linux. Nothing is linked in. On a machine without a decoder, the layer reports an error and the daemon keeps running. Lottie animations need the `media-lottie` build feature.

## GPU compositor

SparkleFlinger lives in `crates/hypercolor-daemon/src/render_thread/sparkleflinger/` and has a CPU version and a wgpu version. `effect_engine.compositor_acceleration_mode` picks one when the daemon starts:

| Mode | Behavior |
|---|---|
| `auto` (default) | Uses the GPU if an adapter passes a startup probe and is not a software renderer. Otherwise uses the CPU and records why |
| `gpu` | Requires the GPU, and refuses to start without a suitable one |
| `cpu` | Always uses the CPU |

On the GPU, blending, transforms, LED sampling, preview scaling, and the final pass for LCD screens are all compute shaders, stored as `.wgsl` files beside the Rust code. Four things about it are worth knowing before you change it:

- **Readback is asynchronous.** Sampled LED colors come back through a small ring of buffers. The render thread asks whether a result is ready and carries on if it is not.
- **Area sampling uses a summed-area table.** The CPU version reads every pixel under each LED's rectangle. The GPU version first builds a table of running totals (`gpu_area_sat.rs`), after which a rectangle of any size costs four lookups.
- **Resources are prepared, then applied.** Methods come in pairs, such as `prepare_canvas_resize` and `apply_canvas_resize`. All allocation happens in the first half, so running out of memory leaves the current state intact.
- **It does not quietly copy GPU frames back to the CPU.** If a composition fails and every source is in CPU memory, that frame is composed on the CPU and reported with a fallback backend. If any source is a GPU texture, nothing is composed for that frame and a warning is logged, because reading the texture back would stall the loop.

Set `HYPERCOLOR_GPU_TIMING=1` when starting the daemon to measure each pass.

## Related pages

- [Render pipeline](@/architecture/render-pipeline.md): the frame these renderers run inside.
- [Native Rust effects](@/effects/native-rust-effects.md) and [Adding an effect](@/contributing/adding-an-effect.md): writing and registering a renderer.
- [Display faces](@/effects/display-faces.md): HTML pages for LCD screens.
- [Effect performance](@/effects/performance.md): what makes a page slow.
