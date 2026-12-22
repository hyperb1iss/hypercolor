# hypercolor-linux-input

*Host keyboard and pointer capture on Linux, through evdev.*

This crate finds keyboards and pointers under `/dev/input`, follows them as they come and
go, and hands their events over in the shared `hypercolor_types::host_input` vocabulary.
Input-reactive effects are built on it.

## What It Owns

- `/dev/input` discovery, hotplug, and per-device open status (`DeviceOpenStatus`), so the
  UI can say which device needs permission
- evdev synchronization, including recovery when the kernel drops events
- `EvdevInputSession` and its worker thread, started by `start_evdev_input`

## What It Must Not Do

Held keys, repeat classification, synthesized releases, and the pointer model belong to
the fold every platform shares, `hypercolor-core/src/input/host_fold.rs`. If you need
state across two batches, it goes there.

## Where It Plugs In

`hypercolor-core/src/input/evdev.rs` starts the session and passes it a sink. Off Linux,
`src/stubs.rs` provides the same API and starting returns
`EvdevInputError::UnsupportedPlatform`, so core compiles unchanged everywhere.

## Testing

`just test-crate hypercolor-linux-input`. Decoding is tested without devices. On macOS or
Windows only the stub contract runs.

Reading real devices needs access to `/dev/input/event*`. `just udev-install` grants it for
supported RGB keyboards and mice only. The rule for every keyboard and mouse,
`udev/70-hypercolor-input-all.rules`, is opt-in because it lets any program in the session
read every keystroke. Read its header before you install it.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
