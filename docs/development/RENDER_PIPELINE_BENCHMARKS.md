# Render Pipeline Benchmarks

This is the local evidence path for deciding whether compositor changes make
the pipeline faster, steadier, or just more complicated.

## Commands

```bash
just bench-smoke
just bench-daemon daemon_sparkleflinger
just bench-daemon daemon_publish_handoff
just bench-daemon daemon_render_pipeline
just bench-gate
```

For before/after work:

```bash
just bench-baseline pre-change
just bench-compare pre-change
```

Both take the baseline name as a plain argument, with no `--` separator. Each
runs all three suites (`bench-core`, `bench-hal`, `bench-daemon`) under the same
baseline name. To save or compare one suite only, pass the Criterion flag
straight to that suite's recipe, again with no separator:

```bash
just bench-daemon --save-baseline pre-change
just bench-daemon --baseline pre-change
```

Criterion reports land under `${CARGO_TARGET_DIR:-target}/criterion/`.

`just bench-gate` reads Criterion `sample.json` output and reports p95/p99
warning budgets for the render-pipeline hot paths. By default the gate is
informational so local hardware can establish baselines without blocking work.
Use `just bench-gate --strict` when a branch should fail on over-budget samples.

The gated benchmark ids and their budgets are the `GATES` list in
`scripts/graphics-benchmark-gate.sh`. They come from both `bench-daemon` and
`bench-core`, and the gate silently skips ids with no Criterion output, so run
both suites, or `just bench`, before you read it as complete.

## Whole-Daemon A/B

Criterion measures one function. A change that moves work between the render
thread, the GPU queue, and the display workers needs two daemons side by side:

```bash
scripts/rig-ab/ab.sh target/rig-ab/run1 8 40 \
  base=/path/to/base/target/preview/hypercolor-daemon=/path/to/base/e2e/harness/browser-config.toml \
  head=target/preview/hypercolor-daemon
scripts/rig-ab/report.py target/rig-ab/run1 base head
```

It needs Linux with `unshare`, `ip`, and python3 with the `websockets` package.
Build both daemons without Servo, on the preview profile:

```bash
./scripts/cargo-cache-build.sh cargo build -p hypercolor-daemon \
  --bin hypercolor-daemon --profile preview \
  --no-default-features --features builtin-drivers,wgpu
```

The optional third part of a label is the e2e config from the checkout that built
the binary, because that file has to name every driver the build knows.

Each pair starts one daemon per label at the same moment, each in its own
network namespace with private state, and samples every rendered frame of both
over the same window. The rig is simulated: one zone running an animated native
effect, DDP strips that end in sockets on loopback, and simulated LCD panels
with no face. No driver but the pixel driver is enabled, so nothing touches real
hardware or a daemon already running on the machine. The report gives
`total_ms`, `composition_ms`, and `wake_late_ms` at p50/p95/p99 per run, the
spread across runs, and paired differences against the first label.

Run pairs concurrently, never one build after the other: on a machine doing
anything else, the gap between two sequential runs is larger than most changes.
Read `wake_late_ms` with care. It follows the sub-millisecond phase at which the
previous frame ended, so it shifts whenever frame time changes, in either
direction, with no change in work.

`RIG_AB_DRIVER=parity.py` swaps the sampler for a capture of each panel's
encoded frame under a still effect, to compare two builds byte for byte.

## SparkleFlinger Scenarios

`daemon_sparkleflinger` covers the compositor decision surface:

- `single_replace_bypass` measures the zero-composition handoff path.
- `alpha_two_layer_compose` measures the same blend on a 320 by 200 canvas.
- `alpha_two_layer_compose_640x480` measures preview-resolution CPU composition.
- `alpha_two_layer_compose_640x480_fresh` defeats CPU replay caching.
- `multi_blend_alpha_add_screen_640x480` measures representative face composition with alpha, additive glow, and screen overlay layers.
- `cpu_zone_sample_640x480` measures CPU LED sampling against a retained canvas.
- `gpu_zone_sample_640x480` samples fresh GPU outputs so cached zone results do not hide dispatch and readback cost.
- `cpu_compose_and_zone_sample_640x480` and `gpu_compose_and_zone_sample_640x480` measure end-to-end preview composition plus LED sampling.
- `gpu_extreme_64_zones_16k_leds_12_layers_no_surface_readback` measures a dense GPU scene
  with 12 blended layers, 64 zones, and 16,384 sampled LEDs without a full-surface
  readback.
- `gpu_*_no_readback` separates GPU composition dispatch cost from readback cost.
- `gpu_alpha_two_layer_compose_640x480_scaled_preview_320x240` measures GPU preview scaling plus preview readback.

## Decision Rule

The default compositor mode is `auto`: the GPU when the daemon finds a usable
adapter, the CPU otherwise. A change to a GPU path has to improve one of these on
the same machine and scene, and leave the others no worse:

- End-to-end p95 or p99 frame latency.
- CPU sampling cost, by more than dispatch and readback add.
- Preview scaling off the render thread, without increasing frame age.
- No-readback paths, for faces that only feed a display.
- Copy-sensitive handoff paths, which stay within the `bench-gate` budgets.

A win in a no-readback microbenchmark that loses end-to-end readback or LED
sampling is not a win. When the GPU cannot be used, the daemon reports the
fallback reason in status and metrics; keep that reason accurate.

## Multi-zone submissions

Run the fixture alone on a machine with a GPU. Transfer counters span every
compositor in the test process.

```bash
./scripts/cargo-cache-build.sh cargo test -p hypercolor-daemon \
  --no-default-features --features wgpu,persistence-test-hooks --lib \
  measured_multi_zone_submissions -- --ignored --nocapture --test-threads=1
```

The fixture uploads six layers per frame across two LED zones and one LCD
face. After 12 warmup frames it measures 120 frames. Check the number of
scene previews, zone previews and LED bytes alongside queue submissions.
The total includes the end-of-frame fence. The render subtotal stops before
zone previews and LED sampling.

The fixture waits for the GPU after every frame. Its wall times include
painting the source canvases, uploading them and waiting for completion.
Use the whole-daemon run above for frame pacing and physical display output.
