+++
title = "CLI reference"
description = "The hypercolor command-line tool: every command, global flags, env vars, and scripting-friendly JSON output."
weight = 50
template = "page.html"
+++

The `hypercolor` binary is the terminal interface to the daemon. It speaks the
daemon's REST API over HTTP, renders results as styled tables by default, and
drops to plain text or JSON when you ask it to. Every command in this reference
maps to a route documented in the [REST reference](@/api/rest.md); the CLI is a
thin, ergonomic shell over that contract.

If you would rather drive Hypercolor from an AI agent, the same JSON output and
exit codes make this CLI a clean tool surface. See
[Agents & MCP](@/agents/_index.md) for both the CLI-scripting angle and the MCP
server alternative.

{% <callout type="info"> %}
**The daemon must be running.** The CLI talks to the daemon on `:9420`. If
nothing is listening, you will get a connection error. Launch the
desktop app, or run `hypercolor service start` on Linux or `brew services start
hypercolor` with Homebrew, and verify with `hypercolor status`. `hypercolor service`, which manages
the daemon process directly, and `hypercolor skill`, which prints built-in guides, never touch the
API.
{% </callout> %}

## Global flags

Every flag below is global: it applies to any subcommand and can appear before
or after it. Connection flags fall back to environment variables, so you set
them once and forget them.

A connection setting comes from the first source that names it: the flag, then
its environment variable, then the active profile in `cli.toml`, then the
built-in default. A value you name always wins, even one equal to the default,
so `--port 9420` means port 9420 whatever the profile says.

```
hypercolor [OPTIONS] <COMMAND>
```

| Flag | Env var | Default | Purpose |
| --- | --- | --- | --- |
| `--host <HOST>` | `HYPERCOLOR_HOST` | profile, else `localhost` | Daemon hostname or IP. |
| `--port <PORT>` | `HYPERCOLOR_PORT` | profile, else `9420` | Daemon port. |
| `--api-key <KEY>` | `HYPERCOLOR_API_KEY` | _(none)_ | Bearer token for authenticated requests. |
| `--profile <NAME>` | `HYPERCOLOR_PROFILE` | _(none)_ | Named connection profile from `cli.toml`. |
| `--format <FORMAT>` | | `table` | Output format. One of `table`, `json`, `plain`. |
| `-j`, `--json` | | | Shorthand for `--format json`. |
| `-q`, `--quiet` | | | Suppress non-essential output. |
| `--no-color` | | | Disable colored output. |
| `--theme <NAME>` | `HYPERCOLOR_THEME` | | Color theme name. |
| `-v`, `--verbose` | | | Increase log verbosity. Repeatable: `-v` info, `-vv` debug, `-vvv` trace. |

{% <callout type="tip"> %}
`--format` hides its allowed values in `--help`, so they are easy to miss. The
valid formats are **`table`** (the styled default), **`json`** (machine
output: the daemon's `data` payload with the envelope stripped), and
**`plain`** (one bare value per line, ideal for piping into `cut`, `grep`, or
a shell loop).
{% </callout> %}

### When you need a key

From the same machine, everyday control needs no API key: effects, scenes, devices,
brightness, and most settings all work with zero configuration.

Pass a control key with `--api-key` or `HYPERCOLOR_API_KEY` in two cases:

- You reach a daemon over the network with auth enabled. If you only read, the read
  key is enough.
- You run a command that starts or chooses a capture (screen, audio source, keyboard
  and mouse), or a full `config reset`. These need the key
  [even on the same machine](@/api/auth-and-security.md#the-loopback-exemption).

The full auth model lives on the [auth and security](@/api/auth-and-security.md)
page.

## Command tree

The top-level commands, grouped by what they touch. `server`, `servers`, and
`service` are easy to confuse, so read the next callout before you script
against them.

```
hypercolor
├── status            System state, render loop, active effect
├── effects           Browse, activate, and control effects
│   ├── list
│   ├── activate
│   ├── stop
│   ├── pause
│   ├── resume
│   ├── info
│   ├── patch
│   ├── reset
│   ├── rescan
│   ├── capture
│   ├── console
│   └── install
├── brightness        {get | set}
├── zones             {list | show | on | off | set}
├── scenes            {list | active | create | snapshot | activate | deactivate | delete | info}
├── devices           Discovery, pairing, hardware control
│   ├── list
│   ├── unclaimed
│   ├── coverage
│   ├── discover
│   ├── pair
│   ├── info
│   ├── identify
│   ├── controls
│   ├── set-control
│   └── action
├── controls          {list | show | set | action}
├── drivers           {list | controls | set-control | action}
├── layouts           {list | show | update | create | delete | active | apply | preview}
├── audio             {devices}
├── access            {authorize-input-monitoring | authorize-screen-recording | choose-screen-source}
├── openrgb           {status | hints | partition | start | stop | resize}
├── library
│   ├── favorites     {list | add | remove}
│   ├── presets       {create | list | info | update | apply | delete}
│   └── playlists     {create | list | info | update | activate | active | deactivate | delete}
├── server            {info | health}
├── servers           {discover | adopt}
├── service           {start | stop | restart | status | enable | disable | logs | choose-owner}
├── config            {show | get | set | reset | path | profile {…}}
├── diagnose          Health checks and diagnostic reports
├── completions       {bash | zsh | fish | powershell}
├── skill             {list | get | install}
└── tui               Launch the interactive terminal dashboard
```

{% <callout type="warning"> %}
**`server`, `servers`, and `service` are different commands.**

- `hypercolor server` (singular) queries the **one daemon you are connected
  to**: its version, identity, and health.
- `hypercolor servers` (plural) **discovers other daemons** on your network over
  mDNS and saves them as connection profiles.
- `hypercolor service` manages the **local daemon process** through `systemctl`
  (Linux) or `launchctl` (macOS). It does not call the API at all.
{% </callout> %}

## Lighting

### status

Show the current system state: daemon version and uptime, the active effect and
scene, render rate against its target, frame timing, and how many devices and
effects the daemon knows about. Under `--format plain` it prints only the active
effect's name, or `Off`.

```bash
hypercolor status
```

| Flag | Default | Purpose |
| --- | --- | --- |
| `--watch` | | Live-updating status that re-renders on state change. Stop with Ctrl-C. |
| `--interval <SECONDS>` | `1` | Shortest gap between two renders under `--watch`. Floored at `0.2`. |

```bash
hypercolor status --watch --interval 0.5
hypercolor status --json | jq '.active_effect'
```

`status --watch` exits `2` when it cannot reach the daemon to begin with, and `1`
when it loses the connection later.

### effects

Browse the catalog, activate an effect, and tune its live controls. The catalog
holds the native built-in effects plus every HTML effect installed on the
daemon.

```bash
hypercolor effects list
hypercolor effects list --audio --category ambient
hypercolor effects list --search aurora
```

`effects list` flags:

| Flag | Purpose |
| --- | --- |
| `--source <KIND>` | Filter by rendering source: `native`, `html`, `shader`. |
| `--audio` | Audio-reactive effects only. |
| `--search <TEXT>` | Match name, description, author, or tags. |
| `--category <NAME>` | Filter by category. |

The daemon narrows the catalog, so every flag above is one query parameter on
`GET /api/v1/effects` and the payload carries only the matching rows. A category
or source that does not exist is refused as a usage error (exit code `2`)
rather than answered with an empty list.

Activate an effect by name or ID. Case, spaces, and punctuation in a name are
ignored, so `plasma-engine` finds Plasma Engine, but a part of a name is not
enough. Tune it with repeatable
`--param key=value` pairs, or the `--speed` / `--intensity` shorthands.

```bash
hypercolor effects activate borealis
hypercolor effects activate borealis --speed 7 --intensity 70
hypercolor effects activate plasma-engine --param theme=Aurora --param density=60
```

`effects activate` flags:

| Flag | Default | Purpose |
| --- | --- | --- |
| `-p`, `--param <KEY=VALUE>` | | Arbitrary control value. Repeatable. Values parse as JSON when valid, otherwise as a string. |
| `--speed <N>` | | Same as `--param speed=N`. |
| `--intensity <N>` | | Same as `--param intensity=N`. |
| `--zone <name\|id>` | primary zone | Load the effect into this zone. |

{% <callout type="tip"> %}
Each effect sets the range of its own controls, and a number outside it is moved
to the nearest end. `hypercolor effects info <effect> --json` lists the controls
with their ranges. `--param` values are parsed as JSON first, so `--param
density=60` sends a number, `--param wrap=true` sends a boolean, and `--param label=neon` falls back
to a string. Quote anything with shell-special characters.
{% </callout> %}

These subcommands act on the **currently running** effect, on the whole output,
or on effect metadata:

```bash
hypercolor effects info borealis          # Show effect details
hypercolor effects stop                   # Clear the effects from every zone
hypercolor effects pause                  # Pause all output, keeping what is set up
hypercolor effects resume                 # Pick up where pause left off
hypercolor effects patch --param speed=45 # Live-patch controls, no re-apply
hypercolor effects reset                  # Restore controls to defaults
hypercolor effects rescan                 # Re-scan the library for new effects
```

`effects stop`, `patch`, and `reset` take `--zone <name|id>` too: `stop` then
clears only that zone, and `patch` and `reset` edit that zone's effect instead
of the primary zone's.

`effects patch` updates the live effect without re-applying it. The CLI reads
`GET /api/v1/scene`, resolves the real zone and layer ids, then calls
`PATCH /api/v1/scene/zones/{zone}/layers/{layer}/controls`. The command requires
at least one `--param`. `effects reset` replaces that layer's controls with the
effect's defaults through `PUT /api/v1/scene/zones/{zone}/layers/{layer}`,
`effects stop` calls `POST /api/v1/scene/clear`, and `pause` and `resume` set
`power` through `PATCH /api/v1/output`.

Run `hypercolor effects rescan` after dropping a freshly built HTML effect into
the effects directory so the daemon picks it up.

#### Writing effects

`install`, `console`, and `capture` cover the loop of writing an HTML effect
against a running daemon: install the page, read what it printed, and look at what it drew.

```bash
hypercolor effects install ember.html --activate   # Install, then apply it
hypercolor effects console --after 41 --level warn # Script errors since then
hypercolor effects capture -o ember.png --width 320
hypercolor effects capture -o ember.png --frames 4 --interval-ms 200
```

`effects install` uploads the file through `POST /api/v1/effects/install`.
Installing the same file name again replaces that effect in place and keeps
its id, so a scene already running it reloads the new page. The command prints
the console cursor taken before the install; pass it to `effects console
--after` to see only what the new version printed.

`effects console` reads `GET /api/v1/effects/console`. Locations in an effect's
own page point at your source file and line rather than the engine's runtime
copy. Each run ends by printing the cursor for the next one.

| Flag | Purpose |
| --- | --- |
| `--after <SEQ>` | Only messages after this cursor. |
| `--effect <ID-OR-NAME>` | One effect's output. |
| `--level <LEVEL>` | Lowest severity: `debug`, `log`, `warn`, or `error`. |
| `--limit <N>` | At most this many messages (default 100). |

`effects capture` saves the composed canvas through `GET /api/v1/canvas/frame`.
The canvas is what effects draw at full brightness, before the spatial sampler
maps it onto LEDs.

| Flag | Default | Purpose |
| --- | --- | --- |
| `-o`, `--output <PATH>` | `canvas-<frame>.png` | File to write. A burst adds `-1`, `-2`, and so on. |
| `--image-format <png\|jpeg>` | `png` | Image encoding. |
| `--width <PX>` | canvas width | Output width; the height keeps the aspect ratio. |
| `--frames <1-8>` | `1` | Capture a burst to judge motion. |
| `--interval-ms <MS>` | `250` | Pause between burst frames. |

A burst stops early when nothing is rendering, since every further frame would
repeat the last one.

### brightness

Global output brightness, clamped to `0-100`. With `--zone`, one zone's own
brightness instead, which sits beneath the global level.

```bash
hypercolor brightness get
hypercolor brightness set 75
hypercolor brightness set 40 --zone Theater
```

Under `--json` each command prints what its route answers: `GET /api/v1/output`
and `PATCH /api/v1/output` give the output resource (`power`, `brightness`);
`get --zone` gives the zone's row from `GET /api/v1/scene/zones` (a
`ZoneSummary`); `set --zone` gives the zone `PATCH /api/v1/scene/zones/{zone}`
returns (a `ZoneResource`). Brightness on the wire is `0.0-1.0`.

### zones

The live scene's lighting zones, each addressed by its ID or its exact name in
any case. A part of a name is refused, with a suggestion when it fits one zone,
so a script stored with a name cannot drift to another zone after a rename;
scripts should prefer the ID. Screens' display zones are left out. An unknown
zone exits `1` and lists the zones there are.

```bash
hypercolor zones list                          # Name, on or off, brightness, effect, scene, members
hypercolor zones show Theater
hypercolor zones off Theater                   # Switch one zone off, keeping its effect
hypercolor zones on Theater
hypercolor zones set Theater --brightness 40 --name Den
```

`zones list --json` prints the `GET /api/v1/scene/zones` list without the
display zones; `show` prints one of its rows, and `on`, `off`, and `set` print
the zone the daemon returns.

### scenes

A scene is what your zones show, saved under a name. Zones are partitions of the
rig and stay the same under every scene. Activating a scene changes the zones it
covers and leaves any other zone as it is.

```bash
hypercolor scenes list
hypercolor scenes active
hypercolor scenes create "Movie Night" --description "Dim and warm"
hypercolor scenes snapshot "Current Rig" --description "Captured live state"
hypercolor scenes snapshot "Theater Dim" --zone Theater    # One zone only
hypercolor scenes compose dusk.json                       # Preview the recipe
hypercolor scenes compose dusk.json --save                # Save without activating
hypercolor scenes activate "Movie Night" --transition 250
hypercolor scenes activate "Movie Night" --zone Theater    # Leave the rest alone
hypercolor scenes deactivate                  # Back to the scene beneath it
hypercolor scenes deactivate --zone Theater   # Hand one zone back
hypercolor scenes deactivate "Movie Night"    # That scene, in front or not
hypercolor scenes activate default            # Take every saved scene off
hypercolor scenes info "Movie Night"
hypercolor scenes delete "Movie Night" --yes
```

Use `scenes compose` with a [JSON recipe](@/guide/scenes-and-snapshots.md#design-a-look-without-touching-the-lights).
The CLI always previews unless you pass `--save`, even if the file sets
`preview` to `false`.

`scenes create` flags:

| Flag | Default | Purpose |
| --- | --- | --- |
| `--description <TEXT>` | | Human-readable description. |
| `--enabled <BOOL>` | `true` | Whether the scene starts enabled. |
| `--mutation-mode <MODE>` | `live` | `live` saves what you change while the scene is on into it; `snapshot` freezes it. |
| `--zone <ZONE>` | every zone | A zone the scene covers, by ID or exact name. Repeat it for more. |

`scenes snapshot` saves what your zones show as a new snapshot-mode scene. It
takes a name and optional `--description`.

`--zone` also works on `snapshot`, `activate`, and `deactivate`, and can be
repeated. `activate` refuses a zone the scene does not cover, and leaves every
zone you do not name as it is, even one the scene is already on in. `deactivate
--zone` takes the zone from whichever scene it shows, even one that is not on top.
Give `deactivate` a scene to take only that one off, everywhere or with `--zone`
in some zones. A script that shares the rig with other controllers should name
the scene, so it never takes off one that was put on a moment ago.

## Devices

### devices

Discover hardware, pair network lights, and drive individual devices. USB and
HID devices are found on their own; network lights such as Hue, Nanoleaf, or WLED
need a discovery scan and, for some vendors, a pairing step.

```bash
hypercolor devices list
hypercolor devices list --status connected --driver razer
hypercolor devices discover --target wled --target hue --timeout 15
hypercolor devices info "Razer Huntsman"
hypercolor devices identify "Razer Huntsman" --duration 8
```

`devices list` filters by `--status`, `--backend-id`, and `--driver`.
`devices discover` takes repeatable `--target` values (for example `wled`,
`usb`, `hue`) and a `--timeout` in seconds (default `10`). Without `--target` it
scans everything that is enabled.

When a device does not show up, these say who has it:

```bash
hypercolor devices unclaimed   # USB devices no enabled driver claims
hypercolor devices coverage    # Native driver, OpenRGB bridge, or neither, per device
```

Network devices that require credentials are paired with `devices pair`. This is
the credential path for Hue's link button, Nanoleaf's power-button hold, and
similar flows; see the per-vendor pages under
[Hardware](@/hardware/_index.md) for the timed pairing steps.

```bash
hypercolor devices pair "Hue Bridge"
hypercolor devices pair "Shapes" --no-activate
```

The control subcommands reach into a device's dynamic control surface (color
order, mode toggles, per-device actions):

```bash
hypercolor devices controls "Aura Motherboard"
hypercolor devices set-control <device> color_order enum:grb
hypercolor devices action <device> reset --input force=true --yes
```

`set-control` takes a `<device> <field> <value>` triple where the value is
typed, for example `enum:grb`, `bool:true`, or `duration:1500`. `action` takes a `<device> <action>` pair with repeatable
`-i`/`--input` assignments and `--yes` to confirm guarded actions.

### controls

The same dynamic control surfaces, addressed by surface, driver, or device. Use
this when you want to enumerate or batch-set typed fields rather than reach
through `devices`.

```bash
hypercolor controls list --device "WLED Desk"
hypercolor controls list --driver wled --include-driver
hypercolor controls show <surface-id>
hypercolor controls set <surface> -v power=bool:true -v ip=ip:10.0.0.2
hypercolor controls action <surface> reboot --yes
```

`controls set` requires at least one `-v`/`--value` assignment in
`field=type:value` form. `controls show` works out whether you named a surface,
a driver, or a device; `--driver` and `--device` settle it when the names clash.
`action` takes repeatable `-i`/`--input` assignments, here and under `drivers`,
and `--yes` for actions that ask for confirmation.

### drivers

List loaded driver modules and reach driver-level control surfaces (settings
that belong to the driver as a whole, not a single device).

```bash
hypercolor drivers list
hypercolor drivers controls wled
hypercolor drivers set-control wled default_protocol enum:ddp
hypercolor drivers action <driver> <action> --input key=value --yes
```

### layouts

Spatial layouts map the composed canvas onto physical LED positions. Create,
inspect, apply, and preview them here. The coordinate system is normalized to
`[0.0, 1.0]`, so layouts stay resolution-independent.

```bash
hypercolor layouts list
hypercolor layouts active
hypercolor layouts show desk-ring
hypercolor layouts create --name desk-ring --data '{"description": "Ring light on the desk"}'
hypercolor layouts update desk-ring --data "$(cat ring.json)"
hypercolor layouts apply desk-ring      # Make it the active layout
hypercolor layouts preview desk-ring    # Preview without committing
hypercolor layouts delete desk-ring
```

`create` and `update` take `--data` as inline JSON; to send a file, let the shell
read it as above. A new layout starts without outputs. `update` accepts `name`,
`description`, and `zones`, and a `zones` list replaces the whole set. A layout
has no size of its own: every layout renders at `daemon.canvas_width` by
`daemon.canvas_height`.

### audio

List the audio input devices the daemon can capture from. For audio-reactive
effects you want a **monitor** source, not a microphone; the selection and
PipeWire/PulseAudio setup live in the [Guide](@/guide/_index.md).

```bash
hypercolor audio devices
```

The selected device is marked in the table. `--json` returns `devices` (each with
an `id`, `name`, and `description`) and `current`, the selected ID. To switch,
write that ID to the config: `hypercolor config set audio.device <id>`. Choosing
what the daemon listens to needs
[protected control](@/api/auth-and-security.md#the-loopback-exemption), so pass a
control key.

### access

Ask for the permissions that protected inputs need. Nothing here runs on its
own; each command is one request you make on purpose.

```bash
hypercolor access authorize-input-monitoring   # macOS: keyboard and pointer input
hypercolor access authorize-screen-recording   # macOS: screen capture
hypercolor access choose-screen-source         # Open the system's screen picker
```

These need [protected control](@/api/auth-and-security.md#the-loopback-exemption), and the daemon has to
be able to show the prompt. Where it can't, the command fails and says it needs
a UI. `choose-screen-source` also needs `capture.enabled` to be on.

### openrgb

Set up the optional OpenRGB bridge, which covers hardware Hypercolor has no
native driver for.

```bash
hypercolor openrgb status      # What is installed, reachable, and covered
hypercolor openrgb hints       # Install commands for your platform
hypercolor openrgb partition   # Turn off OpenRGB detectors native drivers cover
hypercolor openrgb start       # Start a local OpenRGB server, or use the running one
hypercolor openrgb stop        # Stop the server Hypercolor started
hypercolor openrgb resize <device> "<zone>" 60   # Save an LED count for one OpenRGB zone
```

`resize` takes the zone name exactly as OpenRGB reports it, and the count is held
to the range the controller advertises.

## Library

### library

Saved effect configurations: **favorites** (quick-access effect bookmarks),
**presets** (an effect plus a saved set of control values), and **playlists** (timed sequences of effects and presets).

```bash
# Favorites
hypercolor library favorites list
hypercolor library favorites add borealis
hypercolor library favorites remove borealis

# Presets
hypercolor library presets create "Warm Pulse" --effect breathing \
  -c speed=8 -c maxBrightness=80 -t cozy --description "Slow amber breathing"
hypercolor library presets list
hypercolor library presets info "Warm Pulse"
hypercolor library presets update "Warm Pulse" --data '{
  "name": "Warm Pulse", "effect": "breathing", "description": "Slower still",
  "controls": {"speed": 6, "maxBrightness": 80}, "tags": ["cozy"]}'
hypercolor library presets apply \
  "$(hypercolor library presets info "Warm Pulse" --json | jq -r '.id')"

# Playlists
hypercolor library playlists create "Evening" \
  -i effect:borealis:30000 -i "preset:Warm Pulse:60000"
hypercolor library playlists list
hypercolor library playlists info "Evening"
hypercolor library playlists update "Evening" --data '{
  "name": "Evening", "items": [
    {"target": {"type": "effect", "effect": "borealis"}, "duration_ms": 60000},
    {"target": {"type": "preset", "preset_id": "Warm Pulse"}, "duration_ms": 60000}]}'
hypercolor library playlists activate "Evening"
hypercolor library playlists active
hypercolor library playlists deactivate

# Clean up
hypercolor library playlists delete "Evening" --yes
hypercolor library presets delete "Warm Pulse" --yes
```

`presets create` takes repeatable `-c`/`--control key=value` pairs and
`-t`/`--tag` values. The keys are the effect's own control IDs, which
`hypercolor effects info breathing --json` lists. A preset or playlist can be named by
its ID or its full name, except in `presets apply`, which takes the ID.

`playlists create` takes repeatable `-i`/`--item` specs in the form `effect:<name>`
or `preset:<name>`, optionally suffixed with `:duration_ms` and
`:duration_ms:transition_ms`. The transition time is saved but not used yet.
Playlists loop by default; pass `--no-loop` to play through once.

Both `update` commands replace what is saved, so send all of it: `name`, `effect`,
the description, and every control and tag for a preset; `name`, the description, and
every item for a playlist. Only a playlist's loop setting stays when you leave it out.

## Network

### server

Query the daemon you are connected to.

```bash
hypercolor --version       # Version of this CLI
hypercolor server info     # Version, identity, capabilities
hypercolor server health   # Quick health check
```

`server health` probes the daemon's top-level `/health` route, the same
unversioned liveness endpoint a readiness probe hits, so it works even when
the versioned API surface is unavailable.

### servers

Find other Hypercolor daemons on the local network over mDNS and save them as
named connection profiles.

```bash
hypercolor servers discover --timeout 5
hypercolor servers adopt "studio-rig" --as studio --timeout 5
```

`adopt` saves a discovered instance as a profile (defaulting to the instance
name) that you can later select with the global `--profile` flag.

### service

Manage the daemon **process** through your platform's service manager
(`systemctl` on Linux, `launchctl` on macOS). These commands do not call the
daemon API.

```bash
hypercolor service start
hypercolor service stop
hypercolor service restart
hypercolor service status
hypercolor service enable      # Autostart on login
hypercolor service disable
hypercolor service logs --follow --lines 100
hypercolor service logs --since "1 hour ago"
```

`logs` flags: `-f`/`--follow` to tail live, `-n`/`--lines <N>` (default `50`),
and `--since <WHEN>` accepting expressions like `1 hour ago`, `today`, or an ISO date
(Linux only).

On macOS, `hypercolor service choose-owner <app-sidecar|direct-launchd|homebrew>` picks which
installation runs the daemon when more than one is present.

## System

### config

Read and write daemon configuration, and manage CLI connection profiles. Keys
are dotted paths into the config tree (for example `daemon.target_fps` or
`audio.smoothing`).

```bash
hypercolor config show
hypercolor config get daemon.canvas_width
hypercolor config set audio.smoothing 0.6
hypercolor config set daemon.target_fps 60 --no-live  # Persist without touching the daemon
hypercolor config reset audio.smoothing
hypercolor config reset --yes                  # Full reset; needs a control key
hypercolor config path                         # Print the config file location
```

A write applies to the running daemon immediately whenever the key registry
says the daemon can re-apply it; `--no-live` persists the value and leaves the
running daemon alone, and `--live` states the default request explicitly. Ask
`GET /api/v1/config/schema` how any key behaves. The full configuration schema
is documented in the [Guide](@/guide/_index.md).

Connection profiles for the CLI itself live under `config profile`:

```bash
hypercolor config profile list
hypercolor config profile show studio
hypercolor config profile add studio --host 192.168.1.40 --port 9420 --label "Studio rig"
hypercolor config profile set studio host 192.168.1.41
hypercolor config profile default studio
hypercolor config profile remove studio
```

{% <callout type="info"> %}
`hypercolor config profile` stores CLI connection settings (host, port, key)
locally so you can switch which daemon you talk to. The global `--profile` flag
selects one of those connection profiles. Lighting snapshots live under
`hypercolor scenes snapshot`.
{% </callout> %}

### diagnose

Run health checks against the daemon and, optionally, write a full diagnostic
report for bug filing.

```bash
hypercolor diagnose
hypercolor diagnose --check devices --check render
hypercolor diagnose --system
hypercolor diagnose --report ./hypercolor-report.txt
```

| Flag | Purpose |
| --- | --- |
| `--check <NAME>` | Repeat to select checks. The defaults are `daemon`, `render`, `devices`, `conflicts`, `config`, `input`, and `openrgb`. Request `memory` or `macos_screen_parity` explicitly. Profiling memory can briefly stall HTML effects. |
| `--report <PATH>` | Write a full diagnostic report file for bug reports. |
| `--system` | Add the daemon's uptime to the checks. |

### completions

Generate shell completion scripts to stdout.

```bash
hypercolor completions bash > ~/.local/share/bash-completion/completions/hypercolor
hypercolor completions zsh  > ~/.zfunc/_hypercolor
hypercolor completions fish > ~/.config/fish/completions/hypercolor.fish
hypercolor completions powershell | Out-String | Invoke-Expression
```

Supported shells: `bash`, `zsh`, `fish`, `powershell`.

### skill

Print the guides that teach an AI agent to run Hypercolor, or tell your agents about them. The
guides are part of the program, so this works offline and without a daemon. Versions up to 0.13.0
do not have this command.

```bash
hypercolor skill                                          # the everyday guide
hypercolor skill list                                     # all of them
hypercolor skill get effect-livecoding                    # another guide
hypercolor skill get hypercolor-control references/automation.md
hypercolor skill get rig-setup --output my-skills         # the whole folder, scripts included
hypercolor skill install                                  # for the agents you use
```

`install` writes a short `SKILL.md` per guide into `~/.agents/skills`, and into Claude Code's
skills folder if you have one. `--dir <DIR>` picks another skills folder. Both `install` and
`get --output` leave files alone that they would have to overwrite, unless you add `--force`.
[Skills](@/agents/skills.md) explains how agents use them.

### tui

Launch the interactive terminal dashboard. It connects to a daemon that is
already running; start one first with `hypercolor service start`. The
[TUI guide](@/guide/tui.md) covers its views and keys.

```bash
hypercolor tui
hypercolor tui --log-level info
```

`--log-level` sets the TUI session log level (`error`, `warn`, `info`, `debug`,
`trace`); the default is `warn`. The log goes to `hypercolor-tui.log` in your
system's temporary directory, so it never draws over the display.

## Scripting and JSON output

The CLI is built for automation. Its output modes cover the common shapes:

```bash
hypercolor effects list --format table   # Styled, human-readable (default)
hypercolor effects list --format plain   # One name per line, no decoration
hypercolor effects list --json           # Data payload as JSON, for jq
```

JSON output is the `data` payload with the daemon's `{ data, meta }` envelope
stripped, so you query fields directly rather than reaching through `.data`.
Pull them with `jq`:

```bash
# Current effect name
hypercolor status --json | jq -r '.active_effect'

# Names of all audio-reactive effects
hypercolor effects list --audio --json | jq -r '.items[].name'

# Apply an effect only if a device is connected
if hypercolor devices list --json |
  jq -e 'any(.items[]; .status == "connected" or .status == "active")' > /dev/null; then
  hypercolor effects activate borealis
fi
```

`devices list` also returns devices that are switched off or unplugged, so check
`status` and not only the number of rows.

On error the CLI prints the message to stderr and exits `1`, or `2` for a mistake
on the command line, so the usual shell control flow (`&&`, `||`, `set -e`) works as expected. Pair `--quiet` with
`--format plain` or `--json` to keep output clean inside scripts.

## Environment variables

| Variable | Sets |
| --- | --- |
| `HYPERCOLOR_HOST` | Daemon host (same as `--host`). |
| `HYPERCOLOR_PORT` | Daemon port (same as `--port`). |
| `HYPERCOLOR_API_KEY` | Bearer token (same as `--api-key`). |
| `HYPERCOLOR_PROFILE` | CLI connection profile (same as `--profile`). |
| `HYPERCOLOR_THEME` | Color theme (same as `--theme`). |
| `HYPERCOLOR_CLI_CONFIG` | Path of the CLI's own `cli.toml`, where connection profiles live. |
| `HYPERCOLOR_CONFIG` | The path `config path` reports, for a daemon started with a custom config file. |
| `NO_COLOR` | Turns colored output off when set. |

A flag beats its environment variable, and both beat the connection profile.

## Related references

- [REST API reference](@/api/rest.md): every route these commands call.
- [Agents & MCP](@/agents/_index.md): driving Hypercolor from AI agents, over
  both this CLI and the MCP server.
- [Guide](@/guide/_index.md): installation, first launch, audio setup, and the
  full configuration schema.
- [Hardware](@/hardware/_index.md): per-vendor discovery and pairing flows for
  Hue, Nanoleaf, WLED, and Govee.
