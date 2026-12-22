+++
title = "Architecture overview"
description = "How the Hypercolor daemon, its clients, and its drivers fit together, and where to read about each part."
weight = 80
sort_by = "weight"
template = "section.html"
+++

Hypercolor is a background service, the **daemon**, with everything else built around it. The daemon talks to the hardware, renders the effects, and keeps the state of your rig. The web UI, the terminal UI, the `hypercolor` command, the desktop app, and AI assistants are all clients of it. None of them touches a device directly, so they always agree about what the lights are doing.

{% <mermaid> %}
flowchart LR
    subgraph Clients
        UI[Web UI]
        TUI[Terminal UI]
        CLI[CLI]
        APP[Desktop app]
        AI[AI assistants]
    end
    subgraph Daemon
        API[REST, WebSocket, MCP]
        STATE[Rig, scenes, settings]
        RENDER[Render thread]
        INPUT[Audio, screen, keyboard, sensors]
        BUS[Event bus]
        DRIVERS[Drivers]
    end
    HW[(Your devices)]
    UI & TUI & CLI & APP & AI --> API
    API --> STATE
    STATE --> RENDER
    INPUT --> RENDER
    RENDER --> DRIVERS --> HW
    STATE --> BUS
    RENDER --> BUS
    BUS --> API
{% </mermaid> %}

By default the daemon listens on port `9420` and answers only the machine it runs on. [Security](@/api/auth-and-security.md) explains how to open it to your network.

## In this section

- [Render pipeline](@/architecture/render-pipeline.md): what happens during one frame, how the frame rate adapts, and when the daemon stops rendering to save power.
- [Event bus](@/architecture/event-bus.md): how parts of the daemon tell each other what changed.
- [Renderer internals](@/architecture/renderer-internals.md): how effects run, from built-in Rust effects to HTML pages in Servo, and how the GPU compositor works.

## The words used in the code

These mean the same thing in the code, the API, and these docs:

- **Rig:** all of your lights together.
- **Output:** one addressable run of LEDs on a device, such as a fan or a strip segment, placed on a canvas.
- **Zone:** a named part of the rig with its own layout. Each output belongs to one zone. Zones belong to the rig, so they stay the same whichever scene is on.
- **Scene:** what the zones show. A scene can cover every zone or only some of them, and several can be on at once. Each zone shows the topmost scene that covers it.
- **Layer:** one picture in a zone's stack, such as an effect, an image, a video, or your screen. Layers blend from bottom to top, and a layer can be limited to some of the zone's outputs.
- **Effect:** a program that draws an animation onto a canvas.
- **Face:** an HTML effect made for an LCD screen.

[Studio](@/studio/_index.md) is where you work with all of these.

## From effect to LED

Effects never address LEDs. They draw a picture on a canvas, 640×480 by default, and the daemon works out what color that picture has at the position of each LED. That is why one effect can run on a keyboard, a strip, and a wall panel without knowing about any of them, and why placing your devices well in the layout matters so much.

Effects draw at their own speed. A compositor called SparkleFlinger blends the newest picture from each one, so a slow web page never holds up the rest of the rig. The daemon aims for 60 frames per second, slows down in steps when the machine cannot keep up, and speeds up again when it can.

## How the code is organized

The daemon is Rust, split into many small crates with one-way dependencies:

{% <mermaid> %}
flowchart BT
    V[Shared vocabulary<br>hypercolor-color, hypercolor-types] --> E
    V --> DR
    P[Platform crates<br>one per operating system and capability] --> E
    A[Driver API and support<br>hypercolor-driver-api] --> DR[Drivers<br>hypercolor-hal and hypercolor-driver-*]
    V --> A
    A --> E[Engine<br>hypercolor-core]
    E --> D[hypercolor-daemon]
    DR --> D
    E --> C[Clients<br>CLI, TUI, desktop app]
    V --> W[Web UI<br>hypercolor-ui]
{% </mermaid> %}

- **Drivers do not depend on the engine.** A network driver needs only the driver API, so it can be written and tested on its own.
- **Operating system calls live in platform crates.** The engine asks for a screen frame or a key press without knowing which system it runs on.
- **Clients and daemon share their types.** Requests and responses are defined once, in `hypercolor-types`, and the Python client is generated from the same definitions.

The web UI is a WebAssembly app outside the Cargo workspace, so `cargo check --workspace` does not cover it.

If you are changing the code, two files in the repository go further. [`docs/ARCHITECTURE.md`](https://github.com/hyperb1iss/hypercolor/blob/main/docs/ARCHITECTURE.md) explains the boundaries and who owns which state, and [`AGENTS.md`](https://github.com/hyperb1iss/hypercolor/blob/main/AGENTS.md) lists every crate with the full dependency graph. [Contributing](@/contributing/_index.md) covers building and testing.

## Why it is built this way

| Choice | Reason |
|---|---|
| A daemon with clients | Lights keep running with no window open, and every interface sees the same state |
| Effects as web pages | Canvas and WebGL are widely known, and an effect is a single file you can share |
| Servo as the browser engine | It is written in Rust and embeds in the daemon, so there is no separate browser to install |
| A canvas instead of per-LED programs | Effects work on hardware their authors have never seen |
| Colors blended in linear light | Mixed colors behave like mixed light, without muddy midpoints |
| One mechanism for events and another for streams | A client must not miss that a device disconnected, but it only ever wants the newest frame |
