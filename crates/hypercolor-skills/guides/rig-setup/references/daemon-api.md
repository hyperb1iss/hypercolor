# Daemon surfaces the setup touches

Everything runs against a live daemon on `http://localhost:9420/api/v1` (override with
`--base` on the scripts). Use whichever surface the session has:

- **MCP tools** for inspection and activation: `get_devices`,
  `get_layout`, `list_effects`, `activate_scene`, `set_brightness`, `diagnose`.
- **REST** for everything the generator does (attachments, layouts, scenes, identify).
  `curl` works; the generator uses plain `urllib`.
- **`hypercolor` CLI** for the same reads when MCP is not connected: `hypercolor devices`,
  `hypercolor layouts`, `hypercolor scenes`, `hypercolor status`, `hypercolor diagnose`,
  and for the coverage phase `hypercolor devices coverage`, `hypercolor devices unclaimed`,
  `hypercolor devices discover --target openrgb`, `hypercolor config set <key> <value>`,
  and for the bridge `hypercolor openrgb status`, `openrgb hints`, `openrgb partition`,
  `openrgb start`, `openrgb stop`, and `openrgb resize`. Run `hypercolor --help` for the exact subcommand tree of the installed version; older
  daemons lack the `openrgb` verb and the two coverage reads, and `scripts/coverage.py`
  covers that gap.
- **MCP for the bridge**: the `openrgb_setup` prompt walks the whole ladder, the
  `openrgb_status` tool returns the bridge's live state (routes, coverage, what is
  installed), and `diagnose`
  carries the `openrgb` check (endpoint reachable, protocol version, controller count,
  output-disabled routes with reasons).

Responses are enveloped: `{ "data": ..., "meta": {...} }`.

## Inventory

| call | gives you |
|---|---|
| `GET /devices` | every known device: `id`, `name`, `state`, `led_count`, `segments` count |
| `GET /devices/{id}` | `layout_device_id` (the id layouts use), `segments[]` with `name`, `led_count`, `topology_hint` (strip, ring, matrix rows/cols, display w×h) |
| `GET /devices/{id}/attachments` | the controller's `slots[]` (`id`, `led_start`, `led_count`, `suggested_categories`), current `bindings`, `suggested_zones` |
| `GET /attachments/templates?limit=200` | the component catalog: fans, strips, strimers, AIO caps, case strips. `limit` caps at 200 |

Only devices with attachment slots (hubs, controllers, strimer bridges) take bindings.
Everything else (keyboards, LCD receivers, RAM, onboard accents) is placed straight from
its segments as a raw zone.

## Coverage and the OpenRGB bridge

| call | gives you |
|---|---|
| `GET /devices/coverage` | one row per physical device: `identity`, `native: {device_id, driver_id, state} \| null`, `bridge: {device_id, output_enabled, disabled_reason} \| null`, `unclaimed: bool`, `active: native \| bridge \| none \| conflict`. Rows join native devices, bridge routes, and the unclaimed store by serial, then SMBus bus plus address, then USB path |
| `GET /devices/unclaimed` | `ListResponse` of `UnclaimedDevice { vendor_id, product_id, manufacturer, product, serial, bus_path, interface_classes, claimable_by }`; `claimable_by` names a native driver that knows the device but is disabled. USB only; SMBus has no enumerate-then-filter step |
| `GET /devices` (bridged rows) | `origin.driver_id == "openrgb"` (transport `bridge`, which other drivers such as ROLI also report, so key on the driver), layout id `openrgb:<host>:<port>:<identity>` (`openrgb:127-0-0-1:6742:serial:0994fa72ab3cae43`), and `bridge: { endpoint, controller_index, identity_confidence, detector_class, output_enabled, disabled_reason, protocol_version, fingerprint }`; `bridge.fingerprint` (`bridge:openrgb:127.0.0.1:6742:serial:0994FA72AB3CAE43`) is the key `zone_sizes` and `controller_fps` use, also printed by `hypercolor devices info <id>` |
| `GET /drivers` | every driver with `enabled`, `config_key`, and its `protocols[]` (`vendor_id`, `product_id` as integers); the coverage script diffs the host's USB list against this on daemons without the two routes above |
| `GET /config/keys/drivers.openrgb.zone_sizes` | fingerprint → zone name → LED count, the only place hub zone sizes survive an OpenRGB restart |

Facts that bite:

- On a daemon older than the coverage routes, `/devices/coverage` and `/devices/unclaimed`
  answer 404 with `code: device_not_found` (the path matched `/devices/{id}`), not
  `route_not_found`. Treat both codes as "route missing".
- List routes page: `ListResponse { items, total, page: { offset, limit, has_more } }`
  with `limit` capped at 200 (the daemon rejects larger values). Follow `has_more` with
  `offset` rather than assuming one page; the scripts do.
- Bridged devices sit at `status: known` until the active layout targets them and connect
  then. Identify works on them anyway through a temporary connect.
- The conflict guard output-disables a bridge route whenever a renderable native device
  shares its identity, with `disabled_reason = "native driver owns this device (<driver_id>)"`,
  and publishes `DeviceStateChanged`. Handing a device to the bridge is
  `PUT /devices/{id}` with `{"enabled": false}` on the native device.
- Config writes take the bare value as the body: `PUT /config/keys/drivers.openrgb.enabled`
  with `true`, `PUT /config/keys/drivers.openrgb.zone_sizes` with the whole map. The
  response says whether the change went `live` or `requires_restart`. Driver sections may
  read back as `{"redacted": true}`, so a read-merge-write of `zone_sizes` degrades to a
  write of what you hold; keep every bridged hub's sizes in one rig spec.
- `hypercolor devices discover --target openrgb` triggers a bridge-only discovery pass;
  the daemon quiesces it while a native SMBus scan runs, and vice versa.
- Events: `UnclaimedDevicesChanged { count }` on the default `events` topic when the
  unclaimed store changes, so a UI or a long-lived agent refetches instead of polling.
- A device that shows up but never lights is often held by other RGB software.
  `GET /system/conflicts` names what is running (`conflicts[].name`, `matched`,
  `driver_ids` or `all_drivers`, `smbus`, `remedy`); `POST /system/conflicts/scan`
  rescans first. `scan_failed: true` means the latest scan failed and `conflicts` is the
  last successful result. `SoftwareConflictsChanged { count }` fires when the status
  changes.
  OpenRGB never appears there: it coexists through the bridge.

## Attachments

`PUT /devices/{id}/attachments` with `{ "bindings": [...], "validate_only": bool }`
replaces the controller's profile wholesale and answers with `suggested_zones` (one per
template instance, with `led_start`, `led_count`, `topology`). The generator turns those
into layout outputs, so the daemon stays the authority on template geometry.

Facts that bite:

- `validate_only: true` still needs every referenced template to exist, so custom
  templates are created before a dry run. `POST /attachments/templates` takes a bare
  template body; the daemon forces `origin: user`. There is no delete route today.
- Slot `led_start` values can depend on the profile itself. The Nollie 32 puts its GPU
  strimer slot right after the main channels when no ATX binding is enabled and 120 LEDs
  later when one is. Zones that use a relative `led_start` (0) are immune to this.
- A cable-type change (dual vs triple GPU strimer) is stored immediately but reaches the
  USB protocol only when the device reconnects. Until then the driver keeps driving the
  old row count.
- `POST /devices/{id}/attachments/{slot}/identify` with `{"color": "#0000FF",
  "duration_ms": 6000}` flashes one slot through the device path and bypasses the layout
  entirely. Blue coming out blue clears channel order and routing in one shot. Two
  optional selectors narrow the flash: `binding_index` (zero-based position in the slot's
  binding list, default 0, so set it whenever a slot carries several bindings such as two
  strips on one channel) and `instance` (zero-based template instance within that binding,
  default all instances).
- A device without slots (a keyboard, RAM, an onboard header) flashes through
  `POST /devices/{id}/segments/{segment}/identify` or `POST /devices/{id}/identify`, with
  the same `color` and `duration_ms`.

## Layouts

- `POST /layouts` `{name, description}` creates an empty layout; `PUT /layouts/{id}`
  `{zones: [...]}` replaces its outputs wholesale and returns a **summary** (`id`, `name`,
  `zone_count`, `is_active`), not the layout.
- Editing the active layout with `PUT` does not re-apply the live copy. Follow with
  `POST /layouts/{id}/apply`. The generator does this automatically.
- A layout has no canvas size. Positions and sizes are normalized to `[0, 1]`, and every
  layout shares the daemon's render size, `daemon.canvas_width` by `daemon.canvas_height`.
  Any aspect works and a change applies live, so set it once for the rig rather than per
  layout: `hypercolor config set daemon.canvas_width 640`.
- Zone routing: `zone_name` selects the device segment by alias (`channel-3` matches
  `Channel 3`, `atx-strimer` matches `ATX Strimer`); `attachment.led_start` is read as a
  device-global index when it falls inside that segment, otherwise as an offset from the
  segment start when it fits.
- After a layout is applied, the daemon auto-places every connected device the layout
  does not mention (keyboards, desk strips) at default positions. That is expected; the
  case layout only has to cover the case.

## Scenes

- Zones belong to the rig and stay the same under every scene. `GET /scene` lists them;
  the one with role `primary` always exists. While it is the only lighting zone it holds
  exactly the active layout's outputs. Once there are `custom` zones, each keeps its own
  outputs, and applying a layout moves none of them: use `POST /scene/members/edit`.
- `POST /scenes` `{name, description}` creates a scene with nothing in the zones it covers
  and returns a summary; `GET /scenes/{id}` for the full document.
- `PUT /scenes/{id}` is a whole-document replace of what the scene shows. Each zone needs
  its `id` (or the exact `name` of a zone the rig has), `name`, `enabled`, `brightness`,
  and `layers`; `members` and `layout` are accepted and ignored. A zone left out is one the
  scene does not touch. Set `layout_id` so activating the scene applies the layout.
- `POST /scenes/{id}/activate` (or the `activate_scene` MCP tool) puts the scene on in the
  zones it covers; reversible with `POST /scene/deactivate` `{"scene": "<id or name>"}`,
  which takes off that scene and no other.

## Effects and colour surprises

Effects paint the whole canvas, including corners nothing else occupies. Color Wave, for
one, fades its background toward the palette accent at the bottom-right corner, so an
output that lives only in that corner shows a warm tint while the rest sweeps purple.
When a single output looks the wrong colour, flash it with identify before blaming the
mapping; if the flash is right, the answer is in the effect or the zone's position.
