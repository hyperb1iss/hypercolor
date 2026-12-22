# hypercolor-pipewire-interop

*Screen capture on Wayland: the XDG ScreenCast portal and the PipeWire stream behind it.*

On Wayland a program cannot read the screen by itself. It asks the desktop portal, the user
picks a source, and the portal hands back a PipeWire connection. This crate owns both
halves: `open_portal_session` for the request and `connect_stream` for the stream.

## What It Owns

- The portal session and its lifetime guard. End a share with `PortalSessionGuard::close`
- The PipeWire main loop, stream negotiation, and buffer access inside the process callback
- Neutral types for what was negotiated: formats, fractions, crops, transforms, and buffer
  views (`model`)
- `loop_channel`, for sending commands into the PipeWire thread

## What It Must Not Do

- Decide anything about capture. Which formats to offer, when to recover, and how frames are
  reduced live in the `StreamEventHandler` that core implements.
- Let a raw PipeWire pointer outlive the callback that received it. `ProcessBuffer` borrows
  for that reason.
- Persist the restore token. The caller owns settings.

`unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Position in the Workspace

- Depends on: no Hypercolor crates
- Consumed by: `hypercolor-core` (`core/src/input/screen/wayland.rs`) and
  `hypercolor-linux-gpu-interop`, which imports the DMA-BUF planes

Off Linux, `src/stubs.rs` has the same API and opening a session returns
`PortalError::UnsupportedPlatform`.

## Testing

`just test-crate hypercolor-pipewire-interop` checks the model, the channel, and format and
buffer translation without a compositor. Real capture needs a person to approve the share;
`docs/development/LINUX_CAPTURE_ACCEPTANCE.md` is the procedure.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
