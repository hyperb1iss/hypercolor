# hypercolor-leptos-ext

*The WebSocket wire format, and the browser helpers the web UI is built on.*

This crate has a protocol half and a browser half:

- **`ws`** defines Hypercolor's WebSocket topics and every binary frame except the LED color
  frame (`0x01`), which the daemon encodes in `src/api/ws/cache.rs`. The daemon encodes with
  this crate, and the web UI and the TUI decode with it. It is plain Rust, with no Leptos or
  WASM dependency.
- **`events`, `canvas`, `raf`, and `prelude`** are thin wrappers over `web-sys` for the
  browser.

`docs/content/api/websocket.md` and `docs/content/api/websocket-binary-frames.md` describe
the protocol for clients in other languages.

## Features

Default features are empty. Each consumer turns on what it needs.

| Feature | What it adds | Used by |
|---|---|---|
| `ws-core` | Topic registry, frame codecs, chunk reassembly, the `hello` clock, and the reconnect backoff | daemon, TUI, UI |
| `axum` | The server-side WebSocket upgrade handler; includes `ws-core` | daemon |
| `ws-client-wasm` | Browser WebSocket helpers and zero-copy frame views; includes `ws-core` | UI |
| `events` | Typed DOM events | UI |
| `canvas` | Canvas, bitmap, and WebGL helpers | UI |
| `raf` | Animation frame scheduler | UI |
| `prelude` | Timers, local storage, page location, and viewport size | UI |

The browser features build only for `wasm32`.

## Changing the Protocol

1. Declare a new topic in `src/ws/registry.rs`. The macro in `src/ws/topic.rs` refuses to
   compile if two topics claim the same binary tag.
2. Put a new frame layout in `src/ws/`, with a round-trip test in `tests/`.
3. Describe it in `protocol/websocket-v1.descriptions.json`, then run `just ws-manifest` to
   regenerate `protocol/websocket-v1.json`. CI fails when the committed file is stale.
4. Update the two protocol pages in `docs/content/api/`.

The WebSocket interface is covered by the stability promise in
`docs/content/api/stability.md`, so changes to it are additive.

## Tests

```bash
cargo test -p hypercolor-leptos-ext --features ws-core,axum
cargo check -p hypercolor-leptos-ext --target wasm32-unknown-unknown --tests \
  --features events,canvas,raf,prelude,ws-client-wasm
```

The `browser_*_tests.rs` files are `wasm-bindgen-test` suites. Running them needs a local
`wasm-bindgen-test-runner` and a browser.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB lighting
orchestration for Linux, Windows, and macOS. Apache-2.0.
