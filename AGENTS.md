# Hypercolor

Open-source RGB lighting orchestration engine for Linux, Windows, and macOS, written in Rust.

## Quick Start

```bash
# Primary interface: use justfile recipes
just verify          # Boundary checks + fmt + lint + test (run after every change)
just check           # Type-check without building
just build           # Debug build (dev profile)
just build-preview   # Near-release performance, fast compile
just release         # Full release build (LTO, stripped)

# Run
just daemon          # Daemon on :9420 (preview profile, debug logging, Servo and wgpu on by default)
just daemon-servo    # Same daemon through the Servo cache wrapper, for repeated launches
just tui             # TUI client (auto-starts daemon)
just app             # Unified desktop app with system tray
just cli             # CLI tool (`hypercolor`)
just dev             # Daemon + UI dev server together, with generated effects

# UI / SDK
just ui-dev          # Leptos dev server on :9430, proxies API to :9420
just sdk-dev         # Watch-rebuild the SDK packages
just face-dev X      # Face loop: build, install, assign to simulators, rebuild on save
just effects-build   # Build all HTML effects -> effects/hypercolor/*.html
just effect-build X  # Build single effect by name

# Testing
just test            # All workspace tests
just test-crate X    # Test specific crate
just test-one X      # Run single test by name pattern
just linux-guest-proof run X  # Linux installer scenario in a rootless systemd guest

# Quality
just lint            # Clippy with -D warnings
just lint-fix        # Clippy auto-fix
just deny            # License + advisory audit (cargo-deny)
just doc-open        # Build and open API docs
```

`just --list` prints every recipe. Cargo recipes route through
`scripts/cargo-cache-build.sh` (`.ps1` on Windows), which manages sccache/ccache,
lld on Linux, and cache locations; Servo recipes go through
`scripts/servo-cache-build.sh`. Run Cargo by hand only through those wrappers, or the
build misses the caches every worktree shares.

## Project Structure

```
crates/
  hypercolor-color/                # Color kernel: pixel types, conversions, hex, blending, device encoding; bottom of the graph
  hypercolor-skills/               # Leaf: the guides for AI agents that run Hypercolor, compiled into the daemon (MCP) and the CLI (`hypercolor skill`)
  hypercolor-types/                # Shared data vocabulary above the color kernel, for everything that crosses a crate boundary
  hypercolor-core/                 # Engine: render loop, device backends, Servo effect renderer, event bus, spatial sampler, input pipeline, scene/session management
  hypercolor-hal/                  # Hardware abstraction: USB/HID/SMBus protocol encoding and transport for the local driver families
  hypercolor-gpu-frame/            # Neutral imported-GPU-frame vocabulary (format, timings, origin, leases) shared by every interop crate
  hypercolor-worker-retention/     # Leaf: process-wide reaper for workers that outlive bounded shutdown
  hypercolor-video-decode/         # Leaf: video through each platform's own decoder (Media Foundation, AVFoundation, an ffmpeg process on Linux)
  hypercolor-pipewire-interop/     # Audited XDG Portal + PipeWire capture boundary (native on Linux, stubs elsewhere)
  hypercolor-linux-gpu-interop/    # Linux GPU import boundary: Servo GL frames, and PipeWire DMA-BUF screen frames with GPU reduction
  hypercolor-linux-input/          # Linux evdev host keyboard and pointer capture
  hypercolor-linux-session/        # Linux session/power monitors, systemd notify, procfs, parent-death guard, startup CPU scheduling class
  hypercolor-macos-capture/        # macOS ScreenCaptureKit acquisition and retained frame ownership
  hypercolor-macos-gpu-interop/    # macOS IOSurface/Metal texture import boundary
  hypercolor-macos-input/          # macOS CGEventTap keyboard and pointer capture
  hypercolor-macos-media/          # macOS now-playing media Automation adapters
  hypercolor-macos-session/        # macOS session and system-power monitoring
  hypercolor-macos-owner/          # Shared durable macOS daemon ownership, launchd adapter, kqueue lifetime guard, the app's update control socket
  hypercolor-windows-gpu-interop/  # Windows D3D11/Vulkan texture import boundary
  hypercolor-windows-pawnio/       # Windows SMBus access via the PawnIO kernel driver, with a broker service; stubbed on other platforms
  hypercolor-windows-capture/      # Windows DXGI Desktop Duplication screen capture
  hypercolor-windows-input/        # Windows Raw Input host keyboard and pointer capture
  hypercolor-windows-session/      # Windows session and power event monitors
  hypercolor-windows-telemetry/    # Windows WMI/PawnIO sensors and board identity (stubs elsewhere)
  hypercolor-windows-helper/       # Signed elevated helper for Windows privileged operations
  hypercolor-windows-launcher/     # Stable Windows launcher and update recovery bootstrap, the programs outside release units
  hypercolor-windows-install-native/ # Audited Win32 process, service, firewall, registry and token calls behind the Windows install platform
  hypercolor-platform-fs/          # Audited platform filesystem operations
  hypercolor-install/              # Transactional release installer library: install journal, coordinator, Linux systemd, macOS launchd and Windows machine platforms, payload validation
  hypercolor-persistence/          # Durable file replacement and the process-wide flush registry every store writes through
  hypercolor-driver-api/           # Stable trait/type boundary between the daemon and all driver implementations
  hypercolor-driver-support/       # Native credential, discovery, device-session, bounded HTTP, and framing services layered on the driver API
  hypercolor-driver-conformance/   # Contract tests every driver runs against its own emulator (dev-dependency only)
  hypercolor-driver-builtin/       # Compile-time bundle assembling HAL + network drivers into a registry via feature flags
  hypercolor-driver-hue/           # Philips Hue Bridge driver (Entertainment API over DTLS)
  hypercolor-driver-nanoleaf/      # Nanoleaf panels driver (HTTP pairing + UDP external control)
  hypercolor-driver-wled/          # WLED driver (DDP / E1.31 sACN streaming)
  hypercolor-driver-govee/         # Govee smart-lighting driver (LAN UDP + Govee Cloud API)
  hypercolor-driver-lifx/          # LIFX LAN driver: bulbs, multizone strips, and matrix lights over UDP
  hypercolor-driver-twinkly/       # Twinkly per-LED driver (REST login + real-time UDP frames)
  hypercolor-driver-wiz/           # WiZ driver (UDP JSON setPilot, optional signed commands)
  hypercolor-driver-yeelight/      # Yeelight driver (LAN control, music mode for frame streaming)
  hypercolor-driver-pixel/         # Generic pixel controller driver: E1.31 sACN, Art-Net, DDP to configured hosts
  hypercolor-pixel-protocols/      # Leaf: DDP, E1.31, Art-Net packet encoders and DMX universe math
  hypercolor-driver-adalight/      # Adalight and HyperSerial AWA serial LED driver: manually configured ports, no USB-id claiming
  hypercolor-openrgb-sdk/          # Clean OpenRGB SDK protocol client
  hypercolor-driver-openrgb/       # OpenRGB fallback bridge driver (opt-in)
  hypercolor-openrgb-host/         # OpenRGB host integration: binary detection, server probe, install hints, permissions, managed config dir, headless server launch
  hypercolor-network/              # Driver module registry and capability-filtered dispatch, network and local alike
  hypercolor-daemon/               # Daemon binary: render-loop host + REST/WebSocket/MCP server on :9420
  hypercolor-cli/                  # Package `hypercolor`: the CLI binary plus the `hypercolor_cli` extension library
  hypercolor-tui/                  # Ratatui terminal UI library, launched via `hypercolor tui`
  hypercolor-app/                  # Unified desktop app shell: supervises the daemon, owns the tray, handles autostart and single-instance
  hypercolor-leptos-ext/           # Leptos 0.8 extension helpers for the web UI
  hypercolor-ui/                   # Leptos 0.8 CSR web UI (WASM, Trunk), EXCLUDED from workspace
sdk/                       # TypeScript SDK for HTML effects and faces (Bun monorepo)
python/                    # Python client: hand-written surface over a generated OpenAPI client (uv)
e2e/                       # Playwright suite against a hermetic local stack (`just e2e`)
packaging/, nix/, udev/    # Distribution: systemd, launchd, Docker, AUR, Homebrew, the Nix flake, device rules
data/drivers/vendors/      # Canonical device database, one TOML per vendor, consumed by `just compat`
data/compat/               # Generated compatibility matrix outputs (JSON + markdown snippets)
docs/specs/                # Implementation specs (numbered)
docs/design/               # Design documents (numbered)
docs/archive/              # Superseded plans, shipped decisions, stale snapshots
docs/content/              # Public documentation (Zola site at https://hyperb1iss.github.io/hypercolor)
.agents/                   # AI agent skills and agent definitions (`.claude` links here)
skills/                    # Generated stubs that send an agent to `hypercolor skill get`; the guides are in crates/hypercolor-skills
```

## Crate Dependency Graph

Arrows point from a crate to the crates that depend on it. Direct edges already
implied by a longer path are left out, so read reachability here and exact
dependencies from the manifests. Dotted edges are optional or platform-only.

```mermaid
graph TD
    C[hypercolor-color] --> T[hypercolor-types]
    T --> HAL[hypercolor-hal]
    T --> CORE[hypercolor-core]
    T --> LI & MC & MI & MO & WT & WI & OH
    HAL --> CORE
    GF[hypercolor-gpu-frame] --> LGI & MGI & WGI & CORE & D
    SK[hypercolor-skills] --> D & CLI
    WR[hypercolor-worker-retention] --> HAL & CORE & LI & MI & WI & MS
    VD[hypercolor-video-decode] --> CORE
    PWI[hypercolor-pipewire-interop] --> CORE & LGI
    C --> LGI
    LGI[hypercolor-linux-gpu-interop] --> CORE
    LI[hypercolor-linux-input] --> CORE
    MC[hypercolor-macos-capture] --> CORE
    MC -.->|screen-capture| MGI
    MGI[hypercolor-macos-gpu-interop] --> CORE
    MI[hypercolor-macos-input] --> CORE
    MM[hypercolor-macos-media] --> CORE
    MO[hypercolor-macos-owner] --> D[hypercolor-daemon] & APP[hypercolor-app]
    MO -.->|macOS only| CLI[hypercolor-cli]
    WGI[hypercolor-windows-gpu-interop] --> CORE
    WT[hypercolor-windows-telemetry] --> CORE
    WPI[hypercolor-windows-pawnio] --> WT
    WPI -.->|Windows only| HAL & INST
    WC[hypercolor-windows-capture] --> CORE & WGI
    WI[hypercolor-windows-input] --> CORE
    CORE --> LS[hypercolor-linux-session] & WS[hypercolor-windows-session] & MS[hypercolor-macos-session]
    LS --> D & APP
    LS -.->|Linux only| OH
    WS & MS --> D
    WH[hypercolor-windows-helper]
    PFS[hypercolor-platform-fs] --> PER[hypercolor-persistence] & DAPI & MO
    PFS -.->|Windows only| WPI
    PER --> CORE
    T --> DAPI[hypercolor-driver-api]
    DAPI & PER --> DS[hypercolor-driver-support]
    DAPI & DS --> HUE[hypercolor-driver-hue]
    DAPI & DS --> NL[hypercolor-driver-nanoleaf]
    DAPI & DS --> WLED[hypercolor-driver-wled]
    DAPI & DS --> GV[hypercolor-driver-govee]
    PP[hypercolor-pixel-protocols] --> WLED & PX[hypercolor-driver-pixel]
    DAPI & DS --> PX
    DAPI & DS --> ADA[hypercolor-driver-adalight]
    DAPI & DS --> LX[hypercolor-driver-lifx]
    DAPI & DS --> TW[hypercolor-driver-twinkly]
    DAPI & DS --> WZ[hypercolor-driver-wiz]
    DAPI & DS --> YL[hypercolor-driver-yeelight]
    ORS[hypercolor-openrgb-sdk] & DAPI & DS --> ORD[hypercolor-driver-openrgb]
    DS --> CORE
    ORS & PER --> OH[hypercolor-openrgb-host]
    OH --> D & APP & CLI
    DAPI --> DC[hypercolor-driver-conformance]
    DAPI --> NET[hypercolor-network]
    CORE & DAPI & HAL & HUE & NL & WLED & GV & LX & TW & WZ & YL & PX & ADA & ORD & DS & NET --> DB[hypercolor-driver-builtin]
    CORE & DAPI & DB & DS & NET & PFS --> D[hypercolor-daemon]
    CORE --> CLI[hypercolor-cli]
    PFS --> INST[hypercolor-install] --> CLI
    WIN[hypercolor-windows-install-native] -.->|Windows only| INST
    PFS & INST --> WL[hypercolor-windows-launcher]
    MO -.->|macOS only| INST
    INST -.->|Windows; macOS managed-update only| APP
    CORE --> TUI[hypercolor-tui]
    TUI -.->|optional| CLI
    CORE & T --> APP[hypercolor-app]
    T --> UI[hypercolor-ui<br><i>excluded from workspace</i>]
    LE[hypercolor-leptos-ext] --> UI & D & TUI
```

`hypercolor-windows-helper` is a standalone signed binary with no workspace
dependencies; `hypercolor-app` invokes it as a subprocess for privileged
Windows operations, and likewise supervises the daemon as a subprocess rather
than linking it.

`hypercolor-driver-conformance` is a dev-dependency of every standalone driver and
ships in nothing.

Do NOT create cross-crate circular dependencies. `hypercolor-hal` must NEVER depend
on `core` (would be circular). Network drivers depend on `driver-api`, not on `core` directly.

**Platform layer (Design 72).** Shared engines in `core` and the daemon own
lifecycle, publication, and policy; platform crates own native acquisition and
OS calls behind one seam per capability, compile on every target via stubs,
and produce neutral vocabulary (`hypercolor-types`, `hypercolor-gpu-frame`)
rather than mirroring it. `cfg(target_os)` is allowed only inside platform
crates and at composition roots (`daemon/src/{process.rs,session.rs,
startup/services.rs,render_thread/gpu_device.rs,render_thread/sparkleflinger/
gpu/{runtime.rs,native_screen.rs},domain/input_configuration/capture.rs,
api/system/audio.rs}` plus `core/src/input/{media.rs,audio/mod.rs}` until their
seams land). That list is the goal, and older files still break it.
`just platform-cfg-budget-check` (`scripts/check-platform-cfg-budget.sh`) counts
every non-test file in core and the daemon whose cfg predicate (attribute,
`cfg!`, or `cfg_attr`) names `target_os`, `target_family`, `unix`, or `windows`,
skipping comments, strings, test files, and `cfg(test)` items. The script holds
the budget, which only ratchets down: when a seam lands and the count falls,
lower the budget there. The check runs inside `just verify` and the Rust
Check / Shared CI job, and lists the files when the count grows. Never add a
`Macos*`/`Windows*`/`Linux*` type, variant, or field to shared code; carry
per-platform facts as data (`Option`, unit variants, opaque diagnostics
envelopes). See `docs/design/72-cross-platform-boundary-review.md`.

`hypercolor-leptos-ext::ws` (feature `ws-core`, pure, no leptos/wasm) is the
single definition of the daemon's preview, spectrum, and screen-zone binary
WebSocket frames: the daemon's encoders conform to it (round-trip tested in
`daemon/src/api/ws/tests.rs`, byte-exact goldens in
`daemon/tests/ws_golden_tests.rs`), and both the web UI and the TUI decode with
it. LED color frames (tag `0x01`) are the exception and are encoded in
`daemon/src/api/ws/cache.rs`. Never hand-roll those frame layouts.

`hypercolor-types::api` is the single definition of the REST request/response
contracts, one module per domain (assets, attachments, backups, capture,
config, controls, devices, diagnose, displays, drivers, effects, layouts,
library, output, scene, scenes, simulators, system, updates) plus the shared
`envelope` module that owns `ApiResponse`, `ListResponse`, `PageInfo`, and
`ApiErrorBody`. The daemon serializes these types; the web UI, the TUI, the
CLI, the tray, and the desktop app shell deserialize them, and the Python
client is generated from the same schemas. Every collection route answers
`ListResponse { items, total, page }` (registered through
`OperationDoc::get_list`), where `page` is present only on the routes that
genuinely page; an OpenAPI test refuses any enveloped read whose `data` is a
bare array. `GET /effects/console` is a cursor window over a log,
`{ entries, next_seq, truncated }`, not a collection. Check the generated
OpenAPI document before assuming a collection is paged. Diagnostic telemetry
(system status internals, metrics) deliberately stays daemon-local; clients
consume tolerant subsets.
When adding or changing an endpoint in a shared domain, change the type in
`hypercolor-types::api`, never a hand-mirrored copy.

## Architecture

### Rig, Zones, Scenes, Layers

- **Zones belong to the rig.** A zone is a durable partition of the rig's LED outputs with
  its own layout. The rig keeps one `ZoneRecord` per LED zone (id, name, color, audio routing,
  layout) in `SceneManager` (`core/src/scene/`), the only thing that changes one.
- **A scene says what zones show.** For each zone it covers it holds a `ZoneLook`: a layer
  stack plus brightness and power. It may cover only some zones.
- **Several scenes can be on at once.** `PriorityStack` holds them, and each zone shows the
  highest entry that covers it. The Default scene covers the whole rig and stays at the bottom.
- **Layers stack bottom to top** inside a zone. A `LayerScope` limits a layer to some of the
  zone's outputs. A screen's face is a layer of the zone that places the screen.

Call them zones, never rooms.

### Render Pipeline

The daemon runs a render loop on a dedicated thread, targeting adaptive FPS (10/20/30/45/60).
`daemon/src/render_thread.rs` opens with the current loop; `frame_executor.rs` runs one frame:

```
input_publication                 → Off the loop: samples every source at the highest live demand and publishes latest values plus bounded events
build_frame_scene_snapshot()      → Capture the resolved zones, transition, output power, and live control state
frame inputs                      → Read the published audio, screen, interaction, and sensor data; the frame never waits on a source
frame_composer::compose_frame()   → Each producer runs at its own cadence; SparkleFlinger latches the newest surface per producer and blends into canonical RGBA (640×480 default, configurable)
LED sampling                      → Map pixels to LED positions → ZoneColors, on the CPU (`SpatialEngine`) or the GPU sampler. A single-zone scene samples the composed canvas; a multi-zone scene on the GPU keeps each zone in its own texture and samples each with that zone's plan in one dispatch (Spec 86)
BackendManager::write_frame()     → Group by device, queue async sends
bus lanes                         → Publish frame data, previews, and timing metrics
```

`FpsController` auto-shifts between tiers: downshifts fast on budget misses, upshifts
slowly on sustained headroom. With no output and no preview demand the loop parks.

### Event Bus

`HypercolorBus` (`core/src/bus/mod.rs`) splits traffic by shape:

- **Broadcast** (256 capacity): discrete events (device connected, effect changed).
  Publishing never blocks. A subscriber that falls more than the capacity behind gets
  `Lagged` and loses the oldest events, so resync from state after a lag.
- **Watch lanes** (`BusLanes`, latest value): LED frames, spectrum, the canvas previews
  (render, scene, screen, and web viewport, as RGBA `CanvasFrame`), screen zones, and zone
  previews. Subscribers skip stale frames automatically. Lanes report their receivers, and
  that count is the demand signal that wakes or parks the loop.

Rule of thumb: events are broadcast, data streams are watch.

### Key Traits

- **`DeviceBackend`** (`driver-api/src/backend.rs`): hardware communication.
  Discovery adopts devices before connect; frame and display sinks own hot-path delivery.
  Long-running I/O is dispatched internally. Drivers keep their connections in `SessionTable`
  (`driver-support/src/session.rs`): one generation per device at a time, opens run on tasks
  the table owns so a cancelled connect leaves no native work behind, disconnect revokes every
  retained sink and releases the transport, and `retire` does that for a whole backend, refuses
  new sessions, and waits for everything in flight. `hypercolor-driver-conformance` holds that
  contract as one shared test.
- **`EffectRenderer`** (`core/src/effect/traits.rs`): polymorphic renderer implemented by
  `ServoRenderer` and the CPU builtins in `core/src/effect/builtin/`. There is no native GPU
  shader renderer; wgpu drives the SparkleFlinger compositor instead.
  Input: `FrameInput` (timing, audio, interaction, screen, sensors, sources, canvas size).
  Output: `render_into` fills a `Canvas`; `render_output` may return a GPU-resident frame.
- **`ManagedSource`** (`core/src/input/traits.rs`): the base input-source trait, requiring `name`,
  `start`, `stop`, `sample`, and `is_running`, and refined by `AudioSource`, `ScreenSource`,
  `InteractionSource`, and `DataSource` via `SourceRoleBinding`. One broken source never crashes
  the render loop.
- **`Protocol`** (`hal/src/protocol.rs`): USB/HID wire-format encoding per device family.
  See hal-driver-development skill for implementation patterns.

### AppState

`AppState` (`daemon/src/app_state.rs`) is injected into every Axum handler. The serialized
device path sits behind a `Mutex` (`BackendManager`, and `DeviceLifecycleManager` inside the
discovery runtime); `EffectRegistry` is read-heavy and uses `RwLock`; `InputManager` is a
cloneable handle that locks internally.
Scene, layout, effect, output, and spatial state is not reached through raw locks at all: it
lives behind domain services (`SceneService`, `SpatialService`, and the contexts in
`AppState::domains`), which own their own commit ordering and event publication. Mutate
through them, never around them.

## UI Crate

`hypercolor-ui` is **excluded from the Cargo workspace**. `cargo check --workspace` does NOT
cover it. Build and test separately:

```bash
just ui-dev          # Dev server on :9430, proxies API to :9420
just ui-test         # Run UI crate tests
just ui-build        # Production build
```

Tech stack: Leptos 0.8 CSR, Tailwind v4 over the Luminary tokens in `tokens/`, wasm-bindgen, leptos_icons.
Trunk orchestrates Tailwind compilation before WASM build (see `crates/hypercolor-ui/Trunk.toml`).

**Design system:** `docs/DESIGN-SYSTEM.md` is the canonical Luminary style guide:
token architecture, color, typography, motion, glass, ambient reactivity, and
component patterns. All UI design work follows it; §14 is the rules checklist.

**Gotcha:** `leptos_icons::Icon`'s `style` prop accepts `MaybeProp<String>`: it takes
`&str` or `String`, NOT closures. Use conditional rendering to vary icon styles reactively.

**Never poll from the browser.** A timer-driven fetch loop anywhere in the UI is a
fatal defect. The daemon relays every `HypercolorBus` event to ws `events`
subscribers, and `WsManager`/`WsContext` expose them as hint signals
(`last_device_event`, `last_scene_event`, `last_extension_event`, and the rest). To make a
`LocalResource` live, read a hint-derived signal inside its fetcher. Daemon
extensions push their own state changes as
`HypercolorEvent::ExtensionStateChanged { source, kind, payload }`; the relay and
the `last_extension_event` hint carry them with no OSS changes. Events are not
replayed across a socket gap, so also fold `connection_generation` (bumps on every
ws open) into fetcher epochs to refetch after reconnects. One-shot handshakes
with server-driven pacing (device-authorization login) are protocol, not polling.

## SDK

TypeScript SDK for building HTML effects and faces, managed with **Bun**:

```bash
just sdk-install         # bun install
just sdk-dev             # Watch-rebuild the SDK packages
just sdk-build           # Build packages
just effects-build       # Build all effects and faces -> effects/hypercolor/*.html
just effect-build NAME   # Build single effect
just face-build NAME     # Build single face
just effect-sheet NAME   # Contact sheet of an input effect under scripted keys and touches
```

`effects/hypercolor/` is generated build output (gitignored). Never hand-edit, never commit.
Make changes in `sdk/src/effects/` or `sdk/src/faces/` and regenerate.

## Build Profiles

| Profile   | Command              | Use For                                                                                                              |
| --------- | -------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `dev`     | `just build`         | Edit-compile loops. Hypercolor crates at opt-level 1, `core`/`daemon`/`hal` and dependencies at 2, Servo/mozjs at 3. |
| `preview` | `just build-preview` | Local testing. Like dev but disables debug-assertions and overflow-checks in Hypercolor crates.                      |
| `release` | `just release-bin`   | Distribution. LTO, codegen-units=1, panic=abort, stripped. `just release` wraps it in the full bundle.               |

The daemon defaults to `preview` profile (`just daemon`) for responsive local iteration
without the runtime cliffs of unoptimized Servo.

## Conventions

- **Edition 2024**. `rust-version` is the minimum (1.95); `rust-toolchain.toml` pins the toolchain everything is built and linted with
- **Tests:** integration and public-API coverage lives in `tests/` directories, named `{feature}_tests.rs`. Small private-internals unit tests may use `#[cfg(test)]` modules; avoid large inline test bodies.
- **`unsafe_code` is forbidden** workspace-wide by default. The audited opt-outs are `linux-gpu-interop`, `linux-session`, `macos-capture`, `macos-gpu-interop`, `macos-input`, `macos-media`, `macos-session`, `pipewire-interop`, `windows-gpu-interop`, `windows-pawnio`, `windows-capture`, `windows-input`, `windows-session`, `windows-helper`, `windows-install-native`, `windows-launcher`, `platform-fs`, `video-decode`, and `hypercolor-app` (Win32 power-event FFI); each denies `clippy::undocumented_unsafe_blocks`
- **Clippy pedantic** at deny level; see `Cargo.toml` for allowed exceptions
- **`unwrap()` is forbidden**: use `?`, `.ok()`, `expect("reason")`, or handle errors properly
- **`thiserror`** for library errors, **`anyhow`** for application errors
- **Bounded I/O:** drivers read HTTP through `hypercolor_driver_support::http` and delimited streams through `framing`. `deny.toml` bans a direct `reqwest` dependency in driver crates, so every reply has a deadline and a byte cap
- **`tracing`** for all logging (never `println!` in library code)
- **Serde** with `#[serde(rename_all = "snake_case")]` on enums, `#[serde(default)]` for compat
- **Conventional commits**: `feat(scope):`, `fix(scope):`, `refactor(scope):`, etc.
- **1.x stability**: `docs/content/api/stability.md` lists the interfaces semver covers from 1.0 (REST, WS frames and events, config schema, backups, effect SDK, Python client, CLI `--json` and exit codes, MCP tools). Changes to them are additive only; removals wait for 2.0. Config schemas 4 through current and backup schemas 1 through current must keep loading, and both have frozen release fixtures that prove it
- **No inventory counts in docs.** Never write a tally of things that grow (effects, tools, drivers, vendors, devices, crates, routes, modules, recipes) in docs, skills, READMEs, or this file; it rots. Name the kinds and link to the list or give the command that prints it. Real specifications stay: canvas size, FPS tiers, buffer capacities, ports, limits, wire sizes. Generated blocks may keep their numbers
- **Apache-2.0** license

### This repository is public

So are its commit messages, pull requests, and release notes. Keep private products, the
company's registration and identity checks, account and vault names, subscription tiers, and
what a service costs us out of all of them. Say which variables a job reads and how to check
them; the owner's account setup is documented privately. Name an extension seam for what it
does, never for the product that uses it. `just oss-boundary-check-strict` catches known
markers, in `just verify` and on every pull request, and
[the boundary doc](docs/design/69-oss-internal-boundary.md) has the full line.

### Emoji

Expressive, not excessive. One per heading max. Never multiple in a row.

**Use:** 💜 (brand) 🔮 (magic/future) ⚡ (energy/fast) 💎 (quality) 🌈 (variety) 🌊 (flow)
🎯 (goals) 🔥 (important, sparingly) 🪄 (automation) 🧪 (experiments) 🦋 (transformation)

**Never use:** 🚀 (dead) ✨ (filler) 💯 (try-hard) 🙏 (ambiguous) 👀 (overused)

In terminal output, emoji serve as status indicators, not decoration. In docs, they belong
in section headers only, not body text. See `~/dev/conventions/shared/STYLE_GUIDE.md` for
the full SilkCircuit emoji philosophy.

## API Surface

The daemon exposes REST + WebSocket on `:9420` (Axum):

- `GET /api/v1/effects`: List all effects
- `POST /api/v1/effects/{id}/apply`: Apply an effect to a zone
- `GET/PATCH /api/v1/scene`: Read or update the live scene
- `POST /api/v1/scene/deactivate`: Take the active scene off, or a named scene or some zones, down to the scenes beneath
- `POST /api/v1/scene/clear`: Clear one zone or the whole live scene
- `PATCH /api/v1/scene/zones/{zone}/layers/{layer}/controls`: Update live controls
- `GET /api/v1/scene/zones`: The live scene's zones; `PATCH .../zones/{zone}` sets power, brightness, audio, name, color, and order
- `GET /api/v1/devices`: Known devices
- `GET/POST/DELETE /api/v1/library/favorites`: Favorites CRUD
- `GET/POST /api/v1/scenes` + `POST /api/v1/scenes/snapshot`: Scene management
- `POST /api/v1/scenes/{id}/activate`: Scene activation
- `GET/POST /api/v1/layouts`: Spatial layout CRUD
- `WebSocket /api/v1/ws`: Real-time state (events, canvas frames, metrics, spectrum)
- **MCP server** at `/mcp`, off until `[mcp] enabled = true`: tools, resources, and prompt
  templates for AI integration, defined in `crates/hypercolor-daemon/src/mcp/`

Response envelope: `{ data: T, meta: { api_version, request_id, timestamp } }`. The full route
list is `docs/content/api/rest.md`, generated from the daemon's OpenAPI document.

## Gotchas

- **EffectRenderer is Send not Sync.** Wrap in `Mutex`, not `RwLock`. This is by design:
  Servo's renderer is single-threaded.
- **Canvas defaults to 640x480 but is configurable.** Flow dimensions from `daemon.canvas_width`
  and `daemon.canvas_height` through the engine; never hardcode. Both canvas size and target
  FPS retune live: a new size reaches the frame executor inside a layout transaction, which runs
  `RenderCaches::prepare_canvas_resize` before the scene commit and `commit_canvas_resize` with
  it, and `RenderLoop::set_tier` retunes the tier. Spatial coordinates are normalized `[0.0, 1.0]`, so effects stay resolution-
  independent. LED positions are generated once from topology and cached; call `update_layout()`
  to regenerate.
- **Watch vs broadcast.** Don't use broadcast for high-frequency data (frame colors, spectrum).
  Watch gives latest-value semantics; broadcast queues every event.
- **Device fingerprinting.** Scanners provide stable fingerprints so re-discovered devices
  keep their `DeviceId` even if transport details (IP, USB path) change.
- **FPS adaptation.** The render loop auto-shifts between tiers. Downshift is aggressive
  (2 consecutive budget misses), upshift is conservative (sustained headroom).
- **Performance baselines are product contracts.** Never reduce FPS caps, preview cadences,
  render tiers, resolution, sample rates, device output rates, benchmark thresholds, or
  default performance ceilings for convenience, to make telemetry look better, or "to see if
  it helps." No lowering baselines for the fuck of it. Preserve the intended ceiling and fix
  root causes with profiling, rendering changes, build/profile choices, adaptive policy that
  keeps the full baseline under headroom, or explicit user controls.
- **Tests never reach the host, by construction.** What a daemon touches on its machine is
  one value chosen at the composition root: `DaemonState::initialize`, `daemon::run`,
  `daemon::run_with_extensions`, and `daemon::prepare` all require `HostPorts`. Production
  passes `HostPorts::native()`. Tests pass `HostPorts::isolated(&claim)`, which takes a
  share of a live `hypercolor_core::config::paths::IsolatedUserDirs`, and the daemon keeps
  that share, so forgetting either does not compile and the directories stay claimed
  while the daemon lives. Isolated ports compose offline drivers (full contract, no-op
  discovery), a silent audio source, no other input source, and no session monitor. They
  also carry `HostCapabilities::ISOLATED`: every reading a daemon takes on request
  (host names, running software, hardware broker, CPU scheduling, audio devices, capture monitors, USB
  hotplug) comes back empty, and every factory a live configuration change rebuilds from yields a silent
  source. `AppState::new()` and `AppStateBuilder` without an injected registry compose
  the same way. New host reach belongs in `HostPorts` or `HostCapabilities`, never in a
  direct call below them. Tests pass `Some(MdnsScope::Loopback)` or `None` to WLED
  scanners, restrict each mDNS daemon with `MdnsScope::Loopback` before anything else
  touches it, turn mDNS off on other scanners, and feed fixtures through seams such as
  `HidUsageIndex::from_enumeration` and `SmBusScanner::with_dev_root`.
  `just test-hermeticity-check` fails test code that picks the native ports or a
  host-reaching construction, in test files and inline `cfg(test)` items.
- **CI runs the daemon suite with `--test-threads=1`.** Its tests create real GPU devices when
  an adapter exists. If a local run stalls on one, use
  `just test-crate hypercolor-daemon -- --test-threads=1`.
- **A daemon you start is live.** It scans the machine's USB, HID, SMBus, and network and
  lights what it finds, and a second one fights the first over the same devices. Check
  `GET :9420/health` before launching, and see the `running-hypercolor` skill.

## Agent Coordination

Multiple agents may work simultaneously. Follow these rules:

1. **Own your files**: only modify files in your assigned module
2. **Never touch `lib.rs`** of another crate without coordination
3. **`cargo check --workspace`** must pass after your changes (does NOT cover `hypercolor-ui`)
4. **No placeholder implementations**: implement the real logic or don't create the file
5. **Tests are mandatory**: every public type/function needs coverage in `tests/`
6. **Never edit generated code**: especially `effects/hypercolor/` (build artifacts, not source)

## Agent Skills & Agents

Domain-specific knowledge lives in `.agents/`. Skills trigger automatically based on the
work being done. Each skill's `SKILL.md` contains core knowledge; `references/` subdirectories
hold detailed deep-dives. Skills for people running Hypercolor (no source checkout, REST,
MCP, or CLI only) live in `crates/hypercolor-skills/guides/`; `.agents/skills/` symlinks them so
they stay discoverable in-repo. The daemon serves them over MCP, `hypercolor skill get` prints
them, and the release bundle carries them as `share/hypercolor/skills`.

`skills/` is what `npx skills add` and `hypercolor skill install` give an agent: a stub with the
guide's frontmatter and the command that prints the guide. Never edit it. Run `just skill-stubs`
after changing a guide's frontmatter or the stub text. A new file of a guide needs a row in
`SKILL_FILES`, and every `hypercolor` command a guide mentions must parse
(`hypercolor-cli/tests/skill_command_tests.rs`), so renaming one fails until the guides follow.

```
.agents/skills/
  protocol-research/          # USB captures, community docs, spec writing workflow
  hal-driver-development/     # Protocol trait, zerocopy, CommandBuffer, wire formats
  network-driver-development/ # Standalone driver crates over driver-api: discovery, sessions, conformance
  native-effect-authoring/    # EffectRenderer contract, AudioData, Canvas API
  rgb-effect-design/          # LED color science, HTML canvas effects, palette design
  leptos-ui-development/      # Leptos 0.8 signals, WebSocket binary protocol, Luminary tokens
  daemon-development/         # AppState, REST API, event bus, render pipeline, MCP
  running-hypercolor/         # Launch, verify, and screenshot the daemon, web UI, and TUI from a checkout
  effect-livecoding/  -> ../../crates/hypercolor-skills/guides/effect-livecoding
  hypercolor-control/ -> ../../crates/hypercolor-skills/guides/hypercolor-control
  rig-setup/          -> ../../crates/hypercolor-skills/guides/rig-setup

crates/hypercolor-skills/guides/  # User-facing skills (shipped)
  hypercolor-control/         # Drive a running daemon: apply effects, patch controls, and scenes
  effect-livecoding/          # Write and tune an effect live: install, read errors, capture, hot swap
  rig-setup/                  # Case research, device inventory, generated layout + scene, dial-in loop

.agents/agents/
  driver-porter/              # End-to-end driver porting (research -> spec -> implement -> test)
  effect-reviewer/            # Validates effects against LED hardware best practices
```

**Driver families:** Razer, Lian Li (ENE, TL, wireless, LCDs), ASUS Aura (USB and SMBus), Corsair
(Lighting Node, LINK, LCD, peripherals), NZXT, Wooting, Thermalright LCDs, Dygma, Ableton Push 2,
QMK, PrismRGB, Nollie, Gigabyte RGB Fusion 2 motherboards (ITE), plus ROLI Blocks through its own
socket backend. Network backends: Hue, Nanoleaf, WLED, Govee, LIFX, Twinkly, WiZ, Yeelight, and
sACN/Art-Net/DDP pixel controllers, plus an opt-in OpenRGB SDK bridge as a fallback driver. Serial:
Adalight and HyperSerial AWA boards on manually configured ports.

**Adding a driver:** a standalone driver joins the bundle with one row in `BUILTIN_DRIVERS`
(`hypercolor-driver-builtin/src/lib.rs`) plus its Cargo feature; registration and config
seeding both read that table. `e2e/harness/browser-config.toml` needs a disabled `[drivers.<id>]` entry, and
the daemon's startup tests fail until it has one.

For USB, HID, and SMBus drivers in HAL (zerocopy structs, CommandBuffer, Protocol trait,
wire-format gotchas), see the `hal-driver-development` skill. For drivers in their own crate
over `driver-api`, see `network-driver-development`. For protocol research methodology, see
`protocol-research`.

## Specs & Design Docs

Implementation specs live in `docs/specs/` (numbered). Design docs in `docs/design/` (numbered).
Always check the relevant spec before implementing a module.
