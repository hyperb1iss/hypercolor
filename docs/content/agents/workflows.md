+++
title = "Agent workflows"
description = "Complete exchanges to learn from: change one zone and put it back, build a scene for part of the rig, write an effect live, ship one from an SDK workspace, and diagnose a dark or slow device."
weight = 15
+++

Each workflow starts with something you might say, then shows the calls an agent makes and what comes back. Use them to see what is possible, or to check that your agent works sensibly. They use [MCP tools](@/agents/tools-reference.md), with the [command line](@/agents/cli-scripting.md) beside them where it differs. Answers are shortened, and the IDs are made up.

A good agent follows the same order every time: look at the current state, make sure it can go back, change one thing, and look at the result. If yours skips a step, install the [skills](@/agents/skills.md), which teach it.

## Workflow A: change one zone

> Something slow and cold on the desk, please. Leave everything else alone.

**1. Look first.** `get_status`, or the `hypercolor://zones` resource, tells the agent the zone names and what each one shows:

```json
{
  "zones": [
    {
      "id": "01a24a7f-3c5e-7b10-9d42-6f0a1b2c3d4e",
      "name": "Desk",
      "role": "primary",
      "enabled": true,
      "brightness": 100,
      "effect": { "name": "Hyperspace" },
      "scene": { "id": "01a24f2e-05b4-7449-819b-822b9d2393e4", "name": "Deep Work", "mutation_mode": "live" }
    },
    { "name": "Theater", "role": "custom", "effect": { "name": "Lava Lamp" } }
  ]
}
```

The desk shows "Deep Work", and that scene is `live`. An effect applied now would be saved into it. That is what you want when you are editing the scene, and not what you want when you are only trying something out.

**2. Make room to try things.** So the agent works in a scene of its own, which covers only the desk:

```json
// create_scene
{ "name": "Agent preview", "zones": ["Desk"] }
// activate_scene
{ "name": "Agent preview", "transition_ms": 0 }
```

Then it reads the zones again. The desk should now show "Agent preview". If it still shows another scene, that one has a higher priority, and the agent should stop and ask, because its next change would be saved there.

**3. Find something that fits**, with the controls it offers:

```json
// list_effects
{ "query": "northern lights", "include": ["controls"], "limit": 5 }
```

```json
{
  "effects": [
    {
      "name": "Borealis",
      "category": "scenic",
      "controls": [
        { "id": "speed", "kind": "number", "min": 1, "max": 10 },
        { "id": "palette", "kind": "combobox", "labels": ["Cyberpunk", "Fire", "Ice", "Northern Lights"] }
      ]
    }
  ],
  "total": 1,
  "has_more": false
}
```

**4. Apply it once**, with the zone's complete name:

```json
// set_effect
{ "query": "Borealis", "zone": "Desk", "controls": { "speed": 2, "palette": "Ice" } }
```

If the whole rig is paused, it stays paused, because the agent named a zone. The answer then has `"global_state": "paused"`, and the desk is dark until you resume. The agent should ask first, since that lights every zone that is on.

**5. Look at it.** `capture_canvas` returns a picture that the agent can judge by itself:

```json
// capture_canvas
{ "frames": 3, "interval_ms": 400 }
```

**6. Tune the same layer.** "A little slower" is a change to the running effect. Applying it again would restart it and reset its other controls. The layer ID was in the answer to `set_effect`:

```json
// adjust_controls
{
  "zone": "Desk",
  "layer": "01a24f31-7b9d-7c02-8e55-1f2a3b4c5d6e",
  "values": { "speed": { "kind": "float", "value": 1 } }
}
```

### Put it back

> Hm, no. Go back to what I had.

The agent takes its own scene off, by the ID that `create_scene` returned, and the desk shows "Deep Work" again, unchanged:

```json
// deactivate_scene
{ "name": "<scene-id>" }
```

MCP cannot delete a scene, so "Agent preview" stays in your scene list, and a good agent tells you. With the command line, one step does both:

```bash
hypercolor scenes delete <scene-id> --yes
```

It should never activate `Default` without `zones` to undo something. That takes every saved scene off your whole rig.

## Workflow B: a scene for part of the rig

> Make a movie scene for the TV zone, dim and blue, and turn it on every evening at eight.

**1. Create a live scene for that zone and put it on.** `create_scene` with `"zones": ["Theater"]`, then `activate_scene`. The rest of the rig does not change.

**2. Fill it.** While the scene is on, everything the agent changes in the zone is saved into it:

```json
// set_effect
{ "query": "Deep Current", "zone": "Theater" }
// set_brightness
{ "brightness": 25, "zone": "Theater" }
```

**3. Take it off again**, now that it is saved: `deactivate_scene` with the scene's ID, or `hypercolor scenes deactivate "Movie Night"`.

**4. Schedule it.** Hypercolor has no timer, so the agent writes a cron job, a systemd timer, a scheduled task, or a Home Assistant automation that runs one command:

```bash
hypercolor scenes activate "Movie Night" --transition 5000
```

[Lights on a schedule](@/agents/cli-scripting.md#lights-on-a-schedule) has each of them, ready to copy. An assistant without a terminal can prepare the scene, but you have to set up the schedule yourself.

There are two shorter ways to steps 1 to 3. Both make a locked scene, so nobody changes it by accident:

- **You already like what your lights show.** Save it with `snapshot_scene` and `"zones": ["Theater"]`, or `hypercolor scenes snapshot "Movie Night" --zone Theater`.
- **The lights should not change while the agent works**, because someone is using them. [`compose_scene`](@/agents/tools-reference.md#compose-scene) describes the look for each zone, shows what it would do, and saves it without putting it on.

## Workflow C: write an effect live

> Write me an effect: slow embers rising from the bottom, with a control for how many.

The agent writes one HTML page and improves it while your lights run it. It needs no project folder and no build. The [`effect-livecoding`](@/agents/skills.md) skill covers this in depth, including what looks good on LEDs.

**1. Install the page.** It needs a `<title>`, a `<canvas id="exCanvas">`, and a `<script>`. If something is missing, the error lists everything at once.

```json
// install_effect
{ "file_name": "ember-rise.html", "html": "<!DOCTYPE html><html><head><title>Ember Rise</title>…</html>" }
```

```json
{
  "id": "e77d0339-0967-495f-bf5c-b57fcfbc5faf",
  "name": "Ember Rise",
  "controls": 2,
  "replaced_existing": false,
  "console_after": 6
}
```

**2. Apply it, once.** Installing only adds it to the catalog. As in workflow A, a scene of its own keeps your zone safe.

```json
// set_effect
{ "query": "e77d0339-0967-495f-bf5c-b57fcfbc5faf", "zone": "Desk" }
```

**3. Read what it printed**, starting from `console_after`:

```json
// get_effect_console
{ "after": 6, "level": "warn" }
```

```json
{
  "entries": [
    {
      "seq": 7,
      "level": "error",
      "message": "Error at file:///home/you/.local/share/hypercolor/effects/user/ember-rise.html:19:5 drawEmbr is not defined",
      "source_file": "ember-rise.html",
      "line": 19
    }
  ],
  "next_seq": 7,
  "truncated": false
}
```

**4. Fix it and install it again** under the same `file_name`. The effect keeps its ID, and the running layer loads the new version by itself. Do not apply it again.

**5. Look at it.** No errors does not mean it looks right:

```json
// capture_canvas
{ "frames": 4, "interval_ms": 250, "format": "png" }
```

Identical frames mean that the animation has stopped, usually because the script threw an error.

**6. Tune, then repeat.** `adjust_controls` changes speed or color without a reload. Changes to the code go through steps 3 to 5 again.

With the command line, the loop is:

```bash
hypercolor effects install ember-rise.html
hypercolor effects activate "Ember Rise" --zone Desk       # the first time only
hypercolor effects console --after 6 --level warn          # the number that the install printed
hypercolor effects capture -o ember.png --frames 4 --interval-ms 250
hypercolor effects patch --zone Desk --param speed=2
```

## Workflow D: diagnose a dark or slow device

> The strip on the shelf is dark. Find out why before you change anything.

**1. Is it one device, or everything?** `get_status` shows whether output is `paused`, how bright the rig and each zone are, and how many devices are connected.

**2. Find the device.** `get_devices` lists each one with its `state`:

```json
// get_devices
{ "status": "disconnected" }
```

```json
{
  "devices": [
    { "id": "0197a2f4-6c1e-7d3a-9b02-4f8e1c5a7d90", "name": "Shelf Strip", "state": "Known", "transport": "network", "led_count": 90 }
  ],
  "summary": { "total": 1, "connected": 0, "total_leds": 90 }
}
```

`Known` means that Hypercolor has seen it but has not opened it. Often it is a new device that is [in no zone yet](@/studio/device-assignment.md). `Reconnecting` means that the connection drops.

**3. Run the health check.** `diagnose` takes no arguments:

```json
{
  "checks": [
    { "category": "render", "name": "render_loop", "status": "pass", "detail": "state=running, tier=60fps (full)" },
    { "category": "devices", "name": "output_queues", "status": "warning", "detail": "queues=4, usb_queues=3, lagging=1, worker_finished=0, dropped_total=184, errors_total=41" }
  ],
  "summary": { "passed": 16, "warnings": 1, "failed": 0 },
  "snapshot": {
    "device_output": {
      "items": [
        { "fps_target": 60, "fps_sent": 0.0, "errors_total": 41, "last_error": "connection timed out", "worker_finished": false }
      ]
    }
  }
}
```

Hypercolor draws at full speed, and one device gets nothing. A `last_error` about the network points at the device's power, its Wi-Fi, or its address, and not at the effect.

**4. Say what it is, and who can fix it.** Many fixes are yours: a cable, a permission, another lighting program that has to close. The agent should name the step and the reason, and offer to do the parts it can.

The command line answers a few more questions than MCP:

```bash
hypercolor devices unclaimed                  # USB hardware that no driver has taken
hypercolor devices identify "Shelf Strip"     # flash it
hypercolor service logs --lines 200
```

[Troubleshooting](@/troubleshooting/_index.md) starts from the same symptoms and is written for people.

## Workflow E: ship an effect from an SDK workspace

> Build my aurora effect and put it on the desk.

If you write effects in TypeScript with the [SDK](@/effects/setup.md), the source is in your workspace and the HTML is built from it. Two programs share a name here: `bunx hypercolor` builds effects, and `hypercolor` controls your lights.

```bash
bun run build                                       # effects/aurora/main.ts to dist/aurora.html
bun run ship:daemon                                 # check and upload
hypercolor effects activate aurora --zone Desk      # the first time only
hypercolor effects console --level warn
```

After that, each build and upload swaps the running effect for the new version. [Dev workflow](@/effects/dev-workflow.md) has the details.
