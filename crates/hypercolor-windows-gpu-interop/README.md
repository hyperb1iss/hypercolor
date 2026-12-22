# hypercolor-windows-gpu-interop

*D3D11 textures as wgpu textures, without copying pixels through the CPU.*

Two producers hand Windows GPU memory to Hypercolor: Servo, which draws effects through
ANGLE on D3D11, and Desktop Duplication. This crate shares both with the compositor's
device.

## What It Owns

- `WindowsD3d11SharedTextureImporter`: a shared D3D11 texture as a wgpu texture on Vulkan
- `screen`: a captured desktop surface on a DX12 compositor, through D3D11On12
- The Servo rendering context over ANGLE (`servo_context`), with a GL fence ring for
  synchronization

Frames leave in the shared `hypercolor-gpu-frame` vocabulary (`ImportedEffectFrame`), and
errors map to its fallback reasons, so shared code never matches on a Windows type.

## Boundaries

- No capture and no compositing. It imports what someone else produced.
- The producer and the compositor must be on the same adapter. A mismatch is an error the
  caller answers with the CPU path, never a silent wrong picture.
- `unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/effect/servo/gpu_import_backend.rs` for effects, and the daemon's
`render_thread/sparkleflinger/gpu/native_screen/windows.rs` for the screen.

## Cargo Features

| Feature | Description |
|---|---|
| `servo-context` | The Servo rendering context and effect frame import |
| `screen-capture` | Importing `hypercolor-windows-capture` surfaces on DX12 |
| `screen-capture-fixtures` | `screen-capture` plus synthetic surfaces, for tests only |

All are off by default. The stub modules keep the API compiling on other platforms.

## Testing

Off Windows, `just test-crate hypercolor-windows-gpu-interop` covers descriptor validation
and the stubs. On Windows, `--features screen-capture-fixtures` adds the D3D11On12 copy and
device tests.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
