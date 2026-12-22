# hypercolor

TypeScript SDK for writing [Hypercolor](https://github.com/hyperb1iss/hypercolor) lighting effects.

An effect is one function call: a name, some controls, and a function that draws a frame. The SDK runs the animation, puts your controls into the Hypercolor app, reads sound and input for you, and builds everything into a single HTML file that Hypercolor can load.

## Quick start

Create a workspace with the companion [`create-hypercolor`](https://www.npmjs.com/package/create-hypercolor) package:

```bash
bun create hypercolor my-effects --template canvas --first pulse
cd my-effects
bun run build
```

Replace `effects/pulse/main.ts` with this:

```typescript
import { audio, canvas, num, paletteControl } from "hypercolor";

export default canvas(
  "Pulse",
  {
    palette: paletteControl("Palette", ["SilkCircuit", "Aurora", "Synthwave"]),
    size: num("Size", [10, 60], 30),
  },
  (ctx, _time, controls) => {
    const { width, height } = ctx.canvas;
    const palette = controls.palette as (t: number, alpha?: number) => string;
    const { bass, beatPulse } = audio();

    ctx.fillStyle = "#04020e";
    ctx.fillRect(0, 0, width, height);

    const size = (controls.size as number) / 100;
    const radius = Math.min(width, height) * (size + beatPulse * 0.2);
    ctx.fillStyle = palette(bass * 0.5);
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, radius, 0, Math.PI * 2);
    ctx.fill();
  },
  { audio: true },
);
```

Build it and send it to a running Hypercolor:

```bash
bun run build
bun run ship:daemon
```

## Ways to write an effect

- **Canvas effects** with `canvas()`: draw each frame with the 2D canvas API.
- **Shader effects** with `effect()`: a GLSL fragment shader. Controls and sound arrive as uniforms.
- **Display faces** with `face()`: full-screen pages for devices with an LCD, such as pump caps. They can show sensors, the current track, network speed, and more.
- **Plain HTML**: a single hand-written page with a few `<meta>` tags and no build step.

## Command line

Inside a workspace, `bunx hypercolor` builds, checks, and installs effects:

```bash
bunx hypercolor build --all                           # write every effect to dist/
bunx hypercolor validate dist/*.html                  # check the built files
bunx hypercolor install dist/pulse.html --daemon      # upload to a running Hypercolor
bunx hypercolor install dist/pulse.html               # copy into your effects folder (Linux)
```

`bunx hypercolor add` creates another effect from a template. It borrows the templates from the scaffolder, so install that first:

```bash
bun add -d create-hypercolor
bunx hypercolor add ember --template canvas
```

The workspace scripts `bun run build`, `validate`, `ship`, and `ship:daemon` run the same commands.

## Documentation

- [Effects overview](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/_index.md)
- [Setup](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/setup.md)
- [Creating effects](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/creating-effects.md)
- [Dev workflow](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/dev-workflow.md)
- [TypeScript effects](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/typescript-effects.md)
- [GLSL effects](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/glsl-effects.md)
- [Display faces](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/display-faces.md)
- [Raw HTML effects](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/raw-html.md)
- [Controls](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/controls.md)
- [Audio](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/audio.md)
- [Palettes](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/palettes.md)
- [Color science for LEDs](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/color-science.md)
- [SDK API reference](https://github.com/hyperb1iss/hypercolor/tree/main/docs/content/effects/sdk-api-reference.md)

## Requirements and versions

You need Bun 1.4 or newer.

The package has the same version number as the Hypercolor release it belongs to. Before 1.0, a minor release can change the API.

To work against a local Hypercolor checkout, point the dependency at it with a `file:` path:

```json
{
  "devDependencies": {
    "hypercolor": "file:../hypercolor/sdk/packages/core"
  }
}
```

The scaffolder accepts the same path as `--sdk-spec` or in `HYPERCOLOR_SDK_PACKAGE_SPEC`.

## License

Apache-2.0
