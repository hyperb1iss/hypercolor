# Hypercolor Architecture

This is the map for people changing the code: which parts exist, what each one
owns, and the rules that keep them apart. It leaves the details to the documents
that own them:

| You want                                               | Read                                                                                                                              |
| ------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------- |
| Every crate, the full dependency graph, build commands | [`AGENTS.md`](../AGENTS.md)                                                                                                       |
| What happens in one frame, FPS tiers, parking          | [Render pipeline](content/architecture/render-pipeline.md)                                                                        |
| Events, streams, timestamps                            | [Event bus](content/architecture/event-bus.md)                                                                                    |
| Renderers, Servo, media, the GPU compositor            | [Renderer internals](content/architecture/renderer-internals.md)                                                                  |
| Adding an endpoint, MCP tool, event, or config key     | [`daemon-development` skill](../.agents/skills/daemon-development/SKILL.md)                                                       |
| What must not break before 2.0                         | [API stability](content/api/stability.md)                                                                                         |
| Why a subsystem is shaped the way it is                | [Specs](specs/) and [design documents](design/), which record decisions when they were made and are not updated as the code moves |

## Runtime shape

One daemon process owns the hardware, the rendering, and the state. Every
interface is a client of it over REST, WebSocket, or MCP on port `9420`. The
desktop app starts and supervises the daemon as a separate process and does not
link it.

```mermaid
graph TD
    subgraph Clients
        Web[Web UI]
        Cli[CLI]
        Tui[TUI]
        App[Desktop app]
        Mcp[MCP clients]
    end

    subgraph Daemon
        Api[API: REST, WebSocket, MCP]
        Domain[Domain services]
        Plan[(Scene plan snapshot)]
        Queue[(Scene transaction queue)]
        Pump[Input publication pump]
        Render[Render thread]
        Servo[Servo worker thread]
        Out[Per-device output queues]
        Bus[HypercolorBus]
        Disk[(Stores on disk)]
    end

    Hw[Devices]

    Web & Cli & Tui & App & Mcp --> Api
    Api --> Domain
    Domain --> Disk
    Domain --> Plan --> Render
    Domain --> Queue --> Render
    Pump -- latest values --> Render
    Render -- demand --> Pump
    Render <--> Servo
    Render --> Out --> Hw
    Domain --> Bus
    Render --> Bus
    Bus --> Api
```

What runs where:

- **API and domain services** run on the main Tokio runtime.
- **The render thread** is a dedicated OS thread with a Tokio runtime of its own,
  supervised and restarted by the daemon if it fails.
- **Servo** has one worker thread, shared by every HTML effect.
- **Input capture** runs in a pump that samples sources at the rate somebody
  asked for. The render thread reads the last published value.
- **Device output** goes through one queue per device that holds only the newest
  frame, so a slow device delays nothing but itself.

The render thread never waits on the API, on an input source, on Servo, or on a
device. Most of the structure above exists to keep that true.

## State and who owns it

### The rig, zones, and scenes

`SceneManager` in `hypercolor-core/src/scene/` is the only thing that changes a
zone. The rig keeps one `ZoneRecord` per LED zone: its id, name, color, and
layout. A scene stores what it shows in each zone it covers.

`Scene.zones` looks like the zones themselves, but the zone details in it are a
joined copy. `join_zones` in `rig.rs` is the only writer of that copy and runs
after every zone edit. Change the record, never the copy.

Several scenes can be on at once in a `PriorityStack`. Each zone shows the highest
entry that covers it, and the Default scene stays at the bottom.

### Committing a change

Every scene write, from any transport, goes through one path. (Activating a layout
is the exception: it commits at a frame boundary, described below, and joins the
same revision order.)

1. `SceneContext::begin_mutation()` hands out a private copy to edit. No lock is
   held while you work on it.
2. `commit` checks that nobody else committed in the meantime. If someone did,
   the commit is refused as a conflict before anything changes.
3. Under the scene lock it takes the next revision number, installs the new
   state, and publishes a fresh `ScenePlanSnapshot` for the render thread.
4. It writes the scene store when named scenes changed, then publishes the events
   queued on the mutation. Events leave in revision order even when an earlier
   commit's disk write finishes later.

An error from `commit` always means nothing changed. After step 3 the change is
live, whatever the disk does. The returned `CommitDurability` says how the write
went: `Written`, `Superseded` by a newer commit, or `Retrying` in the background.
Events are published only for `Written`, so a client must read current state
after a gap and cannot rely on having heard about every commit.

The revision doubles as the `If-Match` fence on the REST API.

### Reaching the render thread

The render thread reads the plan snapshot at the top of each frame, without a
lock. Changes that need GPU buffers or renderers prepared first (layouts, canvas
size, a backup restore) go through `SceneTransactionQueue`. The loop prepares the
resources between frames and then switches over, or refuses the change and keeps
the running state.

### Shared state in handlers

`AppState` in `hypercolor-daemon/src/app_state.rs` is injected into every handler.
Its `domains` field holds the services that own each area. A handler converts
input, calls one service, and wraps the result. It does not take a subsystem's
lock or publish that subsystem's events, because only the service knows when a
change has landed.

### On disk

User content (scenes, layouts, presets, assets) lives in the data directory.
State that belongs to this machine (device settings, the running session, driver
inventory) lives in the state directory. `hypercolor.toml` lives in the config
directory. `hypercolor-daemon/src/durable_stores.rs` lists every store with its
location and the schema versions it reads and writes, and a test holds the copy
the packages ship equal to it.

Stores write through `hypercolor-persistence`, which replaces files atomically
and flushes everything outstanding at shutdown.

## Contracts between daemon and clients

- **REST types** live in `hypercolor-types::api`. The daemon serializes them, and
  the web UI, TUI, CLI, and desktop app deserialize the same types. The Python
  client and the REST reference are generated from the OpenAPI document the
  daemon builds out of its route registrations.
- **WebSocket topics and binary previews** are defined in `hypercolor-leptos-ext::ws`.
  The daemon encodes with it, and the web UI and TUI decode with it. LED color frames
  are the exception: the daemon encodes them in `src/api/ws/cache.rs`.
- **MCP tools** call the same domain services as REST. Each one declares a schema for
  its arguments and its result.

## Crate boundaries

```mermaid
graph BT
    Color[hypercolor-color] --> Types[hypercolor-types]
    Neutral[Neutral leaves:<br>gpu-frame, worker-retention,<br>persistence, platform-fs] --> Core
    Types --> DApi[driver-api]
    DApi --> DSup[driver-support]
    Types --> Hal[hypercolor-hal]
    Types --> Platform[Platform crates:<br>input, capture, media, GPU import]
    DApi & DSup --> Net[Network and serial drivers]
    DApi & DSup & Hal --> Core[hypercolor-core]
    Platform --> Core
    Core & Hal & Net --> Bundle[driver-builtin]
    Core --> Session[Session crates]
    Core & Bundle & Session --> Daemon[hypercolor-daemon]
    Core --> Clients[CLI and desktop app]
    Core --> Tui[TUI]
    Ws[leptos-ext] --> Daemon & Tui & Ui[hypercolor-ui]
    Types --> Ui
```

Arrows run from a dependency to the crate that uses it. This shows families, and
[`AGENTS.md`](../AGENTS.md) has the exact edges. The rules behind it:

- **`hypercolor-hal` never depends on `hypercolor-core`.** Core depends on the
  HAL, so the reverse edge would be a cycle.
- **Drivers depend on `driver-api` and `driver-support`, never on core.** They are
  tested against `hypercolor-driver-conformance` without an engine.
- **The daemon does not link a device driver directly.** `hypercolor-driver-builtin`
  assembles them behind feature flags and hands over a registry.
- **The session crates sit above core**, unlike the other platform crates. Core
  defines the `SessionMonitor` trait and each of them implements it.
- **`hypercolor-types` holds data, not behavior that needs a runtime.** The web UI
  compiles it to WebAssembly.
- **`hypercolor-ui` is outside the workspace.** It builds with Trunk, and
  `cargo check --workspace` does not cover it.
- **`hypercolor-windows-helper` links no other workspace crate.** It is a small
  signed program that the desktop app runs when it needs elevated rights.

## Platform code

Shared engines decide policy and lifecycle. Platform crates make the operating
system calls and hand back neutral types. Each one compiles on every target,
with stubs where the platform is absent, so shared code needs no conditional
compilation to use it.

In core and the daemon, `cfg` on a platform belongs only at the few composition
roots where the pieces are wired together. `just platform-cfg-budget-check` counts
the files that use one and fails when the count grows. When you remove one, lower
the budget in `scripts/check-platform-cfg-budget.sh` so it cannot come back. Do
not add platform-named types, variants, or fields to shared code; carry the
difference as data. [Design 72](design/72-cross-platform-boundary-review.md) has
the reasoning.

### Unsafe code

The workspace forbids `unsafe_code`. A crate that must call the operating system
opts out in its own `Cargo.toml` and has to justify each block, because every
opt-out denies `clippy::undocumented_unsafe_blocks`:

| Why it opts out                 | Crates                                                                                                 |
| ------------------------------- | ------------------------------------------------------------------------------------------------------ |
| Sharing GPU textures            | `linux-gpu-interop`, `macos-gpu-interop`, `windows-gpu-interop`                                        |
| Screen capture                  | `pipewire-interop`, `macos-capture`, `windows-capture`                                                 |
| Host keyboard and pointer       | `macos-input`, `windows-input`                                                                         |
| Session and power notifications | `linux-session`, `macos-session`, `windows-session`, and `hypercolor-app` for its Windows message pump |
| Media                           | `macos-media` for now-playing metadata, `video-decode` for platform decoders                           |
| Windows hardware and install    | `windows-pawnio`, `windows-helper`, `windows-install-native`, `windows-launcher`                       |
| Privileged file operations      | `platform-fs`                                                                                          |

Everything else, including every driver, is safe Rust. A new opt-out needs a
reason that none of these crates can already serve.

## What a daemon may touch

A daemon's access to its host is one value, `HostPorts`, passed in when it is
built. The real binary passes `HostPorts::native()`. Tests pass
`HostPorts::isolated(..)`, which has no device discovery, no audio, no input, and
its own directories, so a test cannot reach the machine it runs on by accident.
New access to the host belongs in `HostPorts` or `HostCapabilities`, never in a
direct call further down.

Downstream builds extend the daemon without patching it, through
`run_with_extensions`, an `ApiExtension` for routes, and an `ExtensionStateChanged`
event for their own state.
