# hypercolor-video-decode

*Video files and live streams, decoded by what each platform already has.*

Media Foundation decodes on Windows, AVFoundation on macOS, and an `ffmpeg` process on
Linux. Nothing is linked against a decoder the machine might lack, so a missing one is an
error from `VideoDecoder::open` and never a daemon that fails to start.

## Position in the Workspace

- Depends on: no Hypercolor crates
- Consumed by: `hypercolor-core`, whose media producer (`core/src/effect/media/`) owns
  looping, pacing, and scaling policy

## The Contract

- `VideoDecoder::open(path, &VideoRequest)` for a file, `open_stream(url, ...)` for a live
  stream. The caller names the container; a decoder never guesses from the file name.
- `next_frame` returns tightly packed RGBA, top row first, with its time on screen. Rotation
  and size limits are already applied, so every backend gives the same picture for the same
  file.
- A decoder belongs to the thread that opened it. `StopHandle` is the one thing that may
  cross threads, and it ends a wait on a quiet stream.
- A live stream has no duration and cannot rewind.

`unsafe` is allowed here for the Windows and macOS APIs, and every block needs a `SAFETY`
comment.

## Testing

`just test-crate hypercolor-video-decode`. `tests/decode_tests.rs` decodes the same small
files on every platform and compares the pictures, so a backend that pads rows or ignores
rotation fails. On Linux that needs `ffmpeg` and `ffprobe` on the `PATH`. `stream_tests.rs`
covers live streams, which only the process backend plays through this path today.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
