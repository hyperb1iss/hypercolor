+++
title = "Debugging & diagnostics"
description = "For contributors: find out why a running Hypercolor build misbehaves, from logs and the diagnose report down to frame timing, Servo, and display faces."
weight = 10
template = "page.html"
+++

This page is for people changing Hypercolor who have a daemon running from their checkout. If your lights are wrong and you only want them back, start at [Troubleshooting](@/troubleshooting/_index.md). If you are writing a driver and need to see packets, use the [driver debugging guide](https://github.com/hyperb1iss/hypercolor/blob/main/docs/development/DEBUGGING.md).

| You want to know | Look here |
|---|---|
| Why something failed | [Logs](#logs) |
| Which part of the daemon is unhealthy | [The diagnose report](#read-the-diagnose-report) |
| Where the time in a frame goes | [Frame timing](#frame-timing) and [GPU passes](#gpu-passes-and-readbacks) |
| Why an effect is black, frozen, or throws | [HTML effects](#html-effects) |
| Why a face looks wrong on an LCD | [Display faces](#display-faces) |
| What changed, and when | [Live events](#live-events) |

## Logs

A daemon you start with `just daemon` prints to its terminal at `debug` for Hypercolor's own crates and `warn` for everything else. An installed service logs at `info`; read it with `hypercolor service logs --follow`.

The filter comes from the first of these that is set: the `RUST_LOG` variable, the `--log-level` flag, `daemon.log_level` in the config file, then `info`.

`RUST_LOG` replaces the whole filter. A filter that names one module silences the rest, warnings included, so give it a base level first:

```bash
RUST_LOG=info,hypercolor_core::effect::servo=debug just daemon
```

Avoid a bare `RUST_LOG=debug`. It turns on debug output for every dependency and buries Hypercolor's own lines.

A target matches by prefix, so a module path covers everything below it. These are the useful ones:

| Target | What it shows |
|---|---|
| `hypercolor_daemon::render_thread` | Slow frames as warnings, and every finished frame with its stage timings at `trace` |
| `hypercolor_core::engine` | Frame rate tier changes and pauses |
| `hypercolor_core::effect::servo` | HTML effect sessions, page loads, stalls, and worker failures |
| `hypercolor_core::input` | Audio, screen, keyboard, and sensor sources |
| `hypercolor_core::device` | Discovery, connects, and the USB and SMBus output workers |
| `hypercolor_hal` | Packets and protocol decisions, by driver family |
| `hypercolor_daemon::api` | REST and WebSocket handling |
| `hypercolor_daemon::audit_log` | One line per request that changed something |

The desktop app keeps its own log. [Logs](@/guide/desktop-app.md#logs) says where it and the daemon it supervises write.

## Read the diagnose report

```bash
hypercolor diagnose                                      # a table
hypercolor diagnose --check render --check devices       # only some checks
hypercolor diagnose -j | jq '.snapshot.render'           # the numbers behind it
hypercolor diagnose --report /tmp/hypercolor-diag.json   # the whole report
```

The CLI calls `POST /api/v1/diagnose`, which wraps the same body in `.data`. The checks that run by default are `daemon`, `render`, `devices`, `conflicts`, `config`, `input`, and `openrgb`. A name the daemon does not know answers with a warning whose detail is `unknown check`. `--system` adds one row with the uptime. `macos_screen_parity` runs only when you ask for it by name, and needs [protected control](@/api/auth-and-security.md).

The table shows row names with spaces where the JSON has underscores.

### Render rows

| Row | Read it like this |
|---|---|
| `render_loop` | `state`, and the frame rate `tier` the loop is at. `parked=no_output_consumers` means nothing wants frames, so none are drawn. A paused loop says what paused it. |
| `render_thread` | The thread behind the loop. `restarts` counts how often it rebuilt itself since startup, and `last_failure` says why. It fails after 3 seconds without a frame. |
| `gpu_errors` | GPU errors nothing handled. One in the last 10 minutes is a warning. A lost device fails. |
| `frame_liveness` | The age of the last finished frame: a warning from 2 seconds, a failure from 10. |
| `led_freshness` | How the last frame reached the LEDs. Any output error fails it. |
| `multi_zone_sampling` | With several zones on the GPU, how each was sampled. A held zone had no frame, so its LEDs keep their last colors. |
| `recent_output_sources` | How many of the last 120 frames were new and how many were reused. It never fails. |

When the render thread fails, the daemon rebuilds the pipeline and carries on. After five restarts in five minutes, or when the GPU device is lost, it exits so that its service manager can start a fresh process. Each failure is also written to `render-failure.json` in the state directory, and the next run reports that one as `(earlier daemon run)`.

`led_freshness` and the snapshot carry these flags. They describe the compositor reading LED colors back from the GPU, and have nothing to do with Servo:

| Flag | Meaning |
|---|---|
| `gpu_sample_deferred` | The readback was not ready, so the last published colors went out while it finished. |
| `gpu_sample_stale` | A readback from an earlier frame was still outstanding. |
| `gpu_sample_queue_saturated` | The sampler had no free slot. |
| `gpu_sample_wait_blocked` | The render thread had to wait for the GPU. |
| `gpu_sample_cpu_fallback` | This frame's LEDs were sampled on the CPU instead. |

`output_source` is `current_frame` when the LEDs got the frame that was just drawn. `published_frame` and `routed_reuse` are reused colors: normal when nothing changed, and a sign of a slow GPU when the scene is moving.

A compositor running at 60 fps can still reuse an HTML effect's previous picture. Compare `snapshot.render.servo_soft_stalls_total` across reports to spot late HTML frames. The `recent_window` fields `retained_effect`, `reused_canvas` and `zone_composition_skips` also count intentional reuse, such as a still color.

### Device rows

| Row | Read it like this |
|---|---|
| `registry` | How many devices the daemon tracks. |
| `output_queues` | One queue per device. `worker_finished` or `errors_total` above zero fails it. |
| `usb_actor_display_lane` | LED writes go before LCD writes on the same USB device. This is how long the LCD waited; 2 ms or more is a warning. |
| `display_output_encoder` | Encoding frames for LCD screens. |
| `smbus_broker` | Windows only: the service that reaches motherboard and memory lighting. |
| `competing_software` | From the `conflicts` check: other lighting programs that are running. |

`output_queues` warns when a worker falls behind after allowing for its target cadence and intentional skips. Look for `lagging` on the device in question.

```bash
hypercolor diagnose -j | jq '.snapshot.device_output.items[]
  | {name, zones, backend_id, fps_target, delivered_fps, lagging, backend_suppressed,
     coalesced_target_cadence, coalesced_backend_overrun, avg_write_ms, errors_total, last_error}'
```

Compare counters from the same `queue_generation`. The queue counts exact duplicates in `accepted` and `frames_suppressed` before incrementing `frames_received` for the frames it keeps. A driver can then skip an admitted frame, for example when WLED finds very little color change. Each such skip increments both `backend_suppressed` and `frames_suppressed`.

`frames_dropped` includes replacements while pacing to the device's target rate (`coalesced_target_cadence`) and while the worker was busy (`coalesced_backend_overrun`). Cached replays (`cached_payload_reassertions`) and frames still in flight can also make the number sent differ from what you expect.

### Other rows

- `config_persistence` warns while the config file on disk is behind the live config, and names the file and the error.
- The `input` check passes as one row, `source_health`. When a source that something needs is not delivering, you get a row named after it instead, with an error code, the reason, and a remedy.
- `servo_memory` runs only on request because profiling can briefly stall HTML effects. It warns when no HTML effect has started Servo yet, on Windows, where the reporter could bring the daemon down, and in builds without Servo.

## Frame timing

`hypercolor status` shows the current tier and the last frame's total. The snapshot has the breakdown, in microseconds:

```bash
hypercolor diagnose -j | jq '.snapshot.render.latest_frame
  | {input_us, producer_us, composition_us, render_us, sample_us, push_us, publish_us, total_us}'
```

| Field | What it covers |
|---|---|
| `producer_us` | Getting the newest picture from each effect |
| `composition_us` | Blending zones and layers |
| `render_us` | Both of the above together |
| `sample_us` | Mapping the canvas to LED positions |
| `push_us` | Handing colors to the device queues |
| `publish_us` | Sending frames to previews and other subscribers |
| `total_us` | The whole frame |

Compare `total_us` with the budget of the tier you expect: 16.6 ms at 60 FPS, 22.2 at 45, 33.3 at 30, 50 at 20, and 100 at 10. A frame that runs over logs `slow LED pipeline frame` with every stage and a `reason`, at most once every two seconds.

`.snapshot.render.recent_window` holds the same counters over the last 120 frames, with averages and 95th percentiles for the device and publish stages.

HTML effects draw on Servo's own thread, so a slow page may not show up in `producer_us`. Its timings are maximums since startup, in milliseconds:

```bash
curl -s http://localhost:9420/api/v1/system | jq '.data.status.effect_health
  | {servo_render_frame_max_ms, servo_render_evaluate_scripts_max_ms,
     servo_render_paint_max_ms, servo_render_readback_max_ms,
     servo_soft_stalls_total, servo_gpu_import_fallback_reason}'
```

`servo_render_evaluate_scripts_max_ms` is the effect's JavaScript. A `servo_gpu_import_fallback_reason` that is not `null` means each page is copied through main memory instead of staying on the GPU.

[Effect performance](@/effects/performance.md) explains when the frame rate steps up and down, and [Render pipeline](@/architecture/render-pipeline.md) explains the stages. Fix what makes a frame slow. Never lower a frame rate, resolution, or output rate to make the numbers look better: those are what the project promises.

If the numbers look bad on a machine that should cope, check how the daemon was started. A process inherits the scheduling class of the shell that started it, and on Linux the daemon moves itself back to the normal class where the system allows it. `.data.status.cpu_scheduling` in the same response shows what it runs in, and startup logs a warning when it could not change it.

## GPU passes and readbacks

GPU utilization alone does not measure Hypercolor's rendering cost. Compare delivered FPS,
GPU clocks, board power, and stage timings over the same workload. Keep the scene, controls,
canvas dimensions, connected displays, and preview subscribers fixed during comparisons.

For a profiling session, start the daemon with GPU timestamps enabled:

```bash
HYPERCOLOR_GPU_TIMING=1 just daemon
```

The switch is read when the compositor starts. Timestamps default to off because query
resolution and asynchronous mapping add measurable overhead. Restart without the variable
after profiling. Unsupported adapters keep rendering and report why timings are unavailable.

Read the measurements from the system endpoint:

```bash
curl -s http://localhost:9420/api/v1/system \
  | jq '.data.status.effect_health | {gpu_pass_timings, gpu_transfers}'
```

The timing stages cover composition, source-copy shaders, area tables, LED sampling,
preview scaling, and display RGBA/YUV finalization. Durations are GPU execution nanoseconds.
They exclude Servo's separate GPU context, transfer commands, and time waiting in the queue.
Host render-loop timings therefore measure a different part of the pipeline.

For each stage, divide the change in `total_ns` by the change in `completed` to obtain the
mean time per measured pass. Divide by one million to convert nanoseconds to milliseconds.
The scene and display compositors share one timing session on the render device.
Independent preview devices have their own sessions. Compare snapshots with the same
`instance_id`. Check `skipped`, `failed`, and `cancelled` to see how many passes lack timings.

Transfer counters remain available with timestamps off. The `queue_submissions` count
includes SparkleFlinger frame fences. The `rgba_upload_bytes` count includes CPU pixel
data staged for upload and excludes row padding and uniforms. Divide each counter's
change by the number of rendered frames to measure work per frame. These totals cover
all compositors in the process, so keep independent preview activity consistent.

The readback counters measure completed mappings consumed by CPU code, excluding RGBA row padding.

| Counter prefix | Consumer |
|---|---|
| `preview_readback_` | Main and zone preview publications |
| `display_readback_` | LCD RGBA or YUV frames, including JPEG encoding inputs |
| `led_readback_` | Packed colors decoded for LED output, four bytes per LED |
| `sampling_canvas_readback_` | Full canvases read for CPU sampling or scene/display assembly |

Each prefix has `count` and `bytes` fields. Divide the byte-counter delta by elapsed seconds
for payload bytes per second. Transfer totals reset on daemon restart. A new timing session
starts when the render device replaces both compositors.

The mapped pixels are copied into owned storage so asynchronous readers can retain a frame
while the GPU reuses its staging buffers. Shared CPU frame ownership avoids an additional
pixel copy between readers. WebSocket framing still copies the payload into a contiguous
wire buffer. The older `full_frame_copy_count` covers producer/publication copies and does
not include every GPU readback or wire-encoding copy.

## HTML effects

Nearly every effect is a web page that Servo, an embedded browser engine, draws inside the daemon: canvas and GLSL effects from the SDK, hand-written HTML, and display faces. `just daemon` includes Servo. Only a build with `--no-default-features`, such as the one behind `just e2e-build-cpu`, leaves it out.

**Start with what the page printed.** Script errors and console output come back with the line in the author's own file:

```bash
hypercolor effects console --level warn
hypercolor effects capture -o /tmp/canvas.png
```

[Dev workflow](@/effects/dev-workflow.md#read-what-your-effect-printed) covers that loop. If the page is fine and it still does not draw, look at the session:

```bash
curl -s http://localhost:9420/api/v1/system | jq '.data.status.effect_health
  | {servo_session_creates_total, servo_session_create_failures_total,
     servo_page_loads_total, servo_page_load_failures_total,
     servo_soft_stalls_total, servo_breaker_opens_total}'
```

Then read the log with `RUST_LOG=info,hypercolor_core::effect::servo=debug`. All sessions share one worker thread, and these lines tell you what state it is in:

| Log or error | What happened |
|---|---|
| `Servo frame render is late; reusing previous frame` | A soft stall: the page took longer than five frames of its own frame rate. The last picture stays up. |
| `Servo frame render is hard-stalled; surfacing degraded state` | One frame has run for 500 ms. The effect is reported as degraded. |
| `Servo worker is cooling down after repeated failures; retry in Ns` | The worker failed to start three times in a row. New sessions are refused for 30 seconds, doubling up to 5 minutes. |
| `Marked shared Servo worker unrecoverable` | A load or a render never came back, and the worker cannot be interrupted safely. Every later HTML effect fails until you restart the daemon. No cooldown clears this. |

A page that works in Chrome and not here usually relies on something Servo lacks. [Servo CSS support](@/effects/display-faces.md#servo-css-support) lists the CSS that is known to work. For a shader, check which WebGL2 extensions it asks for.

If memory grows over a long session, compare the `servo_memory` row before and after a few effect changes:

```bash
hypercolor diagnose --check memory
```

With MCP, use `diagnose {"memory":true}`. Compare the main process's resident memory (`main_resident_bytes`) or its proportional share of physical memory (`main_pss_bytes`) where available. `main_vsize_bytes` includes virtual address space. Older reports added these overlapping measurements and heap statistics into `non_explicit_bytes`. That sum cannot tell you how much RAM the process uses.

## Display faces

A face draws to an LCD, and a simulated display stands in for the hardware. `just face-dev NAME` builds a face, creates a round and a wide simulator, puts the face on both, and rebuilds on every save. If a simulator of the same size and shape already exists, it uses that one and replaces its face. It does all this on the daemon at `HYPERCOLOR_URL` (`http://127.0.0.1:9420` by default), so point it at one whose displays you are free to change.

**A simulator only draws while someone is watching.** Its frame route answers `404` until something subscribes to its preview, so a script that only polls the route never gets a picture. Open `http://localhost:9420/preview?display=<id>` in a browser, and then:

```bash
curl -s http://localhost:9420/api/v1/displays/<id>/frame -o /tmp/face.jpg
```

A client can subscribe by itself with the [`display_preview`](@/api/websocket.md#topics) topic.

To check that a face draws at all, watch `servo_render_display_requests_total` in `effect_health` climb. LED effects count in `servo_render_scene_requests_total` instead. If a face is cut off at the edges of a round screen, it ignores the safe area: see [One layout per shape](@/effects/display-faces.md#one-layout-per-shape).

## Live events

The daemon announces every change over its WebSocket, which makes the order of things easy to see:

```bash
websocat ws://localhost:9420/api/v1/ws | jq -c 'select(.type == "event") | {event, data}'
```

You are subscribed to events as soon as you connect. [WebSocket](@/api/websocket.md) covers the other topics, among them frame colors, audio spectrum, and per-device metrics.

To find out who made a change after the fact, ask the audit log:

```bash
curl -s 'http://localhost:9420/api/v1/system/audit?limit=20' | jq '.data.items'
```

## Related pages

- [Render pipeline](@/architecture/render-pipeline.md) and [renderer internals](@/architecture/renderer-internals.md)
- [Adding an effect](@/contributing/adding-an-effect.md)
- [Adding a driver](@/contributing/adding-a-driver.md)
