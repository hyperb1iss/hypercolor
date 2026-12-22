+++
title = "Zone API & concurrency"
description = "The live scene tree, real zone and layer identity, one revision token, and the per-zone WebSocket preview protocol."
weight = 120
+++

Studio edits one live resource tree. `GET /api/v1/scene` returns what the rig
shows: every zone, its member device segments, and every authored layer.
Fine-grained writes stay under that same root. Stored scenes remain a collection
under `/api/v1/scenes`, but they do not expose a second nested zone API.

The live document also carries the only concurrency token on the REST wire:
`revision`, qualified by the `run_epoch` it belongs to. Structural writes
generally accept optional `If-Match`; atomic membership edits require one.
Control
values are unguarded and target a real layer id from the document. A replaced
layer has a new id, so a stale control write cannot reach the replacement.

This page is the developer reference for those contracts. For the user-facing
model, see [Zones](@/studio/zones.md), [Layers](@/studio/layers.md), and
[Layouts](@/studio/layouts.md). The shared response and error envelopes live in
the [REST API](@/api/rest.md) reference.

{% <callout type="info"> %}
**Vocabulary.** A zone is a flexible partition of the rig. A member is one
device segment assignment inside a zone. A layer is one authored source in a
zone's stack. A scene is what the zones it covers show: a layer stack, a
brightness, and a power state for each.
{% </callout> %}

## Who a zone belongs to

A zone is the rig's. Its id, name, color, members, and layout are the same under
every scene, so a client can keep a zone id across scene switches.

What the zone shows belongs to the scene that owns it. Scenes stack, and a zone's
owner is the highest one in the stack that covers it: a higher `priority` wins,
and among equals the one activated last. A scene that covers only the Theater
zone goes on over the one that covers the whole rig, and taking it off gives the
zone back. Default covers every zone and is always at the bottom. Every zone in
the live document names its owner:

```json
"scene": {
  "id": "01a24f2e-05b4-7449-819b-822b9d2393e4",
  "name": "Movie Night",
  "mutation_mode": "snapshot"
}
```

Read a lock from there, not from the document's own `mutation_mode`. What each
request does under a `snapshot` owner:

| Request | Under a locked scene |
| --- | --- |
| Name, color, order, `audio`, members, layout, create, delete | Lands: it is about the rig |
| `enabled`, `brightness` | Lands, kept beside the saved scene until it is activated again |
| Apply an effect | Lands: the scene lets go of the zone and the effect goes in the scene beneath |
| Layer writes, control patches, clear | `409 conflict` |
| Renaming the scene through `PATCH /scene` | `409 conflict` |
| `unassigned_behavior`, when the locked scene owns the primary zone | `409 conflict` |

## Route map 🎯

All routes below are mounted under `/api/v1`.

### Stored scenes

Stored scenes use collection and whole-document operations:

```text
GET    /scenes
POST   /scenes
POST   /scenes/snapshot
GET    /scenes/{id}
PUT    /scenes/{id}
DELETE /scenes/{id}
POST   /scenes/{id}/activate
```

`POST /scenes` creates a scene with nothing in the zones it covers, every zone
unless `zones` names some. `POST /scenes/snapshot` is the other creation path: it
saves what the rig, or the zones it names, shows now. The copy is stored
snapshot-locked, so the scene picker's **Duplicate current** follows it with a
guarded `PUT /scenes/{id}` that sets `mutation_mode` to `live` before activating
it. Its **Some zones** checklist is the `zones` of either request. Activating a
stored scene puts it on in the zones it covers, or in those of them the request
names, and leaves every other zone as it is. To edit
what a stored scene shows, activate it and edit the live tree, or replace its
document with `PUT /scenes/{id}`, which reads each zone's layers, brightness, and
power and ignores the rest of the zone.

### Live scene

{% <api_endpoint method="GET" path="/api/v1/scene"> %}
Return the complete live scene document. An active scene always exists, so this
route always returns `200`. The JSON `run_epoch` and `revision` are also
served together as the `ETag`, `"<run_epoch>:<revision>"`.
{% </api_endpoint> %}

{% <api_endpoint method="PATCH" path="/api/v1/scene"> %}
Patch `name` or `unassigned_behavior`. The default scene cannot be renamed.
This structural write optionally accepts `If-Match`.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/deactivate"> %}
Take the active scene off, or hand back only the zones in `zones`, and receive
the new live document. Each zone goes to the scene beneath, down to Default. Add
`scene` to take off that scene and no other, whatever else was put on since.
This route takes neither `If-Match` nor `Idempotency-Key`. The body is optional,
and one that is sent has to be JSON with a JSON content type.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/clear"> %}
Clear every non-display zone's layer stack. Pass
`{ "zone": "<zone_uuid>" }` with `Content-Type: application/json` to clear one
non-display stack; without that header the body is not read and every zone clears.
Display zones stay
owned by the display API, and a targeted display clear is rejected. A layer
whose `scope` reaches only screens is a face and survives the clear. This is
the canonical stop gesture and optionally accepts `If-Match`.
{% </api_endpoint> %}

### Zones and members

{% <api_endpoint method="GET" path="/api/v1/scene/zones"> %}
List every zone as a summary: id, name, color, role, enabled state, brightness,
member count, the zone's effect, and the scene it shows.
Display zones are listed too, with `role` saying so.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/zones"> %}
Create a custom zone and answer `201`. The primary zone and display zones are
created by their owning engine flows, not through this route. A name another LED zone already
has, compared without case or surrounding spaces, answers `409`.
Display zones are named after their device and are exempt.
{% </api_endpoint> %}

{% <api_endpoint method="GET" path="/api/v1/scene/zones/{zone}"> %}
Read one live zone resource. Here and in every route below, `{zone}` is the
zone's id, or the exact name of an LED zone, URL-encoded.
{% </api_endpoint> %}

{% <api_endpoint method="GET" path="/api/v1/scene/zones/{zone}/frame"> %}
Capture a still of what the zone is rendering. `format` is `jpeg` (the default)
or `png`; `width` and `height` scale the picture down and never up, and one of
them alone keeps the proportions. The `ETag` here names the image, not the
scene: send it as `If-None-Match` and an unchanged picture answers `304`. A
zone that has published no frame yet answers `503`.
{% </api_endpoint> %}

{% <api_endpoint method="PATCH" path="/api/v1/scene/zones/{zone}"> %}
Patch the zone's name, color, enabled state, `brightness`, or `audio`, or move it
with `index`: its new position in the zone order. `audio` is `rig`, the audio
the rest of the rig hears, or `none`, which feeds every layer in the zone
silence. LED zones come first in the document and display zones follow them, so
an index past the last LED zone clamps to it. Every field in one request lands
in one commit. A patch that changes nothing, such as a move to the slot the zone
already holds, keeps the revision and publishes no event. Studio's tab strip
reorders zones with `index`. Renaming an LED zone to another LED zone's name
answers `409` and lands nothing, unless the rename only changes the case or
surrounding spaces of the zone's own name.
{% </api_endpoint> %}

{% <api_endpoint method="DELETE" path="/api/v1/scene/zones/{zone}"> %}
Delete a custom zone from the rig, and its look from every scene. Its devices end
up in no zone.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/zones/{zone}/members"> %}
Assign device segments with `{ "device_id": "...", "segments": [...] }`.
The response carries minted member ids.
{% </api_endpoint> %}

{% <api_endpoint method="DELETE" path="/api/v1/scene/zones/{zone}/members/{member}"> %}
Remove one membership by its member id. Segment names are not resource ids.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/members/edit"> %}
Apply an atomic set of membership changes, including moves between zones.
The request contains the active `scene_id` and a `changes` array. Each change
has `before` and `after` states: a state identifies its `zone_id`, complete
`output`, and ordered `index`. Use a null `before` to add an output or a null
`after` to remove one.

To assign a device through the daemon's canonical output factory, send
`assignment` with the target `zone_id`, `device_id`, optional `segments`, and
optional `placements`, leaving `changes` empty. Empty `segments` claims every
light segment. Each placement is a seed for one newly minted output, keyed by
`segment`, with normalized `position` and `size`, plus `rotation`, `scale`, and
an optional `orientation`; the device binding and topology stay daemon-owned. A
hint applies to every output minted for its segment, a segment without a hint
gets the daemon's default placement, and naming a segment twice is rejected.

Studio uses this form when you add a device from Unassigned, and computes the
`placements` from the rig (the active named layout): a zone's first devices are
fitted to the zone's canvas together, and later arrivals keep their physical
relation to the devices already there. A move between zones sends explicit
`changes` instead, with the arrival geometry already in each `after` state.

An `If-Match` fence is required. Omitting it or sending `*` is rejected.
All changes validate before any commit, so a failed transaction makes no
partial assignment changes. The response contains the committed `document`
and canonical `changes` receipts, with complete output snapshots for undo
and redo. `layer_moves` lists every layer with a `scope` that the edit carried to
another zone with its outputs, or narrowed because some of them left. To replay
an edit exactly, send its `layer_moves` beside its `changes`; leave the field
out and the daemon decides which layers follow. Studio uses this route for every
device add, move, and unassign, for undo and redo of those steps, and for the two halves of a zone delete and
its restore (releasing the zone's outputs, then putting them back).
{% </api_endpoint> %}

{% <api_endpoint method="PUT" path="/api/v1/scene/zones/{zone}/layout"> %}
Write a compact zone layout containing member placements. Every placement names
a member id from the live zone document, and the request names exactly the
zone's current members, each once. Studio sends each finished canvas edit
here, fenced at the revision it last confirmed for the zone. Only the fields
you changed carry new values; every other field goes out as the daemon stored
it, so under the fence it changes nothing.
While the rig has no custom LED zone, a write to the primary zone also updates
the active named layout.
{% </api_endpoint> %}

Every mutating route under "Zones and members" is structural. The atomic
membership edit requires the current revision; the others accept it optionally.

### Layers

{% <api_endpoint method="GET" path="/api/v1/scene/zones/{zone}/layers"> %}
List the zone's authored layer stack from bottom to top.
{% </api_endpoint> %}

{% <api_endpoint method="POST" path="/api/v1/scene/zones/{zone}/layers"> %}
Append a layer. The server mints its `SceneLayerId`. An optional
`scope: { "outputs": [...] }` limits the layer to those member ids of the zone;
omitted, the layer applies to the whole zone. An id that is not a current
member, or an empty list, returns `422 validation_error`.
{% </api_endpoint> %}

{% <api_endpoint method="PATCH" path="/api/v1/scene/zones/{zone}/layers/order"> %}
Reorder the stack with every current layer id exactly once, bottom to top.
{% </api_endpoint> %}

{% <api_endpoint method="PUT" path="/api/v1/scene/zones/{zone}/layers/{layer}"> %}
Replace a whole layer. Every successful replacement mints a fresh id, including
a replacement with the same effect and controls. `scope` has three states here:
leaving it out keeps the replaced layer's scope, `null` clears it to the whole
zone, and a value sets it. A client that does not know the field therefore
never widens a scoped layer.
{% </api_endpoint> %}

{% <api_endpoint method="DELETE" path="/api/v1/scene/zones/{zone}/layers/{layer}"> %}
Delete a layer.
{% </api_endpoint> %}

{% <api_endpoint method="PATCH" path="/api/v1/scene/zones/{zone}/layers/{layer}/controls"> %}
Patch effect controls with the shared shape:

```json
{
  "values": {
    "speed": { "kind": "float", "value": 45.0 },
    "palette": { "kind": "enum", "value": "Midnight" }
  },
  "clear_bindings": ["speed"]
}
```

This value write never takes `If-Match`. If the layer was replaced, the old id
returns `404 layer_not_found`. A value targeting a bound control returns
`409 control_bound` unless the same request names that key in `clear_bindings`.
Binding removal and the new values commit atomically.
{% </api_endpoint> %}

Layer create, replace, delete, and reorder are structural writes and may carry
`If-Match`. The control route is the only in-place layer value mutation.

### Layout library

The `/layouts` collection manages named spatial layouts. A live scene may point
at one through `scene.layout_id`, while a zone may hold its own placement
override through `PUT /scene/zones/{zone}/layout`.

```text
GET    /layouts
POST   /layouts
GET    /layouts/active
PUT    /layouts/active/preview
GET    /layouts/{id}
PUT    /layouts/{id}
DELETE /layouts/{id}
POST   /layouts/{id}/apply
```

Effects have no layout of their own; a scene can name one through
`scene.layout_id`.

## The live document and real identity

The live tree embeds the ids a client needs for every follow-up:

```json
{
  "data": {
    "id": "832c4b7f-9f4d-49d2-b37a-674c76bc2a80",
    "name": "Desk rig",
    "kind": "named",
    "is_default": false,
    "unassigned_behavior": "off",
    "layout_id": null,
    "revision": 42,
    "run_epoch": "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10",
    "zones": [
      {
        "id": "84b20af9-0700-4b82-8488-88314b87fb5c",
        "name": "Main",
        "role": "primary",
        "enabled": true,
        "brightness": 1.0,
        "color": null,
        "display_target": null,
        "members": [
          {
            "id": "keyboard-left",
            "device_id": "razer:huntsman-v3",
            "segment": "left",
            "name": "Keyboard left"
          }
        ],
        "layers": [
          {
            "id": "d6cf26a0-2c54-47e1-9eab-65dd8c4021fe",
            "source": {
              "type": "effect",
              "effect_id": "0198c5b6-1111-7000-8000-000000000004",
              "controls": { "speed": { "kind": "float", "value": 45.0 } }
            },
            "blend": "replace",
            "opacity": 1.0
          }
        ]
      }
    ]
  }
}
```

Clients never derive a layer id from the zone id. They read the id from
`GET /scene` or from an effect-apply response. Layer create and apply mint an
id. Whole-layer `PUT` replaces that identity with a new one. Control patches
and reorder operations keep existing ids.

LED zone ids are the rig's. They survive activation, deactivation, restart, and
snapshot, and are safe to store. Layer ids of a saved scene survive the same
way. Layer ids in the auto-managed Default scene are stable only for the current
daemon run, so a client must not persist them.

## Optimistic concurrency

### One token: `revision`

The live scene's `revision` is the commit generation, strictly increasing
within one daemon run. A successful read or mutation returns it in the resource
and serves it, qualified by the run it belongs to, as the response's entity
tag:

```http
ETag: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:42"
```

That tag is the fence: send it back unchanged as `If-Match`. It is the opaque
`run_epoch`, a colon, and the revision, so a client that keeps the scene
document can also build it from `run_epoch` and `revision`. No
resource-specific version counters exist on the REST wire. Internal
bookkeeping may use more detail, but clients coordinate through the one
document revision.

A read serves the revision its contents were committed at. The daemon reads
the document and its `ETag` together, so a client never pairs one commit's
fields with a later commit's revision. A write's reply carries the state its
own commit produced at that commit's revision, never a later writer's. A
layout Save on a primary zone that follows the active layout answers with the
zone as the layout publication's own commit left it, at that commit's
revision.

### Revisions across daemon restarts

Revisions count up within one daemon run, and only the run epoch tells two
runs apart. That is why the fence carries it: an epoch-qualified fence from
before a restart is stale whatever its revision, so it can never land on the
new run's scene. Each run also starts its revisions at the wall clock in
microseconds, so even a bare numeric fence from an earlier run is practically
unreachable; a clock that jumped backwards is the case only the epoch covers.
Expect a jump: the first revision of a new run sits far above the last one the
old run served. Revisions stay below 2^53, so they are exact in a JSON double.
Nothing about revisions is persisted, and nothing near a commit touches the
disk.

Each run also has an opaque `run_epoch`. The live document carries it. Once
startup is done, every HTTP response repeats it in the `hypercolor-run-epoch`
header (zone write replies, `412` refusals, and `401` refusals included), and the
WebSocket `hello` reports it in `state.scene` beside the revision it read. A stored-scene
`PUT` checks the echoed field as part of its body fence (below). Compare epochs
for equality only. A fence that names another run is always stale, whatever
its revision, so a write fenced before a restart can never land after it. When
the epoch changes, read `/scene` again and fence from that read.

### Structural preconditions

Send the last fence when overwriting a stale structure would be harmful:

```http
PATCH /api/v1/scene/zones/84b20af9-0700-4b82-8488-88314b87fb5c HTTP/1.1
If-Match: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:42"
Content-Type: application/json

{ "name": "Desk halo", "color": "#7c5cff" }
```

The epoch-qualified fence passes only while both the run and the revision are
current. A bare revision, `"42"` or `42`, is still accepted for older clients
and checks the revision alone, which is not safe across a restart: prefer the
epoch-qualified form. Omitting the header, or sending `*`, applies without a
precondition on most structural routes. The exception is
`POST /scene/members/edit`, which requires a fence and rejects both a missing
header and `*`. Anything else in `If-Match` is `400 malformed_request`: a weak
tag, a list of tags (comma-joined or split over several `If-Match` lines), a
run epoch that is not the lowercase hyphenated UUID the daemon serves, or a
revision written with a sign or a leading zero. A stale fence returns the
canonical `412 Precondition Failed` envelope, whose `ETag` is the current fence
to rebase onto:

```json
{
  "error": {
    "code": "precondition_failed",
    "message": "version mismatch: expected 0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:42, current 0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:43",
    "details": {
      "expected": 42,
      "current": 43,
      "expected_epoch": "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10",
      "current_epoch": "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10"
    }
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_...",
    "timestamp": "..."
  }
}
```

An epoch-qualified fence puts its run in `details.expected_epoch`; a bare
fence leaves it out. When that run is not the current one, the refusal can show
equal revisions: the run is what was stale. The fence is checked against the
commit itself, so a request that names an unknown effect or stored scene
answers `404` as it would without the header. On the `/scene` routes the fence
is checked before the zone, layer, or member is looked up, so there a stale
fence answers `412` even for an id that does not exist.

Structural writes include scene metadata, zone create, patch, and delete, zone
layout replacement, member assignment and removal, layer create, replace,
delete, and reorder, scene clear, stored-scene replacement, and both effect
apply forms. After a `412`, read `/scene`, rebase the intended edit, and retry
with the new fence. Membership edits also validate their `before` states;
rebuild those states from the current document when rebasing.

`PUT /scenes/{id}` also takes a fence in its body: a stored-scene document read
back echoes `revision` and `run_epoch`, and together they must be current
exactly as `If-Match` must. A document read in another run is refused. No
other body field or query parameter carries a scene fence.

### Retrying a write whose reply was lost

A write whose reply never arrived may still have committed, and a read only
proves it has not committed yet. Send an `Idempotency-Key` on the write and
retry with the same key until an answer arrives:

```http
PUT /api/v1/scene/zones/84b20af9-0700-4b82-8488-88314b87fb5c/layout HTTP/1.1
If-Match: "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:42"
Idempotency-Key: "8e03978e-40d5-43e8-bc93-6894a57f9324"
Content-Type: application/json
```

The key is a client-generated opaque string, typically a UUID: visible ASCII
with no spaces or quotes, at most 255 characters, sent bare or quoted. Keys are
scoped per credential: each environment key, the desktop app's session
credential, and each issued credential has a scope of its own, so two clients
that pick the same key never see each other's answers. Requests that present no
credential at all (security off, or a keyless loopback caller) share one
anonymous scope. These routes honor it:
`PATCH /scene`, `POST /scene/clear`, zone create, patch, and delete, zone
layout replacement, `POST /scene/members/edit`, member assignment and removal,
and layer create, reorder, replace, and delete. The control patch, effect
apply, and stored-scene routes do not. The OpenAPI document lists the header
on exactly the routes that honor it, and every other route ignores it.

- **First request with a key:** applied normally. The daemon finishes it even
  when the client disconnects, then stores the status, headers, and body.
- **Same key, same request:** not applied again. The stored answer comes back
  with `Idempotency-Replayed: true`, including a stored `412`. A repeat that
  arrives while the original is still running waits for it.
- **Same key, different request:** a different method, path, `If-Match`,
  `Content-Type`, or body is refused with `422 idempotency_key_mismatch`. Use a
  new key for a new write.
- **No key:** the request behaves exactly as it always has.

Keys live in memory for one daemon run. The daemon keeps up to the newest 1024
answers and 32 MiB in total, each for at most one hour, and always keeps the
newest answer even when it alone is larger. Past that, a reused key starts a
new write, and an `If-Match` fence still refuses a resend of a write that
landed. A key whose write is still running is never dropped; instead at most
64 keyed writes, holding at most 16 MiB of request bodies, may be in flight at
once. A new key past that answers `503 service_unavailable` without being
recorded, so retrying the same key is safe, and a repeat of a key already in
flight still waits for it. A new `run_epoch` means every key from the old run
is gone.

### Control values never use `If-Match`

A slider would invalidate its own revision on every frame if control writes
were guarded. The control route therefore commits values in arrival order. Its
real layer id is the stale-write fence: a layer replacement removes the old id,
and later writes to it return `404`.

## Zone layout is member placement

`PUT /scene/zones/{zone}/layout` writes the zone-scoped placement override. The
request is compact: each placement names a member and supplies normalized
position, size, rotation, scale, optional orientation, and topology. Membership
itself changes only through the member routes.

The `member` field is the identity returned in the zone's `members` list. A
device-scoped segment name is not unique across devices and cannot identify a
membership on its own.

## Per-zone WebSocket preview

While the user drags a member on the Studio Stage, the editor pushes a
transient preview so the live render reflects the in-progress placement. The
preview is not a REST mutation, does not persist the scene, and does not change
the global spatial layout.

{% <callout type="warning"> %}
The `zone_layout_preview` text command is distinct from the `zone_preview`
binary channel. The command sends an in-progress placement to the daemon. The
binary channel streams rendered preview pixels back to subscribers.
{% </callout> %}

### Pushing and clearing a preview

The editor throttles pushes to one every `75ms` (`PREVIEW_PUSH_INTERVAL_MS`).
The inbound command is keyed by zone id:

```json
{
  "type": "zone_layout_preview",
  "zone_id": "84b20af9-0700-4b82-8488-88314b87fb5c",
  "layout": {
    "id": "preview",
    "name": "Desk",
    "canvas_width": 640,
    "canvas_height": 480,
    "zones": [],
    "version": 1
  }
}
```

`layout` is a whole `SpatialLayout`. Its `zones` array has to list exactly the
outputs the zone has now, each once, so the empty array here suits only a zone
with no devices. The [WebSocket reference](@/api/websocket.md#zone-layout-preview)
says which fields of an entry the daemon takes.

There is no `scene_id`, and the daemon rejects one: a layout is the zone's,
whatever scene is on, so a preview stays through a scene switch. Clear it with:

```json
{
  "type": "zone_layout_preview_clear",
  "zone_id": "84b20af9-0700-4b82-8488-88314b87fb5c"
}
```

The daemon clears a connection's previews when that socket closes, and a zone's
preview when the layout beneath it is saved or changes: a member moves, the zone
is deleted, another named layout is applied. Studio also sends the explicit clear command when a commit lands,
when you switch to another zone tab, and when the editor unmounts.

### The binary preview frame

The rendered `zone_preview` frame still carries both scene and zone UUIDs so a
subscriber can route interleaved frames. The shared codec in
`hypercolor-leptos-ext::ws` owns both layouts:

```text
legacy tag 0x08:
tag u8 | frame u32 | timestamp u32 | scene_id 16B | zone_id 16B |
width u16 | height u16 | format u8 | payload

wide tag 0x0C:
tag u8 | frame u32 | timestamp u32 | scene_id 16B | zone_id 16B |
width u32 | height u32 | format u8 | payload
```

The wide layout is used when either dimension exceeds `u16::MAX`.

## How a structural mutation flows

{% <mermaid> %}
sequenceDiagram
    participant UI as Studio
    participant API as Daemon REST
    participant Bus as Event bus
    participant Other as Other clients

    UI->>API: PATCH /scene/zones/{zone} with If-Match "epoch:42"
    alt run and revision are current
        API->>API: commit scene revision 43
        API-->>UI: 200 with ETag "epoch:43"
        API->>Bus: publish scene event
        Bus-->>Other: refetch live scene
    else run or revision changed
        API-->>UI: 412 with details.current
        UI->>API: GET /scene
        UI->>UI: rebase and retry
    end
{% </mermaid> %}

## Related

- [Studio architecture](@/studio/architecture.md): the client-side contexts
  that drive these calls.
- [REST API](@/api/rest.md): the complete daemon REST surface.
- [WebSocket API](@/api/websocket.md): subscriptions, events, and binary frame
  layouts.
