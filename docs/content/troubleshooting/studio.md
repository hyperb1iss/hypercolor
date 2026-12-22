+++
title = "Studio issues"
description = "Lights that stay dark after you find them, edits that are refused or do not stick, locked scenes, layers that draw nothing, and the errors the scene API returns."
weight = 40
+++

The first part of this page is about things you see in Studio. If you write scripts or tools, the [last part](#for-scripts-and-tools) covers the errors the scene API returns.

If a whole zone is dark, start with [One zone is dark](@/troubleshooting/common-issues.md#one-zone-is-dark).

## A new device is listed but stays dark

Hypercolor finds devices on its own, but it does not put them in a zone. Look for the device under **Unassigned** in Studio's device pane, and click **+** on its card to add it to the open zone. See [Device assignment](@/studio/device-assignment.md).

## All LEDs show the same color

An effect is playing, but every light shows one flat color. Each light takes the color at its own spot on the canvas, so this happens when a zone's boxes are tiny or sit on top of each other.

Open the zone in Studio and drag the boxes to where the devices really are. If they are arranged correctly but squeezed into a corner, click **Fit** in the Stage header to spread them over the canvas. Fit keeps the arrangement, so it does not separate boxes that overlap.

Some effects show a single color on purpose. Try one with movement across the canvas, such as Borealis, to tell the two apart.

## One zone ignores the music

Other zones follow the music, and this one does not. Open its tab's **⋯** menu and check that **React to audio** is on. If no zone reacts, see [Audio not reacting](@/troubleshooting/audio-not-reacting.md).

## Controls are dimmed

The zone is showing a locked scene, which is what `hypercolor scenes snapshot` saves. A locked scene stays as you saved it, so its layers and controls cannot be edited. Power, brightness, devices, and the canvas still can.

To play something else there, pick an effect: the scene comes off that zone and is not changed. To make a version you can edit, open the scene picker, choose **New scene**, and leave **Duplicate current** selected. See [Locked scenes](@/studio/scenes.md#locked-scenes).

## "Scene changed elsewhere. Reloaded, try again."

Something else changed your rig between the moment Studio read it and the moment you made your edit. Studio loads the new state instead of overwriting it, so make your change again.

If you keep seeing the message, something is changing the rig over and over: another browser tab, a script, Home Assistant, or an AI agent. [Find out what changed it](@/troubleshooting/common-issues.md#find-out-what-changed-it) shows how to see which.

## "Layout change not saved yet"

Your edit is on the canvas but has not reached Hypercolor, because the connection dropped or because something else keeps changing the rig. You do not need to redo it. It goes out again when the connection is back, or with your next edit.

## A removed light comes back

You removed a light from **Main**, and after a restart it is there again. While Main is your only zone, its canvas is the record of what your rig has, and lights are put back from it. Add a second zone, and a removed light stays removed. See [Removing a light from your only zone](@/studio/device-assignment.md#removing-a-light-from-your-only-zone).

## Unassigned lights do not turn off

The menu in the **Unassigned** header decides what lights outside every zone show. Set it to **Off**. The choice belongs to the scene that is on in the Main zone, so another scene can have a different one.

## A layer does not show

Look at the layer in the [composition panel](@/studio/layers.md):

- **Not in this zone** means the outputs it was limited to have left the zone. Click the mark and choose others, or remove the layer.
- **Missing** means its media file is gone from your library. **Failed** means it hit an error. Point at the mark to read more.
- With no mark, the layer above it may be covering it. The list shows the top layer first. A layer on **Replace**, or one on **Alpha** with no transparent parts, hides everything below it. Lower its **Opacity**, or move it down.

## Changes vanish after a daemon restart

Studio saves each change as you make it. If one is there until you restart Hypercolor and gone afterwards, it could not be written to disk. Search the log for the reason:

```bash
hypercolor service logs --lines 500 | grep -i persist
```

The usual causes are a full disk, a read-only folder, or a file that belongs to root because Hypercolor once ran with `sudo`. On Linux, check who owns these:

```bash
ls -la ~/.local/share/hypercolor ~/.local/state/hypercolor
```

Your zones and saved scenes are in `scenes.json` in the first folder. What the Default scene shows, and which scenes are on, is in `runtime-state.json` in the second.

## For scripts and tools

These are answers from the routes under `/api/v1/scene`. [Zone API and concurrency](@/studio/zone-api-and-concurrency.md) has the full contract.

### `412 precondition_failed`

You sent an `If-Match` that is no longer current: the scene changed after you read it, or the daemon restarted. The reply's `ETag` is the current one. Read `GET /api/v1/scene` again, reapply your change to what it returns, and retry with the new `ETag`.

To see the value to send:

```bash
curl -s -D - -o /dev/null http://localhost:9420/api/v1/scene | grep -i '^etag'
```

Leaving `If-Match` out makes most writes unconditional, so you never get this answer, and you may overwrite someone else's change. `POST /scene/members/edit` is the exception and always needs it.

### `409 conflict`: "is in snapshot mode"

The zone shows a locked scene, so its layers and controls cannot be written. `GET /api/v1/scene/zones` names the scene each zone shows. Take the scene off that zone, then write:

```bash
curl -s -X POST http://localhost:9420/api/v1/scene/deactivate \
  -H 'Content-Type: application/json' \
  -d '{"zones": ["Desk"]}'
```

If another locked scene lies beneath, the write fails again, so check the zone and repeat. Applying an effect to the zone does it all in one step. To change the saved scene itself, replace its document with `PUT /api/v1/scenes/{id}`.

### `404 layer_not_found`

The layer was replaced after you read its id. Applying an effect and replacing a layer both make a new id, so an old one never reaches the replacement. Read the scene again and use the id it has now:

```bash
scene=$(curl -s http://localhost:9420/api/v1/scene)
zone_id=$(printf '%s' "$scene" | jq -r '.data.zones[0].id')
layer_id=$(printf '%s' "$scene" | jq -r '.data.zones[0].layers[-1].id')

curl -s -X PATCH \
  "http://localhost:9420/api/v1/scene/zones/$zone_id/layers/$layer_id/controls" \
  -H 'Content-Type: application/json' \
  -d '{"values": {"speed": {"kind": "float", "value": 5.0}}}'
```

Layers are listed bottom to top, so `[-1]` is the top one. The control names and value kinds depend on the effect; `hypercolor effects info <effect> --json` lists them. Control writes take no `If-Match`.

### `409 control_bound`

The control follows an input, such as a sensor, which would overwrite your value at once. Release it and set the value in the same request:

```json
{
  "values": { "speed": { "kind": "float", "value": 5.0 } },
  "clear_bindings": ["speed"]
}
```

### A zone's canvas differs from the named layout

This is expected once the rig has a second zone. From then on each zone keeps its own canvas, written through `PUT /api/v1/scene/zones/{zone}/layout`, and the named layouts under `/api/v1/layouts` no longer follow it. With a single zone, the two are the same.
