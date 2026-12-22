# Linux Capture Acceptance

Run this after any change to screen capture on Wayland: the portal session, the
PipeWire stream, frame reduction, or the live reconfiguration path. CI covers
decoding, admission, and publication with synthetic frames. It has no compositor
and nobody to approve a share, so real portal behavior needs a person at a
Wayland desktop.

[Spec 73](../specs/73-input-capture-hardening.md) is the authority for the
contracts below: T17 covers PipeWire decoding and worker lifetime, and T25 covers
physical acceptance.

## Rules that hold in every case

- Never make a failing case pass by lowering capture FPS, monitor resolution,
  canvas size, preview cadence, or memory ceilings. Name the contended resource
  and fix the path under it.
- Do not remove or bypass the Wayland stack while diagnosing it.
- Resolution is not capped by a fixed axis or pixel count. Checked memory and
  compute admission decide whether an exact demand fits.
- The portal negotiates the monitor's native size, and every Surface and Zones
  branch is reduced from that one frame.
- One PipeWire callback copy enters a preallocated CPU double buffer, and the
  branches fan out from it. This says nothing about the compositor, which still
  runs on the GPU.
- A source's committed-plan generation, runtime-owner identity, and branch worker
  generation are distinct. A commit to an unrelated source must not fence an
  unchanged one.
- Retained and newly prepared branches of one source share a finalization gate.
  Publication never mixes generations.

## Baseline

Start from a clean checkout of the commit you are testing, and record it with the
host:

```bash
mkdir -p /tmp/hypercolor-linux-acceptance
{
  date --iso-8601=seconds
  git rev-parse HEAD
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

If a dependency build fails before Hypercolor compiles, preserve the first
external error separately from product test results. Do not report an unrun test
as failed or passed.

## Live bring-up

Everything under `[capture]` is a
[protected setting](../content/guide/configuration.md#protected-settings), so the
daemon needs an API key and so does each client. Export the same key in both
terminals:

```bash
export HYPERCOLOR_API_KEY=capture-acceptance
```

Run the daemon by hand in terminal A so the logs stay visible:

```bash
RUST_LOG=hypercolor_core::input::screen=trace,hypercolor_daemon=debug \
  just daemon 2>&1 | tee /tmp/hypercolor-linux-acceptance/daemon.log
```

In terminal B, confirm health and enable capture transactionally:

```bash
curl -fsS http://127.0.0.1:9420/health
just cli config get capture.enabled
just cli config set capture.enabled true --live
just cli access choose-screen-source
```

Choose a display in the portal. Leave `capture.source` at `auto`; on Linux the
portal's restore token remembers the choice.

Capture baseline telemetry after frames begin moving:

```bash
just cli status --json \
  | tee /tmp/hypercolor-linux-acceptance/status-live.json
just cli diagnose --system --json \
  --report /tmp/hypercolor-linux-acceptance/diagnose-live.json
curl -fsS -H "Authorization: Bearer $HYPERCOLOR_API_KEY" \
  http://127.0.0.1:9420/api/v1/system \
  | tee /tmp/hypercolor-linux-acceptance/system-live.json
```

In the system payload, find the source with `kind = "screen"`. A healthy active
capture should be configured and consented, have `source_id =
"wayland_screen_capture"` with `backend = "pipewire"`, report `state = "live"`
or an explained `degraded`, and remain `fresh` while demanded.
Record its source-graph generation, session generation, resource count, last
sample age, any issue object, and `status.screen_capture_capacity`.

Give the source something to feed, then look at what arrived:

```bash
just cli effects activate screen-cast
just cli effects capture --output /tmp/hypercolor-linux-acceptance/canvas.png
```

For a live view, run `just ui-dev` and watch the canvas preview at
`http://127.0.0.1:9430`. Show a desktop test image with a unique color and label
in every corner, so a rotated, mirrored, cropped, or channel-swapped frame is
obvious.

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

- Stop every effect that uses the screen. The source may remain configured, but
  expensive analysis and publication must become idle when demand is off.
- Apply Screen Cast again and confirm publication resumes without restarting the
  daemon or reopening the portal.
- Apply representative live changes and verify each transaction preserves the
  last-good publication until the replacement is committed:

```bash
just cli config set capture.capture_fps 60 --live
just cli config set capture.grid_cols 32 --live
just cli config set capture.grid_rows 18 --live
just cli config set capture.letterbox true --live
just cli config set capture.letterbox false --live
```

- With demand active, the replacement has to become usable before it commits.
  Linux allows 6 seconds for it, since the replacement makes its own portal round
  trip. A 422 saying the source "did not become usable" is correct when consent is
  needed and nobody grants it, and the last-good publication must survive it. A
  422 on a restore-token reconnect is a failure. A 409 means the capture
  configuration or source graph changed while the replacement was being prepared;
  run the row again.
- Disable and re-enable capture live. The old worker must stop, admitted
  resources must retire, and the replacement must not publish under the old
  runtime identity.

### 3. Portal transitions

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

If the live portal cannot produce one of these cases, mark it unexecuted and
cover it with a synthetic fixture. A normal full-frame desktop stream does not
prove it.

### 6. Failure and recovery

- Revoke portal permission or terminate only a disposable synthetic stream. Do
  not kill the desktop PipeWire service without explicitly accepting the wider
  session blast radius.
- Stream death must make the source unavailable before stale pixels can be
  mistaken for current data.
- Replacing the stream while demand remains active must recover without a daemon
  restart, duplicated worker, or leaked reservation.
- Repeat enable, select, cancel, disable, and re-enable transitions while a
  screen effect comes and goes.

### 7. Soak and resource behavior

- Run at native resolution and the intended FPS ceiling. Do not lower either to
  manufacture stable telemetry.
- After warmup, watch process resident memory through at least ten minutes of
  steady capture and repeated applies and stops of a screen effect.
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

A pass is complete when every executed row has evidence, every case the hardware
could not produce is named as unexecuted, and each reproduced failure has its own
task. A clean basic portal run does not close T17 or T25 by itself.

The code under test is `crates/hypercolor-core/src/input/screen/wayland.rs`,
`crates/hypercolor-pipewire-interop`, the capacity wiring in
`crates/hypercolor-daemon/src/startup/services.rs`, and the live transaction in
`crates/hypercolor-daemon/src/domain/input_configuration/capture.rs`.
