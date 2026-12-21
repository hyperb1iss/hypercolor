+++
title = "Scenes & snapshots"
description = "Save, activate, and automate lighting for the whole rig or a single zone with scenes, snapshot mode, and start_scene boot restore."
weight = 60
+++

Scenes are Hypercolor's reusable lighting. Your zones, and the devices in them,
belong to the rig and stay the same whatever is on. A scene says what to show in
them: a layer stack, effect controls, brightness, and power for each zone it
covers, plus display faces, an optional named layout, and an optional activation
brightness.

A scene may cover the whole rig or a single zone. Activating it changes the
zones it covers in one operation and leaves every other zone as it is, so a
"Movie Night" that covers only the Theater zone never touches your desk. When
you deactivate it, each of its zones goes back to the scene beneath.

The scene's mutation mode decides whether what you change is saved into it:

- `live` scenes take effect, control, and display-face changes while active.
- `snapshot` scenes keep what they captured. Layer and control edits in a zone
  one owns are refused. Power and brightness still turn, and are forgotten the
  next time the scene is activated. A new effect or color always lands: the
  scene lets go of that zone, and the effect goes into the scene beneath it.

## Turn audio reactions off for one zone

In Studio, open **Zone options** on the zone tab and turn off **React to audio**. The lights stay on. Audio effects in that zone receive silence, including layers scoped to one screen. Other zones keep their own settings. Undo restores the previous choice.

The choice stays with the zone when you switch scenes. New zones and setups saved before 0.11 use the rig's audio. To change the setting through the API, send `{"audio":"none"}` or `{"audio":"rig"}` to `PATCH /api/v1/scene/zones/{zone}`.

## Create or capture a scene

Create a live scene when you want an editable workspace:

```bash
hypercolor scenes create "Gaming Night" --description "Desk and displays"
```

The new scene covers every zone and shows nothing in them yet. Activate it and
build it up through Studio, the REST API, or the normal effect commands. To
cover only some zones, pick **Some zones** in the web UI's
[scene picker](@/studio/scenes.md#create-a-scene), or name them in `zones` when
you create the scene over [REST](@/api/rest.md) or with the MCP `create_scene`
tool.

Two more flags shape what you get. `--mutation-mode <live|snapshot>` sets the
mode described above, defaulting to `live`, so `--mutation-mode snapshot`
creates a scene that rejects runtime rewrites from the moment it exists.
`--enabled <true|false>` decides whether the scene starts enabled, defaulting to
`true`.

Capture the current runtime state when you already have the rig tuned:

```bash
hypercolor scenes snapshot "Ambient Work" \
  --description "Low, cool desk lighting"
```

A snapshot saves what the rig shows as a new snapshot-mode scene: every zone's
layers, controls, brightness, and power, the display faces, and the current
named layout reference. Global output brightness is not captured. Brightness
remains global state, although a scene may explicitly carry
`activation_brightness` for use when it is activated.

`POST /api/v1/scenes/snapshot` also takes `zones`, to save one zone's look and
nothing else:

```json
{ "name": "Movie Night", "zones": ["Theater"] }
```

## List, inspect, and activate scenes

```bash
hypercolor scenes list
hypercolor scenes info "Ambient Work"
hypercolor scenes activate "Ambient Work"
hypercolor scenes active
hypercolor scenes deactivate
hypercolor scenes deactivate "Ambient Work"
```

Names are fuzzy matched when activating or inspecting a scene. Deactivate takes
the active scene off and shows the one beneath it. Name a scene to take that one
off, whether or not it is in front. To take every saved scene off at once, run
`hypercolor scenes activate default`.

Add `--zone` to `activate` or `deactivate` to do it in one zone. The other zones
stay as they are, so a scene that covers the whole rig can be in front in the
Theater and behind another scene at the desk.

In the web UI, the [scene picker](@/studio/scenes.md#the-scene-picker) shows
where each scene is on. **This zone only** puts one on in a single zone, and
**Take off** takes it off the zones you choose.

Scene activation commits the scene switch first. A scene that covers the primary
zone then applies its optional named layout and activation brightness. One that
does not leaves both alone, because they are about the whole rig, and so does
putting a scene on in only some of its zones. The REST response reports the
layout and brightness outcomes separately, so a missing layout or output error
is visible without pretending the committed scene switch rolled back.

## Delete a scene

```bash
hypercolor scenes delete "Ambient Work" --yes
```

The confirmation guard keeps fuzzy matching from deleting an unintended scene.

## Boot restore with `start_scene`

The daemon's `start_scene` setting controls which scene loads on startup:

```toml
[daemon]
start_scene = "last"
```

- `"last"` restores the scene active at shutdown.
- `"default"` starts in the auto-managed Default scene.
- Any other non-empty value selects a saved scene by name or id.
- An empty string starts without selecting a saved scene.

The CLI's global `--profile` flag is unrelated. It selects a daemon connection
profile from `cli.toml`, so scripts can switch between local and remote
Hypercolor instances. Lighting state is stored only as scenes.

## Preview a look across rooms

Say you want to dim the Studio and turn the Theater walls violet. Put this
recipe in `dusk.json`. Use the exact names or IDs of your zones.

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

```bash
hypercolor scenes compose dusk.json
hypercolor scenes compose dusk.json --save
hypercolor scenes activate Dusk
hypercolor scenes deactivate Dusk
```

The first command shows the zones and levels. The second saves a snapshot.
The lights change only on activation. Taking Dusk off by name leaves a newer
scene in place. If the master is paused, it stays paused.

Each zone takes at most one of `role`, `color` (RGB hex), or `effect` (an exact
name or ID). Without one, the zone keeps its current layers. A replacement
leaves layers scoped to individual outputs in place. Brightness runs from 0 to
100. Omitting `enabled` keeps the zone's current power setting.

Agents can send the recipe to [compose_scene](@/agents/tools-reference.md#compose-scene)
or `POST /api/v1/scenes/compose`. To save the preview, send the same recipe
with `preview: false` and copy both `run_epoch` and `revision` from the response.
If the scene changed, preview again. Activate the returned `scene_id` separately.

## Include Home Assistant lights

For a room with both a Hypercolor zone and ordinary lamps, assign the zone
light to its Home Assistant area and label each lamp by role. Give each bulb
one controller. Label a native copy of a Hypercolor light `hypercolor_owned`
and reserve `role_path` for passage lights you want left alone.

Try this in Home Assistant's action editor with your own area ID.

```yaml
action: hypercolor.apply_look
data:
  look: ember
  area_id: [studio]
  mode: mixed
  preview: true
```

Check the target list before setting `preview` to `false`. For a temporary
look, add `remember_as: dinner` and `restore_after: 1800`. After 30 minutes
Home Assistant restores lights it could track that nobody changed in the
meantime. A restart clears timers and saved states. Save a Hypercolor scene
for layered effects or custom controls.

The [Home Assistant integration](https://github.com/hyperb1iss/hypercolor-hass)
includes the role list and example scripts for Assist. For an always-on setup,
run a [daemon](@/guide/docker.md) on a host that stays awake and connect it
alongside your desktop in Home Assistant. Put each controller on one host.
Home Assistant can select zones from both by area or floor.

## External automation

Hypercolor does not include a scheduler or trigger engine. An external system
owns time, solar, presence, or webhook conditions and activates a scene when
they match:

```bash
hypercolor scenes activate "Evening"
```

The same action is available through `POST /api/v1/scenes/{id}/activate` and the
MCP `activate_scene` tool. The MCP `setup_automation` prompt helps prepare a
reusable scene and explains this external activation boundary.

## REST routes

The scene collection exposes these operations:

```text
GET    /api/v1/scenes
POST   /api/v1/scenes
POST   /api/v1/scenes/snapshot
POST   /api/v1/scenes/compose
GET    /api/v1/scenes/{id}
PUT    /api/v1/scenes/{id}
DELETE /api/v1/scenes/{id}
POST   /api/v1/scenes/{id}/activate
```

`PUT` replaces a complete stored scene document. Fine-grained edits target the
live tree under `/api/v1/scene`.

## Upgrading from 0.10 or earlier

Scenes used to carry their own copies of your zones, and the copies could
differ. On the first start after the upgrade, Hypercolor gives the rig one set
of zones and fits every scene to it. What was on stays on, with the same
lights, effects, and brightness.

The zones come from the scene that was on. If that scene kept every light in one
zone and another scene divides them, the divided zones are used instead, so you
don't lose them. A zone of another scene that matches none of these is dropped
from that scene, and the daemon log names it.

The files from before the upgrade are kept beside the new ones:

| File | Copy |
| --- | --- |
| `scenes.json` in the data directory | `scenes.json.pre-durable-zones.bak` |
| `runtime-state.json` in the state directory | `runtime-state.json.pre-durable-zones.bak` |

Release 0.10 cannot read the new files and refuses to start with them. To go
back to it, stop the daemon and put **both** copies back under their original
names. Scene and zone changes made since the upgrade are not in them.

## Legacy profile import

On the first startup after upgrading, Hypercolor imports legacy
`profiles.json` entries into scenes. The import preserves effect controls,
display faces, layout references, descriptions, and saved brightness behavior.
The source file is retired only after the converted scenes are durably written.

## See also

- [Configuration](@/guide/configuration.md) for the full `[daemon]` reference
- [CLI reference](@/api/cli.md) for every `scenes` flag
- [REST API](@/api/rest.md) for complete scene documents and revision handling
- [Agent workflows](@/agents/workflows.md) for MCP and CLI automation patterns
