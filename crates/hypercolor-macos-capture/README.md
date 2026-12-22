# hypercolor-macos-capture

*Screen capture on macOS, through ScreenCaptureKit.*

## What It Owns

- Capture sessions, the system picker, stream configuration, and recovery
  (`MacosScreenCaptureSession`)
- Validating every delivered frame against the stream that was asked for: size, pixel
  format, color primaries, transfer function, and dynamic range
- `MacosFrameMailbox`, which holds only the newest frame, so a slow consumer skips frames
  rather than falling behind
- The Screen Recording permission state, and a read-only probe of the microphone permission

## What It Must Not Do

- Expose a framework type. A frame crosses the boundary as plain metadata plus an opaque
  retained surface, and `hypercolor-macos-gpu-interop` is the only crate that turns that
  surface into a texture.
- Prompt on its own. Permission and the picker follow an explicit user action.
- Convert color or reduce pixels for lighting. It reports colorimetry; core and the
  compositor use it.

`unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/input/screen/macos.rs` owns the session. `src/stubs.rs` keeps the API
compiling on other platforms.

## Testing

`just test-crate hypercolor-macos-capture --features capture-fixtures` runs on any platform.
The feature builds synthetic frames, and `capture_contract_tests` is skipped without it.
Geometry, stream validation, the mailbox, and status decoding are pure.

On a Mac, two examples look at real frames. Each prints metadata only, and prompting, the
picker, and writing pixels are separate flags. The second one needs macOS 26 or newer:

```bash
cargo run -p hypercolor-macos-capture --features capture-fixtures --example dump_macos_frame
cargo run -p hypercolor-macos-capture --example capture_macos_screenshot_reference
```

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
