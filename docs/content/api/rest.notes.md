<!--
Authored notes for the generated REST reference (docs/content/api/rest.md).

scripts/gen-rest-reference.ts renders every operation from the daemon's
OpenAPI document and merges in the prose below. Zola skips this file
(`ignored_content` in docs/config.toml); run `just rest-reference` after
editing it, and `just rest-reference-check` to confirm the page is current.

Each `# ` line opens one note:

  # @intro                          prose at the top of the page
  # @outro                          prose at the bottom of the page
  # @tag <tag> [Title]              a resource heading's title and intro prose
  # @section <tag> <Title> </path>  a subsection holding that tag's operations
                                    whose path starts with a listed prefix
                                    (the longest matching prefix wins)
  # <METHOD> </path>                prose inside that operation's card

Notes carry what the document cannot: behavior, examples, and caveats. The
card already shows the summary, parameters, request and response types, and
statuses, so do not restate them. A key that names no current operation,
tag, or path prefix fails generation.
-->

# @intro

The Hypercolor daemon serves a REST API over `/api/v1` on port **9420** by
default. The same daemon also speaks [WebSocket](@/api/websocket.md), the
[CLI](@/api/cli.md), and an [MCP server](@/agents/_index.md); this page
covers HTTP only.

## Base URL 🎯

```
http://localhost:9420
```

These paths sit outside the `/api/v1` tree:

| Path | Purpose |
| --- | --- |
| `/health` | Liveness and readiness check. No authentication, and a plain JSON object instead of the envelope. |
| `/mcp` | MCP server (Streamable HTTP), mounted only when `mcp.enabled` is true. |

Everything else lives under `/api/v1`. Path parameters use brace syntax, so a
device route is `/api/v1/devices/{id}`, not `:id`.

## Conventions

- **Envelope.** A JSON success wraps its payload as `{ data, meta }` and an
  error as `{ error, meta }`. [Envelope & errors](@/api/rest-envelope-and-errors.md)
  documents both shapes, the `meta` fields, and every error code. A card whose
  body reads "no envelope" answers the bare type instead.
- **Collections.** List routes put `items` and `total` under `data`, plus a
  `page` block on the routes that genuinely page. See
  [list responses](@/api/rest-envelope-and-errors.md#list-responses).
- **Request bodies.** Send `Content-Type: application/json` with every JSON body.
  A body without that header is refused, even where the body is optional.
  See [always send the content type](@/api/rest-envelope-and-errors.md#always-send-the-content-type).
- **Authentication.** Loopback clients need no key for ordinary control. Screen
  capture, the audio source, host input, macOS media access, and a full config
  reset need a control key even there. Remote clients send
  `Authorization: Bearer <key>`: `HYPERCOLOR_API_KEY` grants control and
  `HYPERCOLOR_READ_API_KEY` grants reads. See
  [auth & security](@/api/auth-and-security.md).
- **Concurrency.** Structural scene writes accept the scene fence as
  `If-Match`, so a stale write returns `412 Precondition Failed` instead of
  overwriting a concurrent edit. Control-value patches never use `If-Match`.
  See [Zone API and concurrency](@/studio/zone-api-and-concurrency.md#optimistic-concurrency).
- **Daemon restarts.** Once startup is done, every response carries a
  `hypercolor-run-epoch` header that changes when the daemon restarts. See
  [the run epoch header](@/api/rest-envelope-and-errors.md#the-run-epoch-header).

# @outro

## Where to go next

For the streaming side of the daemon (live frames, spectrum, preview canvases,
and REST-over-WebSocket), see the [WebSocket protocol](@/api/websocket.md). To
drive the same surface from a shell or an agent, see the
[CLI reference](@/api/cli.md) and the [Agents and MCP guide](@/agents/_index.md).
The request and response types are defined once in `hypercolor-types::api` and
shared by the daemon, the web UI, the TUI, the desktop app, the CLI, and the
generated Python client.

# @tag system

# GET /health

Use this in your reconnect loop and readiness probes.

`200` with `"status": "healthy"` means the daemon is ready. `503` with
`"status": "degraded"` means it is up but a check failed: the render loop has
stopped, or there are devices and no backend to drive them. `checks` says which.

The daemon answers as soon as its port is bound, before startup finishes. While
it is still starting, a request from the same machine gets `503` with
`"status": "starting"` and a `startup` block naming the current `phase`, a
`sequence` counter that advances
each time startup completes a unit of work (a phase, or a step inside one such
as loading one effect file or compiling one compositor pipeline), and, while a
step is running, a `detail` naming it. Every other route returns
`503 service_unavailable` until startup is done, and so does `/health` for a
request from another machine.

```json
{
  "status": "starting",
  "version": "0.11.0",
  "uptime_seconds": 4,
  "checks": { "render_loop": "starting", "device_backends": "starting", "event_bus": "starting" },
  "startup": {
    "phase": "starting_render_thread",
    "sequence": 17,
    "detail": "SparkleFlinger GPU area horizontal tile scan"
  }
}
```

# GET /api/v1/system

`identity` is always present so discovery probes can verify the daemon.
`status` is present for loopback clients and requests with a valid read or
control key. Anonymous remote requests to a keyed daemon receive the public
identity without the status block. This answer is trimmed; the `SystemStatus`
schema lists every field.

```json
{
  "data": {
    "identity": {
      "instance_id": "0190f3c2-7a4e-7b21-9c83-2f6e1a4d5b90",
      "instance_name": "Studio",
      "version": "0.11.0",
      "device_count": 3,
      "auth_required": true
    },
    "status": {
      "running": true,
      "version": "0.11.0",
      "device_count": 3,
      "effect_count": 60,
      "active_effect": "Borealis",
      "global_brightness": 85,
      "audio_available": true,
      "screen_capture_capacity": {
        "admission_enforced": true,
        "physical_transition_byte_capacity": 268435456,
        "physical_transition_backend_capacity": 4,
        "physical_reserved_bytes": 33177600,
        "physical_available_bytes": 235257856,
        "steady_total_byte_budget": 134217728,
        "steady_total_backend_capacity": 2,
        "steady_publication_byte_budget": 134217728,
        "transition_publication_backend_capacity": 2
      },
      "input": {
        "enabled": true,
        "host_capture_registered": true,
        "host_capturing": true,
        "devices_opened": 3,
        "devices_denied": 1,
        "degraded": "access_denied",
        "backends": ["evdev"],
        "source_graph_generation": 2,
        "sources": []
      },
      "render_loop": {
        "state": "running",
        "target_fps": 60,
        "capacity_fps": 60.0,
        "delivered_fps": 59.8,
        "actual_fps": 60.0,
        "output_demand": {
          "parked": false,
          "output_devices": 3,
          "stream_receivers": 2,
          "input_event_streams": 0,
          "demand_holds": 0,
          "parks_total": 1,
          "last_wake_reason": "output_consumer"
        }
      }
    }
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_019b1f9a-3f4b-7c8d-a2e1-91b4c0d86a25",
    "timestamp": "2026-06-25T18:03:11.482Z"
  }
}
```

`render_loop.output_demand` says what consumes rendered frames. With no device,
stream, preview, or capture attached the loop parks: `parked` turns true,
`idle_reason` reads `no_output_consumers`, `parked_ms` counts up, and
`delivered_fps` and `actual_fps` read zero until a consumer appears and the loop
resumes at its current tier.

`status.effect_count` reflects whatever the registry holds at request time
(native built-ins plus discovered HTML effects); treat it as live, not a fixed
product number.

`status.screen_capture_capacity` reports the byte fences that gate
screen-capture publication admission. The fences are installed on Linux and
Windows, where `admission_enforced` is `true` and the capacity fields are
populated; on other platforms the object collapses to
`{ "admission_enforced": false }` with every fence field omitted. When an
analysis plan is active, additional `analysis_*` fields describe its
resolution, byte budgets, and compute capacity.

`status.input` is the host keyboard and mouse capture health snapshot.
`enabled` is the consent gate from config, `host_capturing` reports whether a
host backend is actively reading input, and `devices_opened` versus
`devices_denied` separates "input is off" from "input is on but blocked". The
denied counter counts device nodes that are present but unreadable, a
Linux-specific failure (udev rules missing); Windows has no per-node denial, so
its session-level failure arrives through `degraded` instead, as one of
`no_interactive_session`, `access_denied`, or `unavailable`. Each entry in
`sources` carries per-source lifecycle, freshness, and issue detail.

`status.capabilities` names what this daemon's scene surface can do. A client
that may be talking to an older daemon reads it and hides the control a missing
entry gates, instead of sending a request that daemon would misread.

| Capability | The daemon |
| --- | --- |
| `multi-zone-sampling` | samples each zone's outputs from that zone's own canvas |
| `zone-crud` | serves the zone create, read, patch, and delete routes |
| `zone-device-assignment` | serves the member assignment and removal routes |
| `zone-layout-edit` | serves `PUT /scene/zones/{zone}/layout` |
| `zone-preview-frames` | publishes per-zone preview frames |
| `zone-frame-still` | serves a conditional still image from `GET /scene/zones/{zone}/frame` |
| `scene-unassigned-behavior-write` | accepts `unassigned_behavior` on `PATCH /scene` |
| `layer-scope` | accepts `scope` on the layer routes, limiting a layer to some of its zone's outputs |
| `screen-layers` | renders a layer scoped only to screens at each panel's own size, as that screen's face |

A build with release notifications adds `oss-release-notifications`. The list
grows over time, so ignore entries you do not recognize.

# GET /api/v1/system/sensors

CPU temperature, GPU load, RAM usage, and raw component readings. These feed
sensor-bound effect controls.

# GET /api/v1/system/audio-devices

Capture devices for reactive effects. Pick the **monitor** of your output, not
a microphone, if you want lights to follow what's playing.

# GET /api/v1/system/audit

Entries come from the daemon's audit trail. Each has the time, transport
(`http`, `websocket`, or `mcp`), method, path without its query string, MCP
tool name, status, the socket peer's address, any `X-Forwarded-For` or
`X-Real-IP` claim (as `forwarded_for`, never trusted for `remote`), user agent,
and the durable stores the request changed. A request whose client disconnects
before the response is recorded with status `499`. Request bodies, query
strings, credentials, and tool arguments are never recorded. The same entries
live on disk in
`${XDG_STATE_HOME:-~/.local/state}/hypercolor/logs/api-audit.jsonl`; see
[Undoing an unwanted change](@/troubleshooting/common-issues.md#undoing-an-unwanted-change).

# GET /api/v1/system/openrgb

Reports installation path and version, configured SDK endpoints, negotiated
protocol versions, controller counts, permission checks, and installation
hints, plus native and bridge coverage and the output-disabled route count.
Endpoints are probed even when the bridge is disabled, so setup can check
readiness before enabling output.

# GET /api/v1/system/conflicts

Competing software includes SignalRGB, L-Connect, and Razer Synapse. The
response carries `supported` (false where the host can't list running
software, macOS today), `scanned`, `scan_failed` (the latest scan failed, so
`conflicts` holds the last successful result), and `conflicts`: each entry has
an `id`, a display `name`, the process and service names it `matched`, the
`driver_ids` it competes with (or `all_drivers`), whether it drives SMBus
lighting, and a `remedy` for the user. The daemon rescans every 30 seconds,
after discovery, and when a device fails, and publishes
`software_conflicts_changed` whenever that status changes. See
[Conflicting software](@/hardware/conflicting-software.md).

# POST /api/v1/system/conflicts/scan

Returns the same body as `GET /api/v1/system/conflicts`.

# @tag drivers

# GET /api/v1/drivers/{id}/config

Driver settings are read here rather than through `GET /api/v1/config`, which
masks every `drivers` entry.

# @tag devices

# GET /api/v1/devices

This route genuinely pages: `limit` defaults to 50 and anything above 200 is
rejected with `validation_error`. Follow `page.has_more`, advancing `offset` by
the number of items you received, until it reads `false`.

- `status` keeps devices that are `known`, `connected`, `active`,
  `reconnecting`, or `disabled`.
- `driver` and `backend_id` match the origin fields, ignoring case.
- `q` searches device names and vendors.
- `include=attachments` adds each device's attachment profile.

```json
{
  "data": {
    "items": [
      {
        "id": "0190f3c2-7a4e-7b21-9c83-2f6e1a4d5b90",
        "layout_device_id": "razer:1532:0287:001-6-4-4",
        "name": "Razer BlackWidow V4",
        "origin": { "driver_id": "razer", "backend_id": "usb", "transport": "usb" },
        "presentation": { "label": "Razer" },
        "status": "active",
        "brightness": 100,
        "total_leds": 126,
        "segments": []
      }
    ],
    "total": 1,
    "page": {
      "offset": 0,
      "limit": 50,
      "has_more": false
    }
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_019b1f9a-3f4b-7c8d-a2e1-91b4c0d86a25",
    "timestamp": "2026-06-25T18:03:11.482Z"
  }
}
```

A device has two identities. `id` addresses it under `/devices/{id}`.
`layout_device_id` is what a layout output puts in its `device_id`, and it stays
the same when the device is found again.

# GET /api/v1/devices/unclaimed

Each item includes vendor and product IDs, identifying strings, bus path,
interface classes, and a `claimable_by` driver when native support exists but
is disabled. Subscribe to `unclaimed_devices_changed` to refresh after arrivals
and removals.

# GET /api/v1/devices/coverage

Joins native devices, OpenRGB routes, and unclaimed hardware by physical
identity. Each row reports its native and bridge matches and active owner:
`native`, `bridge`, `none`, or `conflict`. A bridge match includes its
effective output state and disabled reason.

# GET /api/v1/devices/{id}

Segments, LED counts, firmware version, and how the device is connected. Every
`/devices/{id}` route takes the device's ID or its exact name in any case. A name
two devices share answers `409 conflict`.

# PUT /api/v1/devices/{id}

Updates `name`, `enabled`, `brightness` (0 to 100), and, for display-capable
devices, `display_rotation` (`deg0`, `deg90`, `deg180`, `deg270`), which is how
the panel is mounted so everything drawn on it turns to read upright. Sending
`display_rotation` for hardware without a panel answers 422.

# DELETE /api/v1/devices/{id}

Removes a device from tracking and deletes its saved outputs, attachments, and
logical segments from all layouts and scenes, including the default scene.

# POST /api/v1/devices/forget

Deletes a saved controller by its layout identity, even when the hardware is
absent from device tracking. Removal clears its outputs from all layouts and
scenes, including the default scene. When retained ownership identifies the
physical controller, removal also clears its attachments and logical segments.
An empty identity returns 422; repeating a completed removal succeeds.
Temporary disconnection preserves saved content.

# POST /api/v1/devices/discover

Scans every enabled target, or only the ones in `targets`. The answer is `202`
with a `scan_id` right away, and `device_discovery_completed` on the WebSocket
says when the scan is done. Send `"wait": true` to hold the request open until
then and get `200` with the result.

Each entry in the result's `scanners` has a `status` of `ok`, `partial`, or `error`. A
`partial` scanner may have missed devices and lists why in `gaps`. What it did
see still applies. A gap that names one device holds only that device, and any
other gap keeps all of that scanner's devices from being reported vanished.

# POST /api/v1/devices/{id}/pair

Starts pairing for a device that requires authentication (Hue link button,
Nanoleaf hold-to-pair token). This is the credential path for network devices;
see the per-vendor hardware guides for the timed pairing windows.

# DELETE /api/v1/devices/{id}/pair

Forgets the device's stored pairing credentials.

# POST /api/v1/devices/{id}/identify

Flashes the device's LEDs so you can spot it physically. `duration_ms` runs from
1 to 120000 and defaults to 3000; `color` is a hex color such as `80ffea`.

# PUT /api/v1/devices/{id}/attachments

Send `"validate_only": true` to return the computed profile without persisting
it, publishing events, or changing the live device.

# @tag controls Control surfaces

Control surfaces expose typed fields and actions for dynamic device or driver
configuration (WLED protocol selection, Hue bridge IP, and the like). The web
UI reads these to render device-specific settings panels.

# PATCH /api/v1/control-surfaces/{id}/values

The body is the same control-patch shape the layer-control route takes, keyed
by field id. Control surfaces have no input bindings, so a non-empty
`clear_bindings` is rejected here.

```json
{
  "values": {
    "protocol": { "kind": "enum", "value": "ddp" },
    "ip": { "kind": "ip", "value": "10.0.0.50" }
  }
}
```

# POST /api/v1/control-surfaces/{id}/actions/{action}

Actions are typed operations such as Discover, Sync, and Reset.

# @tag effects

Live effect state belongs to `GET /scene`. Patch controls through the real
layer id embedded in that document, and clear the show through
`POST /scene/clear`.

# GET /api/v1/effects

The catalog holds the native built-ins and every effect installed on the daemon.
It answers complete, so it carries no `data.page` block.

```json
{
  "data": {
    "items": [
      {
        "id": "0199c1f2-3a4b-7c5d-8e6f-0a1b2c3d4e5f",
        "name": "Borealis",
        "description": "Aurora curtains ripple across a star-dusted polar sky.",
        "author": "Hypercolor",
        "category": "scenic",
        "source": "html",
        "runnable": true,
        "tags": ["html", "scenic", "webgl"],
        "version": "1.0.0",
        "audio_reactive": false
      }
    ],
    "total": 1
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_019b1f9a-3f4b-7c8d-a2e1-91b4c0d86a25",
    "timestamp": "2026-06-25T18:03:11.482Z"
  }
}
```

# GET /api/v1/effects/{id}

The `controls` array (types, ranges, defaults) is what a UI renders into
sliders, color pickers, and dropdowns.

An effect that asks to use the network carries a `network` object with the
sites it names, the private things it reads, and whether the owner has allowed
it. An effect without one has no network access.

# PUT /api/v1/effects/{id}/network-access

Allows an effect to use the sites it names, or stops it. Effects run with no
network access until the owner answers here. Even then an effect only reaches
those sites, over `https` and `wss`, and never an address on the home network.

This needs protected control, the same authority as screen capture. See
[auth & security](@/api/auth-and-security.md).

```json
{
  "allowed": true,
  "sites": ["api.weather.gov"],
  "private_inputs": ["keyboard"]
}
```

Send back the `sites` and `private_inputs` the owner was shown. If the effect
has started asking for something else since, the answer is refused with `409`
and nothing changes. An allowed effect that later names another site, or reads
something new, goes back to no network access until the owner answers again.

# GET /api/v1/web-viewport/home-addresses

Pages cannot reach the home network. A web viewport can show an address there
once the owner allows that exact host and port. Without `url`, this lists every
address the owner allowed.

With `url`, the text of one viewport's URL control, `allowed` holds the
addresses on that host, and `refused` names the one the viewport is kept from.
A host name that leads home is only known once a viewport has tried it. Its
layer then fails, and `layer_health_changed` is the event to read this again
on. Leave out the path and query of the URL, which can hold secrets and make
no difference here.

`can_allow` is `false` for Hypercolor's own API, which nobody can allow.

# PUT /api/v1/web-viewport/home-addresses

Allows web viewports to show one address on the home network, or stops them.
Any page at that address can then be shown on the lights and seen by whoever
can control them.

This needs protected control, the same authority as screen capture. See
[auth & security](@/api/auth-and-security.md).

```json
{
  "address": "homeassistant.lan:8123",
  "allowed": true
}
```

The `address` is a host and a port, with no scheme or path. It covers viewports
whose own URL names that host, for as long as the page stays there and the host
leads home. Effects and pages on other sites stay out, also in a frame of the
allowed page. The answer takes effect at once: allowing loads the page, and
stopping closes it along with every connection it had open. Clients hear of it
through `effect_registry_updated`.

Port 9420 is always refused, and so is the port this installation listens on at
any of its own addresses.

# POST /api/v1/effects/{id}/apply

Replaces the target zone's whole-zone layers with one new layer running this
effect. Layers limited to some of the zone's outputs by a `scope` stay above
it, in their existing order, so changing the base effect keeps a keyboard's own
layer. A zone with no scoped layer ends up with exactly one layer. The server
validates the effect, zone, and controls before committing. It creates a fresh
layer id and sets any requested zone brightness (0 to 1) and power in the same
revision. Naming a zone preserves global pause, even for the primary zone.
Omit the zone to resume playback, or set `enabled: false` to stage the effect
with its zone switched off.

```json
{
  "zone": "84b20af9-0700-4b82-8488-88314b87fb5c",
  "controls": {
    "speed": { "kind": "float", "value": 7.0 },
    "palette": { "kind": "enum", "value": "SilkCircuit" }
  },
  "transition": { "type": "cut" }
}
```

A `preset_id` sent without `controls`, or with an empty map, starts the effect
with that preset's values, and an ID that names no preset is `404`. With values
in `controls`, yours win and the preset only says where they came from, so one
deleted since is left out and the effect starts.

Omit `zone` to target the primary zone, which the daemon creates if needed. The
response contains the updated zone resource, including the new layer id, the
applied transition, and the output-wake outcome. A post-commit wake failure is
reported inside a `200` response. Repair output through `PATCH /output` instead
of retrying apply, because every apply creates another layer id.

Send `Content-Type: application/json` with the body, or the request is refused with
`415`. With no body, the effect goes to the primary zone with its default controls.

# GET /api/v1/effects/{id}/presets

Lists the bundled and saved presets available for this effect.

# POST /api/v1/effects/{id}/presets/{preset}/apply

Applies the preset through the same stack-replacement contract as
`POST /effects/{id}/apply`, content type included. `{id}` is the effect's ID or
name, but `{preset}` is the preset's ID only, and a name is `404`. The IDs of
bundled and saved presets are in `GET /effects/{id}/presets`. Preset CRUD remains
under `/library/presets`, but the library does not expose a second apply route.

# POST /api/v1/effects/rescan

Picks up newly built effects without restarting the daemon. Call this after
shipping an effect from the SDK.

# POST /api/v1/effects/install

Gets a freshly built HTML bundle into the library without a manual file copy.
Uploading a file name that is already installed replaces that effect in place
and keeps its id, so a scene already running it reloads the new page on its
next frame.

If the page asks to use the network, the response says so in `network`. The
page runs without a connection until the
[owner allows it](#set_effect_network_access).

# GET /api/v1/effects/console

Holds what HTML effect pages printed: `console.*` output and uncaught script
errors, oldest first. Locations in an effect's own page point at the author's
source file and line, not the engine's runtime copy with its injected preamble.
The daemon keeps the most recent 512 messages.

```json
{
  "entries": [
    {
      "seq": 42,
      "timestamp_ms": 1760300000000,
      "level": "error",
      "message": "TypeError: ctx is null at file:///home/me/fx/ember.html:57:9",
      "effect_name": "Ember",
      "effect_id": "0199c1f2-3a4b-7c5d-8e6f-0a1b2c3d4e5f",
      "source_file": "ember.html",
      "line": 57
    }
  ],
  "next_seq": 42,
  "truncated": false
}
```

This is a cursor window, not a paged list. Pass `next_seq` back as `after` to
read only newer output. `truncated: true` means messages after your cursor
were evicted before the read.

# GET /api/v1/effects/{id}/cover

Serves curated art when present, else the image the effect ships in
`<meta cover>`, else a frame the daemon captured once the effect had the canvas
to itself for a few seconds. Effects with none of these advertise no
`cover_image_url`.

Covers are named by the SHA-256 of their bytes. `cover_image_url` carries it as
`?v=<sha256>`, and the `ETag` is `"sha256-<sha256>"`. A request whose `v` names
the cover served gets `Cache-Control: public, max-age=31536000, immutable`; any
other request gets `no-cache`. `If-None-Match` with the current `ETag` answers
`304 Not Modified`. A cache can check what it holds by hashing it.

# @tag canvas

The canvas is the composed image every effect layer draws into before the
spatial sampler maps it onto LEDs. It is rendered at full brightness, so it
shows what an effect looks like rather than how bright the hardware is set.

# GET /api/v1/canvas/frame

The request waits up to 1.5 seconds for a frame rendered after it arrives, so
the image reflects the scene as it is now, then returns the raw image bytes
rather than a JSON envelope. Use `png` for exact pixel values.

Captures never upscale past the canvas size. The response carries
`X-Canvas-Frame-Number`, `X-Canvas-Timestamp-Ms`, `X-Canvas-Width`,
`X-Canvas-Height`, `X-Canvas-Source-Width`, and `X-Canvas-Source-Height`.
The capture waits for a full resolution frame even if a smaller preview
arrives first. If the wait expires with only an old frame or a reduced
preview available, the response returns that image with `X-Canvas-Fresh: 0`.
An empty canvas returns `503` until the first frame arrives.

```bash
curl -s 'http://127.0.0.1:9420/api/v1/canvas/frame?format=png&width=320' -o canvas.png
```

# @tag assets

# @tag media

# POST /api/v1/media/authorize

Requests macOS Automation access for an already-running media application. The
endpoint requires a control credential and accepts either Apple Music or
Spotify:

```json
{
  "adapter": "music"
}
```

The response reports the selected adapter and whether access was authorized.
The daemon returns `422` when the application is not running and `409` when
Automation access is unavailable or denied.

# @tag displays Displays and faces

Display devices are physical screens (AIO LCD modules, Ableton Push 2) that
show full-screen HTML faces. See [display faces](@/effects/display-faces.md)
for the authoring contract.

# GET /api/v1/displays/{id}/frame

A JPEG preview frame from the display. Live frame streaming runs over the
`display_preview` [WebSocket topic](@/api/websocket.md#topics).

A screen is an output of the zone that places it, and its face is a layer of
that zone whose `scope` names the screen. Any layer source can be scoped to a
screen: a face, media, a web page, a color. Layers scoped only to screens
compose above the zone's lighting on those screens, in stack order, and the
bottom enabled one carries the blend and opacity the whole stack meets the
backdrop with. One layer scoped to several screens renders once per panel, at
each panel's size, from one set of controls. Pausing a zone pauses the faces of
the screens it places.

`GET /scene` also lists every connected screen as a zone with `role: display`,
the screen's view. Its `layers` are the screen's layers as authored with `scope`
omitted, and `view_of` names the zone and member that place the screen. The
layer routes accept a view's id and apply the write to that one screen: a new
layer is scoped to it, a replaced layer stays on it whatever `scope` the request
carries, and a layer other screens share is split first so they keep theirs. A
`scope` on a create addressed to a view is a validation error. A client that
reads screens from their owning zone skips zones with the `display` role.

The face routes below are the same writes by device id. `scope: scene` addresses
the screen's layers in the active scene. `scope: default`, the default, is
deprecated in favor of screen layers and keeps working through 1.x: it
addresses the kept face, one stored assignment per display that shows whenever
the active scene has no face layer for the screen and no enabled layer on it.
It goes dark with the zone that places the screen, as a face layer does.

Every face answer carries `rendering`, which says what is on the panel: `scene`
for the scene's layers, `default` for the kept face, `none` for neither.
`live_scope` says where the returned assignment lives, which is not always what
is showing: a screen with only a color layer in the scene answers with its kept
face and `rendering: scene`. A disabled face, and any face whose zone is
switched off, answers `rendering: none`.

# PUT /api/v1/displays/{id}/face

With `scope: scene`, makes this effect the screen's whole stack in the active
scene: one enabled layer scoped to the screen, with the request's blend and
opacity. The screen's own layers are removed and it leaves the scope of layers
it shares. A screen no zone places has no output to scope a layer to, so its
face is stored as a `display` zone of the scene, under the id its view had,
and becomes a screen layer when the screen is placed.

# PATCH /api/v1/displays/{id}/face/composition

Sets the blend mode and opacity the screen's stack meets its backdrop with: the
bottom enabled layer's, or the kept face's when the scene assigns none.

# @section displays Simulators /api/v1/simulators

Virtual display simulators let you build and test face effects with no physical
display attached.

# GET /api/v1/simulators/displays/{id}/frame

The latest composited frame from the simulated display.

# @tag attachments

Attachment templates describe the LED hardware you plug into a controller, such
as strips and fans: how many LEDs it has and where they sit.

# GET /api/v1/attachments/templates

Lists built-in and user-defined templates. This route pages: `limit` defaults
to 50 and anything above 200 is rejected with `validation_error`.

# @tag output

Global output has one resource and two knobs. Pausing preserves the live scene,
its effects, and their controls: devices hold the configured static off color
until you set power back to `running`.

# GET /api/v1/output

```json
{
  "power": "running",
  "brightness": 0.8
}
```

`power` is `running` or `paused`. A destructive stop leaves outputs dark, so it
reads as `paused` here; the stop's other consequences are visible on the effect
surface. `brightness` is a float on `0.0` to `1.0`.

# PATCH /api/v1/output

Every field is optional, but a document that sets neither returns `422` rather
than quietly succeeding, so a client that drops its payload hears about it.

```json
{
  "power": "paused",
  "brightness": 0.35
}
```

A brightness outside `0.0` to `1.0` returns `422` naming the offending field,
and it is refused before power moves, so a rejected patch changes nothing.

# @tag scenes

Zones are the rig's: each has an id, a name, and a set of device segments that
stay the same whatever is on. A scene is what to show in them. It holds a look
(layers, brightness, power) for each zone it covers, which may be the whole rig
or one zone. Activating it changes the zones it covers and leaves the others as
they are, so several scenes can be on at once, each in its own zones.

# @section scenes Stored scenes /api/v1/scenes

Stored scenes are edited as whole documents with `PUT /scenes/{id}`; the
fine-grained editing routes below address the live scene only.

# POST /api/v1/scenes

A new scene covers every zone with nothing in it, or only the ones `zones`
names, each by id or exact name. Each look starts with the zone's current brightness and power but no
layers. To stage content before activation, use `POST /scenes/compose`.

```json
{
  "name": "Late Night",
  "description": "Dim amber for late sessions",
  "enabled": true,
  "mutation_mode": "live",
  "zones": ["Desk", "Shelf"]
}
```

# POST /api/v1/scenes/compose

Design a lighting scene without changing playback. Use exact zone names or
IDs. Give each zone a hex color, a palette role, an exact effect name or ID,
or leave its content alone. The recipe leaves the named layout, unassigned
output settings and separate display faces with their current owners.

```json
{
  "name": "Dusk",
  "palette": { "fill": "#6935cf" },
  "zones": [
    { "zone": "Studio", "brightness": 35 },
    { "zone": "Theater", "role": "fill", "brightness": 18, "enabled": true }
  ]
}
```

Preview is the default. Check the targets, then send the recipe again with
`preview: false` and both `revision` and `run_epoch` from the preview. A stale
pair returns 412. The new `scene_id` identifies a locked snapshot by default.
Choose `mutation_mode: "live"` to tune the new scene after activation. A new
base keeps the zone’s scoped overlays, brightness and power. To guard activation
against another edit, send the save response's `"<run_epoch>:<revision>"` as
`If-Match`. Deactivation and deletion accept the same header with the latest
fence from the live scene.

# POST /api/v1/scenes/snapshot

Saves what the rig shows as a new snapshot-mode scene: the layers, controls,
brightness, and power of every zone, whichever scenes they come from. With
`zones`, each an id or an exact name, it saves those zones alone, which is how
one zone's look gets a name of its own. The display faces of screens no zone
places, the active named layout, and the unassigned-output policy are saved
along with the primary zone. Global output brightness is not captured.

```json
{
  "name": "Movie Night",
  "description": "The theater, after dark",
  "zones": ["Theater"]
}
```

# GET /api/v1/scenes/{id}

Returns the stored scene as a complete document: the zones it covers, each with
the scene's layer stack, brightness, and power, beside a read-only copy of what
the zone is (its name, color, members, and layout). The response carries the document's `revision` and
`run_epoch`, and their fence, `"<run_epoch>:<revision>"`, as the `ETag` header.

# PUT /api/v1/scenes/{id}

Replaces the stored scene in full. Read the current document first, apply the
intended edits, and send the whole document back. The read-only fields the
read carried are checked, not written: the body's `revision` and `run_epoch`
together act exactly like `If-Match`, so a document read before someone else's
write, or in an earlier daemon run, is refused with `412 Precondition Failed`.
`If-Match` remains accepted, and when both are sent each must be current.

The route id is authoritative. If the body includes `id`, it must match the
route or the daemon returns `422 Unprocessable Entity`; `kind` and `is_default`
likewise must match the stored scene. Omitted optional fields are cleared, so
partial update bodies are not accepted. A stale `If-Match` returns `412
Precondition Failed` with the current revision.

`zones` says what the scene shows in each zone it covers. A zone's `layers`,
`brightness`, and `enabled` are written. Its `name`, `description`, `role`,
`color`, `members`, and `layout` are the rig's: they are accepted, so a document
can be sent back as it was read, and ignored. Change them with the zone routes
under `/scene/zones`. A zone is named by `id`, or by `name` when it has no id,
and one the rig does not have is `422`: create it with `POST /scene/zones`
first. A zone left out of the body is one the scene stops covering.

Send back what `GET /scenes/{id}` answered, not the live document from
`GET /scene`. Several scenes can be on at once, and the live document then lists
zones that show other scenes than this one. Each zone that was read carries the
`scene` it shows, and a body with a zone that names another scene is `422` and
changes nothing. To copy a look from another scene, leave `scene` out.

Existing layer ids must already belong to this scene. Omit a layer's id only
when creating the layer, and the daemon mints it.

A layer's `scope` is the one field with three states, as it is on a single-layer
replace. A value sets the scope, `null` clears it to the whole zone, and leaving
the key out keeps the scope of the stored layer that the entry names by `id`. A
read-back document carries each scoped layer's scope, so sending it back
unchanged changes nothing, and a client that drops the field cannot widen a
layer. Because a whole-zone layer reads back with no `scope` key, deleting the
key does not clear a scope; send `null`. Ids the stored layer's scope already
held are accepted as they are, and any other id must be one of the zone's
members, or the daemon returns `422` with `details.unknown_member`.

# POST /api/v1/scenes/{id}/activate

Puts the scene on, with the configured transition, in every zone it covers.
Every other zone stays as it is. Pass `zones`, each an id or an exact name, to
put it on in some of its zones only; one it does not cover is `422`.

Where the scene is already on, activating it brings it to the front as it was
saved, so a power or brightness set by hand over a locked scene is gone. With
`zones` that is true of those zones alone. In any other zone the scene stays
where it is, in front of another scene or behind it, with its power and
brightness.

The faces a scene stores for screens that no zone holds come with the primary
zone, or with all of its zones. Activating the scene for other zones leaves them
as they are.

The default scene is on always, beneath every other. Use `default` as the `{id}`
to take every saved scene off at once, or off the zones in `zones`.

```json
{
  "transition_ms": 250,
  "zones": ["Theater"]
}
```

Send `Content-Type: application/json` with the body, or the request is refused with
`415`. Check the spelling of `zones`: this route ignores fields it does not know, so
a misspelled one puts the scene on in every zone it covers.

Send `{}` to use the scene's authored transition for all of its zones. The
response reports the post-commit layout and brightness outcomes separately,
because either side effect may fail after the scene switch has committed. A
scene applies its named layout and its activation brightness only when it is put
on in all the zones it covers and the primary zone is one of them, since both
are about the whole rig.

The media producer caps count what the rig would show afterwards, so scenes
that are on in different zones count together.

# @section scenes Live scene /api/v1/scene

# GET /api/v1/scene

The live scene is what the rig shows: every zone, its member device segments,
and every layer with its real id, under the id, name, and settings of the scene
activated last. Zones of one live scene may come from different scenes. Each
zone's `scene` names the one it shows, with its `mutation_mode`, so read a lock
from the zone and not from the document. The response always exists. Its `ETag` is the
document's fence, `"<run_epoch>:<revision>"`, ready to send back as `If-Match`.

# PATCH /api/v1/scene

Changes the active scene's name, or what outputs in no zone do with
`unassigned_behavior`. The default scene cannot be renamed, and a
snapshot-locked one answers `409 conflict`. The unassigned-output policy is the
one of the scene that owns the primary zone.

# POST /api/v1/scene/deactivate

Takes a scene off, and each zone it had goes back to the scene beneath it, down
to the default scene. Answers with the new live scene document.

| Body | What comes off |
| --- | --- |
| none, or `{}` | The active scene, everywhere it is on. |
| `zones` | From each of these zones, the scene it shows. |
| `scene` | That scene, everywhere it is on. |
| `scene` and `zones` | That scene, from these zones. |

`zones` takes ids or exact names, and `scene` an id or a name. Name the scene when
something else may switch the zone at the same time: only that scene comes off,
in front or behind another, and a zone it is not on in stays as it is. An unknown
scene is `404`, and the default scene, which is always on, is `422`. An empty
body, with any content type, is the same as none.

```json
{
  "scene": "Movie Night",
  "zones": ["Theater"]
}
```

# POST /api/v1/scene/clear

Clears every lighting layer stack, or pass `{ "zone": "<zone_uuid>" }` with
`Content-Type: application/json` to clear one zone. A body without that header is
refused with `415` and clears nothing.

A screen's view remains owned by the display API, and a targeted clear of one is
rejected. This is the canonical stop gesture. It
removes whole-zone and scoped layers alike, with one exception: a layer whose
scope reaches only screens is a face, not lighting, and stays. A zone whose
scene is snapshot-locked answers `409 conflict`, and so does clearing every zone
while one is. To make such a zone dark, switch it off with `PATCH
/scene/zones/{zone}`.

# @section scenes Scene zones /api/v1/scene/zones /api/v1/scene/members

Zones are flexible partitions of the rig. A zone keeps its id under every
scene, so a client can hold on to it. These routes make different kinds of edit:

- What the zone is: its name, color, place in the order, members, and layout.
  These are true in every scene at once, and no scene's lock refuses them.
- What it shows: its layers and their controls. These are written to the scene
  that owns the zone, and answer `409 conflict` when that scene is
  snapshot-locked.

Power and brightness always turn. Under a locked scene they are kept beside it
until the scene is activated again, and the saved scene is not rewritten.
Applying an effect always works too: a locked scene lets go of the zone, and the
effect goes into the scene beneath.

Fine-grained editing is live-tree-only under `/scene`; stored scenes use
whole-document `PUT /scenes/{id}`.

# GET /api/v1/scene/zones

Lists the zones `GET /scene` carries, in the same order, display zones
included, without their layer stacks or layouts. `effect` names the zone's
effect layer: its topmost layer that covers the whole zone and runs an effect,
enabled or not, which is the layer status reports and control patches address.
It is `null` when the zone has no such layer, or when the effect catalog no
longer knows that effect. `scene` names the scene the zone shows. The response carries the scene fence as its `ETag`.

# POST /api/v1/scene/zones

```json
{
  "name": "Desk",
  "color": "#80ffea"
}
```

The zone joins the rig with no devices and nothing in it. A live-mode scene that
is on in the primary zone covers the new zone too; other saved scenes leave it
alone until they are given a look for it. A name another LED zone already has,
compared without case or surrounding spaces, is `409 conflict`, with the holder
in `details.zone_id`. Display zones are named after their device and take no
part in the rule.

# PATCH /api/v1/scene/zones/{zone}

Updates a zone's name, enabled state, brightness, or color, or its place in the
order with `index`, which counts the LED zones. A rename to a name another LED
zone already has is `409 conflict`, as on create, and lands none of the patch.

```json
{
  "name": "Desk halo",
  "brightness": 0.8,
  "enabled": true
}
```

# DELETE /api/v1/scene/zones/{zone}

Deletes the zone from the rig and its look from every scene. Its devices end up
in no zone, and no other device moves. A screen it held keeps the face each scene
has for it, whether or not the screen is connected. The primary zone and display
zones cannot be deleted through this route.

# POST /api/v1/scene/zones/{zone}/members

Assigns one device's segments to the zone. The response carries the minted
member ids, which are the resource identities for later removal.

```json
{
  "device_id": "razer:huntsman-v3",
  "segments": ["left", "right"]
}
```

When the zone is the rig's only LED zone, the assigned outputs are also written
to the active layout that zone follows, in the same commit, so they are still
there after the next layout apply or restart. A device that layout already holds outputs for is assigned
as those outputs, under the ids the layout gave them. See
[`POST /scene/members/edit`](#edit_live_scene_members).

# DELETE /api/v1/scene/zones/{zone}/members/{member}

Removes one membership by the member id returned in the live zone document. A
layer whose `scope` names the member keeps the id and stops rendering on it;
assigning the same output again revives the layer.

When the zone is the rig's only LED zone, what happens to the active layout that
zone follows depends on the output:

- **A screen's output** leaves the layout in the same commit, so no later
  rebuild of the zone brings it back.
- **A light's output** stays in the layout. The layout is the rig: the device
  stays connected, and the scene's `unassigned_behavior` applies to it. The
  next rebuild of the zone from the layout (a layout apply, a scene that names a
  layout, a restart) puts the light back in the zone. Keeping a light out of a
  rig's only zone for good is not supported yet.

# POST /api/v1/scene/members/edit

Adds, moves, or removes outputs in one atomic transaction. Supply the active
`scene_id` and the scene fence in `If-Match`, then choose one request form:

- **Explicit changes:** a `changes` array containing `before` and `after`
  states. Each state contains `zone_id`, the complete `output`, and its ordered
  `index`. A null `before` adds an output; a null `after` removes it.
- **Device assignment:** an `assignment` object containing the target
  `zone_id`, `device_id`, optional `segments`, and optional `placements`.
  Leave `changes` empty. The daemon creates canonical outputs for the device;
  placement hints preserve prepared geometry without choosing device bindings.

All changes validate before committing. A failed request leaves membership
unchanged. The response contains the committed `document` and canonical
`changes` receipts with complete output snapshots for undo and redo. The
committed revision is available in `document.revision` and the response `ETag`.

A rig's only LED zone follows the active layout: a layout apply, a scene that
names a layout, and a restart rebuild it from that layout. An output that
arrives in such a zone, or moves within it, is written to the layout in the same
commit, as published and as stored: a new output is placed at its `index`, and
one the layout already holds takes the new placement and keeps the rest of its
stored copy. A screen that leaves the zone leaves the layout too.

A light that leaves the zone stays in the layout, so its device stays in the
rig, connected, under the scene's `unassigned_behavior`. The next rebuild of
the zone brings the light back. That holds for a replay as well: undoing an
assignment is the same request as an unassignment, so the undo empties the
zone and leaves the light in the layout. Keeping a light out of a rig's only
zone for good is not supported yet.

Once the rig has a second LED zone, every zone keeps its members itself, and
edits leave the layout alone. Deleting the last other zone turns that around:
the deletion writes the remaining zone's members and placements into the active
layout, so nothing on screen moves. An output whose stored copy was edited and
never applied keeps that edit in the stored layout. The two per-zone member
routes above write through the same way.

Scoped layers follow their outputs, in the live scene and in every saved one.
When an edit moves every live output of a layer's `scope` to one other zone, the
layer moves to the top of that zone's
stack with its id and scope intact. When it moves only some of them, the layer
stays and loses those ids. The response lists each such layer in `layer_moves`,
with its zone and stack position before and after and its scope before and
after. To undo an edit exactly, send the reversed `changes` together with the
reversed `layer_moves`: the daemon then applies those moves and carries nothing
else. `layer_moves` is only valid beside explicit `changes`. Each move has to
follow an output that the same edit moves between zones. Within its zone, a layer
may lose the ids of outputs that leave and gain the ids of outputs that arrive.
To another zone, it goes with one of its outputs and keeps its scope. Any other
move is `422` with `details.layer_id`.

Membership is the rig's, so an edit reaches every scene. The response lists only
layers that are on show. In a scene that is not, and in a locked one, a layer
whose outputs all move goes with them, and the stack is put back as it was when
the outputs return, unless the scene was edited or the daemon restarted in
between.

Omitting `If-Match` or sending `*` is rejected. A stale revision returns `412`.
Explicit edits also validate their `before` states, so rebasing requires fresh
member states from the current document.

# GET /api/v1/scene/zones/{zone}/frame

Fetch a JPEG of one live zone without opening a WebSocket. Use `width=320` for a camera thumbnail or `format=png` for lossless pixels. The camera serves the latest available preview for that scene and zone. The first camera request wakes an idle renderer. If rendering is quiet, it can return the last available image after a short wait. A zone with no published image returns 503. Send the previous `ETag` in `If-None-Match` to receive 304 when the encoded image is identical.

# PUT /api/v1/scene/zones/{zone}/layout

Replaces the zone-scoped spatial placement override. The compact body contains
`placements`, keyed by member id. Add or remove members through the member
routes.

# @section scenes Scene layers /api/v1/scene/zones/{zone}/layers

Each zone stacks layers bottom to top. Clients use the layer ids returned by
`GET /scene`; they never derive an id from the zone.

A layer applies to its whole zone unless it carries a `scope`: a list of the
zone's member ids the layer is limited to. Outputs outside the scope render the
stack as if the layer were not there. A whole-zone layer reads back with no
`scope` key. A scope id whose output has left the zone is kept and renders
nothing, and a layer with no live output left is dormant: compare the scope's
ids with the zone's `members` to detect it. Check for the `layer-scope`
capability in `GET /system` before sending the field to a daemon that may be
older.

# POST /api/v1/scene/zones/{zone}/layers

Appends a layer to the zone. The server mints its id.

```json
{
  "source": {
    "type": "effect",
    "effect_id": "0198c5b6-1111-7000-8000-000000000004",
    "controls": {}
  },
  "blend": "screen",
  "scope": { "outputs": ["keyboard-left"] }
}
```

Omit `scope` to apply the layer to the whole zone. Every id in
`scope.outputs` must be a current member of the zone, or the daemon returns
`422 validation_error` with the missing id in `details.unknown_member`. An
empty list is also a `422`. The stored list is sorted and deduplicated.

# PATCH /api/v1/scene/zones/{zone}/layers/order

Send every layer id exactly once, from bottom to top.

# PUT /api/v1/scene/zones/{zone}/layers/{layer}

Every successful replacement mints a fresh layer id, even when the effect is
unchanged. The body is the creation shape with one difference, in `scope`:

| `scope` in the body | Result |
| --- | --- |
| Key left out | The replacement keeps the replaced layer's scope |
| `null` | The replacement applies to the whole zone |
| `{ "outputs": [...] }` | The replacement is limited to those outputs |

Leaving the key out keeps the scope so that a client written before the field
existed, which replaces a layer by sending back the fields it knows, cannot
widen a keyboard's layer to the whole zone by changing its blend mode. Changing
a layer's scope is this route with a new value.

Ids the replaced layer's scope already held are accepted even when their output
has left the zone, so a dormant layer can still be edited. Any other id must be
a current member, or the daemon returns `422 validation_error` with
`details.unknown_member`.

# PATCH /api/v1/scene/zones/{zone}/layers/{layer}/controls

Send `{ "values": {...}, "clear_bindings": [...] }`. Control patches never use
`If-Match`. A vanished layer returns `404 layer_not_found`.

# @tag layouts

Layouts define how the effect canvas maps onto physical LED positions, in
normalized `[0.0, 1.0]` coordinates so effects stay resolution-independent.

# GET /api/v1/layouts

This route pages: `limit` defaults to 50 and anything above 200 is rejected
with `validation_error`.

# POST /api/v1/layouts

A new layout starts without outputs. It has no size of its own: every layout
renders at `daemon.canvas_width` by `daemon.canvas_height`. Names are unique,
ignoring case, and a taken one answers `409 conflict`.

# PUT /api/v1/layouts/active/preview

Shows a layout on the real lights without saving it. The body is the whole
layout. It stays until another layout goes live, such as one you apply or one a
scene brings with it, or until the daemon restarts.

# GET /api/v1/layouts/{id}

Every `/layouts/{id}` route takes the layout's ID (such as `layout_0190f3c2-...`)
or its exact name in any case.

# PUT /api/v1/layouts/{id}

Leave out `name` or `zones` to keep them. A `zones` list replaces every output in
the layout, so send the full set. Send `description` again each time; leaving it
out clears it. Changing the active layout this way does not move any lights until
you apply it.

# DELETE /api/v1/layouts/{id}

Deleting the active layout switches to the first remaining one by name, or to an
empty default when none is left.

# POST /api/v1/layouts/{id}/apply

Makes this the active layout. `persistence_pending: true`, sent with a `202`,
means the lights already follow it and saving the choice is still being retried.

# @tag library

# @section library Favorites /api/v1/library/favorites

A fresh install starts with a few curated favorites, which the daemon seeds
once on its very first run. An existing install never gets them, even one whose
favorites list is empty.

# POST /api/v1/library/favorites

```json
{
  "effect": "Borealis"
}
```

Takes an effect ID or name. Adding a favorite again moves it to the front of the
list, and the answer says `"created": false`.

# DELETE /api/v1/library/favorites/{effect}

The path takes the effect's ID or name. Favorites have no ID of their own.

# @section library Presets /api/v1/library/presets

A preset is an effect plus a set of control values. Apply one through
`POST /api/v1/effects/{effect}/presets/{preset}/apply`: the effect-scoped route
is the only apply contract, and the library owns storage and CRUD.

Every `/library/presets/{id}` route takes the preset's ID or its name in any
case. The apply route takes only the ID, which every preset carries as `id`. The
list starts with the most recently changed.

# POST /api/v1/library/presets

Saves the effect and control values you send; it does not read what is playing.

```json
{
  "name": "Warm Sweep",
  "effect": "Borealis",
  "controls": { "speed": 7.5 },
  "tags": ["night"]
}
```

Control values are plain JSON here: a number, `true` or `false`, text, or four
numbers from 0 to 1 for a color with alpha. They are checked against the effect's
controls. The answer carries them in the typed form the rest of the API uses.

# PUT /api/v1/library/presets/{id}

Replaces the whole preset, so send all of it. `name` and `effect` are required,
and `description`, `controls`, and `tags` are cleared when you leave them out.

# @section library Playlists /api/v1/library/playlists

A playlist plays effects and presets one after another. Every
`/library/playlists/{id}` route takes the playlist's ID or its name in any case.
Changing or deleting the playlist that is playing stops it.

# POST /api/v1/library/playlists

```json
{
  "name": "Night Rotation",
  "loop_enabled": true,
  "items": [
    { "target": { "type": "effect", "effect": "Borealis" }, "duration_ms": 60000 },
    { "target": { "type": "preset", "preset_id": "Warm Sweep" } }
  ]
}
```

An item without `duration_ms` plays for 30 seconds. `loop_enabled` defaults to
`true`. `transition_ms` is stored but not used yet.

# PUT /api/v1/library/playlists/{id}

Replaces the name, the description, and the whole item list, so send every item
you want to keep. Leaving out `items`, or misspelling it, saves an empty playlist.
Only `loop_enabled` keeps its value when you leave it out.

# GET /api/v1/library/playlists/active

Answers `404 playlist_not_found` when nothing is playing.

# POST /api/v1/library/playlists/{id}/activate

Starts with the first item right away, in place of any playlist already playing.
An empty playlist is a `422`.

# POST /api/v1/library/playlists/deactivate

Stops moving through the list. The effect that is on stays on.

# @tag capture Capture and input

The protected capture operations below require protected control: the
control-tier `HYPERCOLOR_API_KEY`, the desktop app's session credential, or a
trusted in-process connection. Every other caller receives `403 Forbidden`,
including a keyless client on the same machine and a read key. Writing the config
keys that start or redirect a capture needs it too; see
[auth & security](@/api/auth-and-security.md#the-loopback-exemption).

The system status response keeps the selected session source identifier only
for a caller with protected control. Every other response replaces application
and window selection identifiers with `session_scoped`; stable display UUIDs
remain available for diagnostics.

# POST /api/v1/input/authorize

Asks the process that owns host keyboard capture to request Input Monitoring
access. The response reports whether access is currently authorized and names
the process topology that owns the grant.

# POST /api/v1/capture/authorize

Asks the process that owns screen capture to request Screen Recording access.
The response reports whether access is currently authorized and names the
process topology that owns the grant.

# PUT /api/v1/capture/source

Lets the user choose a display, window, or application for screen-reactive
effects. An accepted display persists by its stable display UUID. Window and
application choices persist as `session_scoped`, so Hypercolor remembers the
privacy boundary without writing the selected window ID or bundle ID to
configuration. Cancelling the picker leaves the current source unchanged.

# GET /api/v1/capture/monitors

Builds a monitor picker. Each entry carries a ready-to-store `value` for the
`capture.source` config key.

```json
{
  "items": [
    {
      "index": 0,
      "id": "DP-1",
      "name": "\\\\.\\DISPLAY1",
      "width": 2560,
      "height": 1440,
      "primary": true,
      "value": "monitor:DP-1"
    }
  ],
  "total": 1
}
```

The list is empty on platforms where the backend picks its own source (the XDG
portal on Linux); a UI uses that emptiness to decide between a monitor dropdown
and the portal picker button.

# @tag config Configuration

# GET /api/v1/config

Secret-classified sections render masked as `{"redacted": true}`: every
`drivers` entry, plus any top-level section this build does not model. Driver
settings are read through `GET /api/v1/drivers/{id}/config`.

# GET /api/v1/config/keys/{key}

The dotted key is a single path segment.

# PUT /api/v1/config/keys/{key}

The request body is the value itself:

```json
true
```

Add `?live=false` to persist without re-applying the change to the running
daemon; the default re-applies every live-classified key.

The response carries the effective value, whether the daemon applied it live,
whether the key is boot-frozen (`requires_restart`), and which sections are
currently waiting on a restart (`pending_restart`).

The response also says whether the config file holds the change. When the file
write fails (a read-only config directory, a full disk), the change still takes
effect in the running daemon, which keeps retrying the file, and the response
reports `"persisted": false` with the failure in `persistence_error`. A restart
before a retry lands loads the older file. The `config` diagnose check reports
the same lag until it clears. The reset routes report it the same way.

Writes that rebuild the live screen-capture source are the exception: a key in
the `capture` section, or a whole-config reset, with live apply on. They stage
the new file before touching the running source, so a config directory that
refuses the staged file fails the request with `500` and leaves the live value
unchanged.

# PATCH /api/v1/config/keys/{key}

Unmentioned entries survive; `null` removes an entry. The daemon merges and
validates against the current config under its write lock, so concurrent
patches to different OpenRGB controllers or zones preserve each other's sizes.
The response and `?live=` option match PUT.

# DELETE /api/v1/config/keys/{key}

Takes the same `?live=` query parameter as the write.

# POST /api/v1/config/reset

The `drivers` map, unmodeled extension sections, and the include list survive
the reset.

# GET /api/v1/config/schema

Describes every configuration key: how a change applies (`live` with a section,
`live_on_read`, `next_scan`, `restart`, or `inert`), how it renders on read
surfaces, whether the daemon validates it beyond type checking, and which
writes need a protected-control credential (`protection`: `open`,
`section_root`, or `tree`). Clients derive their live and restart affordances
from this table.

# @tag backups

Backups transfer authored lighting configuration, including scenes, layouts,
presets, favorites, and portable preferences. Self-installed effect files and
local media stay on their respective machines. Importing an older archive
verifies and discards its file payloads; it does not install them or remove
existing local resources.

# GET /api/v1/backups/export

The archive downloads with attachment filename `hypercolor.hypercolor-backup`.
Newly exported archives contain no effect or media blobs.

# POST /api/v1/backups/import

Send the raw archive bytes to validate them and stage a restore preview. The
response includes an `operation_id`, configuration counts, and resource
warnings. The preview does not apply the uploaded settings. It captures the
destination revision and relevant preferences for the subsequent apply.

# POST /api/v1/backups/apply

Send the staged preview's operation ID:

```json
{"operation_id": "019b1f9a-3f4b-7c8d-a2e1-91b4c0d86a25"}
```

The restore merges configuration and favorites and applies the saved
selection. Reusing the same staged operation ID replays its durable result
after a lost response. If the destination changed after preview, the apply
returns `409 Conflict`; import the archive again to obtain a fresh preview.

Both preview and apply responses include `unresolved_devices` (device names)
and `missing_resources` (effect, media, and preset ID arrays under `effects`,
`media`, and `presets`). Missing resources keep their authored references;
unavailable render sources remain inactive while other configuration restores.
Install effects or reconnect media separately where needed.

# @tag diagnostics

# POST /api/v1/diagnose

Runs the checks named in `checks`, or the standard set: `daemon`, `render`,
`devices`, `conflicts`, `config`, `input` and `openrgb`. Request `memory` explicitly
to profile Servo. Profiling can briefly interrupt HTML rendering.
`macos_screen_parity` runs only when you name it. The `conflicts` check scans for competing RGB
software before it reports, as `devices.competing_software`. On Windows the
`devices` checks include `devices.smbus_broker`, which fails when the
`HypercolorSmBus` broker is installed but not running. MCP runs the standard set and accepts `memory: true` to add the profile.

# @tag websocket WebSocket

# GET /api/v1/ws

Upgrades to the `hypercolor-v1` WebSocket subprotocol. Its topics, JSON
messages, and binary frames are outside what OpenAPI can describe; the
[WebSocket protocol](@/api/websocket.md) and
[binary frame format](@/api/websocket-binary-frames.md) pages document them.
