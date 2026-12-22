# hypercolor-windows-helper

*The one Hypercolor program that runs elevated on a user's request.*

Repairing or removing the SMBus service needs administrator rights, and the desktop app does
not have them. The app writes a request file, starts this helper through a UAC prompt, and
reads the exit code. The helper does the one named operation and exits.

## The Contract

- One argument: `--request-file <absolute path>`. Everything else is in the JSON file.
- The operation is a `Verb`, a closed enum in `src/verbs.rs`. There is no catch-all variant,
  so an unknown verb is refused before anything runs. `tests/verb_allowlist_tests.rs` freezes
  that.
- A failure prints one JSON object to stderr with `verb`, `error_kind`, and `detail`.

Verbs without a handler in `dispatch` return `verb_not_implemented`. Installing PawnIO and the
SMBus service goes through the bundled `install-windows-hardware-support.ps1` instead.

## Rules

- Never add a verb that takes a command line, a script path, or anything the caller could
  turn into one.
- Treat the request file as hostile input. Whoever wrote it was not elevated, and
  `load_and_validate` checks only its shape: it does not yet prove who wrote the file or
  refuse a replayed nonce. Do not add a verb whose safety depends on either.
- Keep the program small. It has no Hypercolor dependencies on purpose, so the elevated code
  is easy to read in full. The app repeats the verbs it uses in
  `hypercolor-app/src/helper_client.rs`; add one there too when the app needs it.

## Testing

The program compiles everywhere, and off Windows it prints an error and exits. Its tests need
Windows: `just test-crate hypercolor-windows-helper`.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
