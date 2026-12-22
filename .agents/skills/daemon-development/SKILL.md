---
name: daemon-development
description: >-
  This skill should be used when working on the Hypercolor daemon, REST API,
  WebSocket protocol, MCP tools, or render pipeline. Triggers on "daemon
  route", "API endpoint", "WebSocket channel", "event bus", "render pipeline",
  "render thread", "scene commit", "device lifecycle", "AppState", "adaptive
  FPS", "HypercolorBus", "backend manager", "daemon config", "config key",
  "MCP tool", "daemon startup", "HostPorts", or any work in
  crates/hypercolor-daemon/ or crates/hypercolor-core/src/engine/.
---

# Hypercolor Daemon Development

The daemon serves REST, WebSocket, and MCP on port 9420 and runs the render loop.
Paths below are relative to `crates/hypercolor-daemon/` unless they name another crate.

`docs/ARCHITECTURE.md` says what owns what. This skill says how to change it without
breaking a contract. Most contracts here are held by a test or a script, so a
mistake shows up as a gate you did not know existed. The checklists name them.

## Pick your reference

| You are                                                   | Read                              |
| --------------------------------------------------------- | --------------------------------- |
| Adding an endpoint, MCP tool, config key, event, or store | `references/adding-things.md`     |
| Writing a handler, returning an error, fencing a write    | `references/api-patterns.md`      |
| Changing scenes, zones, layers, or layouts                | `references/state-and-commits.md` |
| Publishing or subscribing on the bus                      | `references/event-bus.md`         |
| Touching `render_thread/`, or chasing jank                | `references/render-thread.md`     |

## Where things live

| Path                        | What                                                                               |
| --------------------------- | ---------------------------------------------------------------------------------- |
| `src/domain/`               | One service per area. Every change goes through one                                |
| `src/api/<area>.rs`         | HTTP handlers                                                                      |
| `src/api/routes/<area>.rs`  | Route registration and OpenAPI docs                                                |
| `src/api/ws/`               | WebSocket sessions, relays, and the protocol manifest                              |
| `src/mcp/tools/`            | MCP tools by cluster                                                               |
| `src/render_thread/`        | Frame loop, input publication, SparkleFlinger, sampling, supervision               |
| `src/startup/host.rs`       | `HostPorts` and `HostCapabilities`                                                 |
| `src/durable_stores.rs`     | Every file the daemon keeps, with its location and schema versions                 |
| `hypercolor-types::api`     | REST request and response types, shared by every client                            |
| `hypercolor-leptos-ext::ws` | Preview, spectrum, and screen-zone frame layouts, and the WebSocket topic registry |

## Mistakes to avoid

**API**

- Do not take a subsystem lock or publish an event in a handler. Call one function on
  `state.domains.<area>`; the service publishes once its commit lands.
- Do not name Axum's own extractors. `clippy.toml` bans them. Use the wrappers in
  `src/api/extract.rs`, whose rejections render as the error envelope.
- Do not build an error body or return a `Response` inside a `Result`. Return
  `DomainError`. `api_error_surface_tests` scans the whole crate for both.
- Do not register a route with a bare `.route()`. It serves traffic but never reaches
  the OpenAPI document, the REST reference, or the Python client.
- Do not answer a bare array. Collections answer `ListResponse`.
- Do not declare a wire type in the daemon that a client also reads. Put it in
  `hypercolor-types::api`.
- Do not rename or remove a field, status, event, tool, or config key. Everything in
  `docs/content/api/stability.md` is additive until 2.0.

**State**

- Do not write `Scene.zones` to change a zone's name, color, or layout. That copy is
  joined from the rig's `ZoneRecord` and gets overwritten.
- Do not read scene contents and the revision in two calls. Use `read_with_revision`.
- Do not mirror state in a new `Arc<RwLock<_>>` on `AppState`. Extend the service that
  owns it.

**Render thread**

- Do not wait for anything: no device I/O, no Servo round trip, no blocking GPU
  readback, no lock an API handler can hold for long.
- Do not allocate per frame on a warmed path. `just alloc-contracts` counts.
- Do not lower an FPS tier, canvas size, preview cadence, or device rate to make a
  number look better. Those ceilings are product contracts; find the cause.

**Host and platform**

- Do not reach the machine from below `HostPorts` or `HostCapabilities`. A test must be
  able to run the same code and touch nothing.
- Do not add `cfg(target_os)`, `cfg(unix)`, or `cfg(windows)` to core or the daemon. Put
  the difference in a platform crate with stubs. `just platform-cfg-budget-check`
  fails when the count grows, and the fix is never to raise the budget.
- Do not name a type, variant, or field after an operating system in shared code.

**Config**

- Do not change a default and stop there. Every save writes the whole config, so
  existing files already hold the old default. It takes a schema migration.

## Tests that stay off the host

Handler tests build state with `AppState::new()`, which makes its own temporary
directory, or `AppStateBuilder::new(data_dir)` over one the test made. Both compose
offline drivers.

A test that boots a daemon claims isolated directories and passes isolated ports.
`tests/daemon_integration_tests.rs` has the working fixture:

```rust
let dir = tempfile::tempdir()?;
let dirs = IsolatedUserDirs::claim(dir.path());   // must drop before `dir`
let ports = HostPorts::isolated(&dirs);
```

`HostPorts::native()` in a test fails `just test-hermeticity-check`, and so does
building a scanner that would search the USB bus, SMBus, or LAN. The script's
`FORBIDDEN` table names the replacement for each.

Never point a test, a script, or a quick experiment at the daemon on port 9420 unless
the user asked for it. It is driving real lights.

## Checking your work

```bash
just check                                    # type-check
just test-crate hypercolor-daemon             # adds the test-only features the suite needs
just test-one <name>
just alloc-contracts                          # after touching a per-frame path
just rest-reference-check python-generate-check ws-manifest-check python-ws-protocol-check
just verify                                   # everything the repo requires
```

- `just verify` does not check the generated REST reference, Python client, or
  WebSocket manifest, but CI does. Run those four `-check` recipes after any API or
  event change.
- The daemon suite can deadlock on machines where several GPU tests share one device.
  Serialize it with `just test-crate hypercolor-daemon -- --test-threads=1`.
- `cargo check --workspace` never covers `hypercolor-ui`. Changing a type in
  `hypercolor-types::api` or a WebSocket hint also needs `just ui-test`.
- `just api-doc-route-check` reads this skill and every tracked Markdown page for
  retired routes. Quote only routes the daemon serves.

## Asking a running daemon

Query it before asking anyone for logs. These only read:

```bash
just diagnose --json
hypercolor diagnose --system --json
curl -s http://127.0.0.1:9420/api/v1/system
curl -s http://127.0.0.1:9420/api/v1/openapi.json
```

`references/render-thread.md` explains the render and device-output fields.

## Device lifecycle

`DeviceLifecycleManager` in `hypercolor-core/src/device/` is a pure state machine. It
returns actions and does no I/O; the discovery runtime carries them out. Do not add a
device call to it.

- A dropped connection moves a device to `Reconnecting`. Backoff starts at one second
  and doubles to a minute.
- A successful connect does not reset the backoff until it has held for
  `RECONNECT_STABLE_AFTER`. Several unstable reconnects in a row raise a flap report
  the user sees (`state_machine.rs`).
- A hot-unplug drops the device to `Known`, and so does a scan that no longer finds it,
  even from `Disabled`.
- Read the user's choice from `user_settings.enabled` in the device registry, never from
  the state. The conflict guard also sets `Disabled`, and discovery puts a returning
  device back in it from the saved setting.

## Downstream builds

A closed or custom build extends the daemon through `run_with_extensions`, without
patching it. `ApiExtension` mounts routes on the documented router,
`AppState::extensions` holds typed state, and `HypercolorEvent::ExtensionStateChanged`
carries its state changes to clients. If a feature belongs only to such a build, add
the seam here and not the feature. `just oss-boundary-check-strict` guards the line.
