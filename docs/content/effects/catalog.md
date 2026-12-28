+++
title = "Effect catalog"
description = "Every effect and display face that ships with Hypercolor, by category, with what each one reacts to and how to browse them from the CLI, REST, and MCP."
weight = 190
+++

This page lists what ships with Hypercolor: the effects in `sdk/src/effects/`, the display faces in `sdk/src/faces/`, and the effects compiled into the daemon. Your own daemon may know more, because effects you install join the same catalog. To see exactly what yours has loaded, run `hypercolor effects list` or open the **Effects** page.

The **Reacts to** column says what an effect listens to besides its own controls. **Audio** effects need sound playing and [audio capture](@/effects/audio.md) working. **Input** effects respond to key presses, clicks, pads, and touch surfaces, and several stay dark until you press something, so they layer well over another effect. **Screen** effects need screen capture turned on.

## Ambient

Slow, set-and-forget looks.

| Effect | Reacts to | What you see |
|---|---|---|
| Ambilight | Screen | The colors at the edge of your screen, spread outward around the rig |
| Breathing | none | A soft pulse in one color, two crossfading colors, or an aurora mode |
| Color Wave | none | Bands of light traveling across the rig, from soft glow to hard edges |
| Color Zones | none | Several solid color areas on one canvas, with blended or sharp seams |
| Deep Current | none | Two fields of color pushing against each other along a turbulent edge |
| Einstein Bridge | none | A braided bridge of light stretched between two anchors |
| Frost Crystal | none | A hexagonal lattice that grows, breathes, and slowly turns |
| Gradient | none | Linear and radial gradients with gentle drift |
| Hyperbloom | Audio | The Hypercolor mark in a breathing bloom that opens up on bass and beats |
| Ink Tide | none | Ink drops spreading through dark water |
| Lava Lamp | none | Blobs rising, merging, and sinking |
| Nebula Drift | none | Ribbons of nebula moving at different depths, with stars behind |
| Nyan Dash | none | A small pixel cat running through stars |
| Poisonous | none | Neon rings moving through a dark haze |
| Rainbow | none | Rainbow sweeps, with a tunnel mode and an adjustable black floor |
| Roller Rink | none | Blacklight arcade-carpet patterns |
| Solid Color | none | One color, or split and checker patterns |
| Synth Horizon | none | A synthwave sun over a scrolling wireframe landscape |
| Vortex | none | Spiral arms turning inward at different speeds |

{{< img path="img/effects/frost-crystal.webp" alt="Frost Crystal: a glowing hexagonal lattice in cold blues" />}} {{< img path="img/effects/synth-horizon.webp" alt="Synth Horizon: a striped sun setting behind a neon wireframe grid" />}} {{< img path="img/effects/lava-lamp.webp" alt="Lava Lamp: smooth glowing blobs merging on a dark background" />}}

## Audio

Driven by whatever your computer is playing.

| Effect | Reacts to | What you see |
|---|---|---|
| Audio Pulse | Audio | Blooms and rings that expand on the beat |
| Cymatics | Audio | Geometric figures shaped by the sound, with a camera that follows |
| Frequency Cascade | Audio | Frequency bars in 3D, with older rows receding into the distance |
| Interlock | Audio | Two shutters that close on the kick and let a notch of light through between beats |
| Iris | Audio | An iris that closes on the kick while high notes trace its rim |
| Shockwave | Audio | Rotating bands that swell with bass and throw rings on beats |
| Spectral Fire | Audio | Flames whose height and embers follow the music |

{{< img path="img/effects/cymatics.webp" alt="Cymatics: symmetrical glowing geometry formed by sound" />}} {{< img path="img/effects/iris.webp" alt="Iris: layered petals of light around a dark pupil" />}} {{< img path="img/effects/spectral-fire.webp" alt="Spectral Fire: tall layered flames with rising embers" />}}

## Interactive

Played with your keyboard, mouse, pads, or a touch surface. On a keyboard with per-key lighting, a key press starts at that key's position on the rig.

| Effect | Reacts to | What you see |
|---|---|---|
| Echo Loop | Input, audio | Every hit flashes where it lands, then repeats as a fading loop, locked to the beat when one is steady |
| Fracture | Input | Each press breaks into flat shards of light that fly apart when you let go |
| Interference | Input | Held presses send out rings that cancel where they cross |
| Keystrike | Input | Ripples from each key, a light that follows the mouse, and a slow breath when idle |
| Overdrive | Input | Each press fires a chevron, and the stream speeds up with your typing |
| Stir | Input | Presses push dye around a tank of moving liquid |
| Touch Ripple | Input | Each finger lights a glow that grows with pressure and sends out a ripple |

{{< img path="img/effects/fracture.webp" alt="Fracture: flat magenta and teal shards flying apart from a point" />}} {{< img path="img/effects/interference.webp" alt="Interference: two sets of rings cutting each other into a checkered pattern" />}} {{< img path="img/effects/echo-loop.webp" alt="Echo Loop: glowing rings of different colors spreading from several hits" />}}

## Particle

Many small things in motion.

| Effect | Reacts to | What you see |
|---|---|---|
| Bubble Garden | none | Glossy bubbles rising and drifting |
| Digital Rain | none | Falling columns of glyphs with bright leading edges |
| Ember Glow | none | Embers spiraling through hot air |
| Fiberflies | none | Glowing creatures drifting through the dark |
| Hyperfocus | none | Sparks and halos collapsing toward a single point |
| Hyperspace | none | Star lanes streaking past a turning tunnel |
| Meteor Storm | none | Meteors with fading trails over a night-sky gradient |
| Starfall | none | Falling particles with comet tails |
| Swirl Reactor | none | Particle trails winding into a colorful spiral |
| Voidweaver | none | An endless tunnel with several surface styles |

{{< img path="img/effects/bubble-garden.webp" alt="Bubble Garden: glossy colored bubbles floating on a dark field" />}} {{< img path="img/effects/hyperspace.webp" alt="Hyperspace: star trails streaking toward the viewer" />}} {{< img path="img/effects/voidweaver.webp" alt="Voidweaver: the inside of a glowing, ribbed tunnel" />}}

## Generative

Patterns from math.

| Effect | Reacts to | What you see |
|---|---|---|
| Arc Storm | none | Branching lightning with colored edges |
| Breakthrough | none | Mirrored fractals folding into each other |
| Fractalux | none | A fractal kaleidoscope with several motion modes |
| Plasma Engine | none | Layered plasma with dark valleys between bright bands |
| Voronoi Glass | none | Stained-glass cells that shift and reform |

{{< img path="img/effects/arc-storm.webp" alt="Arc Storm: white-hot lightning with violet and cyan edges" />}} {{< img path="img/effects/plasma-engine.webp" alt="Plasma Engine: saturated waves of color separated by dark valleys" />}} {{< img path="img/effects/voronoi-glass.webp" alt="Voronoi Glass: a mosaic of glowing cells" />}}

## Scenic

Places.

| Effect | Reacts to | What you see |
|---|---|---|
| Borealis | none | Aurora curtains over a starry sky |
| Cyber Descent | none | A flight down through neon towers |
| Neon City | none | A night skyline with lit windows, traffic, rain, and a hazy moon |

{{< img path="img/effects/borealis.webp" alt="Borealis: green and violet aurora curtains over stars" />}} {{< img path="img/effects/cyber-descent.webp" alt="Cyber Descent: neon-lit towers seen from above" />}} {{< img path="img/effects/neon-city.webp" alt="Neon City: a dark skyline with glowing windows and a large moon" />}}

## Source and utility

Effects that show something from outside, or help you set up a rig. **Media Player**, **Web Viewport**, and **Screen Cast** are compiled into the daemon.

| Effect | Category | Reacts to | What it does |
|---|---|---|---|
| Media Player | `source` | none | Plays an image, animation, or video from your [media library](@/studio/layers.md#media-layers) |
| Web Viewport | `source` | none | Shows a crop of a web page. An address on your own network [needs your permission](#web-pages-on-your-home-network) |
| Calibration | `utility` | none | Sweeps, quadrants, rings, and corner markers for checking a layout |
| Screen Cast | `utility` | Screen | Shows a crop of your screen |
| Screen Cast Canvas2D | `utility` | Screen | A coarser screen projection built with the SDK |

### Web pages on your home network

A page in a web viewport cannot reach your own computer or network, even through a public name. To show a Home Assistant dashboard, or anything else at home, enter its URL and then choose **Allow** under it. Hypercolor asks about that one host and port, such as `homeassistant.lan:8123`.

- Any page at an address you allow can be shown on your lights, and seen by anyone who can control them.
- Only a viewport whose URL has that host can use it. Effects cannot, and neither can a page on another site, even when your page shows it in a frame. If the page goes to another host, it loses the permission until the viewport loads again.
- A name that leads home now can lead to the internet later. The page still loads then, but it cannot use your permission until the viewport loads again.
- A dashboard that loads things from a second port or a second name at home stays without them. You can allow another port of the same host by entering it as the URL once.
- A page inside a sandboxed frame without `allow-same-origin` shows, but it cannot load anything more from the address.
- Hypercolor's own port can never be allowed.
- You can answer in the Hypercolor app, or with a control key. Agents and Remote sessions cannot.

Choose **Stop** in the same place to take it back. Viewports showing that address go dark at once.

## Display faces

Faces are pages for the LCDs on your rig. They have the `display` category. The Effects page leaves them out; you pick them in Studio when you add a layer to a screen. See [display faces](@/effects/display-faces.md) for how they work and how to write one.

| Face | Reads | What it shows |
|---|---|---|
| Neon Clock | none | Large digits over a drifting nebula |
| Now Playing | Media player | Album art, progress, and track details |
| Pulse Temp | Sensors | One reading, with a background that shifts from cool to hot |
| Sensor Grid | Sensors | Several readings side by side |
| SilkCircuit HUD | Sensors | A system panel whose parts you can switch on and off |
| Spectrum | Audio | The spectrum as a glowing landscape |
| System Pulse | Sensors, network, rig lighting | Clock, metrics, network throughput, and your rig's current colors |

## Browse from the CLI

```bash
# Everything the daemon has loaded
hypercolor effects list

# Narrow it down; filters combine
hypercolor effects list --audio
hypercolor effects list --category interactive
hypercolor effects list --source native
hypercolor effects list --search aurora

# One effect's description, author, and category
hypercolor effects info borealis

# The same, with its controls and presets
hypercolor effects info borealis --json

# Names only, one per line
hypercolor effects list --format plain
```

The daemon does the filtering. A `--category` or `--source` value that does not exist is an error, not an empty list. Add `--json` for the raw response.

`hypercolor effects install my-effect.html` adds an effect file to a running daemon, and `hypercolor effects rescan` picks up files you copied into the library yourself. The [CLI reference](@/api/cli.md) covers the rest of the `effects` commands.

## Browse over REST

{% <api_endpoint method="GET" path="/api/v1/effects"> %}
Lists the effect catalog. Optional query parameters: `q` (a case-insensitive substring of the name, description, author, or tags), `category`, `source`, `audio_reactive`, `screen_reactive`, `input_reactive`, and `include=controls,presets`. The answer is complete, so there is no `page` block.
{% </api_endpoint> %}

Each entry in `items` is a summary:

```json
{
  "id": "827c9703-0314-460c-86a9-585787224799",
  "name": "Borealis",
  "description": "Aurora curtains ripple across a star-dusted polar sky.",
  "author": "Hypercolor",
  "category": "scenic",
  "source": "html",
  "runnable": true,
  "tags": ["combobox-control", "html", "scenic", "webgl"],
  "version": "0.1.0",
  "audio_reactive": false,
  "input_reactive": false,
  "capabilities": {
    "audio_reactive": false,
    "screen_reactive": false,
    "input_reactive": false
  },
  "cover_image_url": "/api/v1/effects/827c9703-0314-460c-86a9-585787224799/cover?v=<sha256 of the cover>"
}
```

- **`id`** is a UUID. A bundled effect has the same one on every install, so it is safe to store. Read it from this list instead of working it out from the name.
- **`source`** is `html` for SDK and raw HTML effects, or `native` for effects compiled into the daemon.
- **`runnable`** is `false` when the daemon knows an effect but cannot render it. Check it before offering an effect to someone.
- **`cover_image_url`** is missing when the effect has no cover image.

`GET /api/v1/effects/{id}` returns one effect with its controls and presets.

## Browse from an MCP agent

The `list_effects` tool takes `category`, `audio_reactive`, `query` (names, descriptions, and tags), `limit` (default 20, at most 100), and `offset`. It returns names, descriptions, categories, and tags. To get controls and presets as well, add `"include": ["controls", "presets"]`.

```json
{
  "name": "list_effects",
  "arguments": { "category": "audio", "limit": 10 }
}
```

Then `set_effect` applies one. Its `query` accepts an effect ID, an exact name, or a part of a name that matches only one effect, and its optional `zone` picks which zone to change. The MCP server is off until you enable it in the daemon's config; see [Agents & MCP](@/agents/_index.md).

## Categories

An SDK or HTML effect can declare its category. If it does not, the daemon picks one from what the effect listens to and the words in its name, description, and controls. The accepted values are `ambient`, `audio`, `generative`, `particle`, `scenic`, `interactive`, `fun`, `source`, `utility`, and `display`. No bundled effect uses `fun`, so it is free for your seasonal ones.

## Add your own

Start with [creating effects](@/effects/creating-effects.md). To contribute an effect to Hypercolor itself, see [adding an effect](@/contributing/adding-an-effect.md).
