# A private daemon (Linux)

Runs your build on `127.0.0.1:9420` inside its own network namespace, beside
whatever already owns that port outside. Two things in the repository do the same
job, and are the places to look if this drifts:

- `scripts/rig-ab/side.sh` launches isolated daemons to compare two builds.
- `e2e/harness/global-setup.mjs` launches one for the Playwright suite.
  `e2e/harness/browser-config.toml` is its config: discovery and every driver off.

These steps were run as written against a `preview` build, beside a live daemon with
real devices: the private one started, listed no devices, opened no hardware, took a
simulated display, and stopped cleanly. The pixel devices and `just e2e` in a namespace
were not run.

## 1. Launch

Build first, outside the namespace, which has no network:

```bash
./scripts/cargo-cache-build.sh cargo build -p hypercolor-daemon --bin hypercolor-daemon -p hypercolor --bin hypercolor --profile preview
just effects-build
just ui-build
```

Then save this as a script in your scratch directory and run it from the repository
root. Set `run` to a new directory of your own:

```bash
#!/bin/sh
repo="$PWD"
run=/path/to/your/scratch/private-daemon

mkdir -p "$run/home" "$run/config" "$run/data" "$run/state" "$run/cache" "$run/tmp" "$run/runtime"
chmod 700 "$run/runtime"
cp "$repo/e2e/harness/browser-config.toml" "$run/config.toml"

HOME="$run/home" \
XDG_CONFIG_HOME="$run/config" XDG_DATA_HOME="$run/data" \
XDG_STATE_HOME="$run/state" XDG_CACHE_HOME="$run/cache" \
XDG_RUNTIME_DIR="$run/runtime" TMPDIR="$run/tmp" \
HYPERCOLOR_EFFECTS_DIR="$repo/effects/hypercolor" \
setsid unshare -Urn env -u RUST_LOG -u DBUS_SESSION_BUS_ADDRESS -u WAYLAND_DISPLAY -u DISPLAY \
  sh -c 'ip link set lo up && echo $$ > "$0/pid" && exec "$@"' "$run" \
  "$repo/target/preview/hypercolor-daemon" -c "$run/config.toml" --log-level debug \
  > "$run/daemon.log" 2>&1 < /dev/null &
```

Why each part is there:

- **The config is a copy.** The daemon saves settings changes back to the file it was
  given, and the original is tracked in git.
- **`RUST_LOG` is unset**, because it would override `--log-level`.
- **`-c` with discovery and drivers off** keeps it away from the user's devices. The
  namespace does not: device nodes are still visible inside it.
- **Private XDG directories** keep it out of the user's scenes, credentials, and
  audit log.
- **`TMPDIR` is set for the daemon only.** Do not export it into a cargo build. A
  shared sccache server keeps the environment of whoever started it, and other
  builds fail once that directory is gone.
- **`exec` all the way down** means the PID in the file is the daemon's own.

If `CARGO_TARGET_DIR` is set, the binary is under that directory instead of
`target/`.

macOS and Windows have no network namespaces, so this page does not apply there. The
e2e harness also refuses to run on Windows, where `HOME` and the XDG variables do not
move the daemon's directories. On those systems, ask before you stop the user's
daemon.

## 2. Prove it is yours and touches nothing

Each step is its own call, so they work from separate shells. Use the number in the
`pid` file for `PID`:

```bash
nsenter --preserve-credentials -U -n -t PID curl -s http://127.0.0.1:9420/api/v1/system | jq -r .data.status.config_path
```

It must print your copy of the config. Without `nsenter`, the same request reaches
the user's daemon. **That is the easiest mistake to make here.** Every command below
needs the prefix.

Then list the hardware it holds open:

```bash
ls -l /proc/PID/fd | grep -E 'hidraw|i2c-|bus/usb|ttyUSB|ttyACM'
```

It must print nothing. If it prints anything, stop the daemon: it is talking to real
hardware.

## 3. Drive it

The CLI reads the user's connection profile, which may name another machine and hold
its key, so give it the private config directory:

```bash
nsenter --preserve-credentials -U -n -t PID env XDG_CONFIG_HOME=/path/to/your/scratch/private-daemon/config target/preview/hypercolor status
nsenter --preserve-credentials -U -n -t PID env XDG_CONFIG_HOME=/path/to/your/scratch/private-daemon/config target/preview/hypercolor effects activate borealis
```

If `HYPERCOLOR_HOST`, `HYPERCOLOR_PORT`, or `HYPERCOLOR_API_KEY` is set in your shell,
unset it first.

This daemon is yours, so change anything you like. One exception: never run a
device discovery without a target. If you need one, use `--target pixel`.

### Devices

- **An LCD.** Create a simulated display:

  ```bash
  nsenter --preserve-credentials -U -n -t PID curl -s -X POST http://127.0.0.1:9420/api/v1/simulators/displays \
    -H 'content-type: application/json' \
    -d '{"name":"Test round","width":320,"height":320,"circular":true,"enabled":true}'
  ```

  It does not count as an output, so it renders only while something watches it.
- **LED strips.** Enable `[drivers.pixel]` and list DDP devices on `127.0.0.1` in your
  config copy, bind a UDP socket for each port, then discover, lay out, and apply.
  `scripts/rig-ab/side.sh` writes that config, and `scripts/rig-ab/driver.py` does
  the rest. These are real outputs and keep the render loop running.

### The end-to-end suite

`just e2e` starts its own daemon, so it fails while another one is running in the same
namespace. Build with `just e2e-build` outside, then run the suite in a namespace of
its own:

```bash
unshare -Urn sh -c 'ip link set lo up && just e2e'
```

## 4. Stop it

Check the PID before you kill it, then stop only that one:

```bash
ps -o pid,args -p PID
kill PID
```

Do not use `pkill`. The user's daemon has the same name.
