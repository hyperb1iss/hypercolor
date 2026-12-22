# hypercolor-tui

*The full-screen terminal interface for Hypercolor, built with Ratatui.*

![The effects screen, with the effect list on the left, a live preview at the top right, and the selected effect's controls below it](../../docs/static/img/tui/tui-effects.png)

This is a library, not a program. `hypercolor tui` launches it. It connects to a running
daemon over REST and WebSocket and has screens for the dashboard, effects, and devices, with
pickers for scenes and themes.

`docs/content/guide/tui.md` is the user guide, with every key.

## Usage

```bash
hypercolor tui
just tui          # From a checkout; starts the daemon if it is not running
just tui-dev      # Daemon and TUI together
```

## Position in the Workspace

- Consumed by `hypercolor-cli`, behind its `tui` feature, which is on by default.
- Depends on `hypercolor-types` and `hypercolor-color` for shared vocabulary,
  `hypercolor-core` for config paths, and `hypercolor-leptos-ext` (feature `ws-core`) for the
  WebSocket frame codecs. Never decode a frame by hand here.
- Built on `ratatui`, `ratatui-image` for previews, `opaline` for themes, and `tachyonfx` for
  motion.

## Entry Point

```rust
pub async fn launch(
    host: String,
    port: u16,
    api_key: Option<String>,
    theme: Option<String>,
    log_level: &str,
) -> anyhow::Result<()>
```

`launch` takes over the terminal and returns when the user quits. It installs its own
`tracing` subscriber, which writes to `hypercolor-tui.log` in the system temp directory,
because anything printed would corrupt the screen. The caller must not install one first.

The other modules are public so tests can reach them. They carry no stability promise.

## Where Things Live

| Path | Responsibility |
|---|---|
| `src/app.rs`, `src/state.rs`, `src/action.rs` | Event loop, application state, and the actions that change it |
| `src/client/`, `src/bridge.rs` | REST and WebSocket clients, and the task that feeds them to the app |
| `src/views/` | Dashboard, effect browser, and device manager |
| `src/scene_picker.rs`, `src/theme_picker.rs`, `src/zone_brightness.rs` | Overlays and zone controls |
| `src/preview.rs`, `src/preview/` | Live preview: Kitty, Sixel, and iTerm2 graphics, with block characters as the fallback |
| `src/widgets/`, `src/chrome/` | Shared widgets and the frame around every screen |

A `--theme` flag wins over the theme saved from the picker.

## Cargo Features

None.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB lighting
orchestration for Linux, Windows, and macOS. Apache-2.0.
