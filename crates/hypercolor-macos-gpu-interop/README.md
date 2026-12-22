# hypercolor-macos-gpu-interop

*IOSurface and Metal textures as wgpu textures, without copying pixels through the CPU.*

Two producers hand macOS GPU memory to Hypercolor: Servo, which draws effects into an
IOSurface, and ScreenCaptureKit. This crate wraps both as textures the compositor can
sample.

## What It Owns

- `MacosIosurfaceImporter`: an IOSurface as a wgpu texture on the same Metal device
- `screen_capture`: a captured surface as textures, plane by plane, including HDR formats
- `native_reduction`: the Metal pass that shrinks a captured frame, and
  `probe_macos_metal4_capabilities`, which decides whether it can run
- The Servo rendering context (`servo_context`)

Frames leave in the shared `hypercolor-gpu-frame` vocabulary (`ImportedEffectFrame`), and
errors map to its fallback reasons, so shared code never matches on a macOS type.

## Boundaries

- No capture and no compositing. It imports what someone else produced and keeps it alive
  through the frame's lease.
- Dropping the lease early is the bug to look for here: the producer reuses the surface and
  the compositor samples the next frame.
- `unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/effect/servo/gpu_import_backend.rs` for effects, and the daemon's
`render_thread/sparkleflinger/gpu/native_screen/macos.rs` for the screen.

## Cargo Features

| Feature | Description |
|---|---|
| `servo-context` | The Servo rendering context and effect frame import |
| `screen-capture` | Importing `hypercolor-macos-capture` surfaces and the reduction pass |

Both are off by default. `src/stubs.rs` keeps the API compiling on other platforms.

## Testing

Off macOS, `just test-crate hypercolor-macos-gpu-interop` covers descriptor validation and
the stubs. Everything else needs a Mac with Metal, and the screen and Servo suites need
their feature:

```bash
just test-crate hypercolor-macos-gpu-interop --features screen-capture
```

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
