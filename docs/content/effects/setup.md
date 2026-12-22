+++
title = "Setup & workspace"
description = "Install Bun, scaffold an effect workspace with one command, and see what each file in it is for."
weight = 10
template = "page.html"
+++

You write Hypercolor effects in a small project folder called a workspace. It depends on one npm package, [`hypercolor`](https://www.npmjs.com/package/hypercolor), which holds both the effect SDK and the command-line tool that builds your effects. This page gets a workspace running. You do not need a copy of the Hypercolor source.

{% <callout type="info" title="Versioning"> %}
The SDK carries the same version number as the engine. The effect API is [covered by semver from 1.0](@/api/stability.md); before that, a minor release can change it. The scaffolder writes a caret range into your workspace, so `bun update` stays inside the minor release you started on.
{% </callout> %}

## Install Bun

The SDK, its command-line tool, and the scaffolder all run on [Bun](https://bun.sh). On Linux and macOS:

```bash
curl -fsSL https://bun.sh/install | bash
```

On Windows, in PowerShell:

```powershell
powershell -c "irm bun.sh/install.ps1 | iex"
```

You need Bun 1.4 or newer:

```bash
bun --version
```

You do not need Node. The workspace `package.json` mentions a Node version in `engines`, but everything runs on Bun.

## Scaffold a workspace

One command, anywhere you like:

```bash
bun create hypercolor my-effects --template canvas --first aurora
```

That creates `my-effects/` with one starter effect named `aurora`, runs `git init`, installs the dependencies, and prints the next command to run. Check that it works:

```bash
cd my-effects
bun run build
```

You should see one line for the effect, ending in the path of the file it wrote:

```text
✓ aurora → /home/you/my-effects/dist/aurora.html (39.2 KB)
```

If you leave out the workspace name or `--template`, the scaffolder asks you for the name, the template, the first effect, and whether it should react to audio.

### Flags

| Flag | Effect |
| --- | --- |
| `--template <type>` | Starter template: `canvas`, `shader`, `face`, or `html`. |
| `--first <name>` | Name of the first effect. Defaults to `my-effect`. |
| `--audio` | Start from a version of the template that reacts to sound. The `html` template ignores it. With `face`, also add `audio: true` to the options in the generated `main.ts`, or the face gets no sound. |
| `--sdk-spec <spec>` | Where to get the `hypercolor` package. Defaults to the published version. See [local engine checkout](#developing-against-a-local-engine-checkout). |
| `--no-git` | Skip `git init`. |
| `--no-install` | Skip `bun install`. |

The target folder has to be empty or not exist yet.

## The templates

| Template | What you get | Authoring guide |
| --- | --- | --- |
| `canvas` | A TypeScript effect that draws on a Canvas2D context. Start here if you are not sure. | [TypeScript effects](@/effects/typescript-effects.md) |
| `shader` | A GLSL fragment shader plus a short TypeScript file that declares its controls. | [GLSL effects](@/effects/glsl-effects.md) |
| `face` | A full-screen page for an LCD: a pump cap, a strip, a panel. | [Display faces](@/effects/display-faces.md) |
| `html` | A single HTML file with no TypeScript and no build step. | [Raw HTML](@/effects/raw-html.md) |

The template only picks the first effect. Canvas effects, shaders, and faces can live side by side in one workspace.

## Workspace layout

A `canvas`, `shader`, or `face` workspace looks like this:

```text
my-effects/
  effects/
    aurora/
      main.ts          # one folder per effect; the folder name is its id
  package.json         # dependencies and the scripts below
  bun.lock
  bunfig.toml          # lets TypeScript import .glsl files as text
  biome.jsonc          # formatter and linter config
  tsconfig.json
  README.md
  .gitignore           # node_modules, dist, .DS_Store
```

A shader effect has a `fragment.glsl` next to its `main.ts`.

`dist/` appears the first time you build. It holds one HTML file per effect, and those files are what Hypercolor loads. Never edit them by hand; change the source and build again.

An `html` workspace has nothing to build, so the effect is the file you ship:

```text
my-effects/
  effects/
    aurora.html
  package.json
  bun.lock
  README.md
  .gitignore
```

## The package scripts

The scripts in `package.json` wrap the SDK's command-line tool:

| Script | What it does |
| --- | --- |
| `bun run build` | Build every effect into `dist/`. |
| `bun run build:one effects/aurora/main.ts` | Build one effect. |
| `bun run validate` | Check the built files. |
| `bun run ship` | Copy the built files into your user effects folder. |
| `bun run ship:daemon` | Upload the built files to a running Hypercolor. |
| `bun run add` | Scaffold another effect. Needs [one extra package](@/effects/dev-workflow.md#adding-more-effects-to-a-workspace). |
| `bun run check`, `bun run check:fix` | Lint and format with Biome. |

An `html` workspace has only `validate`, `ship`, and `ship:daemon`, and they work on `effects/*.html` directly. [Dev workflow](@/effects/dev-workflow.md) covers the loop these scripts belong to, and the [SDK CLI reference](@/effects/sdk-cli-reference.md) lists every flag.

### Type-checking

The build bundles your TypeScript without type-checking it. Your editor reports type errors as you work, and you can run the same check from the terminal:

```bash
bunx tsc --noEmit
```

If the workspace contains a shader effect, TypeScript also needs to be told what a `.glsl` import is. Create `effects/glsl.d.ts`:

```typescript
declare module "*.glsl" {
  const shader: string;
  export default shader;
}
```

The build works without this file. Only the type check complains.

## Developing against a local engine checkout

Skip this section unless you are changing the SDK or the engine itself. By default your workspace uses the published package. To use a checkout instead, clone Hypercolor next to where the workspace will live and install its SDK dependencies once:

```bash
git clone https://github.com/hyperb1iss/hypercolor.git
cd hypercolor/sdk
bun install
cd ../..
bun create hypercolor my-effects --template canvas \
    --sdk-spec "file:../hypercolor/sdk/packages/core"
```

The scaffolder writes whatever you pass into `package.json`:

```json
{
  "devDependencies": {
    "hypercolor": "file:../hypercolor/sdk/packages/core"
  }
}
```

The path is relative to the workspace, so this example expects `my-effects/` and `hypercolor/` side by side. You can also set `HYPERCOLOR_SDK_PACKAGE_SPEC` once instead of passing the flag every time.

{% <callout type="warning" title="Use file:, not link:"> %}
Bun's `link:` does not take a relative path. It looks the package up in a global registry that `bun link` fills, so a copied `link:` spec breaks `bun install` without saying why. Use `file:`.
{% </callout> %}

### Inside the Hypercolor repository

The effects that ship with Hypercolor live in `sdk/src/effects/` and `sdk/src/faces/` in the main repository, and they are built with `just` recipes instead of a scaffolded workspace. See [inside the Hypercolor repository](@/effects/dev-workflow.md#inside-the-hypercolor-repository).

## What next

- [Creating effects](@/effects/creating-effects.md) walks through your first effect, from the source to your lights.
- [Dev workflow](@/effects/dev-workflow.md) covers the build, install, and debug loop in detail.
- For worked examples, read the source of [the effects Hypercolor ships](https://github.com/hyperb1iss/hypercolor/tree/main/sdk/src/effects).
