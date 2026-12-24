# Zones and scenes in depth

## Who decides what a zone shows

Scenes stack. A zone shows the topmost scene that covers it: a higher `priority` wins, and
among equals the one put on last. Default covers every zone and is always at the bottom, so
taking scenes off always lands somewhere.

- Putting a scene on changes the zones it covers and leaves the others alone. With `zones`
  (or `--zone`) it changes only the ones you name, which must be zones it covers.
- Taking a scene off uncovers whatever is beneath, zone by zone. Always name the scene. A
  bare `scenes deactivate` takes off whichever is on top, which may not be yours.
- `hypercolor scenes activate default --zone Desk` returns one zone to Default. Without the
  zone it does that to the whole rig.
- Zone power and brightness belong to the scene the zone is showing, so they change when the
  scene does. Whether a zone reacts to audio belongs to the zone and stays.

Read `scene.{id,name,mutation_mode}` on each zone (`hypercolor zones list -j`, or
`get_status` over MCP) before you edit.

## Live and locked scenes

| The zone shows a scene that is | Edit layers or controls | New effect or color | Power and brightness |
|---|---|---|---|
| `live` | Saved into the scene as you go | Saved into the scene | Saved into the scene |
| `snapshot` | Refused with a conflict | Takes that scene off the zone, unchanged, and plays in the first one beneath that is not locked | Works, forgotten at the next activation |

`scenes snapshot` makes locked scenes, `scenes create` makes live ones. To build a look meant
to stay fixed, tune it live and then snapshot it.

A snapshot holds each zone's layers, controls, brightness, and power. With the primary zone
included it also holds the faces on the screens and which layout was active. Global brightness
is never part of it.

## Layers

A zone holds a stack, bottom to top. `set_effect` and `effects activate` replace the layers
that cover the whole zone and leave the ones limited to part of it on top. To put something
over what is there, or on one device only:

```json
{ "effect": "Audio Pulse", "zone": "Desk", "outputs": ["Keyboard"], "blend": "screen", "opacity": 0.6 }
```

That is `add_layer`. `outputs` names lights inside the zone: a device for all of it, or one
output of a controller such as a single fan channel. Every call adds another layer, so do not
retry it blindly after a timeout; read `GET /scene` first. Remove one with
`DELETE /scene/zones/{zone}/layers/{layer}`.

`hypercolor effects patch` cannot reach a layer that covers only part of a zone. Use
`adjust_controls` with the layer ID.

## Zones themselves

Changing how the rig is divided holds under every scene, so ask before doing it. MCP and the
CLI cannot create, delete, or fill zones. Studio in the web UI is the comfortable way; over
REST:

| Job | Request |
|---|---|
| Create | `POST /scene/zones` `{"name":"Shelf"}`. It starts empty |
| Put a device in it | `POST /scene/zones/{zone}/members` `{"device_id":"<layout_device_id>","segments":[]}`. An output is in one zone at a time, so this takes it out of the old one |
| Rename, dim, switch | `PATCH /scene/zones/{zone}`, or `hypercolor zones set Shelf --name Bookcase --brightness 60` |
| Stop it reacting to sound | `PATCH /scene/zones/{zone}` `{"audio":"none"}`, and `"rig"` to undo |
| Delete | `DELETE /scene/zones/{zone}`. Its devices end up in no zone, and dark |

`layout_device_id` comes from `GET /devices`. Leave `segments` empty only for a device with one
segment. For a controller, name each one, or the daemon refuses and lists them for you in the
error's `details.segments`. The primary zone cannot be deleted.

A newly discovered device lands in no zone unless the active layout already places it, and it
stays dark until someone assigns it. Most devices are not even connected before that and are
listed as `known`. That is the most common reason a "working" device shows nothing.

## Screens

A screen's picture is its face, set with `set_display_face`. With `scope: "scene"` the face
belongs to the active scene; without it, the face is the screen's own and shows whenever no
scene says otherwise. `clear: true` removes the one on that scope. Faces are effects in the
`display` category and the lighting tools refuse them. `GET /displays/{id}/frame` returns what
the screen is showing.
