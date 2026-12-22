+++
title = "Effects"
description = "Make your own lighting: how effects work, which way of writing one suits you, and where every part of the SDK is documented."
sort_by = "weight"
weight = 0
template = "section.html"
+++

An effect is a picture that moves. It paints a canvas, Hypercolor reads the color of that canvas at the position of each LED, and your lights show the result. If you can draw on a web page, you can make one.

You do not have to write any to enjoy Hypercolor. The [catalog](@/effects/catalog.md) lists the effects and faces that come with it, and [effects and controls](@/studio/effects-and-controls.md) shows how to apply and adjust them. This section is for making your own.

## How it works

{% <mermaid> %}
graph LR
  A[Your effect draws a canvas] --> B[Layers and zones are blended]
  B --> C[Colors are read at each LED's position]
  C --> D[Lights]
{% </mermaid> %}

The canvas is 640×480 unless someone changed it, and it is redrawn up to 60 times per second. Two habits follow from that, and they make one effect work on a 24-LED ring, a keyboard, and a wall of strips:

- **Read the canvas size every frame** instead of assuming it.
- **Animate from elapsed time** instead of counting frames, because the frame rate drops when the computer is busy.

The third habit is about the lights. LEDs sit far apart and look brighter and paler than a monitor, so big shapes, saturated colors, and real darkness work best. [Color science](@/effects/color-science.md) explains why.

## Pick a way to write it 🎯 { #pick-an-authoring-path }

| You want to | Write | Start at |
|---|---|---|
| Draw shapes, particles, or anything with memory | A canvas effect in TypeScript | [TypeScript effects](@/effects/typescript-effects.md) |
| Compute every pixel: noise, plasma, tunnels | A shader | [GLSL effects](@/effects/glsl-effects.md) |
| Fill a small screen with something readable | A display face | [Display faces](@/effects/display-faces.md) |
| Port one file, or skip the build tools | A single HTML page | [Raw HTML](@/effects/raw-html.md) |
| Add an effect that is compiled into Hypercolor | A Rust renderer | [Native Rust effects](@/effects/native-rust-effects.md) |

If you are not sure, take the first one. [Creating effects](@/effects/creating-effects.md) goes from an empty folder to your own effect on your lights.

You can also let a coding agent write it. It can install each version, read the errors, and look at the picture by itself. [Prompting a model](@/effects/ai-prompt-template.md) has a prompt that works without any setup, and [agents](@/agents/_index.md) shows how to connect one.

## Set up and iterate

- [Setup](@/effects/setup.md) installs Bun and creates a workspace from a template.
- [Dev workflow](@/effects/dev-workflow.md) covers the loop: build, send it to Hypercolor, read errors, adjust.
- [Troubleshooting](@/effects/troubleshooting.md) explains each build error, and what to do when an effect is black or frozen.
- [Publishing](@/effects/publishing.md) is for sharing what you made.

## Look things up

- [Controls](@/effects/controls.md): sliders, colors, dropdowns, presets, and how they reach your code
- [Palettes](@/effects/palettes.md): the named palettes and how to sample them
- [Audio](@/effects/audio.md): every field you can read from the music, and which one to use
- [Performance](@/effects/performance.md): behaving well at every frame rate
- [SDK API reference](@/effects/sdk-api-reference.md): everything the `hypercolor` package exports, including keyboard, mouse, and touch input
- [SDK CLI reference](@/effects/sdk-cli-reference.md): the commands that build, check, and install
