+++
title = "Raw HTML effects"
description = "Write an effect as one plain HTML page, or bring a LightScript effect along: the tags Hypercolor reads, and what your script can use."
weight = 100
template = "page.html"
+++

An effect can be a single HTML page that you write by hand, with no TypeScript, workspace, or build step. Hypercolor reads the page's `<meta>` tags to learn its name and controls, then runs its script and samples its canvas.

This is a good way to try an idea, to let an [AI assistant](@/effects/ai-prompt-template.md) write an effect in one go, or to bring over an effect written for LightScript, whose format this one follows. For a larger effect, [TypeScript](@/effects/typescript-effects.md) gives you typed controls, palettes, and helpers for motion, sound, and touch.

## A complete effect

Save this as `gradient-drift.html`:

```html
<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="hypercolor-version" content="1" />
    <title>Gradient Drift</title>
    <meta description="A band of color that crosses a dark canvas" />
    <meta publisher="Your name" />

    <meta property="speed" label="Speed" type="number" min="1" max="10" default="4" />
    <meta property="tint" label="Color" type="color" default="#00c8ff" />
  </head>
  <body style="margin:0;overflow:hidden;background:#000;">
    <canvas id="exCanvas" style="display:block;width:100vw;height:100vh;"></canvas>
    <script>
      const canvas = document.getElementById("exCanvas");
      const ctx = canvas.getContext("2d");
      let last;
      let position = 0;

      function resize() {
        canvas.width = window.innerWidth;
        canvas.height = window.innerHeight;
      }

      function frame(now) {
        const dt = Math.min((now - (last ?? now)) / 1000, 0.1);
        last = now;

        const speed = Number(window.speed ?? 4);
        const tint = window.tint ?? "#00c8ff";
        position = (position + dt * speed * 0.05) % 1;

        const { width, height } = canvas;
        ctx.fillStyle = "#000";
        ctx.fillRect(0, 0, width, height);

        const band = width * 0.4;
        const x = position * (width + band) - band;
        const gradient = ctx.createLinearGradient(x, 0, x + band, 0);
        gradient.addColorStop(0, "#000");
        gradient.addColorStop(0.5, tint);
        gradient.addColorStop(1, "#000");
        ctx.fillStyle = gradient;
        ctx.fillRect(x, 0, band, height);

        requestAnimationFrame(frame);
      }

      resize();
      window.addEventListener("resize", resize);
      requestAnimationFrame(frame);
    </script>
  </body>
</html>
```

You can open the file in a browser to see it move. To put it on your lights:

```bash
hypercolor effects install gradient-drift.html --activate
```

Or open **Effects** in the app and click **Install effect**. [Publishing](@/effects/publishing.md#how-people-install-it) lists the other ways.

## What the page needs

Hypercolor refuses to install a page that lacks one of these:

- **A surface to draw on:** `<canvas id="exCanvas">`. A [display face](@/effects/display-faces.md) has `<div id="faceContainer">` instead. The id matters.
- **A `<title>`**, which becomes the effect's name.
- **A `<script>`.**

Put everything into the one file, and keep it under 1 MiB. Effects have no network access of their own, so scripts and images from other sites do not load. An effect that shows live data can [ask for the sites it needs](#using-the-network).

## Metadata tags

Put these in the `<head>`. Only the title is required:

| Tag | What it does |
| --- | --- |
| `<title>Name</title>` | The effect's name |
| `<meta description="..." />` | One sentence for the effect's card. `<meta name="description" content="..." />` works too |
| `<meta publisher="..." />` | Who made it. `<meta name="author" content="..." />` works too |
| `<meta category="ambient" />` | Where the app files it: `ambient`, `audio`, `generative`, `particle`, `scenic`, `interactive`, `fun`, `source`, `utility`, or `display` for faces. Without the tag, Hypercolor guesses |
| `<meta cover="data:image/webp;base64,..." />` | The picture on the card. It has to be embedded as base64; links are ignored |
| `<meta audio-reactive="true" />` | Lets the page read [sound](#sound) |
| `<meta input-reactive="true" />` | Lets it read keys, the pointer, touches, and device buttons |
| `<meta screen-reactive="true" />` | Lets it read the colors on the screen |
| `<meta data-sources="media,net,lighting" />` | The [extra data](@/effects/display-faces.md#data-you-can-show) a face shows. List only what you use |
| `<meta network-access="api.weather.gov" />` | Asks to [use a site](#using-the-network). Separate several with commas |
| `<meta renderer="webgl" />` | Says that the page draws with WebGL (`webgl`) or a 2D canvas (`canvas2d`). Without it, Hypercolor looks at your script |
| `<meta name="hypercolor-version" content="1" />` | The version of this format. The validator warns when it is missing |

The three `-reactive` tags are never guessed. If an effect ignores your music, look for `audio-reactive` first.

Tags inside HTML comments are ignored.

## Using the network

An effect cannot reach the internet or your home network. If yours shows live data, name the sites it fetches from:

```html
<meta network-access="api.weather.gov, *.tiles.example.org" />
```

The app then asks the person running the effect, and shows them the list. Until they allow it, the effect runs without a connection, so draw something sensible when a fetch fails.

- Name hosts, without `https://`, a port, or a path. `*.example.org` means every host under `example.org`, but not `example.org` itself. One effect can name 16.
- Use `https` and `wss`. Unencrypted connections are refused.
- The site has to allow requests from any origin (CORS), as with any web page that is opened from a file.
- Addresses on a home network are always refused, even behind a public name.
- If the effect also reads keys, the screen, sound, or media, the question says that it could send them. Leave out inputs you do not use.
- A new version that asks for nothing more keeps its answer. One that names another site, or reads something new, asks again.

When a connection is refused, the [console](@/effects/dev-workflow.md) says which site and what to add.

## Controls as meta tags

A `<meta property="...">` tag adds a control to the app:

```html
<meta property="speed" label="Speed" type="number" min="1" max="10" default="5" group="Motion" />
<meta property="mode" label="Mode" type="combobox" values="Wave,Pulse,Drift" default="Wave" />
<meta property="tint" label="Tint" type="color" default="#80ffea" group="Color" />
<meta property="trails" label="Trails" type="boolean" default="true" group="Motion" />
```

| Attribute | What it does |
| --- | --- |
| `property` | The control's key, and the name of the variable your script reads. Required. Not `document`, `location`, `top`, or `window`, which every page already has |
| `label` | What people see. Without it they see the key |
| `type` | One of the types below. `number` if you leave it out |
| `default` | The starting value |
| `min`, `max`, `step` | The range of a slider |
| `values` | The entries of a menu, separated by commas |
| `group` | The heading the control is listed under |
| `tooltip` | A line of help |
| `aspectLock`, `preview` | For `rect`: a fixed ratio of width to height, and what to show behind the selection (`screen`, `web`, or `canvas`) |

| Type | Control | Value in your script |
| --- | --- | --- |
| `number`, `area` | Slider | Number |
| `hue` | Slider. Give it `min="0"` and `max="360"` | Number |
| `boolean` | Switch | `true` or `false` |
| `color` | Color picker | Text such as `"#80ffea"` |
| `combobox` or `dropdown` | Menu | The chosen entry as text |
| `text`, `textfield`, or `input` | Text field | Text |
| `sensor` | Sensor picker | The sensor's name. Read it with `engine.getSensorValue(name)` |
| `rect` | Rectangle picker. The default is `x,y,width,height` from 0 to 1 | An object with `x`, `y`, `width`, and `height` |

Hypercolor sets a global variable for each control and updates it when someone moves the control, so read the variables in every frame, as the example above does. If you would rather be told, define a function named `on`, the key, and `Changed`:

```javascript
window.onspeedChanged = () => {
  console.log("speed is now", window.speed);
};
```

Do not declare a control's name with `let` or `const` at the top level of your script. Your variable would hide Hypercolor's, and the control would do nothing.

## Presets as meta tags

A preset is a named set of control values, written as JSON:

```html
<meta
  preset="Slow Pulse"
  preset-id="slow-pulse"
  preset-description="Calm, for the evening"
  preset-controls='{"speed":2,"mode":"Pulse","tint":"#ff6a3d","trails":true}'
/>
```

Put single quotes around the attribute, because JSON needs the double ones. Write an apostrophe inside the values as `\u0027`. Controls you leave out go to their defaults.

`preset-id` is optional. It lets you rename the preset later without breaking playlists that use it.

## Sound

With `audio-reactive="true"`, the current analysis is in `engine.audio`:

```javascript
const audio = window.engine?.audio;
const bass = audio?.bass ?? 0; // 0 to 1
const pulse = audio?.beatPulse ?? 0; // jumps up on a beat, then falls to 0
```

Read it in every frame. The fields have the same names and meanings as on the [audio page](@/effects/audio.md#fields), with one difference: `beat` and `onset` are `true` or `false` here. The fallback keeps the page working in a browser, where there is no `engine`.

## Everything else on `engine`

`engine.time` is the time in seconds, and it stops while output is paused. `engine.width` and `engine.height` are the canvas size. Keys, pointer, touches, device buttons, screen colors, and sensors are there as well. The [SDK API reference](@/effects/sdk-api-reference.md#engine) describes each of them.

## WebGL

Call `canvas.getContext("webgl2")` and write shaders as in any web page. Hypercolor keeps the picture from one frame to the next, whatever you pass for `preserveDrawingBuffer`, so call `gl.clear` yourself if your page does not redraw everything in each frame. The [GLSL page](@/effects/glsl-effects.md) has advice for shaders on LEDs, but its uniforms come from the SDK. In your own page you set them yourself.

## Bringing a LightScript effect

Many LightScript effects run after two small additions: give the canvas the id `exCanvas` if it has another one, and add `audio-reactive="true"` if the effect listens to sound. The variables for controls, the `onspeedChanged` style of function, `engine.audio.freq`, and `engine.zone` all exist here.

When one stays black, read what it printed:

```bash
hypercolor effects console
```

## Check the page

In a [workspace](@/effects/setup.md), the validator finds mistakes in the tags before you install the page:

```bash
bunx hypercolor validate gradient-drift.html
```

It reports duplicate controls, menus without entries, ranges that run backward, defaults outside their range, broken presets, and files loaded from elsewhere. [Troubleshooting](@/effects/troubleshooting.md#artifact-validation-errors) explains the messages. Installing runs a similar check, so you can also just install the page and read the answer.

To change a page and see the result, install it again under the same file name. Layers that run it switch to the new version at once. The [dev workflow](@/effects/dev-workflow.md) covers the console, captures, and judging an effect at LED resolution.

LEDs do not look like a monitor. Keep the background dark and the colors saturated, and read [color science](@/effects/color-science.md) before you tune.
