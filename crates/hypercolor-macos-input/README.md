# hypercolor-macos-input

*Host keyboard and pointer capture on macOS, through a Core Graphics event tap.*

## What It Owns

- The event tap, its run loop thread, and re-enabling a tap macOS disabled
  (`MacosInputSession`)
- The Input Monitoring permission: `input_monitoring_granted` reads it and
  `request_input_monitoring` prompts for it
- Decoding keys, media keys, buttons, scrolling, and motion into the shared
  `hypercolor_types::host_input` vocabulary
- Secure input detection, because a password field silences the tap

## What It Must Not Do

- **Never prompt on its own.** Only an explicit user action may call
  `request_input_monitoring`. Starting a session without permission reports the missing
  permission and stops there.
- No held-key state or repeat handling. That is the shared fold,
  `hypercolor-core/src/input/host_fold.rs`.
- No Core Graphics or Core Foundation types in the public API.

`unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/input/macos.rs` owns the session. `src/stubs.rs` keeps the API
compiling on other platforms, where starting a session is an error.

## Testing

`just test-crate hypercolor-macos-input` runs on any platform: event decoding, masks, and
the status envelope are pure and live outside `src/macos.rs`. On a Mac,
`cargo run -p hypercolor-macos-input --example dump_macos_input` prints live events, and
`probe_macos_tcc_owner` shows which program macOS charges the permission to, which changes
with how the daemon was launched.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
