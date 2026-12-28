# Working in an SDK workspace

A workspace has a `package.json` that lists the npm package `hypercolor`, with sources in
`effects/<id>/main.ts` and builds in `dist/`. Two commands share a name: `bunx hypercolor` is
the authoring tool inside the workspace, and `hypercolor` controls the running system.

## The loop

```bash
bun run build            # effects/<id>/main.ts to dist/<id>.html
bun run ship:daemon      # validate, then upload dist/*.html
hypercolor effects activate <id> --zone Desk     # once; later uploads hot swap
hypercolor effects console --level warn
hypercolor effects capture -o fx.png
```

Edit the TypeScript, never `dist/`. Console line numbers point into the built file; build
without `--minify` and search it to get back to the source. GLSL errors show up only in the
console, because the build does not compile shaders. It does not check types either; run
`bunx tsc --noEmit`.

`bunx hypercolor build --all --watch` rebuilds on every save. It updates the lights by itself
only when the owner has listed the `dist` folder under `extra_effect_dirs` in the
`[effect_engine]` config section. In that setup do not install as well, or the effect is
listed twice.

## Pick the right install

| Command | What happens |
|---|---|
| `bun run ship:daemon`, `bunx hypercolor install <file> --daemon` | Uploads. Replaces the effect with the same file name, and running layers switch over |
| `hypercolor effects install <file>` | The same upload. The only one of these that can send an API key |
| `bun run ship`, `bunx hypercolor install <file>` | Copies into the user effects folder. Never replaces: it adds `<id>-2.html`. Linux only; elsewhere the folder is not one Hypercolor reads |

## One effect at a time

```bash
bunx hypercolor build effects/ember/main.ts
bunx hypercolor validate dist/ember.html --strict --json
bunx hypercolor add ember --template canvas      # canvas, shader, face, or html
```

`add` needs the scaffolder in the workspace first: `bun add -d create-hypercolor`. To start a
workspace from nothing, use `bun create hypercolor my-effects --template canvas --first ember`.

A single hand-written HTML file does not need any of this. Use the main loop.
