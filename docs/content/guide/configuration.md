+++
title = "Configuration"
description = "The hypercolor.toml reference: every section and key, their defaults, and the CLI and REST config surface."
weight = 140
template = "page.html"
+++

Most people never open this file, because everyday settings live in **Settings** in the web UI. Hypercolor keeps them in one file, `hypercolor.toml`, and this page describes every key in it.

## Config file location

| Platform | Path                                                       |
| -------- | ---------------------------------------------------------- |
| Linux    | `~/.config/hypercolor/hypercolor.toml`                     |
| Windows  | `%APPDATA%\hypercolor\hypercolor.toml`                     |
| macOS    | `~/Library/Application Support/hypercolor/hypercolor.toml` |

On Linux, `$XDG_CONFIG_HOME` moves it if you set that variable. To print the path on your machine:

```bash
hypercolor config path
```

**The file may not exist yet.** The daemon runs on built-in defaults until the first time a setting is saved, and then writes the file. You can also create it yourself with only the keys you want to change. Everything you leave out keeps its default. The file needs a `schema_version` line at the top, described below.

To run the daemon with a different file, pass `--config`. That file has to exist:

```bash
hypercolor-daemon --config /etc/hypercolor/hypercolor.toml
```

## Changing settings

There are three ways to change a setting:

- **In the web UI**, under **Settings**. Most changes apply as you make them.
- **From a terminal**, with `hypercolor config set <key> <value>`, where the key is the section and name joined by a dot, such as `daemon.target_fps`.
- **By editing the file.** The daemon reads the file only when it starts, so restart it afterwards.

{{< img path="img/ui/ui-settings.webp" alt="The Settings page, showing the audio and screen capture settings" />}}

When a change takes effect depends on the key:

| Takes effect | Keys |
| --- | --- |
| Right away | Everything in `[audio]`, `[capture]`, and `[input]`, and `daemon.target_fps`, `daemon.canvas_width`, `daemon.canvas_height` |
| The next time it is needed | `[media]` limits, `[session]`, `[drivers.<id>]`, `effect_engine.effect_error_fallback` |
| At the next device scan | `discovery.blocks_scan`, `discovery.blocks_socket_path` |
| After a restart | Everything else, including `session.enabled`, `media.stream_private_network_allowlist`, and the rest of `[discovery]` |

A misspelled key inside a known section stops the daemon from starting, and the error names the key.

### Protected settings

Some settings decide when a microphone, a keyboard, or your screen is read. A web page or another program on your computer can't change these just because it can reach the daemon:

- everything in `[capture]`
- `audio.enabled` and `audio.device`
- `input.enabled`, `input.keyboard`, and `input.mouse`
- resetting the whole configuration

In an ordinary browser tab these rows are locked, and `hypercolor config set` is refused with "requires a control credential". There are three ways to change them:

1. **Use the desktop app** on the computer the daemon runs on, under the same user account.
2. **Edit the file and restart the daemon.** This always works, and it is the simplest way on a machine where the daemon runs as a service.
3. **Set an API key on the daemon** and give it to the client: `hypercolor --api-key <your-key> config set audio.device microphone`. The web UI asks for the key when you open it from another machine, and the rows unlock once you enter it. It doesn't ask at `localhost`. [Authentication](#authentication) shows how to set a key.

### Schema versions

The `schema_version` line records which layout the file uses. The current one is `7`, and Hypercolor reads every version from `4` up. An older file is upgraded in memory when it loads and saved in the current layout the next time a setting changes. One value changes along the way: `target_fps = 30`, the default before version 7, becomes `60`, so set it again if you chose 30 yourself. A file that is too old, or that comes from a newer Hypercolor, is refused with a message that says what to do, and is never changed. [Stability and versioning](@/api/stability.md#config-files) lists which releases wrote each version.

Start a file you write by hand with the current number:

```toml
schema_version = 7

[daemon]
target_fps = 45
```

---

## Sections

| Section           | What it controls                                         |
| ----------------- | -------------------------------------------------------- |
| `[daemon]`        | Frame rate, canvas size, address and port, startup       |
| `[web]`           | Web access from other origins, preview memory            |
| `[mcp]`           | Model Context Protocol server (off by default)           |
| `[effect_engine]` | Compositor, effect folders, what to do when one fails    |
| `[rendering]`     | How HTML effects reach the GPU                           |
| `[media]`         | Limits for video and livestreams                         |
| `[audio]`         | What to listen to, and how sound is analyzed             |
| `[capture]`       | Screen capture for ambient lighting                      |
| `[input]`         | Keyboard and mouse access for effects                    |
| `[display]`       | Frame rate limit for faces on screens                    |
| `[discovery]`     | How and when Hypercolor looks for devices                |
| `[network]`       | Access from other machines                               |
| `[drivers.<id>]`  | A switch and settings for each driver                    |
| `[session]`       | What happens when the computer locks or sleeps           |

---

## `[daemon]`

```toml
[daemon]
listen_address   = "127.0.0.1"        # This machine only. See [network] to open it up
port             = 9420               # API, WebSocket, and web UI
target_fps       = 60                 # 10, 20, 30, 45, or 60
canvas_width     = 640                # Pixels
canvas_height    = 480                # Pixels
log_level        = "info"             # trace, debug, info, warn, or error
start_scene      = "last"             # "last", "default", or a scene's name
state_history_generations       = 10  # Older versions kept of each saved file; 0 keeps none
state_history_min_interval_secs = 30  # Skip versions that lasted less time than this
```

**`target_fps`** is a ceiling. The daemon moves between 10, 20, 30, 45, and 60 frames per second on its own, depending on how much work the effects need, and never goes above this number. A slower machine drops to a lower step without any help, so there is no need to lower it for that reason.

**`canvas_width`** and **`canvas_height`** set the size of the picture effects are drawn on. Device positions are stored as fractions of the canvas, so your layouts stay correct when you change it. A larger canvas costs more rendering time.

**`start_scene`** decides what comes back when the daemon starts. `"last"` restores every scene that was on. `"default"` starts with only the Default scene. Anything else is the name or ID of a saved scene to put on.

**`log_level`** can be overridden for one run with the daemon's `--log-level` flag or the `RUST_LOG` environment variable.

**`state_history_generations`** and **`state_history_min_interval_secs`** control the older versions Hypercolor keeps of your scenes, layouts, device settings, library, and this file. Before it overwrites one, it copies the old version aside. Versions that lasted less than the minimum interval are skipped, so dragging a slider doesn't push out everything older. [Undoing an unwanted change](@/troubleshooting/common-issues.md#undoing-an-unwanted-change) shows how to bring one back.

Flags on the daemon override the file for one run and leave it unchanged:

```bash
hypercolor-daemon --port 9421           # Another port, same access rules
hypercolor-daemon --listen 192.168.1.42 # One network interface, port from the file
hypercolor-daemon --listen-all          # Every interface
hypercolor-daemon --bind 0.0.0.0:9421   # Address and port together; can't be combined with --port
```

`--port` never opens the daemon to your network by itself. The other three can, and the daemon refuses to start on a network address unless it has an [API key](#authentication) or `[network]` allows access without one.

---

## `[web]`

```toml
[web]
cors_origins = []                                # Other web origins allowed to call the API
interactive_preview_resource_bytes = 1073741824  # Memory limit for interactive previews (1 GiB)
```

The web UI is always served on the daemon's port, at `http://localhost:9420` by default. A web page from one of the `cors_origins` can call the API only when the daemon has an [API key](#authentication).

---

## `[mcp]`

Lets AI assistants see and control your lights through the Model Context Protocol. It is **off by default**.

```toml
[mcp]
enabled             = false   # Turn the server on
base_path           = "/mcp"  # Where it answers
stateful_mode       = true    # Keep a session for each client
json_response       = false   # Answer with plain JSON instead of an event stream
sse_keep_alive_secs = 15      # Seconds between keep-alive messages; 0 sends none
```

After a restart it answers at `http://localhost:9420/mcp`. [MCP setup](@/agents/mcp-setup.md) connects your assistant, and the [MCP reference](@/api/mcp.md) lists what it can do.

---

## `[effect_engine]`

```toml
[effect_engine]
compositor_acceleration_mode = "auto"   # "auto", "gpu", or "cpu"
effect_error_fallback        = "none"   # "none" or "clear_zones"
extra_effect_dirs            = []       # More folders to load effects from
watch_effects                = true     # Reload an effect when its file changes
```

**`compositor_acceleration_mode`** chooses where zones and layers are blended. `"auto"` uses the GPU when it can and the CPU when it can't. `"gpu"` insists on the GPU, and the daemon won't start without a usable one. `"cpu"` never uses it.

**`effect_error_fallback`** decides what happens when an effect fails to load or fails while it runs. `"none"` leaves it in place and reports the error. `"clear_zones"` clears it from the zones that were showing it.

**`extra_effect_dirs`** adds folders of built effect files (`.html`) beside the bundled effects and your own. Write full paths. With `watch_effects` on, saving a file in one of them updates the running effect, which is handy while you're writing one:

```toml
[effect_engine]
extra_effect_dirs = ["/home/you/dev/my-effects/dist"]
```

---

## `[rendering]`

```toml
[rendering.servo_gpu_import]
mode = "auto"   # "auto", "on", or "off"
```

HTML effects are drawn by an embedded browser engine called Servo. This key decides whether those frames stay on the GPU or are copied through main memory. `"auto"` keeps them on the GPU when the machine supports it. `"on"` reports an error instead of falling back to copying. If effects look corrupted, try `"off"`.

---

## `[media]`

```toml
[media]
max_video_producers              = 2   # Videos playing at once, 1 to 4
max_livestream_producers         = 1   # Livestreams playing at once, 0 to 2
stream_private_network_allowlist = []  # Private addresses streams may come from
```

Livestreams from public addresses always work. A stream from your own network, such as a security camera, is blocked until you list its address or range: `["192.168.1.40", "10.0.0.0/24"]`.

---

## `[audio]`

```toml
[audio]
enabled          = true       # Allow listening; false stops it for certain
device           = "default"  # "default", "microphone", "none", or a device ID
fft_size         = 1024       # 256, 512, 1024, 2048, or 4096
smoothing        = 0.8        # 0.0 falls instantly, 1.0 never falls
noise_gate       = 0.02       # Quieter than this counts as silence
beat_sensitivity = 1.2        # Higher means fewer, stronger beats
```

`"default"` listens to what the computer is playing and never to a microphone. `hypercolor audio devices` lists the device IDs. [Audio setup](@/guide/audio-setup.md) covers each platform and how to tune the reaction.

**`beat_sensitivity`** appears as **Beat threshold** in Settings, which describes it better: it is how strong a hit has to be to count. Below `1.0`, a held bass note can count as several beats a second, and effects that follow the beat start to strobe.

---

## `[capture]`

Reads your screen for effects that mirror it. It is on by default on Windows, which shows no prompt, and off on Linux and macOS, where the system asks you first. X11 sessions on Linux are not supported. [Input and screen capture](@/guide/input-capture.md#screen-capture) explains the choices, and [what starts and stops capture](@/guide/input-capture.md#when-capture-runs). Every key here is a [protected setting](#protected-settings).

```toml
[capture]
enabled                = false    # true by default on Windows
source                 = "auto"   # Which display to read, see below
capture_fps            = 30       # How often to read the screen
cadence                = "fixed"  # macOS: "native_refresh" follows the display instead of capture_fps
grid_cols              = 8        # Columns the picture is averaged into
grid_rows              = 6        # Rows the picture is averaged into
smoothing              = 0.3      # 0.0 never changes, 1.0 follows instantly
scene_cut_threshold    = 100.0    # A jump this large skips smoothing (0 to 765)
letterbox              = false    # Find and ignore black bars
letterbox_threshold    = 0.02     # How dark a bar must be (0 to 1)
saturation             = 1.0      # 0 to 4
brightness             = 1.0      # 0 to 4
gamma                  = 1.0      # 0.2 to 5; above 1 darkens the middle tones
exposure_ev            = 0.0      # HDR exposure in stops, -8 to 8
target_led_white_x     = 0.3127   # The white point of your LEDs (CIE xy)
target_led_white_y     = 0.3290
target_led_reference_white_nits = 203.0   # 1 to 5000
target_led_peak_nits   = 406.0            # Up to 10000, and above the reference white
# publication_memory_bytes = 536870912    # Memory limit; leave out to let the daemon choose
```

**`source`** depends on the system:

- **Linux:** always `"auto"`. Your desktop's screen picker makes the choice, and Hypercolor saves the answer in a `restore_token` key it manages itself.
- **Windows:** `"auto"` for the main display, or `monitor:<id>` for a particular one. Choose it with **Monitor** under **Settings → Screen capture**, which fills in the right ID.
- **macOS:** `"auto"`, `"primary_display"`, or `display:<uuid>`. A window or app you pick is saved as `"session_scoped"` and has to be picked again after a restart. If a saved display is missing, Hypercolor waits for a new choice instead of capturing another one.

**`letterbox`** helps with films that have black bars. Leave it off for normal desktop use, where dark windows can be mistaken for bars.

**`target_led_*`** and **`exposure_ev`** describe your LEDs for HDR screens. They apply together, so set them as a group.

**`publication_memory_bytes`** limits how much memory screen capture may use. A configuration that doesn't fit is refused with an error that says so.

---

## `[input]`

Lets effects react to your keyboard and mouse. It is off by default. [Input and screen capture](@/guide/input-capture.md) explains what is read and what isn't.

```toml
[input]
enabled       = false      # Allow input capture at all
keyboard      = true       # Key positions, never typed text
mouse         = true       # Pointer, buttons, and wheel
daemon_route  = "host"     # What drives your lights: "host", "browser", or "merge"
preview_route = "browser"  # What drives previews: "host", "browser", or "merge"
```

`host` is the keyboard and mouse of the machine Hypercolor runs on, `browser` is what you do inside a preview in the web UI, and `merge` combines them.

---

## `[display]`

```toml
[display]
face_fps_cap = 30   # 15 to 60
```

The highest frame rate for faces on device screens. A device that can't go that fast uses its own limit.

---

## `[discovery]`

```toml
[discovery]
background_enabled  = true    # Look for devices automatically
mdns_enabled        = true    # Find devices that announce themselves on the network
scan_interval_secs  = 300     # Seconds between automatic scans
blocks_scan         = true    # Look for ROLI Blocks
# blocks_socket_path = "/path/to/blocksd.sock"   # Only if blocksd uses an unusual location
```

Hypercolor scans when it starts, when you plug something in, and every `scan_interval_secs`. With `background_enabled = false` it only scans when you ask it to, with `hypercolor devices discover` or the button on the Devices page.

---

## `[network]`

Decides who can reach the daemon from other machines. By default nobody can.

```toml
[network]
access_mode                         = "local_only"     # See the table below
client_scope                        = "local_subnets"  # "local_subnets", "private_ranges", or "custom"
allowed_clients                     = []               # More addresses or ranges, such as "192.168.1.0/24"
allowed_hosts                       = []               # More names the daemon answers to, such as "hypercolor.home"
allow_unauthenticated_remote_access = false            # Let other machines in without a key
remote_access                       = false            # Open every interface without changing access_mode
mdns_publish                        = true             # Announce the daemon on the network
# instance_name = "Studio PC"                          # Announced name; the host name if left out
```

The usual way to control your lights from a phone or another computer is `lan_protected` with an API key:

```toml
[network]
access_mode = "lan_protected"
```

[Authentication](#authentication) shows how to set the key. If you skip it, the daemon stays reachable from its own machine only and says why in the log.

| `access_mode`   | Who can connect                                   | Do other machines need a key? |
| --------------- | ------------------------------------------------- | ----------------------------- |
| `local_only`    | Programs on this machine                          | No other machine gets in      |
| `lan_protected` | Machines in `client_scope` and `allowed_clients`  | Yes                           |
| `lan_trusted`   | Machines in `client_scope` and `allowed_clients`  | Only if you have set one      |
| `custom`        | Machines in `allowed_clients`, or every machine if that list is empty | Yes. With `allow_unauthenticated_remote_access` on, only if you have set one |

`lan_protected` and `lan_trusted` listen on every network interface. To listen on one only, put its address in `daemon.listen_address`. `custom` ignores `client_scope` and listens on `daemon.listen_address`, so change that too, or set `remote_access = true`. In `local_only` mode, `remote_access = true` also opens every interface, so leave it off unless you mean to.

{% <callout type="warning"> %}
With `lan_trusted` and no API key, anyone on your network can control your lights and change every setting that isn't [protected](#protected-settings). [AI assistants](@/agents/mcp-setup.md#agent-on-another-computer) are the exception: they need the key from another machine in every mode.
{% </callout> %}

If a browser on another machine is refused with "not a name this daemon answers to", add the name you typed to `allowed_hosts`. [Auth and security](@/api/auth-and-security.md) covers the rules in full, including reverse proxies.

---

## `[drivers.<id>]`

Each driver has its own section with an `enabled` switch and settings of its own. For example:

```toml
[drivers.govee]
enabled              = true
known_ips            = ["192.168.1.50", "192.168.1.51"]  # Always check these addresses
power_off_on_disconnect = false
```

To turn a driver off:

```toml
[drivers.wled]
enabled = false
```

`hypercolor drivers list --format plain` prints every driver ID. The settings each network driver accepts are on its page under [Hardware](@/hardware/_index.md).

---

## `[session]`

What your lights do when the computer locks or goes to sleep.

```toml
[session]
enabled = true

on_screen_lock         = "ignore"  # "off", "dim", or "ignore"
screen_lock_brightness = 0.0       # Used by "dim", 0.0 to 1.0
screen_lock_fade_ms    = 2000
screen_unlock_fade_ms  = 500

on_suspend      = "off"            # "off", "dim", or "ignore"
suspend_fade_ms = 300
resume_fade_ms  = 150
```

- `off` fades out and stops updating the devices.
- `dim` lowers the brightness. For sleep there is no level to choose, so it fades to black.
- `ignore` changes nothing.

The file also accepts `"scene"` for these keys, but the daemon doesn't act on it yet and leaves your lights as they are.

Switching to another user counts as locking the screen.

These keys decide what the devices show while they're off:

```toml
off_output_behavior = "static"    # "static" or "release"
off_output_color    = "#000000"   # The color "static" holds
```

`static` holds one color, black by default. `release` lets go of the devices, and most return to their built-in lighting.

---

## Keys with no effect

The daemon accepts these so that a file containing them still loads, but changing them does nothing:

- `daemon.unix_socket`, `daemon.max_devices`, `daemon.log_file`, `daemon.shutdown_behavior`, `daemon.shutdown_color`
- `web.enabled`, `web.open_browser`, `web.websocket_fps`
- `effect_engine.preferred_renderer`, `effect_engine.servo_enabled`, `effect_engine.wgpu_backend`, `effect_engine.watch_config`
- `session.screen_lock_scene`, because scenes for a locked screen don't work yet
- in `[session]`, the idle keys (`idle_enabled`, `idle_backend`, `idle_dim_timeout_secs`, `idle_off_timeout_secs`) and the laptop lid keys (`on_lid_close`, `lid_close_brightness`, `lid_close_scene`, `lid_close_fade_ms`, `lid_open_fade_ms`), because no platform reports idle time or the lid to Hypercolor

---

## Authentication

An API key lets other machines in and unlocks [protected settings](#protected-settings). It lives in the daemon's environment, not in the config file. With the Linux service, open an override:

```bash
systemctl --user edit hypercolor
```

Add these lines with a long random value of your own, save, and restart the service:

```ini
[Service]
Environment=HYPERCOLOR_API_KEY=<your-key>
```

```bash
systemctl --user restart hypercolor
```

Clients then send the key. The CLI reads the same variable, or takes `--api-key`:

```bash
hypercolor --api-key <your-key> effects list
curl -H "Authorization: Bearer <your-key>" http://192.168.1.10:9420/api/v1/system
```

Set `HYPERCOLOR_READ_API_KEY` as well for clients that should see your lights and not change them. [Auth and security](@/api/auth-and-security.md) has the full model.

---

## CLI config commands

```bash
hypercolor config show                          # Everything, as JSON
hypercolor config get daemon.target_fps         # One key
hypercolor config set daemon.target_fps 45      # Change it, live when the key allows it
hypercolor config set daemon.canvas_width 800 --no-live   # Save it for the next start
hypercolor config reset audio.smoothing         # Back to the default
hypercolor config reset --yes                   # Reset everything (a protected action)
```

A full reset keeps your `[drivers]` sections.

**Connection profiles** save the address and key of other daemons, so you can switch between them by name:

```bash
hypercolor config profile add studio --host 192.168.1.42 --port 9420 --api-key <your-key>
hypercolor --profile studio status       # Use it once
hypercolor config profile default studio # Use it from now on
hypercolor config profile list
```

A saved key is only sent to the address in its profile. If you name another host or port on the command line, pass `--api-key` too.

---

## REST config API

```bash
# Get the full config
curl http://localhost:9420/api/v1/config | jq

# Read a single key
curl http://localhost:9420/api/v1/config/keys/audio.device | jq

# Set a key (the body is the value; add ?live=false to persist only)
curl -X PUT http://localhost:9420/api/v1/config/keys/daemon.target_fps \
  -H "Content-Type: application/json" \
  -d '45'

# Reset a key to its default
curl -X DELETE http://localhost:9420/api/v1/config/keys/audio.smoothing

# Full config reset (protected, so it needs the API key even on this machine)
curl -X POST http://localhost:9420/api/v1/config/reset \
  -H "Authorization: Bearer <your-key>"

# Ask how every key applies, renders, and validates
curl http://localhost:9420/api/v1/config/schema | jq
```

The response to a write says what happened: `live` when the running daemon applied it, `requires_restart` when it needs one, and `pending_restart` with the sections whose saved values differ from what the daemon started with. `persisted` is `false` when the file couldn't be written, for example because the disk is full. The change still applies, the daemon keeps trying, and `hypercolor diagnose --check config` warns until the file is saved. Changes in `[capture]` and full resets are stricter: if the file can't be written, they return an error and the old settings stay.

Driver settings are hidden in `/api/v1/config`, because they can contain credentials. Read them from `GET /api/v1/drivers/{id}/config` and change them with `hypercolor drivers set-control`.

`GET /api/v1/config/schema` describes every key: how it applies, which values it accepts, and whether it is protected.
