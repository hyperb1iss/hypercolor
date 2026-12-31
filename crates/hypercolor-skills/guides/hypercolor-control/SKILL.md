---
name: hypercolor-control
description: >-
  Control RGB lighting through a running Hypercolor daemon, over its MCP tools, the
  `hypercolor` CLI, or REST. Use it whenever someone wants something done to their lights:
  "turn off the lights", "make my keyboard blue", "dim the case", "something calm for
  tonight", "party mode", "only the desk", "put it back how it was", "save this look", "switch
  to Movie Night", "put a clock on my AIO screen", "turn it red when the build fails", "dim
  at 11pm". Use it too when lights misbehave: a dark or missing device, wrong colors, stutter
  or low fps, no reaction to music, keys, or the screen. Covers effects, colors, brightness,
  power, zones, layers, scenes, screens (LCD faces), presets, devices, diagnosis, and undoing
  a change. For writing a new effect use effect-livecoding; for mapping a PC build use
  rig-setup.
---

# Hypercolor control

These are somebody's real lights, and they are looking at them. Read what is on, change the
smallest thing that does the job, look at the result, and leave a way back.

## Pick a surface

| Use | When |
|---|---|
| **MCP tools**, such as `set_effect` | They are connected. Typed, and the only surface that hands you images directly |
| **`hypercolor` CLI** | You have a shell. Also needed for what MCP lacks: deleting scenes, layouts, pairing, config, the service |
| **REST** on `http://localhost:9420/api/v1` | You have HTTP and nothing else, or the CLI is not on `PATH` |

**Check that they reach the same rig before you mix them.** MCP talks to the address it was
registered with, the CLI to its saved profile, and REST to the URL you type, and those can be
different machines. Every rig has its own zone IDs, so compare the ones in `get_status`,
`hypercolor zones list -j`, and `GET /scene/zones`. If they differ, use one surface only.

`references/surfaces.md` has JSON shapes, REST equivalents, where the CLI binary hides on
Windows and macOS, API keys, remote daemons, and how to turn MCP on.

`bunx hypercolor` is a different program: the effect authoring tool of an SDK workspace.

## The loop

1. **Read.** `get_status`, or `hypercolor status` and `hypercolor zones list`. Note each
   zone's name, power, brightness, effect, and which scene it shows.
2. **Pick a way back** before you replace anything (below).
3. **Change one thing, once.** Search the catalog, choose, apply. Do not audition five
   effects on lights someone is sitting next to.
4. **Look.** `capture_canvas`, or `hypercolor effects capture -o look.png` and view the file.
   Then read the state back.
5. **Say what changed** and the command that undoes it.

## What you are changing

- A **zone** is a part of the rig with its own effect, brightness, and power. Zones belong to
  the rig and stay the same under every scene. The one with role `primary` always exists.
- A **scene** is a saved look for some or all zones. Several can be on at once, and each zone
  shows the topmost scene that covers it. **Default** lies under everything.
- A **layer** is one effect (or image, or screen capture) in a zone's stack.
- A **face** is what a screen such as a pump LCD shows. Screens are not lighting zones.

There is no single "current effect" once a rig has several zones. "Make the theater blue" is
one zone; "turn the lights off" is the rig. When a request could be either, the zone list
usually settles it.

**What happens when you leave the zone out differs by action.** Effects, colors, `patch`, and
`reset` go to the primary zone. Brightness, power, `clear_zone`, and `effects stop` cover the
whole rig: `clear_zone` without a `zone` empties **every** lighting zone and stops output.

## Common requests

Leave out the zone for the default described above. CLI commands start with `hypercolor`.

| Ask | MCP | CLI |
|---|---|---|
| Lights off, keep the look | `set_output_power {state:"paused"}` | `effects pause` |
| Back on | `set_output_power {state:"running"}` | `effects resume` |
| One zone off or on | `set_output_power {state, zone}` | `zones off Desk`, `zones on Desk` |
| Dim | `set_brightness {brightness:40, zone?}` | `brightness set 40 [--zone Desk]` |
| A plain color | `set_color {color:"dodgerblue", zone?}` | `effects activate "Solid Color" --param color=#1e90ff [--zone Desk]` |
| Find an effect | `list_effects {query, category, audio_reactive}` | `effects list --search wave`, `effects list --category ambient`, `effects list --audio` |
| Apply an effect | `set_effect {query:"Borealis", zone?, controls?}` | `effects activate borealis --param speed=3 [--zone Desk]` |
| Tune it | `adjust_controls {zone, layer, values}` | `effects patch --param speed=2 [--zone Desk]` |
| Add on top, keep the rest | `add_layer {effect, zone?, outputs?, blend?, opacity?}` | none; use MCP or REST |
| Put a scene on | `activate_scene {name, zones?}` | `scenes activate "Movie Night" [--zone Theater]` |
| Take that scene off | `deactivate_scene {name, zones?}` | `scenes deactivate "Movie Night"` |
| Save the current look | `snapshot_scene {name, zones?}` | `scenes snapshot "Evening" [--zone Desk]` |
| Prepare a look for several zones, lights untouched | `compose_scene {name, zones, palette?}` | `scenes compose look.json [--save]` |
| Put a face on a screen | `set_display_face {device, effect_id}` | none; use MCP, REST, or Studio |

Read a control's real range before you set it: `list_effects {query:"Borealis",
include:["controls","presets"]}` over MCP, or `effects info borealis -j`. Without `include`,
`list_effects` returns only names, descriptions, categories, and tags. Ranges are per effect. One
`speed` runs 1 to 10, another 0 to 100, so avoid the CLI's `--speed` and `--intensity` shorthands
and pass `--param`.

The same two calls return the effect's **presets**, which are looks its author tuned and
often the quickest good answer. Pass a preset's `controls` to `set_effect` as plain values, or
apply it with `POST /api/v1/effects/{effect}/presets/{preset}/apply`, a JSON content type, and
`{"zone":"<zone ID>"}`. The preset and the zone are IDs here; a name is refused.

## Leave a way back

`set_effect` and `set_color` replace whole-zone layers, keeping scoped overlays.
`clear_zone` also clears scoped lighting layers. Worse, when the zone shows a saved scene whose `mutation_mode` is `live`, your edit
is **saved into that scene**. Choose one of these first.

**Trying something out: work in a scene of your own.** Everything beneath stays untouched, as
long as your scene really is the one on top. Another scene can have a higher priority, and then
your activation succeeds, changes nothing, and your next edit lands in **their** scene. So look
before you edit:

```bash
hypercolor scenes create "Agent preview" --zone Desk -j | jq -r .id    # note this ID
hypercolor scenes activate <scene-id> --transition 0
hypercolor zones list -j | jq -r '.items[] | select(.name == "Desk") | .scene.id'
```

Go on only if the last command prints your ID. If it doesn't, delete your scene and ask.

```bash
hypercolor effects activate borealis --zone Desk
# they say no thanks: the zone goes back to exactly what it showed
hypercolor scenes delete <scene-id> --yes
```

A paused rig stays paused, because you named the zone. Your effect is ready but dark, and
resuming lights **every** zone that is on, so ask first.

Name the zones. A scene that covers every zone also covers the ones you never fill, and
those go dark. If they love it, leave the scene on: it is already saved.

**Changing the look for good: take a snapshot first.**

```bash
hypercolor scenes snapshot "Before tonight" --zone Desk -j | jq -r .id    # note this ID
hypercolor effects activate borealis --zone Desk
# undo
hypercolor scenes activate <snapshot-id> --zone Desk
```

The snapshot goes on top as a locked scene and brings the look back. If the zone was showing a
saved `live` scene, that scene keeps your change underneath, so use a scene of your own when it
must stay as it was.

**Always use the ID you noted.** Two scenes can have the same name, and then the name finds
neither.

**Only MCP, no shell.** The same two recipes work:

- For a live copy, use `compose_scene` with `mutation_mode:"live"` and `zones:[{zone:"Desk"}]`.
  Include `effect` on the zone to swap the base before activation. Save as below, activate by
  ID and check `get_status` before editing. Undo with `deactivate_scene {name:"<scene-id>"}`.
  To discard the copy, pass its private `cleanup_token` to `cleanup` before daemon restart.
- Snapshot: `snapshot_scene {name, zones:["Desk"]}` returns the ID to activate later.

**Nobody should see you work.** `compose_scene` describes a look for each zone and previews it
without changing a light. Check the zones it lists, then repeat the call with `preview:false` and
the preview's `revision` and `run_epoch`. The default is a locked scene. Activate it by `scene_id`.

- `activate_scene {name:"Default"}` without `zones` takes **every** saved scene off the rig,
  including ones the owner put on. It is not an undo for your change.
- Global brightness and global power belong to no scene. Write the old value down.
- Delete only scenes you made. Ask before deleting, overwriting, or stopping anything else.

## Things that surprise agents

- **Names.** Zones and scenes need the complete name, in any case. Effects do too, though
  spaces and punctuation don't matter (`bubble-garden` is Bubble Garden). MCP is looser: effects
  (except in `compose_scene`), layers, and devices also match a unique part of a name. Zones do so only in `add_layer`,
  `adjust_controls`, and `clear_zone`, and scenes only in `activate_scene`. Store IDs in anything
  automated.
- **Applying an effect turns lights on.** `set_effect`, `set_color`, and `effects activate`
  switch the zone on. Leave the zone out and they also resume a paused rig, every zone of it.
  Pass `enabled:false` over MCP to prepare a zone while it stays off.
- **Re-applying resets.** Tune a running effect with a control patch. Applying it again puts
  every control back to its default.
- **`effects stop` is not `pause`.** Stop clears the layers. Pause keeps them.
- **`adjust_controls` wants tagged values**: `{"speed": {"kind":"float","value":2}}`.
  `set_effect` and `add_layer` want plain ones: `{"speed": 2}`. Details in
  `references/surfaces.md`.
- **A locked scene** (`mutation_mode: "snapshot"`) refuses layer and control edits. Choosing a
  new effect works, and takes that scene off the zone, with any locked ones right beneath it.
- **Brightness multiplies.** A zone at 20% under a global 50% is close to dark. MCP and CLI
  arguments use 0 to 100; REST bodies and CLI JSON use 0.0 to 1.0.
- **On a rig with several zones, `capture_canvas` is a composite**: each zone is drawn only
  where its lights sit in the layout. For one zone's whole picture, pass `zone` or save
  `GET /api/v1/scene/zones/{zone}/frame?width=320` to a file and view that. Both show the
  image before LED sampling and brightness. `capture_leds {device}` shows queued RGB values
  after those steps. Neither proves a device lit up.

## Schedules and triggers

Hypercolor has no scheduler. Save the look as a scene, then have something else put it on: a
cron job, a systemd timer, a Task Scheduler task, a Home Assistant automation, or a hook in
the owner's build script. `references/automation.md` has a working recipe for each.

## When something is wrong

Diagnose before you change anything. Start with `diagnose` or `hypercolor diagnose`, then
follow the symptom in `references/troubleshooting.md`: dark rig, dark zone, dark device,
missing device, wrong colors, stutter, no reaction to audio, keys, or screen, a crashed
effect, and "who changed my lights".

## References

- `references/surfaces.md`: MCP selectors, control value forms, errors, CLI JSON shapes, REST
  routes, authentication, remote daemons, enabling MCP
- `references/zones-and-scenes.md`: partial scenes, layers on part of a zone, scene modes,
  creating zones and moving devices between them
- `references/automation.md`: schedulers and build hooks
- `references/troubleshooting.md`: symptoms to causes, with the telemetry to read
