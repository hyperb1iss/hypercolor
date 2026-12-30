---
name: effect-livecoding
description: >-
  Write, debug, and tune a Hypercolor lighting effect against a running daemon in a tight
  loop: install an HTML page, apply it once, read its script errors with line numbers in
  your own file, look at the rendered canvas, patch controls live, and hot swap new
  versions without re-applying. Use this whenever someone asks you to create, write,
  design, port, fix, or iterate on a Hypercolor effect, an RGB or LED animation, or a
  lighting visual; when an effect "looks wrong", "is black", "froze", "only fills part of
  the strip", or "ignores its slider"; or when you need to see what Hypercolor is
  rendering right now. Works through the MCP tools (install_effect, capture_canvas,
  get_effect_console, adjust_controls) or the `hypercolor` CLI (effects install,
  capture, console, patch); it never needs the source tree.
---

# Effect Livecoding

You can see what you render and read what it throws, so never declare an effect done
from the source alone. Every change ends with a console read and a capture.

## Preview on one zone

With MCP, install under a new file name. Keep the effect ID and private `cleanup_token`.
Stage the complete look while the previous scene is still playing.

1. Call `compose_scene` with
   `{"name":"Effect preview","mutation_mode":"live","zones":[{"zone":"Desk","effect":"<effect-id>"}]}`.
   The new base goes under the current scoped layers. Their names, adjustments, controls and
   order carry over, along with the zone's brightness and power. Omit `effect` to copy the entire stack.
2. Check the preview, repeat with `preview:false` and its `revision` and `run_epoch`.
   Keep the scene's own `cleanup_token`. Pass the saved `scene_id` as `name` to `activate_scene`
   with the **save's** revision and run epoch. Skip `set_effect` if you already staged the effect.
3. Check `get_status` before tuning. If the zone's scene ID differs, your edits would land
   in another scene. Otherwise read the base layer ID from `inspect_zone`.
4. When undoing the preview, call `deactivate_scene {name:"<scene-id>"}`. To discard the
   experiment, call `cleanup {cleanup_token}` with the scene token first, then the latest
   effect token. Keep these tokens private. They expire on daemon restart. If `cleanup` says
   someone else changed the scene, it is theirs now: leave it and its effect in place.

With the CLI, put the same recipe in a JSON file, run `hypercolor scenes compose look.json --save`,
then `hypercolor scenes activate <scene-id> --transition 0`. Check the scene ID with
`hypercolor zones list -j`. Undo with `hypercolor scenes delete <scene-id> --yes`.

Always name the zone when you apply. Without one, a
paused rig resumes and every zone lights up.

## The loop

| Step | MCP | CLI |
| --- | --- | --- |
| 1. Install the page | `install_effect {html, file_name}` | `hypercolor effects install fx.html` |
| 2. Apply once if you did not stage it | `set_effect {query: <id>, zone: "Desk"}` | `hypercolor effects activate <id> --zone Desk` |
| 3. Read errors | `get_effect_console {after: <console_after>, level: "warn"}` | `hypercolor effects console --after <N> --level warn` |
| 4. Look at it | `capture_canvas {zone: "Desk", frames: 4, interval_ms: 200}` | `hypercolor effects capture -o fx.png --frames 4 --interval-ms 200`, then view the files |
| 5. Tune live | `adjust_controls {zone, layer, values: {speed: {kind: "float", value: 2}}}` | `hypercolor effects patch --param speed=2 --zone Desk` |
| 6. Edit and reinstall | `install_effect {cleanup_token, edits:[{old,new}]}` | `hypercolor effects install fx.html` |

Leave out the zone and the effect goes to the primary zone, which is also where
`effects install --activate` puts it. The layer ID for `adjust_controls` is in the result
of `set_effect`.

Both install paths return `console_after`, a console cursor taken just before the
page loads. Pass it to step 3 so you read only what this version printed. Give the
page about a second to load and throw before you read.

A black capture can also mean the rig is paused: nothing draws until it resumes. When you name
the zone, `set_effect` answers with `global_state`, so check it for `paused` first. Resuming lights
every zone that is on, so ask the owner, and pause again when you finish.

Without MCP or the CLI, the REST equivalents are `POST /api/v1/effects/install`
(multipart field `file`), `GET /api/v1/effects/console?after=N&level=warn`, and
`GET /api/v1/canvas/frame?format=png&width=320`.

If the owner writes effects in TypeScript with the SDK, the source is in their workspace and
the installed HTML is build output. Read `references/sdk-workspace.md` before you edit.

## How reloads behave

- **Patch your page by token.** Each `old` must match once. Edits run in order and install
  together after validation. Use the returned token next time. For a rewrite send the token
  and `html`. A file-name overwrite alone gives no right to delete a preexisting page.
- **Keep one file name for the whole session.** The effect id comes from the
  installed path, so reinstalling the same name replaces the effect in place and
  a layer already running it reloads the new page on its own. A new name makes a
  second effect that nothing is running.
- **Do not re-apply after a reinstall.** `set_effect` and `--activate` replace the
  zone's whole-zone layers and reset the new base controls. Scoped overlays stay on top.
- **Every reinstall restarts the page.** Time, particles, and any other script
  state start over. Use controls for tuning, since a control patch reaches the
  running page without a reload.
- **Editing the installed file in place also hot reloads,** through a file watcher
  on the user effects directory (the `path` the install returned). It skips
  validation, so prefer installing. A directory that did not exist when the
  daemon started is not watched until it restarts.

## Reading what you get back

- **The capture is the canvas, not the LEDs.** It shows the composed image at
  full brightness before the spatial sampler maps it onto LED positions. Detail
  finer than the LED spacing disappears on hardware, and output brightness
  applies after the capture.
- **With several zones, the capture is a composite.** Each zone is drawn only where its
  lights sit in the layout, and the rest is black. That is not your effect failing to fill
  the frame. For the zone's whole picture, pass `zone` or save
  `GET /api/v1/scene/zones/{zone}/frame?format=png&width=320` to a file and view it.
- **`fresh: false`** means no new full-size frame arrived. The CLI warns and
  REST sends `X-Canvas-Fresh: 0`. A burst ends with the last available
  preview, which can be smaller than the canvas.
- **Repeated frames** can mean a script error or a stalled producer. Check the console
  and `diagnose` for retained frames. Memory profiling can stall HTML effects, so keep
  `memory` off while checking pacing.
- **Inspect LED values** with `capture_leds {device, frames:4}`. These RGB bytes include
  sampling and brightness. The driver can still suppress, encode or fail to deliver them.
- **Console locations point at your file.** The engine loads a copy of your page
  with an injected preamble; messages are rewritten to the author's path and
  line, and each entry carries `line` and `source_file`.
- **`truncated: true`** means you fell more than 512 messages behind. Do not log
  every frame.

## The page contract

The validator rejects a page missing any of these, and lists every problem at
once: a `<title>` (the catalog name), a render surface, and at least one inline
`<script>`. For an LED effect the render surface is `<canvas id="exCanvas">`; the
parser looks for that id, so a plain `<canvas>` fails. Keep everything inline:
effects have no network access, so an outside script, font, or image never
loads. An effect that shows live data names its sites with
`<meta network-access="api.weather.gov">` and stays offline until the owner
allows it in the app; you cannot allow it for them, so tell them it is waiting,
and draw something sensible meanwhile. The console names each refused site. `references/starter.html` is a complete page that follows
every rule below; copy it rather than starting blank.

- **Size the canvas from the window.** The engine renders at 640x480 by default
  and the user can change it. Set `canvas.width = innerWidth` and
  `canvas.height = innerHeight`, and redo it on `resize`. A fixed
  `width="320" height="200"` fills only the top-left corner of the frame.
- **Declare controls as meta tags.**
  `<meta property="speed" label="Speed" type="number" min="0" max="10" default="5">`.
  The everyday types are `number`, `boolean`, `color`, `combobox` (with
  `values="A,B,C"`), `hue`, and `text`; `sensor`, `area`, `rect`, and `asset`
  cover specialized inputs. `min` must be below `max`.
- **Read controls every frame.** The runtime defines each control as a global
  before your script runs and reassigns it on every patch, so
  `const speed = window.speed` at load time freezes the value. Read
  `window.speed ?? 5` inside the frame, or define `window.onspeedChanged`, which
  the runtime calls after each change. Errors thrown inside an `on<name>Changed`
  callback are swallowed without reaching the console, so keep them trivial.
- **Animate on elapsed time.** The render loop shifts between 10 and 60 fps
  under load; use the `requestAnimationFrame` timestamp and clamp the step.
- **WebGL keeps the last picture.** The engine turns `preserveDrawingBuffer` on for every
  page, so call `gl.clear` yourself unless each frame covers the whole canvas.
- **Audio needs an explicit opt-in:** `<meta audio-reactive="true">`, then
  `window.engine.audio` (`levelLinear`, `bass`, `beat`, `beatPulse`,
  `frequency`). The daemon does not infer it from your script.

## Designing for LEDs

A gorgeous screen effect often looks like mud on a strip. Check captures against
these before calling it done, and use `format: "png"` when exact colors matter.

- Saturation at 85 to 100 percent, or zero for intentional white. Pastels wash out.
- In vivid areas keep `min(r,g,b) / max(r,g,b)` under 0.3: at least one channel
  near zero.
- Pure yellow reads as white; shift to amber or gold by pulling green below red.
- Features should span at least three LEDs, and waves ten or more. Thin lines, text, fine
  noise, and bloom vanish after sampling.
- Leave a dark floor: 30 to 50 percent of the frame dim or off reads better than
  everything lit.
- Do not gamma correct. The engine owns the transfer curve, and a second one
  crushes the midtones.

## Display faces

LCD faces are effects in the `display` category, rendered into
`<div id="faceContainer">` rather than a canvas. `set_effect` refuses them;
assign one with `set_display_face {device, effect_id}`. `capture_canvas` shows the
LED scene canvas, not a face; read a face's pixels from
`GET /api/v1/displays/{id}/frame`.
