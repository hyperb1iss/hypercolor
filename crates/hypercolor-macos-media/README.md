# hypercolor-macos-media

*Now-playing title, artist, and transport state from macOS media apps.*

macOS has no public way to ask what is playing system-wide. This crate asks the apps that
publish a scripting dictionary, Music and Spotify, and only while they are already running.

## Rules

- **Never bind MediaRemote.** It is a private framework.
- **Never launch an app.** A poll that opened Music would be a nasty surprise, so an adapter
  checks that its app is running before it sends anything.
- **Never prompt from a poll.** Automation permission is asked for per app through
  `request_authorization`, after the user asks for it.
- `unsafe` is allowed for the native calls, and every block needs a `SAFETY` comment.

## Where It Plugs In

`MediaProvider` feeds the media source in `hypercolor-core/src/input/media.rs`, which merges
it with the same now-playing model Linux fills from MPRIS. The crate depends on no other
Hypercolor crate.

To add an app, add a `MediaAdapter` variant with its bundle id and teach the backend its
dictionary.

## Testing

`just test-crate hypercolor-macos-media` runs on any platform: the provider's lifecycle and
selection rules are tested over a fake `AutomationBackend`. Off macOS the native backend
reports that it is unavailable.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
