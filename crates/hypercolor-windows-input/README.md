# hypercolor-windows-input

*Host keyboard and pointer capture on Windows, through Raw Input.*

Raw Input suits a lighting daemon: it reports input while another program has focus, needs
no permission, and gives the physical scan code, so a French keyboard names the same keys
here as on Linux.

## What It Owns

- The message-only window, its pump thread, and Raw Input registration (`RawInputSession`)
- `RAWINPUT` decoding, device identity, hotplug, and cursor sampling
- `interactive_session_state`, because a service in session 0 never sees input

## What It Must Not Do

- No key naming beyond `hypercolor_types`, and no held-key state, repeat handling, or
  pointer model. That is the shared fold, `hypercolor-core/src/input/host_fold.rs`.
- No queue between the pump and the sink. The sink folds on the pump thread, as the Linux
  one does, and `src/lib.rs` explains what a queue would cost.
- No allocation per event once warm. `tests/alloc_contract_tests.rs` counts.

`unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`hypercolor-core/src/input/windows.rs` starts the session and passes it a sink.
`src/stubs.rs` keeps the API compiling elsewhere.

## Testing

`just test-crate hypercolor-windows-input` runs on any platform: decoding, claims,
normalization, and pending-batch rules are pure. Only `session_tests.rs` needs Windows. Run
`just alloc-contracts` after touching the hot path; it also runs anywhere. On Windows,
`cargo run -p hypercolor-windows-input --example dump_input` prints live input for a
hardware check.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
