+++
title = "Studio issues"
description = "Scene revision conflicts, live-tree recovery, zone layouts, layer identity, and Studio rendering issues."
weight = 40
+++

Studio edits the always-present live tree under `/api/v1/scene`. Structural
writes may carry the scene's fence, the `ETag` the last read or write returned,
in `If-Match`; the daemon returns HTTP 412 when that fence is stale, and an
epoch-qualified fence from before a daemon restart is always stale. Control
values follow a different rule: they never use `If-Match` and instead address a
real layer id from the live document.

{{< img path="img/ui/studio.webp" alt="Studio workspace with zone tabs, the device pane, and the open zone's canvas" />}}

## Edit rejected: "Scene changed elsewhere. Reloaded, try again."

The daemon returned `412 Precondition Failed` because the `If-Match` fence no
longer matched the live scene: its `revision` moved on, or the daemon restarted
and the fence names the earlier run. The response's `ETag` is the current fence,
and `error.details` carries `current` and `current_epoch`. Studio reloads
`GET /scene` so you can reapply the edit without overwriting another client's
change.

Canvas edits retry on their own: Studio reads the zone again, keeps only the
changes the daemon does not hold yet, and sends them once more. After three
stale rejections in a row the toast reads "Layout change not saved yet: the
scene keeps changing elsewhere. It goes out again with your next edit." The
edit stays on your canvas until then. A lost reply is settled the same way:
Studio rereads the scene before sending anything else.

If the rejection repeats, another browser tab, CLI command, or MCP agent is
actively changing the scene. Run the daemon with debug logging and watch the
live-tree routes:

```bash
journalctl --user -u hypercolor -f | grep '/scene'
```

A missing `If-Match` is an unconditional structural write. Send the fence when
you need conflict detection, and update it from each successful response's
`ETag` before issuing the next guarded mutation.

## A control change returns `layer_not_found`

The layer was replaced after the client read the scene. Whole-layer
replacement and effect apply both mint a fresh layer id, so the old identity
cannot absorb a late control write.

Read `GET /scene` again, locate the current effect layer, and retry against its
real id:

```bash
scene=$(curl -s http://localhost:9420/api/v1/scene)
zone_id=$(printf '%s' "$scene" | jq -r '.data.zones[0].id')
layer_id=$(printf '%s' "$scene" | jq -r '.data.zones[0].layers[-1].id')

curl -s -X PATCH \
  "http://localhost:9420/api/v1/scene/zones/$zone_id/layers/$layer_id/controls" \
  -H 'Content-Type: application/json' \
  -d '{"values":{"speed":{"kind":"float","value":45.0}}}'
```

Do not add `If-Match` to that control request. Layer identity is its stale-write
fence.

## A control change returns `control_bound`

The named control has an active input binding. A manual value would be replaced
by the next sensor update, so the daemon rejects it. Clear the binding and set
the value atomically:

```json
{
  "values": { "speed": { "kind": "float", "value": 45.0 } },
  "clear_bindings": ["speed"]
}
```

## All LEDs show the same color

The effect is running, but every LED receives one flat sample. Check the zone's
member placements in Studio. If blocks overlap at the origin, or have no useful
spatial separation, the sampler reads nearly the same canvas location for every
output.

Move each output to its physical position, or click **Fit** in the Stage
header to spread the zone's devices across the canvas; the change commits when
you release. Some effects intentionally render one color per zone. Switch to a spatial effect such as Borealis, Color
Wave, or Gradient to distinguish an effect choice from a placement problem.

## Zone went stale mid-edit

An incoming scene event invalidated Studio's local projection. Common causes
include activating another scene, changing membership from another client, or
reconnecting after a daemon restart. Studio refetches the live document because
events are hints, not a replayable source of truth.

If refreshes repeat, inspect mutation traffic:

```bash
journalctl --user -u hypercolor -f \
  | grep -E '(POST|PATCH|PUT|DELETE).*/scene'
```

## "Scene is in snapshot mode"

A layer or control edit landed in a zone whose scene is snapshot-locked, and a
saved scene is never rewritten by a live edit. `GET /scene/zones` names the scene
each zone shows. Hand the zone back with `POST /scene/deactivate` and
`{ "zones": ["<zone>"] }`, or apply an effect to it, which takes the zone from
the locked scene. To change the saved scene itself, replace its document through
`PUT /scenes/{id}`.

Power, brightness, names, devices, and layouts are never refused by a lock.

## Changes vanish after a daemon restart

Successful scene mutations persist through the scene commit path. If a change
survives an in-session reload but disappears after restart, check for a 5xx at
the original write and confirm the daemon's config directory is writable:

```bash
ls -la ~/.config/hypercolor/
```

Also verify that the daemon is starting with the same config path that received
the write. `hypercolor service status` and the startup log show the active path.

## A zone's canvas differs from the named layout

The two edit related but distinct resources. Studio writes a zone's member
placement through `PUT /api/v1/scene/zones/{zone}/layout`. Named layouts live
in the collection under `/api/v1/layouts` (`hypercolor layouts` on the CLI).

In a scene with a single LED zone, the Main zone follows the active named
layout, and a canvas edit there writes through to it. Once a scene has a second
LED zone, every zone's canvas belongs to that scene alone, so it drifts from the
named layout by design. Studio still places devices joining a zone from the
active named layout.

A scene can deliberately reference a named layout through `scene.layout_id`.
The daemon does not infer that link from the current effect. Effect-layout
associations no longer exist.

## Zone canvas edits are not visible in the live render

Studio pushes an in-memory `zone_layout_preview` WebSocket command while you
drag. The command is keyed by `zone_id`. A disconnected socket cannot deliver
it, so check the WebSocket indicator first.

The preview is temporary. Releasing the drag commits the member placements
through the live zone layout route and clears the preview. Switching zone tabs,
leaving Studio, or disconnecting also clears it.

## Layer ordering looks reversed

The stored stack is bottom to top, while Studio presents the visual top layer
first. Composition starts with the bottom layer and blends each layer above it.
If the top layer is not visible, inspect its blend mode and opacity before
changing the order.

## Zone enable or brightness changes do not land

Both fields are patched at `/api/v1/scene/zones/{zone}`. The route accepts the
same optional scene `If-Match` as other structural writes. A stale header
returns 412; a request without the header applies unconditionally. Check the
daemon log for the exact response instead of retrying a stale revision.

## Unassigned devices do not turn off

`unassigned_behavior` controls device segments that are not members of any zone.
It is set by the scene that owns the primary zone. Patch it through `PATCH /api/v1/scene`. Studio exposes the
same setting as the select on the **Unassigned** section header in the device
pane.

## Debug a revision conflict directly

Read the live scene and its `ETag`, then send that one fence on a structural
write:

```bash
curl -s -D /tmp/hypercolor-scene-headers \
  http://localhost:9420/api/v1/scene \
  | jq '{id: .data.id, revision: .data.revision, run_epoch: .data.run_epoch}'

grep -i '^etag' /tmp/hypercolor-scene-headers
# etag: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:1798012345678901"

curl -s -X POST http://localhost:9420/api/v1/scene/zones \
  -H 'Content-Type: application/json' \
  -H 'If-Match: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:1798012345678901"' \
  -d '{"name":"Desk"}'
```

A successful mutation returns the new `ETag`. A stale write returns
`precondition_failed` with `error.details.current` and `current_epoch`, and the
current fence as its `ETag`. There are no separate zone, layer, or control
version tokens.

For the complete contract, see
[Zone API and concurrency](@/studio/zone-api-and-concurrency.md).
