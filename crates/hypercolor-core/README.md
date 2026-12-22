# hypercolor-core

*The engine: effects, spatial sampling, scenes, input, device output, and the event bus.*

Everything Hypercolor does that is not serving an API lives here. The daemon runs this
engine; the CLI, TUI, desktop app, and driver bundle use parts of it. The frame loop itself
and the compositor are in `hypercolor-daemon`, which drives the pieces below.

## Position in the Workspace

- Depends on: `hypercolor-color`, `hypercolor-types`, and `hypercolor-gpu-frame` for
  vocabulary; `hypercolor-driver-api`, `hypercolor-driver-support`, and `hypercolor-hal` for
  devices; `hypercolor-persistence`, `hypercolor-platform-fs`, and
  `hypercolor-worker-retention` for infrastructure; `hypercolor-video-decode`; and the
  platform crates for input, screen capture, media, telemetry, and GPU texture sharing
- Consumed by: `hypercolor-daemon`, `hypercolor-cli`, `hypercolor-tui`, `hypercolor-app`,
  `hypercolor-driver-builtin`, and the session crates, which feed the `SessionMonitor`
  defined here
- Never a dependency of: `hypercolor-hal` or a network driver. Those sit on
  `hypercolor-driver-api`

The platform crates compile on every target through stubs, so code here calls them without
`cfg`.

## Modules

| Module | What it owns |
|---|---|
| `effect` | The `EffectRenderer` trait, the factory, the renderer pool, the catalog, the built-in effects, Servo, and media playback |
| `spatial` | `SpatialEngine`: where each LED falls on the canvas, and sampling it |
| `scene` | `SceneManager`: the rig's zones, scenes, layers and their scope, priorities, transitions |
| `input` | Audio, screen, keyboard, pointer, media, network, and sensor sources behind `ManagedSource`, and the graph that publishes their latest values |
| `device` | `BackendManager`, per-device output queues, discovery, and the connection state machine |
| `bus` | `HypercolorBus`: broadcast events and latest-value streams |
| `engine` | `RenderLoop` and `FpsController`: frame timing and adaptive FPS |
| `config` | `ConfigManager`: the TOML config, its migrations, and where files live |
| `session` | `SessionMonitor` and the policy for lock, sleep, and shutdown |
| `attachment` | Components wired to generic controller channels |
| `asset` | The user media library |
| `portable_setup` | Content-addressed storage for backup archives |

`hypercolor-persistence` is re-exported as `persistence`. The public items of `effect` are
re-exported at `effect::`, and most of its submodules are private.

Two contracts catch people out:

- **`EffectRenderer` is `Send` but not `Sync`.** Give a renderer one owner, or a `Mutex`.
  An `RwLock` will not compile.
- **`SceneManager` is the only writer of a zone.** `Scene.zones` carries a joined copy of
  each zone record; edits to the copy are overwritten.

## Cargo Features

Nothing is on by default. The daemon enables what it needs.

| Feature | Description |
|---|---|
| `servo` | HTML effects, through an embedded Servo |
| `servo-gpu-import` | Keeps finished HTML frames on the GPU, through the `*-gpu-interop` crates and `wgpu` |
| `media-lottie` | Lottie animations in media layers |

`allocation-contract-tests`, `persistence-test-hooks`, `spatial-workspace-test-hooks`,
`windows-capture-fixtures`, `macos-native-fixtures`, and `macos-capture-fixtures` exist for
tests.

## Working on it

```bash
just test-crate hypercolor-core
just alloc-contracts            # the paths that must not allocate per frame
```

[Renderer internals](../../docs/content/architecture/renderer-internals.md) covers `effect`,
and [Event bus](../../docs/content/architecture/event-bus.md) covers `bus`.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
