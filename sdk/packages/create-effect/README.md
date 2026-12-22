# create-hypercolor

Scaffolder for [Hypercolor](https://github.com/hyperb1iss/hypercolor) effect workspaces.

One command gives you a Bun workspace with the [`hypercolor`](https://www.npmjs.com/package/hypercolor) SDK installed, a starter effect, and scripts to build, validate, and install it.

## Quick start

```bash
bun create hypercolor my-effects --template canvas
```

If you leave out the workspace name or `--template`, the scaffolder asks for them,
along with the first effect's name and whether it should react to audio. With both
on the command line it runs without prompts, and the first effect is called
`my-effect` unless you pass `--first`:

```bash
bun create hypercolor my-effects --template canvas --first aurora --audio
```

Then:

```bash
cd my-effects
bun run build          # write dist/aurora.html
bun run ship:daemon    # upload it to a running Hypercolor
```

To develop against a local Hypercolor engine checkout instead of the published
SDK, point the workspace's `hypercolor` dependency at it:

```bash
bun create hypercolor my-effects --template canvas \
    --sdk-spec "file:../hypercolor/sdk/packages/core"
```

## Templates

| Template | What you get                                    |
| -------- | ----------------------------------------------- |
| `canvas` | TypeScript effect with a Canvas2D draw function |
| `shader` | TypeScript effect with a GLSL fragment shader   |
| `face`   | A full-screen face for an LCD display           |
| `html`   | A single HTML file, no TypeScript or build step |

`--audio` starts from a version of the template that reacts to sound. The `html`
template ignores it. With `face`, also add `audio: true` to the options in the
generated `main.ts`, or the face gets no sound.

## Options

```
create-hypercolor-effect [name] [options]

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

## Adding more effects

Once a workspace exists, the `hypercolor` CLI inside it can scaffold more effects. It
borrows its templates from this package, so add it to the workspace once:

```bash
bun add -d create-hypercolor
bunx hypercolor add ember --template canvas
bunx hypercolor add skyline --template shader --audio
bunx hypercolor add flicker --template html
```

## Prerequisites

- Bun 1.4 or newer

## Documentation

See [Setup](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/setup.md) and [Dev Workflow](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/dev-workflow.md) for the full guide.

## License

Apache-2.0
