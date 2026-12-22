# The render thread

`docs/content/architecture/render-pipeline.md` follows one frame from start to finish, and
`renderer-internals.md` beside it covers renderers and the GPU compositor. Read those for how
it works. This page is the rules for changing it and how to read its telemetry.

`src/render_thread/pipeline_driver.rs` runs the loop, `frame_executor.rs` runs one frame,
and `supervision.rs` restarts the thread when it fails.

## Rules

- **Nothing in a frame waits.** Input arrives as the last published value. A Servo page
  that is not ready keeps showing its previous frame. Device writes go to per-device
  queues. GPU readbacks are polled and used when they arrive, so an LED frame may be
  sampled from an earlier canvas.
- **Split slow changes into prepare and commit.** Prepare builds buffers, renderers, or
  plans and may fail. Commit swaps them in and cannot. `prepare_canvas_resize` with
  `commit_canvas_resize`, and `PreparedEffectPoolReconcile`, are the pattern. A failed
  prepare leaves the running state alone.
- **Allocate in prepare, not per frame.** Reuse the buffer you were given and resize only
  when the shape changed. `just alloc-contracts` runs a counting allocator over the
  warmed paths; add a case there when you add a path.
- **Skip work nobody receives.** Check demand before producing a preview, a canvas, or a
  spectrum. A new consumer has to register demand, or its data stops when the loop parks.
- **Read state from the snapshot.** `build_frame_scene_snapshot` takes one consistent view.
  Reading a service again later in the frame can mix two revisions.
- **Nothing can interrupt a stuck frame.** The supervisor restarts the thread after an
  error or a panic, but a frame that never returns only makes the daemon report itself
  unhealthy after `RENDER_WEDGED_AFTER`. Work that can hang belongs on a worker.
- **Take GPU submissions through the existing limiter.** `MAX_GPU_FRAMES_IN_FLIGHT` bounds
  the frames queued on the GPU. A separate submission path escapes it.

The GPU suites need one adapter to themselves, so run them with `--test-threads=1`.

## Reading telemetry

`hypercolor diagnose --system --json` returns `snapshot.render`, `snapshot.usb`,
`snapshot.display_output`, and `snapshot.device_output`. The WebSocket `metrics` and
`device_metrics` topics carry live versions.

`snapshot.render.latest_frame`:

| Field                                                                 | Meaning                                                                             |
| --------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| `output_frame_source`                                                 | `current_frame`, `published_frame` (LEDs resent), or `routed_reuse`                 |
| `compositor_backend`                                                  | `gpu`, `cpu`, or `gpu_fallback` for a frame the CPU composed instead                |
| `gpu_sample_deferred`, `gpu_sample_stale`                             | The LED sample was not ready, or came from an earlier canvas                        |
| `gpu_sample_queue_saturated`, `gpu_sample_wait_blocked`               | The GPU is behind                                                                   |
| `gpu_sample_cpu_fallback`, `gpu_readback_failed`                      | GPU sampling did not work for this frame                                            |
| `gpu_zone_sampling`, `held_zone_count`                                | Zones sampled together from their own textures, and zones holding their last colors |
| `producer_us`, `composition_us`, `sample_us`, `push_us`, `publish_us` | Where the time went                                                                 |

`snapshot.render.output_demand` says who is keeping the loop awake.
`snapshot.render.supervision` says whether it has restarted.

Per device, in `snapshot.device_output.items`: compare `delivered_fps` with the target, then
read queue wait, transport latency, and `last_error`. `coalesced_target_cadence` is normal,
because a slow device skips frames by design. `coalesced_backend_overrun` is pressure.

## Finding jank

1. **Previews smooth, LEDs not:** look at `output_frame_source` and the `gpu_sample_*`
   fields before touching a driver.
2. **Every USB device at once:** suspect the shared LED sample or the shared USB actor, and
   check `display_led_priority_wait_avg_ms` for screens competing with LEDs.
3. **One device or family:** its queue and transport fields above.
4. **Frame time low but frames late:** the thread is not being scheduled. Check
   `wake_late_ms` in the `metrics` timeline, then the host. A build running beside the
   daemon does this. On Linux the daemon also corrects an idle or batch scheduling class
   inherited from its shell, and the startup log says whether that worked.
5. **Slow frames:** find the stage that grew. Then fix that stage. Lowering the canvas, the
   tier, or the device rate hides the cause and breaks a promise.
