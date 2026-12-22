+++
title = "Publishing effects"
description = "Share a finished effect: what is in the file, what to polish first, how other people install and update it, and how to get it into Hypercolor itself."
weight = 180
template = "page.html"
+++

A built effect is a single HTML file with everything it needs inside. To share an effect, you send someone that file. This page covers what to check before you do, how the other person installs it, and how to ship updates without breaking their setup.

## What is in the file

`bun run build` writes one file per effect to `dist/`. It contains your bundled script, shader, and palettes, plus `<meta>` tags that tell Hypercolor about the effect before it runs: its name, description, author, controls, presets, and what it reacts to. The build creates the tags from the arguments you pass to `canvas()`, `effect()`, or `face()`, so you never write them by hand. [Raw HTML](@/effects/raw-html.md#metadata-tags) lists them.

## Before you share it

**Fill in the options.** The app shows `description` and `author` next to your effect. Without `author`, the effect is credited to "Hypercolor".

**Add presets.** They are the fastest way for someone to see what your effect can do. A control you leave out of a preset goes to its default, so list every one that matters to the look. See [presets](@/effects/controls.md#presets).

**Add a cover.** Put a `cover.webp` next to `main.ts` and the build embeds it as the picture on the effect's card. Keep it small. The build warns above 256 KB, and Hypercolor refuses an HTML file larger than 1 MiB.

```text
effects/
  aurora/
    main.ts
    cover.webp
```

**Look at it on real shapes.** Try it on a strip and on a keyboard if you can, or render an [LED sheet](@/effects/dev-workflow.md#judge-it-at-led-resolution). If it reacts to sound, also watch it in silence.

**Run the strict check.** Ordinary validation lets warnings through, such as a missing description, a default outside its range, or a script loaded from another site. `--strict` does not:

```bash
bunx hypercolor build --all --minify
bunx hypercolor validate dist/*.html --strict
```

[Troubleshooting](@/effects/troubleshooting.md#artifact-validation-errors) explains each message.

## Pick names you can keep

Three names in your source end up in other people's saved scenes. Settle them before you share the effect, because changing one later breaks something for whoever already uses it:

| Name | Comes from | If you change it |
|---|---|---|
| File name | The folder: `effects/aurora/main.ts` becomes `aurora.html` | Hypercolor treats it as a new effect. Scenes keep pointing at the old one |
| Control keys | The keys of the controls object, such as `speed` | The value people chose for that control is no longer applied |
| Preset ids | The preset's `id`, or its name if you leave `id` out | Playlists and scenes that use the preset lose track of it |

The titles people see are safe to change: the effect's name, a control's label, and a preset's name if you gave it an `id`.

## How people install it

An effect is a script that runs on the machine that installs it, so install effects from people you trust.

- **In the app:** open **Effects**, click **Install effect**, and choose the file. A summary shows the name, author, controls, and any problems before anything is installed.
- **From a terminal:** `hypercolor effects install aurora.html`. Add `--activate` to start it right away.
- **By hand:** copy the file into the user effects folder. Hypercolor watches that folder and picks up changes. If the folder did not exist yet, run `hypercolor effects rescan` once.

| Platform | User effects folder |
|---|---|
| Linux | `~/.local/share/hypercolor/effects/user/` (or under `$XDG_DATA_HOME`) |
| macOS | `~/Library/Application Support/hypercolor/effects/user/` |
| Windows | `%LOCALAPPDATA%\hypercolor\effects\user\` |

**To update** an effect, install the new file under the same name. It replaces the old one, scenes keep using it, and layers that are running it switch over at once.

**To remove** an effect, delete its file from the user effects folder.

## Install from your own tool

The app, the command line, and `bun run ship:daemon` all use the same endpoint:

{% <api_endpoint method="POST" path="/api/v1/effects/install"> %}
Install one HTML effect. Send a multipart form with the file in a field named `file`. The file name decides which effect it becomes, and an existing effect of that name is replaced.
{% </api_endpoint> %}

```bash
curl -F "file=@dist/aurora.html" http://localhost:9420/api/v1/effects/install
```

It answers `201` with the installed effect:

```json
{
  "data": {
    "id": "e77d0339-0967-495f-bf5c-b57fcfbc5faf",
    "name": "Aurora",
    "path": "/home/you/.local/share/hypercolor/effects/user/aurora.html",
    "controls": 3,
    "presets": 1,
    "console_after": 42
  },
  "meta": { "api_version": "1.0", "request_id": "req_…", "timestamp": "…Z" }
}
```

Use `id` to apply the effect. Pass `console_after` as the `after` parameter of `GET /api/v1/effects/console` to read only what this version prints. A file that fails validation is refused with the list of problems, and one above 1 MiB with `413`.

## Get it into Hypercolor

If you would like your effect to ship with Hypercolor, open a pull request that adds it under `sdk/src/effects/`. [Adding an effect](@/contributing/adding-an-effect.md) explains the layout and what reviewers look for.
