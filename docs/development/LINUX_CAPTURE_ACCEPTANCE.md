# Linux capture acceptance

Use this procedure to check Wayland screen capture on a real compositor.
A synthetic PipeWire producer can exercise transport, synchronization and
pixel accuracy. Only a desktop session can confirm the compositor's choice
of modifiers, the portal picker, grant restoration and monitor changes.

## Capture paths

- The portal selects the source. PipeWire delivers native frames. Checked
  memory and compute admission determine which exact branches fit.
- On hardware Vulkan adapters, the daemon offers explicit DRM modifiers for
  packed RGBA, BGRA, RGBx and BGRx images. The callback copies an imported
  DMA-BUF into one of two owned textures. A read fence protects the producer's
  image until the copy finishes.
- The analysis worker reduces the due planes on the GPU. Only the packed
  reduction results cross to the CPU for smoothing, surface and zone
  publication. A full-size request still needs a full-size readback.
- Shared memory supports packed 24-bit RGB and BGR as well as 32-bit
  formats. If the layouts don't match or GPU processing fails, the daemon
  requests shared memory on the same stream. The producer must offer it.
  The callback copies into a preallocated host double buffer and the CPU
  handles reduction. The compositor keeps its own device selection.
- A source's committed-plan generation, runtime-owner identity, and branch
  worker generation are distinct. An unrelated source commit must not fence an
  unchanged source.
- Retained and newly prepared branches for one source share a finalization gate.
  Mixed-generation publication must remain atomic.

## Coverage to record

1. Record the compositor, portal backend, GPU, driver and negotiated transport.
2. Spec 73 T17 remains the authority for chunk offset and size, signed stride,
   crop metadata, all eight SPA D4 transforms, exact-once buffer requeue, stream
   death, and reconnect acceptance.
3. Record `data.status.screen_capture_capacity` from `/api/v1/system` in
   every acceptance row, including `admission_enforced`.
4. Branch-aware Wayland acquisition envelopes remain Sibyl task
   `c292d05e-2aef-410b-b3c9-526a52a14549`. Native acquisition is the correct
   fallback until that transaction is designed and verified.
5. The broader Wayland admission task
   `dc55c2cd-23f0-451d-ab83-c4ce069c5628` still carries unverified 16K,
   repeated-restart, and shrink-rollback acceptance. Do not mark it complete
   from the WSL fixture suite alone.

Do not make a failing case pass by lowering capture FPS, monitor resolution,
canvas size, preview cadence, or memory ceilings. Record the contended resource
and fix the underlying path.

## Linux baseline

Start with a clean current tree:

```bash
git status --short --branch
git fetch origin main
git switch main
git merge --ff-only origin/main
git rev-parse HEAD
```

Record the host before testing:

```bash
mkdir -p /tmp/hypercolor-linux-acceptance
{
  date --iso-8601=seconds
  uname -a
  printf 'session=%s desktop=%s\n' "$XDG_SESSION_TYPE" "$XDG_CURRENT_DESKTOP"
  rustc --version
  cargo --version
  pkg-config --modversion libpipewire-0.3
  wpctl status
} | tee /tmp/hypercolor-linux-acceptance/host.txt
```

`XDG_SESSION_TYPE` must be `wayland` for this pass. Confirm that PipeWire,
WirePlumber, and the desktop portal are healthy using the service tools native
to the distribution. Do not restart desktop media services casually; that can
interrupt audio, video, and the current graphical session.

Run the static gate before live testing:

```bash
just verify
```

On a Vulkan device with DMA-BUF import, export and sync-file support, run
the hardware tests with synthetic pixels. These commands include the
transfer and reduction benchmarks and do not open the desktop portal.

```bash
export HYPERCOLOR_REQUIRE_GPU_TESTS=1
./scripts/cargo-cache-build.sh cargo test --locked -p hypercolor-linux-gpu-interop \
  -- --include-ignored --test-threads=1 --nocapture
./scripts/cargo-cache-build.sh cargo test --locked -p hypercolor-core \
  --features screen-gpu-import --lib input::screen::wayland \
  -- --include-ignored --test-threads=1 --nocapture
```

If a dependency build fails before Hypercolor compiles, preserve the first
external error separately from product test results. Do not report an unrun test
as failed or passed.

## Live bring-up

Run the daemon manually in terminal A so the portal interaction and logs remain
visible:

```bash
RUST_LOG=hypercolor_core::input::screen=trace,hypercolor_daemon=debug \
  just daemon 2>&1 | tee /tmp/hypercolor-linux-acceptance/daemon.log
```

In terminal B, confirm health and enable capture transactionally:

```bash
curl -fsS http://127.0.0.1:9420/health
just cli config get capture.enabled
just cli config set capture.enabled true --live
curl -fsS -X PUT http://127.0.0.1:9420/api/v1/capture/source
```

Choose a display in the portal. Use `source = "auto"`; the portal restore token
owns the persistent selection on Linux.

Capture baseline telemetry after frames begin moving:

```bash
just cli status --json \
  | tee /tmp/hypercolor-linux-acceptance/status-live.json
just cli diagnose --system --json \
  --report /tmp/hypercolor-linux-acceptance/diagnose-live.json
```

In the status payload, find the source with `kind = "screen"`. A healthy active
capture should be configured and consented, have `source_id =
"wayland_screen_capture"` with `backend = "pipewire"`, report `state = "live"`
or an explained `degraded`, and remain `fresh` while demanded.
Record its source-graph generation, session generation, resource count, last
sample age, and any issue object.

Compare two snapshots of the `wayland.pipewire.capture` diagnostics after
warmup. Interpret each counter over the same interval.

| Counter | Meaning |
| --- | --- |
| `dma_buf_frames` | Native frames copied into owned textures |
| `gpu_readback_bytes` | Packed bytes read back across the due physical reductions |
| `copied_frames`, `copied_bytes` | Shared-memory callback copies |
| `dma_buf_fallbacks` | Requests to renegotiate a DMA-BUF stream to shared memory |
| `drop_reasons.producer_timeout` | Producer fences that missed the wait deadline |
| `drop_reasons.buffer_unavailable` | Frames that arrived while both slots were in use |

For one 640×360 RGBA reduction of a 3840×2160 desktop, expect 921,600
readback bytes per reduced frame. A native RGBA copy is 33,177,600 bytes.
Other reductions can run at different cadences. Record each branch and
count shared physical reductions once.

For visual inspection, attach a screen preview through the web UI in a separate
terminal:

```bash
just ui-dev
```

Open `http://127.0.0.1:9430`, subscribe to the screen preview, and use a desktop
test image with unique colors and labels in every corner. This makes rotation,
reflection, crop, row-order, and channel-order defects immediately visible.

## Acceptance matrix

Record host topology, exact command or desktop action, expected result, actual
result, status JSON, and relevant daemon log lines for every row.

### 1. Basic publication

- Select the primary display and verify continuous preview publication.
- Verify the preview dimensions and orientation match the selected output.
- Verify channel order with pure red, green, blue, white, and black regions.
- Confirm no stale-runtime, wrong-generation, authority, or allocation error is
  emitted after warmup.

### 2. Demand and live configuration

- Detach the screen preview and stop every screen-consuming effect. The source
  may remain configured, but expensive analysis and publication must become
  idle when demand is off.
- Reattach the preview without restarting the daemon. If the old session
  closed, the portal may restore consent or ask you to select the display.
- Keep that viewer connected to the same display and move a window across
  it. Run the commands below one at a time. Check that the old stream
  continues until the swap and that the window keeps moving in the preview
  after each successful change. A fresh source status alone can miss a
  frozen preview.

```bash
just cli config set capture.capture_fps 30 --live
just cli config set capture.capture_fps 60 --live
just cli config set capture.grid_cols 32 --live
just cli config set capture.grid_rows 18 --live
just cli config set capture.letterbox true --live
just cli config set capture.letterbox false --live
```

- With demand active, a live configuration change prepares a replacement
  source. Linux allows six seconds for the portal round trip and the first
  sample. If the replacement times out, verify that the previous stream
  still publishes and record the portal outcome. If demand changed during
  preparation, repeat the test with steady demand.

- Disable and re-enable capture live. The old worker must stop, admitted
  resources must retire, and the replacement must not publish under the old
  runtime identity.

### 3. Portal transitions

- With no screen effect active, connect one screen preview. Close it after
  the first live frame and wait for the portal session to close. Reopen the
  preview in the same daemon. Verify a new portal session delivers pixels
  and the capture status leaves `starting`.
- Reopen the picker and cancel. Cancellation must not corrupt or partially
  replace the committed source. Record whether an existing last-good stream is
  retained and whether an initial cancelled selection becomes unavailable.
- Reselect the same display. A replacement session may advance the session
  generation without duplicating publications.
- Select a different display. Source geometry and topology must change together,
  with no wrong-sized or wrong-generation frame between them.
- Restart the daemon and verify the restore token reconnects or requests consent
  cleanly according to the desktop portal policy.

### 4. Resolution and topology

- Start capture on an already rotated or fractionally scaled display. Confirm
  that the first frame has the expected orientation and the portal opened
  only one session, even when the buffer and logical sizes differ.
- Exercise every available native mode, prioritizing 1080p, 1440p, 4K,
  ultrawide, high-refresh, and mixed-DPI multi-monitor layouts.
- Exercise 8K and 16K through real or virtual outputs when available. Admission
  may reject an impossible configuration with a typed capacity error; it must
  never overflow, panic, silently clamp, or partially commit.
- Change display resolution while capture is live. The topology generation must
  advance and publication must transition without a stale-size frame.
- Rotate a display through every compositor-supported orientation. Quarter turns
  must swap logical axes exactly once.
- Exercise reflected transforms where the compositor exposes them. Unavailable
  transform cases remain explicit unexecuted gates, not presumed passes.

### 5. Crop, stride, and format

- Prefer a compositor or synthetic PipeWire source that exposes non-zero chunk
  offsets, row padding, negative stride, crop metadata, and format changes.
- Use the unique-corner image to prove raw-plane crop happens before the SPA D4
  transform and that cursor geometry follows the same transform.
- Malformed or truncated buffers must drop with a typed reason. They must not
  read out of bounds, poison the last-good frame, or crash the callback thread.

If the live portal cannot produce one of these cases, leave it unexecuted and use
the T17 synthetic fixture seam later. Do not infer coverage from a normal
full-frame desktop stream.

### 6. Failure and recovery

- Revoke portal permission or terminate only a disposable synthetic stream. Do
  not kill the desktop PipeWire service without explicitly accepting the wider
  session blast radius.
- Stream death must make the source unavailable before stale pixels can be
  mistaken for current data.
- Replacing the stream while demand remains active must recover without a daemon
  restart, duplicated worker, or leaked reservation.
- Repeat enable, select, cancel, disable, and re-enable transitions while a
  preview subscriber attaches and detaches.

### 7. Soak and resource behavior

- Run at native resolution and the intended FPS ceiling. Do not lower either to
  manufacture stable telemetry.
- After warmup, observe process resident memory during at least ten minutes of
  steady capture and repeated preview attach/detach cycles.
- Memory may move within admitted pools but must converge instead of growing per
  frame or per transition.
- Record render FPS, budget misses, sample age, publication counts, callback
  drops, and any typed admission failure.

## Stop conditions

Stop the current case and preserve evidence if any of these occur:

- panic, abort, callback-thread death, or daemon exit;
- stale pixels remain reported as fresh after stream loss;
- wrong dimensions, orientation, crop, channel order, or source identity;
- a retained branch is fenced by an unrelated-source configuration change;
- memory grows without converging after warmup;
- more than one callback copy occurs for one native frame;
- a rejected transition changes the committed plan or last-good publication;
- performance stabilizes only after lowering a product baseline.

For a failure, save the full daemon log, status and diagnosis JSON before and
after, the selected display topology, exact reproduction steps, and the first
error. Diagnose before patching. Production changes belong in a focused task
after the root cause is confirmed.

## Completion bar

The Linux pass is complete only when every executed row has evidence, every
unavailable hardware case is named as unexecuted, and reproduced failures have a
separate task. A clean basic portal run is valuable evidence, but it does not by
itself close T17 or T25.

Primary references:

- `docs/specs/73-input-capture-hardening.md`, especially the arbitrary-resolution
  contract, T17, and T25.
- `crates/hypercolor-core/src/input/screen/wayland.rs` and its tests.
- `crates/hypercolor-daemon/src/startup/services.rs` for Linux capacity wiring.
- `crates/hypercolor-daemon/src/api/system.rs` for current status telemetry.
