# hypercolor-windows-capture

*Screen capture on Windows, through DXGI Desktop Duplication.*

Desktop Duplication reads the compositor's own output. It costs nothing while the screen is
still, needs no permission, and draws no border.

## What It Owns

- The D3D11 device, output duplication, and recovery when a display changes
  (`DesktopDuplicator`)
- Two ways out: owned RGBA frames through pooled readback, and shareable GPU surfaces the
  compositor samples without a trip through the CPU
- `CaptureResourceAdmission`, which charges every texture and buffer against a budget before
  creating it. The budget is the caller's, through `open_with_resource_admission`; plain `open`
  has no limit
- Monitor enumeration and selection

## What It Must Not Do

- Depend on another Hypercolor crate, or on `wgpu`. `hypercolor-windows-gpu-interop` imports
  the surfaces.
- Decide cadence, zones, or color policy. Those belong to core and the daemon.

`unsafe` is allowed for COM, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/input/screen/windows.rs` drives capture, and the daemon's compositor
picks up GPU surfaces in `render_thread/sparkleflinger/gpu/native_screen/windows.rs`.

## Testing

`just test-crate hypercolor-windows-capture` runs the extent, subsample, topology, and
surface-contract tests on any platform. `duplication_tests.rs` needs Windows with a real
desktop.

On Windows, dump a frame to a file and look at it. Averaged zone colors hide a wrong row
pitch or swapped channels; a picture does not:

```bash
cargo run -p hypercolor-windows-capture --example dump_frame -- out.png
```

`just bench-windows-capture` measures GPU reduction (the `capture-bench` feature).
`capture-fixtures` exposes synthetic surfaces for the interop crate's tests.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
