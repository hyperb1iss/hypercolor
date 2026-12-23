+++
title = "Scenes & snapshots"
description = "Save a look, put it on across the rig or in one zone, stack several scenes, take them off again, and drive scenes from Home Assistant, cron, or REST."
weight = 60
+++

A **scene** is a saved look. A **zone** is a part of your rig: some of your lights, with their own canvas. Zones belong to the rig, so they stay the same whichever scene is on. A scene says what to show in the zones it covers: the layers and their controls, the zone's brightness, and whether the zone is on.

This page covers saving, stacking, and automating scenes, mostly from the command line. For the same jobs in the web UI, see [Scenes in Studio](@/studio/scenes.md). To divide your rig into zones, see [Zones](@/studio/zones.md).

## How scenes and zones fit together

A new rig has one zone, **Main**, which holds the lights you add to it. A scene then covers the whole rig, and switching scenes changes everything.

Once you have more zones, a scene can cover all of them or only some:

- **Putting a scene on changes the zones it covers.** Every other zone keeps what it was showing. A "Movie Night" that covers only the Theater zone never touches your desk.
- **Several scenes can be on at once.** "Movie Night" can be on in Theater while "Deep Work" is on at the desk.
- **Where two scenes cover the same zone, one is on top.** That is the one you put on last. The other is still on underneath.
- **Taking a scene off uncovers what is beneath it.** Each of its zones goes back to the next scene that covers it.
- **The Default scene is under everything.** It covers every zone and is always on, so a zone with no saved scene shows whatever you left in Default.

Here is a rig with two zones as scenes come and go:

| You do this | Desk shows | Theater shows |
|---|---|---|
| Nothing yet | Default | Default |
| Activate "Deep Work" (covers both) | Deep Work | Deep Work |
| Activate "Movie Night" (covers Theater) | Deep Work | Movie Night |
| Deactivate "Movie Night" | Deep Work | Deep Work |
| Activate `default` | Default | Default |

{% <callout type="info"> %}
Scenes also have a priority. Every scene you create gets the same one, so the most recent wins. A scene given a higher priority through the REST API stays on top of the others, and activating Default does not take it off.
{% </callout> %}

## Save a scene

### Capture what you see

When the lights look right, save them:

```bash
hypercolor scenes snapshot "Ambient Work" --description "Low, cool desk lighting"
```

A snapshot saves every zone's layers, controls, brightness, and power. If it includes the Main zone, it also saves the faces on your screens and which layout was active. The rig's global brightness is not part of it.

To save one zone's look and nothing else, name the zone. Repeat `--zone` for more:

```bash
hypercolor scenes snapshot "Movie Night" --zone Theater
```

### Start from an empty scene

```bash
hypercolor scenes create "Gaming Night" --description "Desk and displays"
hypercolor scenes create "Desk Focus" --zone Desk
```

A new scene shows nothing until you fill it. Activate it, then choose effects in Studio, in the terminal UI, or with `hypercolor effects activate`. What you change is saved as you go.

### Design a look without touching the lights

Say you want the Studio dimmer and the Theater violet, but not yet. Describe it in a file called
`dusk.json`, with the names or IDs of your own zones:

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
hypercolor scenes compose dusk.json           # show what it would do
hypercolor scenes compose dusk.json --save    # save it as a locked scene
hypercolor scenes activate "Dusk"             # now the lights change
```

Each zone takes at most one of `color` (such as `#6935cf`), `effect` (its complete name or ID), or
`role`, which is a name from `palette`. Without one, the zone keeps the layers it shows now.
`brightness` runs from 0 to 100, and a zone keeps its power unless you set `enabled`. The name
must not belong to another scene.

### Live and snapshot scenes

A scene's mode decides whether your changes are saved into it:

- A **live** scene is editable. While it is on, the effects, controls, brightness, and faces you change in its zones become part of it. `scenes create` makes live scenes.
- A **snapshot** scene is locked and keeps what you captured. `scenes snapshot` makes these, and so does `scenes create --mutation-mode snapshot`.

In a zone that shows a snapshot scene, layer and control edits are refused. Power and brightness still work, and the next activation forgets them. Choosing a new effect always works: the locked scene comes off that zone, unchanged, and the effect plays in the scene beneath.

## Put scenes on and take them off

```bash
hypercolor scenes list                        # every saved scene
hypercolor scenes info "Ambient Work"         # one scene's details
hypercolor scenes activate "Ambient Work"     # put it on in every zone it covers
hypercolor scenes active                      # the scene on top
hypercolor scenes deactivate                  # take the top scene off
hypercolor scenes deactivate "Ambient Work"   # take this one off, on top or not
hypercolor scenes activate default            # back to Default everywhere
```

You can use a scene's name or its ID. Upper and lower case don't matter, but the name has to be complete. If two scenes share a name, use the ID.

New scenes fade in over one second. Use `--transition` to choose the length in milliseconds, with `0` for an instant switch:

```bash
hypercolor scenes activate "Evening" --transition 5000
```

### One zone at a time

Add `--zone` to put a scene on, or take it off, in some of its zones:

```bash
hypercolor scenes activate "Deep Work" --zone Desk
hypercolor scenes deactivate --zone Theater
hypercolor scenes activate default --zone Desk
```

- The first command puts "Deep Work" on at the desk, even though it covers the whole rig. A scene can only go on in zones it covers.
- The second takes off whichever scene Theater is showing. Name a scene as well to take off that one.
- The third returns only the desk to Default.

Zone names work like scene names: complete, in any case. `hypercolor zones list` prints yours.

In the web UI, the scene picker shows where each scene is on. **This zone only** puts a scene on in the zone you have selected, and **Take off** asks which zones to take it off.

{{< img path="img/ui/ui-scenes.webp" alt="The scene picker open in the web UI, listing Default and the saved scenes with a check on what is on" />}}

### Scenes with a layout or a brightness

A scene can carry a named layout, and through the REST API a global brightness, to apply when it goes on. Both affect the whole rig, so they apply only when you activate all of the scene and it is on top in the Main zone. If the layout has since been deleted, the scene still goes on, and the REST response says what happened to the layout and the brightness separately.

## Change one zone without a scene

Zones have their own power, brightness, and audio, so not every change needs a new scene:

```bash
hypercolor zones off Theater
hypercolor zones on Theater
hypercolor zones set Desk --brightness 40
hypercolor effects activate borealis --zone Desk
```

Switching a zone off keeps its effect ready for when you switch it back on. Power and brightness belong to the scene the zone is showing, so they change when you switch scenes.

### Turn audio reactions off for one zone

In Studio, open **Zone options** on the zone's tab and turn off **React to audio**. The lights stay on, and audio effects in that zone hear silence. This choice belongs to the zone, so it stays the same when you switch scenes.

Through the API, send `{"audio":"none"}` or `{"audio":"rig"}` to `PATCH /api/v1/scene/zones/{zone}`.

## Delete a scene

```bash
hypercolor scenes delete "Ambient Work" --yes
```

Without `--yes`, the command only reminds you to add it. If the scene is on, its zones go back to what is beneath. Your zones and devices are not touched.

## Choose what comes on at startup

`start_scene` in the [configuration file](@/guide/configuration.md) decides what the daemon shows when it starts:

```toml
[daemon]
start_scene = "last"
```

| Value | What happens |
|---|---|
| `"last"` | Everything that was on at shutdown comes back, in every zone. This is the default. |
| `"default"` | The rig starts in the Default scene. |
| A scene's name or ID | That scene is activated. |

## Switch scenes automatically

Hypercolor has no timer or rules of its own for switching scenes. Another program decides when, and tells Hypercolor which scene to put on.

**Home Assistant.** The [Hypercolor integration](https://github.com/hyperb1iss/hypercolor-hass) makes each saved scene a scene entity, so any automation can turn one on at sunset, when you arrive, or when a film starts.

**cron.** Run the CLI at a fixed time. Cron has a short `PATH`, so use the full path that `command -v hypercolor` prints:

```text
30 19 * * *  /usr/bin/hypercolor scenes activate "Evening"
0  23 * * *  /usr/bin/hypercolor scenes activate "Night" --transition 10000
```

A systemd timer does the same job by running that command from a oneshot service.

**Scripts and other tools.** Call the REST API:

```bash
curl -X POST http://localhost:9420/api/v1/scenes/Evening/activate

curl -X POST http://localhost:9420/api/v1/scenes/Evening/activate \
  -H 'Content-Type: application/json' \
  -d '{"zones": ["Desk"], "transition_ms": 3000}'
```

An AI assistant can do it too, with the MCP `activate_scene` tool. See [Agent workflows](@/agents/workflows.md).

If a script should keep working after you rename a zone or a scene, give it the ID instead of the name.

## Include Home Assistant lights

A room often has a Hypercolor zone and a few ordinary lamps. With version 0.12 of the [Home Assistant integration](https://github.com/hyperb1iss/hypercolor-hass) and Hypercolor 0.12, one Home Assistant action can light them together.

1. Assign each Hypercolor zone's light to its Home Assistant area.
2. Label each ordinary lamp with its role: `role_key`, `role_fill`, `role_accent`, `role_back`, or `role_spark`. Lamps without a role are left alone, and so is anything labeled `role_path`.
3. If a lamp shows up twice because Hypercolor drives it too, label Home Assistant's own copy `hypercolor_owned`, so only one of them controls it.

Then preview a look in Home Assistant's action editor, using your own area ID:

```yaml
action: hypercolor.apply_look
data:
  look: ember
  area_id: [studio]
  mode: mixed
  preview: true
```

Nothing changes yet. The response lists each light with what would happen to it, and the reason for any it would skip. When the list is right, set `preview` to `false` to apply the look.

For a temporary look, add `remember_as: dinner` and `restore_after: 1800` before you apply it, because undo goes back to the lighting from just before that call. After 30 minutes Home Assistant puts it back, except on lights somebody has changed since. `hypercolor.restore_look` with `name: dinner` does it sooner. Restarting Home Assistant forgets the timer and the name, so save a Hypercolor scene for anything you want to keep.

The [integration's README](https://github.com/hyperb1iss/hypercolor-hass#coordinate-the-lights-in-several-rooms) covers every role and option, and has example scripts that let Assist do the same.

## REST routes

Saved scenes live under `/scenes`. What is on now, across every scene, is `/scene`.

```text
GET    /api/v1/scenes                    list saved scenes, with the zones each covers and is on in
POST   /api/v1/scenes                    create a scene
POST   /api/v1/scenes/snapshot           save what the zones show
POST   /api/v1/scenes/compose            preview or save a look for several zones
GET    /api/v1/scenes/{id}               read one scene
PUT    /api/v1/scenes/{id}               replace one scene
DELETE /api/v1/scenes/{id}               delete a scene
POST   /api/v1/scenes/{id}/activate      put a scene on
GET    /api/v1/scene                     read what is on now
POST   /api/v1/scene/deactivate          take a scene off
```

Create, snapshot, activate, and deactivate all accept `zones`, a list of zone names or IDs. To change what a zone is (its name, color, devices, or canvas), use the zone routes under `/api/v1/scene/zones`. The [REST reference](@/api/rest.md) has every field.

## Upgrading from 0.10 or earlier

Scenes used to carry their own copies of your zones. The first start after the upgrade gives the rig one set of zones and fits every scene to it. What was on stays on, with the same lights, effects, and brightness.

The zones come from the scene that was on. If that scene kept every light in one zone and another scene divides them, the divided zones are used instead. A zone of another scene that matches none of these is dropped from that scene, and the daemon log names it.

Release 0.10 can't start with the new files. Hypercolor keeps a copy of the old ones, and [Go back to 0.10](@/guide/installation.md#go-back-to-0-10) has the steps to put them back.

If you still have a `profiles.json` from an older release, the first start turns its profiles into scenes.

## See also

- [Scenes in Studio](@/studio/scenes.md) and [Zones](@/studio/zones.md) for the web UI
- [CLI reference](@/api/cli.md) for every `scenes` and `zones` flag
- [Configuration](@/guide/configuration.md) for the rest of the `[daemon]` settings
