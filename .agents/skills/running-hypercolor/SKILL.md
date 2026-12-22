---
name: running-hypercolor
version: 1.0.0
description: >-
  This skill should be used when running, exercising, verifying, or looking at
  Hypercolor from a source checkout. Triggers on "run the daemon", "start
  Hypercolor", "second daemon", "daemon already running", "port 9420", "just
  verify", "which gate", "which tests", "just daemon", "just dev", "screenshot
  the UI", "screenshot the TUI", "capture the canvas", "see what it renders",
  "simulated display", "capture-screenshots", "capture-faces", "effect-sheet",
  "e2e", "daemon logs", "diagnose", "tests hang", "GPU test deadlock", or any
  task that ends with checking a change in the running app.
---

# Running Hypercolor

How to start a build, prove a change, and look at the result, on a machine where
someone may already be using Hypercolor. Paths are relative to the repository
root.

## First: whose daemon is on :9420?

A daemon on `:9420` is usually the user's own, driving real lights in a room with
people in it. Find out before you run anything else:

```bash
curl -s http://127.0.0.1:9420/api/v1/system | jq '.data.status | {version, config_path, device_count}'
```

`config_path` tells you which daemon answered. If it is not one you started:

- **Read only.** `GET` requests, `hypercolor status`, and `effects capture` change
  nothing. `diagnose` is a `POST`, but it only inspects.
- **Do not change it without saying so first.** Say what will change, then work in
  a scene of your own, and only once the zone really shows that scene. Another
  scene with a higher priority stays on top, and your edit would be saved into it:

  ```bash
  export HYPERCOLOR_HOST=127.0.0.1 HYPERCOLOR_PORT=9420
  scene=$(hypercolor scenes create "Agent test" --zone Desk -j | jq -er .id) &&
    hypercolor scenes activate "$scene" --transition 0 &&
    shown=$(hypercolor zones list -j | jq -r '.items[] | select(.name == "Desk") | .scene.id') &&
    [ "$shown" = "$scene" ] && echo "ready: $scene" || echo "STOP: do not apply anything"
  ```

  After `ready`, apply with the same `--zone` and look. Without it the effect goes
  to the primary zone, which your scene does not cover. Then delete the scene, which
  uncovers exactly what was there. Do that after `STOP` too, if it was created:

  ```bash
  hypercolor effects activate borealis --zone Desk
  hypercolor scenes delete "$scene" --yes
  ```

  The two variables matter: without them the CLI may follow a saved connection to
  another machine, not the daemon `curl` just showed you. A key saved in that
  connection is still sent, which on localhost is harmless. Brightness and power
  of the whole rig belong to no scene, so note their old values. Applying an effect
  resumes a paused rig, so run `hypercolor effects pause` afterwards if it was paused.
  The `hypercolor-control` skill has the rest.
- **Do not stop it to free the port.** Run your own beside it, as below.

These recipes look harmless and are not. Each one drives or changes whatever
daemon it reaches:

| Recipe | What it does |
| --- | --- |
| `just daemon`, `just dev`, `just tui-dev`, `just app` | Start a daemon that opens every supported device on the machine |
| `just tui` | Does the same when nothing answers on `:9420` |
| `just capture-screenshots` | Applies one effect after another, then clears the scene. It does not restore |
| `just capture-faces` | Changes the saved faces of the Face Dev simulators, then puts back what was on screen, which is not always what was saved |
| `just face-dev NAME` | Installs a face and saves it on two simulated displays. It takes over any simulator of the same size and shape |
| `just simulator-demo`, `just simulator-smoke` | Edit and re-apply the active layout |
| `hypercolor-debug detect` | Probes the same USB and SMBus hardware as the daemon |

Run the capture and face recipes against a daemon of your own, below. Pass
`--daemon URL` to the capture recipes, and set `HYPERCOLOR_URL` for `just face-dev`.

## Run your own beside it

Only one daemon runs at a time. On Linux the guard is an abstract unix socket, so
it applies per network namespace. A second daemon in the same namespace prints
`hypercolor-daemon is already running; exiting` and exits 0, whatever port you
give it. A script that checks only the exit code will think it started.

The way around it is a private network namespace, private XDG directories, and a
config with discovery and every driver off. **All three matter.** The namespace
hides the socket and the port. It does not hide `/dev/hidraw*`, `/dev/i2c-*`, or
`/dev/bus/usb`, so a daemon with the default config opens the user's real devices
while their own daemon is using them.

`references/private-daemon.md` has the launch command, how to reach the daemon
from a later shell call, how to give it simulated devices, and how to stop it.

If no daemon is running and you want real hardware, ask first. Then `just daemon`
is enough.

## Choose the check

`just verify` covers the Rust workspace and nothing else. `hypercolor-ui` is
outside that workspace, so `just verify`, `just check`, and
`cargo check --workspace` all pass on a UI that does not compile.

| You changed | Also run |
| --- | --- |
| `crates/hypercolor-ui/` | `just ui-test`, `just ui-build` |
| `sdk/` | `just sdk-lint`, `just sdk-check`, `just effects-build`, and `cd sdk && bun test` |
| `python/` | `just python-verify` |
| A REST route or type | `just rest-reference-check`, `just python-generate-check` |
| A WebSocket topic | `just ws-manifest-check`, `just python-ws-protocol-check` |
| `data/drivers/vendors/` | `just compat-check` |
| `docs/content/` | `just docs-build` |
| Anything a person sees | Look at it. See below |

`references/gates.md` says what each gate misses, and what to do when the GPU
tests hang.

## Look at it

A green build says nothing about a clipped menu or a black canvas.

| Surface | How |
| --- | --- |
| One effect, no daemon | `just effect-sheet NAME`, then read the PNG |
| The composed canvas | `hypercolor effects capture -o canvas.png` |
| An effect's script errors | `hypercolor effects console --level warn` |
| The web UI | `npx playwright screenshot` from `e2e/` |
| The TUI | `tmux capture-pane` |
| A display face | The UI's `/preview?display=<id>` page |

`references/looking.md` has the commands and the reasons a capture comes back
empty. To write or tune an effect, use the `effect-livecoding` skill instead.

## Building

- **Go through `just`, or `./scripts/cargo-cache-build.sh cargo ...`.** The wrapper
  sets the linker and flags. Plain `cargo` uses different ones, so it rebuilds
  everything, and so does the next `just` command.
- **`just daemon` includes Servo.** So does every default build of the daemon.
  `just daemon-servo` differs in its build cache wrapper and in reading
  `HYPERCOLOR_DAEMON_BIND`. For a fast build that cannot run HTML effects, use
  `--no-default-features --features builtin-drivers,wgpu`.
- **Judge speed in the `preview` or `release` profile**, never `dev`.
- **A fresh checkout has no effects and no web UI.** Run `just effects-build` and
  `just ui-build` once. A binary under the checkout's `target/` finds
  `effects/hypercolor` by itself. With a target directory elsewhere, set
  `HYPERCOLOR_EFFECTS_DIR`.
- **The web UI on `:9420` is the last `just ui-build`**, not your source. The daemon
  finds `crates/hypercolor-ui/dist` relative to its working directory. `:9430` is
  the dev server, and it proxies the API to `:9420`, so it controls whichever
  daemon is there.
- **Do not run cargo in `crates/hypercolor-ui` while Trunk is serving.** They share a
  target directory and break each other's artifacts. Trunk writes a new
  `.dist-dev/*.wasm` only when a build succeeds, so its timestamp tells you
  whether the page you reload is new.
- **An error that contradicts the source is often a stale artifact**, especially when
  several worktrees share one `CARGO_TARGET_DIR`. `touch` the crate's `src/` files
  and build again before you investigate.

## Logs and diagnosis

```bash
RUST_LOG=info,hypercolor_daemon::render_thread=debug just daemon
hypercolor diagnose -j | jq '.checks[] | select(.status != "pass")'
```

- `RUST_LOG` replaces the whole filter. Keep the leading `info`, or every other
  target goes silent.
- The daemon logs to stdout. An installed one is read with
  `hypercolor service logs`, or from the app's logs folder.
- `docs/content/contributing/debugging.md` explains the report, frame timing, and
  Servo failures. `docs/development/DEBUGGING.md` covers USB and SMBus packets.

## Process traps

- Finding the daemon: use `pidof hypercolor-daemon`. `pgrep -x` and `pkill -x` never
  match, because the kernel cuts process names to 15 characters. `pkill -f` matches
  your own shell, whose command line contains the pattern.
- Agent shells often run at low CPU priority, and children inherit it
  (`chrt -p $$` shows it). The daemon moves its own threads back to normal at
  startup and logs `CPU scheduling: started in ..., running in ...`. It warns if
  the system refuses. Builds, tests, and Trunk stay at low priority, so do not read
  their timing as a regression.
- A daemon with no connected device and no viewer stops rendering to save work, and
  simulated displays do not count as devices. Memory, CPU, and frame numbers from it
  describe an idle process. Keep a preview open while you measure.
- To compare two builds, use `scripts/rig-ab/ab.sh`. It runs both at the same
  moment in separate namespaces, so other load on the machine lands on both.

## Before you say it works

State which daemon you used, which gates ran, and what you looked at. Say which
hardware you did not test. If you changed the user's rig, say that it is restored,
or what is still different.
