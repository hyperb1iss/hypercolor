# hypercolor-windows-launcher

*The Windows programs that live outside the release folders.*

On Windows each release lives in its own folder, and an update switches between folders. Something
outside them has to choose the right one, even after a power cut halfway through. These programs
do that:

| Program | Installed as | Job | Replaced by |
|---|---|---|---|
| `hypercolor-launcher` | `Hypercolor.exe` | What shortcuts, sign-in, and links run. Picks the release and starts its app | An installer only |
| `hypercolor-update-bootstrap` | `update\slot-a.exe`, `update\slot-b.exe` | The `HypercolorUpdate` service. Starts the update program from the chosen release and stays behind it | Each update, in the slot that is not in use, so the proven copy can take over again |

## Rules

- **Put decisions in `hypercolor_install::windows`.** They run there on any platform against
  fakes. This crate holds the entry points and the Win32 calls that crate cannot make.
- **Read the update journal before the pointer to the current release.** After a power cut the
  pointer can still name the old release although the new one has already proved itself.
- **The service joins its job object before it starts anything.** When it dies, everything it ran
  dies too, so nothing is left to race the recovery. The app and daemon ask to leave the job,
  which is how they survive.
- **A launcher bug outlives updates.** Fixing one takes a new installer, so keep it small.

## Testing

`just test-crate hypercolor-windows-launcher` runs the ordinary tests. **Do not run the ignored
one on your own machine.** It installs into `C:\Program Files\Hypercolor` and registers the real
service. CI's `Rust Windows Update Service` job runs it on a machine that is thrown away.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
