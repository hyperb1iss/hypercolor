+++
title = "Dev workflow"
description = "Build, install, look, adjust: how to iterate on an effect against a running Hypercolor, read its errors, and judge it at LED resolution."
weight = 120
template = "page.html"
+++

You work on an effect in short rounds: change the source, build it, send it to Hypercolor, and look at the result. There is no separate preview server. Hypercolor itself is the preview, so you see your effect with the renderer, controls, and audio that everyone else will get.

This page assumes you have a [workspace](@/effects/setup.md) with at least one effect in it.

## The loop

```bash
bun run build            # effects/<id>/main.ts → dist/<id>.html
bun run ship:daemon      # upload dist/*.html to the running Hypercolor
```

Then apply the effect once, from the Effects page or the terminal:

```bash
hypercolor effects activate aurora
```

From here on, building and uploading again is enough. The upload replaces the installed effect of the same file name, and every layer that runs it switches to the new version by itself. Applying it again would work too, but that resets its controls to their defaults.

Each new version starts from the beginning: time, particles, and anything else your script keeps in memory are gone. Control values stay.

{% <callout type="info" title="Two commands with the same name"> %}
`bunx hypercolor` is the authoring tool from your workspace. It builds, checks, and installs effects, and the `bun run` scripts call it. The `hypercolor` command that comes with the app controls the running system. This page uses both; the [SDK CLI reference](@/effects/sdk-cli-reference.md) covers the first and the [CLI reference](@/api/cli.md) the second.
{% </callout> %}

## Reload on every save

You can skip the upload step altogether. Tell Hypercolor to load effects straight from your workspace: in **Settings**, open **Developer** and add your `dist` folder to **Extra effect folders**, or put it in the [config file](@/guide/configuration.md):

```toml
[effect_engine]
extra_effect_dirs = ["/home/you/my-effects/dist"]
```

Build once so the folder exists, then restart Hypercolor, because it picks up new folders only when it starts. After that, leave the build running:

```bash
bunx hypercolor build --all --watch
```

Every time you save a `.ts` or `.glsl` file, the build rewrites the HTML, Hypercolor notices the change, and your lights update. Press Ctrl+C to stop.

Do not also install the same effect with `ship` or `ship:daemon`. Hypercolor would list it twice.

## Read what your effect printed

Effects run inside Hypercolor, so `console.log` output and script errors do not show up in a browser. Read them with:

```bash
hypercolor effects console                 # everything recent
hypercolor effects console --level warn    # warnings and errors only
```

Check it whenever an effect is black, frozen, or half drawn. It is also the only place where GLSL compile errors appear, because the build does not compile shaders.

Line numbers refer to the built file in `dist/`, not to your TypeScript. Unless you build with `--minify`, that file is readable, and searching it for the line leads you back to the source.

Hypercolor keeps the last 512 messages. To see only what came after a certain point, pass the cursor that the previous call printed: `--after <N>`.

## Look at a frame

Save what Hypercolor is rendering right now as an image:

```bash
hypercolor effects capture -o aurora.png
hypercolor effects capture -o aurora.png --frames 4 --interval-ms 250
```

The second form writes a short series, which helps you judge motion. The image shows the full canvas, before it is reduced to one color per LED.

## Adjust controls while it runs

A control change reaches the running effect without a restart, so it is the quickest way to tune speed, size, or color:

```bash
hypercolor effects patch --param speed=7 --param palette=Ember
```

Use the control's key from your source (`trailLength`), not its label (`Trail Length`). Once you like the values, copy them into your defaults or a preset.

## Build

`bun run build` turns every `effects/<id>/main.ts` into one HTML file in `dist/`, with the code, shaders, palettes, and embedded images inside it. It prints a line per effect:

```text
✓ aurora → /home/you/my-effects/dist/aurora.html (39.2 KB)
💎 clocky → /home/you/my-effects/dist/clocky.html (56.9 KB)
```

The diamond marks a display face.

```bash
bunx hypercolor build effects/aurora/main.ts    # just one
bunx hypercolor build --all --minify            # smaller files
bunx hypercolor build --all --prune             # also delete dist files whose source is gone
```

The build stops when an effect reads audio or input without declaring it, or when a shader has no uniform for a control. [Troubleshooting](@/effects/troubleshooting.md) covers those errors. It does not check types; run `bunx tsc --noEmit` for that ([setup](@/effects/setup.md#type-checking)).

## Validate

`bun run validate` checks the built files: a surface to draw on, a title, a script, and sensible controls and presets. Both install commands run the same check first, so you rarely need it on its own. It is useful in CI, and with `--strict` before you [share an effect](@/effects/publishing.md).

## Install

There are two ways to install, and they treat an existing effect differently:

| | `bun run ship:daemon` | `bun run ship` |
|---|---|---|
| How | Uploads to a running Hypercolor | Copies into your user effects folder |
| Needs Hypercolor running | Yes | No |
| Same name already installed | Replaces it, and running layers switch over | Adds a second copy, such as `aurora-2.html` |
| Platforms | All | Linux. On macOS and Windows it copies to a folder Hypercolor does not read |

Use `ship:daemon` while you work. Either way the effect stays installed after a restart. After your very first `ship`, run `hypercolor effects rescan`: Hypercolor watches the user effects folder, but not one that was created after it started.

`ship:daemon` talks to `http://127.0.0.1:9420`. To use another address, pass `--daemon-url` or set `HYPERCOLOR_DAEMON_URL`:

```bash
bunx hypercolor install dist/aurora.html --daemon --daemon-url http://192.168.1.50:9420
```

The authoring tool does not send an API key. If the other machine [requires one](@/api/auth-and-security.md), upload with the system command:

```bash
hypercolor --host 192.168.1.50 --api-key "$KEY" effects install dist/aurora.html
```

`hypercolor effects install` also takes `--activate`, which applies the effect right after installing it.

## Judge it at LED resolution

A canvas looks far more detailed than a keyboard or a strip can show. The Hypercolor repository has a tool that renders an effect at several moments and shows each one three ways: the raw canvas, the canvas blended over another layer, and the canvas reduced to a grid of LEDs. Judge the effect by the last row.

You need a clone of the repository with its SDK dependencies installed, and Chromium or Chrome. The tool accepts any built HTML file:

```bash
cd hypercolor/sdk
bun scripts/effect-sheet.ts ~/my-effects/dist/aurora.html -o aurora-sheet.png
bun scripts/effect-sheet.ts ~/my-effects/dist/aurora.html --device huntsman --set speed=8 -o keys.png
```

`--device` gives the canvas the shape and LED grid of a real device, such as a full-size keyboard or a small touch pad. The tool also plays scripted key presses, clicks, and touches, so you can test an interactive effect without the hardware: `--pattern typing` types, `--pattern pads` taps pads, and `--scenario` takes a JSON file with events of your own. Run it without arguments to see every option. It does not simulate sound, so judge audio effects with real music.

## Adding more effects to a workspace

One workspace holds as many effects as you like. `hypercolor add` creates another from a template. It borrows the templates from the scaffolder package, so install that once per workspace:

```bash
bun add -d create-hypercolor
```

```bash
bunx hypercolor add ember --template canvas
bunx hypercolor add skyline --template shader --audio
bunx hypercolor add status --template face
```

Each one gets a folder under `effects/`, joins the next build, and opens in your `$EDITOR` if you have one set. You can also just create `effects/<id>/main.ts` yourself.

`--template html` writes a single file, `effects/<id>.html`. The scripts of a TypeScript workspace look only in `dist/`, so install that file by name: `bunx hypercolor install effects/flicker.html --daemon`.

## Working with an agent

An AI agent can run this whole loop: install, read the console, look at a capture, adjust, and repeat.

- [Write an effect live](@/agents/workflows.md#workflow-c-write-an-effect-live) shows it over MCP.
- The [effect-livecoding skill](https://github.com/hyperb1iss/hypercolor/tree/main/crates/hypercolor-skills/guides/effect-livecoding) teaches it to an agent, over MCP or the command line. It ships with Hypercolor and needs no source checkout.
- The [prompt template](@/effects/ai-prompt-template.md) helps when you only want a model to write the code.

## Inside the Hypercolor repository

The effects and faces that ship with Hypercolor live in `sdk/src/effects/` and `sdk/src/faces/`. In a clone of the repository, `just` recipes take the place of the workspace scripts:

```bash
just effects-build                # build all effects and faces into effects/hypercolor/
just effect-build borealis        # build one effect
just face-build silkcircuit-hud   # build one face
just effect-sheet fracture --device huntsman   # build one and render its LED sheet
just face-dev system-pulse        # live loop for a face
just sdk-dev                      # rebuild the SDK packages themselves on save
```

`just face-dev` builds a face, installs it, shows it on a simulated round screen and a simulated strip, and does it again on every save. [Display faces](@/effects/display-faces.md#the-dev-loop) describes it.

{% <callout type="danger"> %}
`effects/hypercolor/` is build output and not tracked by git. Change the source under `sdk/src/` and build again.
{% </callout> %}
