# hypercolor-daemon

*The daemon: render loop, device output, rig and scene state, and the API server.*

This crate builds `hypercolor-daemon`, the process that owns the hardware and everything
else that has to keep running when no window is open. It serves REST, WebSocket, and MCP on
port 9420, along with the web UI when the UI files are installed. It also builds as a
library, so downstream binaries and the integration tests can compose a daemon of their own.

## Position in the Workspace

- Depends on: `hypercolor-core` for the engine, `hypercolor-driver-builtin` and
  `hypercolor-network` for drivers, `hypercolor-types` and `hypercolor-leptos-ext` for the
  wire contracts, and the platform crates for sessions, capture, and GPU texture sharing.
  The dependency graph in `AGENTS.md` has the exact edges
- Consumed by: no shipped crate. `hypercolor-cli` uses it as a dev-dependency for
  integration tests, and `hypercolor-app` runs the binary as a separate process

## Where Things Live

| Path | Responsibility |
|---|---|
| `src/daemon.rs`, `src/startup/` | Building and running a daemon. `run`, `run_with_extensions`, and `prepare` all take `HostPorts`, which decides what the daemon may touch on its host |
| `src/render_thread/` | The frame loop, input publication, SparkleFlinger, LED sampling, and supervision |
| `src/domain/` | One service per area. Every change goes through these, whichever transport asked |
| `src/api/` | HTTP handlers, with route registration in `api/routes/` and the WebSocket in `api/ws/` |
| `src/mcp/` | MCP tools, resources, and prompts over the same domain services |
| `src/discovery/`, `src/network/` | Device scans, lifecycle, and the host side of the driver API |
| `src/durable_stores.rs` | The inventory of everything the daemon keeps on disk |

`docs/ARCHITECTURE.md` explains how these fit together, and the `daemon-development` skill
in `.agents/skills/` has the steps for adding an endpoint, a tool, an event, or a setting.

## Binaries

| Binary | Purpose |
|---|---|
| `hypercolor-daemon` | The daemon |
| `hypercolor-debug` | Diagnostics for development |
| `hypercolor-openapi` | Prints the OpenAPI document, which feeds the REST reference and the Python client |
| `hypercolor-ws-manifest` | Writes the WebSocket protocol manifest (`just ws-manifest`) |

## Cargo Features

| Feature | Default | Description |
|---|---|---|
| `builtin-drivers` | yes | Every bundled driver, through `hypercolor-driver-builtin`, and the OpenRGB SDK client |
| `wgpu` | yes | The GPU compositor. Also pulls in the Windows capture and GPU texture crates |
| `screen-capture` | yes | GPU screen capture on macOS. Implies `wgpu` |
| `servo` | yes | HTML effects |
| `servo-gpu-import` | yes | Hands finished HTML frames to the compositor without a CPU copy. Implies `servo` and `wgpu` |
| `media-lottie` | no | Lottie animations in media layers |

`macos-tcc-canary`, `gpu-test-fixtures`, `allocation-contract-tests`, and
`persistence-test-hooks` exist for tests.

## Usage

```bash
just daemon          # preview profile, debug logging
just daemon-servo    # the same daemon through the Servo build cache
just diagnose        # health checks against the daemon that is running
```

With a daemon running, the interactive API reference is at
`http://localhost:9420/api/v1/docs` and the raw document at `/api/v1/openapi.json`.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
