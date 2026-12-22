+++
title = "SDK CLI reference"
description = "Every command, flag, exit code, and environment variable of bunx hypercolor, the tool that builds, checks, and installs effects."
weight = 140
template = "page.html"
+++

`bunx hypercolor` is the command-line tool in the [`hypercolor`](https://www.npmjs.com/package/hypercolor) npm package. It builds your effects into HTML files, checks them, and installs them. Run it in an [effect workspace](@/effects/setup.md). For the steps of everyday work, read the [dev workflow](@/effects/dev-workflow.md). This page lists the details.

{% <callout type="warning" title="Two tools share a name"> %}
The `hypercolor` command that comes with the app is a different program. It controls the running system: devices, scenes, brightness, and installed effects. The [CLI reference](@/api/cli.md) covers it.
{% </callout> %}

## Commands

```text
bunx hypercolor build [entry.ts ...] [flags]
bunx hypercolor validate <file.html ...> [--strict] [--json]
bunx hypercolor install [file.html ...] [--daemon] [--daemon-url <url>]
bunx hypercolor add [name] [--template <type>] [--audio]
```

`bunx hypercolor --help` prints the list of commands. The commands themselves have no help. `bunx hypercolor build --help` starts a build.

{% <callout type="warning" title="Put files before flags"> %}
The tool takes the word after any flag as that flag's value, even if the flag has none. `validate dist/aurora.html --strict` works. `validate --strict dist/aurora.html` finds no file and stops with a usage message, and `build --minify effects/aurora/main.ts` builds everything instead of one effect.
{% </callout> %}

## `build`

Turns each `effects/<id>/main.ts` into `dist/<id>.html`, with the script, shaders, palettes, and embedded images inside.

```bash
bunx hypercolor build --all                      # everything
bunx hypercolor build effects/aurora/main.ts     # one effect
```

Without a file it builds everything, with or without `--all`.

| Flag | Default | What it does |
|---|---|---|
| `--all` | on if you name no file | Build every `<id>/main.ts` in the entry folders |
| `--out <dir>` | `dist` | Where to write the HTML files |
| `--minify` | off | Smaller files, harder to debug |
| `--watch` | off | Build again whenever a `.ts` or `.glsl` file changes. Ctrl+C stops it |
| `--prune` | off | Delete HTML files in the output folder whose source is gone. Only for a full build |
| `--entry-root <dir>` | `effects` | Folder to look for effects in. Repeat it for several folders |
| `--workspace-root <dir>` | current folder | Folder the entry folders are relative to |
| `--sdk-alias-path <file>` | none | Use this source file as the `hypercolor` package. For work on the SDK itself |

It prints a line for each file. A check mark is an effect, a diamond a display face:

```text
✓ aurora → /home/you/my-effects/dist/aurora.html (39.2 KB)
💎 clocky → /home/you/my-effects/dist/clocky.html (56.9 KB)
```

The build stops at the first effect that

- reads sound without `audio: true`, or input without `input: true` (it checks the
  entry file only, not your helper files),
- has a control with no matching uniform in its shader,
- or never calls `canvas()`, `effect()`, or `face()`.

[Troubleshooting](@/effects/troubleshooting.md) lists the messages. The build does not check types, and it does not compile shaders. Run `bunx tsc --noEmit` for the first, and read the [effect console](@/effects/dev-workflow.md#read-what-your-effect-printed) for the second.

## `validate`

Checks built or hand-written HTML files.

```bash
bunx hypercolor validate dist/*.html
bunx hypercolor validate dist/aurora.html --strict
bunx hypercolor validate dist/aurora.html --json
```

| Flag | What it does |
|---|---|
| `--strict` | Warnings count as failures |
| `--json` | Print the result as JSON: one object for one file, a list for several |

```text
aurora.html

PASS  Render surface + title + script

Result: PASS
```

Problems appear as `FAIL` and `WARN` lines above the result:

```text
broken.html

FAIL  Validation errors present
FAIL  Missing required render surface

Result: FAIL
```

[Artifact validation errors](@/effects/troubleshooting.md#artifact-validation-errors) explains each one.

## `install`

Checks HTML files and installs the ones that pass.

```bash
bunx hypercolor install dist/aurora.html             # copy into your user effects folder
bunx hypercolor install dist/aurora.html --daemon    # upload to a running Hypercolor
```

Without a file it takes `dist/*.html`. A file that does not exist is skipped without a message.

| Flag | Default | What it does |
|---|---|---|
| `--daemon` | off | Upload instead of copying |
| `--daemon-url <url>` | `$HYPERCOLOR_DAEMON_URL`, or `http://127.0.0.1:9420` | Where to upload to |

Effects stay installed after a restart either way. The difference is what happens to an effect that already exists:

- **An upload replaces it.** Layers that are running the effect switch to the new version at once. Use this while you work.
- **A copy is added next to it**, as `aurora-2.html`, and shows up as a second effect. A copy does not need Hypercolor to be running. It goes to `$XDG_DATA_HOME/hypercolor/effects/user/`, or `~/.local/share/hypercolor/effects/user/` if that variable is not set. Hypercolor reads this folder only on Linux, so use `--daemon` on macOS and Windows.

Hypercolor notices new files in the user effects folder by itself. If the copy created the folder, run `hypercolor effects rescan` once.

An upload prints the effect's name and how many controls it has:

```text
✓ /home/you/my-effects/dist/aurora.html → /home/you/.local/share/hypercolor/effects/user/aurora.html (Aurora, 3 controls)
```

If Hypercolor refuses a file, you see its reasons. Files over 1 MiB are too large.

This tool cannot send an API key. For a Hypercolor that asks for one, use the system command, `hypercolor --host <address> --api-key <key> effects install <file>`. To install from your own program, use the [install endpoint](@/effects/publishing.md#install-from-your-own-tool).

## `add`

Creates another effect in the workspace from a template. It needs the scaffolder package, once per workspace:

```bash
bun add -d create-hypercolor
```

```bash
bunx hypercolor add ember --template canvas
bunx hypercolor add skyline --template shader --audio
```

| Flag | What it does |
|---|---|
| `--template <type>` | `canvas`, `shader`, `face`, or `html` |
| `--audio` | Start from a version that reacts to sound. `html` ignores it. For a face, also set `audio: true` in the options of the new file |

It asks for the name or the template if you leave either out, and prints the path of the new file at the end.

If `$VISUAL` or `$EDITOR` is set, `add` opens the new file in that editor and waits until you close it. In a script or an agent's shell, unset both:

```bash
env -u VISUAL -u EDITOR bunx hypercolor add ember --template canvas
```

## Exit codes

| Command | 0 | 1 |
|---|---|---|
| `build` | Everything was built | Nothing to build, `--prune` without a full build, or an error in an effect |
| `validate` | Every file passed | An error, a warning with `--strict`, or no file named |
| `install` | Every file found was installed | One was refused, or none was found |
| `add` | The effect was created | No name or no valid template, or the effect could not be created |
| anything else | | Unknown command |

With `--watch`, the first build has to succeed. After that, the command prints errors and keeps watching.

## Environment variables

| Variable | Used by | What it does |
|---|---|---|
| `HYPERCOLOR_DAEMON_URL` | `install --daemon` | Where to upload to. `--daemon-url` wins |
| `XDG_DATA_HOME` | `install` | Base folder for local copies |
| `VISUAL`, `EDITOR` | `add` | Editor for the new file. `VISUAL` wins |
| `HYPERCOLOR_SDK_PACKAGE_SPEC` | the scaffolder | Where new workspaces get the SDK. `--sdk-spec` wins |

## Workspace scripts

A new workspace has short names for the usual commands:

| Script | Runs |
|---|---|
| `bun run build` | `hypercolor build --all` |
| `bun run build:one <entry.ts>` | `hypercolor build <entry.ts>` |
| `bun run validate` | `hypercolor validate dist/*.html` |
| `bun run ship` | `hypercolor install dist/*.html` |
| `bun run ship:daemon` | `hypercolor install dist/*.html --daemon` |
| `bun run add` | `hypercolor add` |
| `bun run check` | `biome check .` |
| `bun run check:fix` | `biome check --write .` |

In an `html` workspace, `validate`, `ship`, and `ship:daemon` work on `effects/*.html`, and the others do not exist.

## The scaffolder

`bun create hypercolor` runs a second package, `create-hypercolor`, which makes new workspaces. [Setup](@/effects/setup.md#scaffold-a-workspace) walks through it.

```text
create-hypercolor-effect [name] [options]

Options:
  --template <type>       Starter template: canvas, shader, face, html
  --first <effect-name>   Name of the first effect (default: my-effect)
  --audio                 Include audio-reactive starter boilerplate
  --no-git                Skip git init
  --no-install            Skip bun install
  --sdk-spec <spec>       Override the workspace's hypercolor dependency spec.
                          Defaults to the published caret range (^<version>).
                          Use file:../hypercolor/sdk/packages/core to develop
                          against a local engine checkout.
                          (HYPERCOLOR_SDK_PACKAGE_SPEC env var also works).
```
