# hypercolor-ui

*The Hypercolor web UI, built with Leptos 0.8 and compiled to WASM by Trunk.*

![The dashboard, with a live preview of the running effect and a list of favorite effects beside it](../../docs/static/img/ui/dashboard.webp)

This is the interface you see in the browser at `http://localhost:9420` and inside the
desktop app. It renders entirely on the client and talks to the running daemon over REST
and one WebSocket.

## Workspace Status

**This crate is excluded from the Cargo workspace.** `cargo check --workspace` does not
compile it, and `just verify` only checks its formatting. Build and test it on its own:

```bash
just ui-dev          # Trunk dev server on :9430, proxies /api to :9420
just ui-build        # Production WASM build into dist/
just ui-test         # Tests
just e2e             # Playwright suite, after just e2e-install, e2e-browsers, and e2e-build
```

`just ui-dev` needs a running daemon, which `just daemon` starts. `just dev` runs both.
Trunk compiles Tailwind v4 before the WASM build; `Trunk.toml` has the details.

## Position

- Depends on `hypercolor-color`, `hypercolor-types`, and `hypercolor-leptos-ext` through
  relative paths. Everything else is a third-party browser crate, and versions are pinned
  here because the workspace's do not apply.
- Request and response types come from `hypercolor_types::api`. Do not mirror them here.
- Consumed by nothing in this workspace. A downstream app can depend on the library.

## Where Things Live

| Path | Responsibility |
|---|---|
| `src/lib.rs`, `src/main.rs` | `run()` and `run_with_extensions()`; the binary only calls `run()` |
| `src/app.rs` | `app_view`: contexts, routes, and the shell |
| `src/extensions.rs` | `UiExtensions`: routes, nav items, settings sections, and sidebar widgets a downstream app adds |
| `src/pages/` | Dashboard, effects, Studio, media, devices, and settings |
| `src/components/` | Shared components, the layer panel, and the layout builder |
| `src/zones.rs`, `src/zones/` | Which zones and scenes are on, and which zone the page acts on |
| `src/api/` | Typed REST client |
| `src/ws/` | WebSocket client, subscriptions, and event hints |
| `src/tauri_bridge.rs` | Native hooks when running inside `hypercolor-app` |
| `tokens/`, `input.css` | Design tokens and component styles |

Everything lives in the library target, so tests in `tests/` import `hypercolor_ui`
directly.

## Before You Change Something

- `docs/DESIGN-SYSTEM.md` is the visual specification. Its §14 is the checklist.
- `.agents/skills/leptos-ui-development/` holds the working rules for people and agents:
  how state is shared, how writes are fenced, and the Leptos traps this code has hit.
- Never poll the daemon. It pushes every change over the WebSocket.

## Cargo Features

None.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB lighting
orchestration for Linux, Windows, and macOS. Apache-2.0.
