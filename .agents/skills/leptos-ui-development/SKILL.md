---
name: leptos-ui-development
version: 1.0.0
description: >-
  This skill should be used when working on the Hypercolor web UI in
  crates/hypercolor-ui/. Triggers on "UI component", "Leptos signal", "WASM
  build", "Trunk build", "WebSocket frame", "canvas preview", "effect card",
  "control panel", "device page", "Studio", "zone tab", "Luminary token",
  "design token", "theme switching", "sidebar", "layout builder", "Leptos
  context", "web-sys binding", "UI state", "optimistic update", "stale
  revision", "scene lock", "WebGL texture", "toast notification", "command
  palette", "color wheel", "device pairing", "bottom sheet", "phone layout",
  "leptoaster", or any work in crates/hypercolor-ui/.
---

# Hypercolor UI Development

The web UI is a Leptos 0.8 client-side app in `crates/hypercolor-ui/`, built by
Trunk and excluded from the Cargo workspace. Paths below are relative to that
crate unless they start with `docs/`, `e2e/`, or `crates/`.

This page is what every UI change needs. Read the reference for the area you
are touching before you edit it:

| Working on | Read |
| ---------- | ---- |
| Signals, effects, callbacks, async work, component props | `references/signal-patterns.md` |
| Anything that writes to the scene: zones, layers, controls, effects, brightness | `references/scene-writes.md` |
| `src/pages/studio/`, the layout builder, or the layer panel | `references/studio.md` |
| Live data, previews, or `src/ws/` | `references/websocket-protocol.md` |
| Popovers, drags, touch, animation, ambient color, theme scoping | `references/interaction-and-style.md` |
| How a surface should look | `docs/DESIGN-SYSTEM.md` (canonical), §14 is the checklist |

## Build and check

```bash
just ui-dev      # Trunk dev server on :9430, proxies /api to the daemon on :9420
just ui-test     # native cargo test for this crate
just ui-build    # production WASM build
just e2e         # Playwright suite in e2e/, against a hermetic stack (just e2e-build first)
```

- `cargo check --workspace` and `just verify` do not compile this crate. Run
  `cargo check --lib` inside it: everything lives in the lib target, and
  `src/main.rs` only calls `hypercolor_ui::run()`.
- Do not run cargo here while Trunk is serving. The two share a target
  directory, and the symptom is a burst of phantom "missing field" or "no such
  variant" errors. If an error contradicts the source you are reading, suspect
  a stale target before the code.
- Put rules in Leptos-free functions and test them from `tests/` as
  `hypercolor_ui::...`. Never pull source into a test with `#[path]`.
- Test files gated on `target_arch = "wasm32"` use `wasm-bindgen-test`. Neither
  `just ui-test` nor CI runs them, so a change they cover needs a manual run.
  `wasm-bindgen-test` is pinned exactly because it holds the `wasm-bindgen`
  version; do not loosen it.
- CI rejects raw HTML sinks (`inner_html` and friends) anywhere in `src/`
  (`scripts/check-ui-html-sinks.sh`).
- Look at the result. Check both themes and a phone width with `agent-browser`;
  a green build says nothing about a clipped dropdown.

## Never poll

A timer-driven fetch loop anywhere in the UI is a fatal defect. The daemon
pushes every change, and the UI refetches on a hint.

**Create resources with `api::daemon_resource(fetcher)`**, not
`LocalResource::new`. It reads `WsContext::connection_generation`, which bumps
each time the daemon admits the connection. Events are not replayed across a
socket gap, so without it the resource stays stale after a reconnect.

```rust
// Signals are read in the synchronous part. A read inside the async block
// registers no dependency.
let face = api::daemon_resource(move || {
    let display_id = selected_display_id.get();
    async move {
        match display_id {
            Some(id) => api::fetch_display_face(&id).await,
            None => Ok(None),
        }
    }
});
```

**Add an event hint** when the data also changes while the socket is up. Each
`last_*_event` signal on `WsContext` holds the latest event of its kind. Two
hints that land in one reactive turn collapse into the last one, so for scenes
compare the counters on `SceneEventHint` (`scene_generation`,
`structural_generation`, `active_effect_generation`, `control_generations`)
rather than matching on `event_type`. `src/zones.rs` is the model to copy.

Before writing a refetch rule, check for the tested one:
`should_refetch_devices_for_event` in `src/device_event_logic.rs` takes
`(id, status)` pairs, because an unplugged device keeps its row as
`reconnecting` and a connect on a known id is a real change.

**A failed read is no news.** Keep showing the last good document instead of
emptying the page. `Held` in `src/zones.rs` does this for the scene.

A daemon extension announces its own state through `last_extension_event`;
filter on `source` and `kind`. A login handshake that the server paces is
protocol, not polling.

## Where state lives

Contexts are provided in `src/app.rs` and read with `expect_context::<T>()`.
These are the ones you reach for most:

| Context | Holds | Watch out for |
| ------- | ----- | ------------- |
| `WsContext` | Everything streamed: `canvas_frame`, `metrics`, `layer_health`, `connection_state`, `connection_generation`, `run_epoch`, the event hints, the `set_*_consumers` counters | `metrics` and `sensors` stream only while a mounted view calls `ws::telemetry::use_telemetry` |
| `ZonesContext` | The live scene document and its zones: `active_scene`, `zones`, `led_zones`, `focused_zone`, `target_zone()`, `terms()`, `refresh` | Never fetch `/api/v1/scene` from a component |
| `ScenesContext` | Saved scenes: `scenes`, `active`, `switching`, `refresh`, and `switch`, which takes an `api::SceneSwitch` | Several scenes can be on at once, in different zones |
| `EffectsContext` | The effect library, `zone_effects`, `apply_effect` (target zone), `apply_effect_to` (a named zone) | The singular `active_*` signals mirror the primary zone only |
| `CapabilitiesContext` | Capability names the daemon advertises: `has(name)`, `zone_crud_ready()` | An unadvertised capability hides its control silently. If your control never appears, check this first |
| `DevicesContext`, `DisplaysContext` | Device, layout, and display resources | |
| `ConfigContext`, `ConfigSchemaContext` | The daemon config and its key registry | |
| `PreviewZoneContext` | The zone `canvas_frame` belongs to | `None` means the whole scene canvas |
| `StudioContext` | Studio's page state, provided by the page | Visible only inside Studio |

The theme choice (`dark`, `light`, or `system`) lives in `src/theme.rs`, whose
`ThemeContext` backs Settings → Appearance and follows the operating system while
the choice is `system`. An inline script in `index.html` applies the stored
`hc-theme` value before first paint. The choice belongs to the browser, so it
never goes to the daemon.

### Zones

Most features act on one zone, and there is one record of which:
`ZonesContext::focused_zone`. Read it through `target_zone()`, which falls back
to the primary zone when the value is unset or stale. Controls beside a preview
act on the zone that preview shows (`src/preview_zone.rs`).

Show a zone's name only through `zones::surface::zone_display_name`. Anything
that lists what is playing reads `EffectsContext::zone_effects`, so it is right
on a rig with several zones. The vocabulary is scene, zone, layer, and output;
never "room".

## Writing to the daemon

- **Every edit to zones or layers carries a `Fence`**: the scene revision and the
  daemon run it was read in. Take it from the document you acted on, never guess
  the next revision, and handle `MutationOutcome::Stale` by refetching. Live
  control values, brightness, and picking an effect are unfenced on purpose.
- **In Studio, go through `StudioHistory`**, never `api::zones` or
  `api::layers`. A direct call skips undo and races the write queue.
- **Ask before offering an edit.** A locked scene refuses some edits in the
  zones it covers. `ZonesContext::refusal(edit, zone_id)` returns the words to
  show; wrap a block of controls in `LockedEdits`.
- **A slider is a `ValueSlider`** (`src/components/value_slider.rs`), and a
  surface that patches controls uses `use_control_patch_session`
  (`src/control_session.rs`), which owns the debounce, batching, and retry.
- Domain types come from `hypercolor-types::api`. Never hand-mirror a request,
  response, or daemon enum in the UI.
- **Enums from the desktop app are the exception.** `src/tauri_bridge.rs` declares
  its own, and the app can be newer than the page. Give a tagged one a
  `#[serde(other)] Unknown` variant, or a new outcome fails to parse.
  `#[serde(default)]` does not cover an unknown variant.

`references/scene-writes.md` has the model, the client helpers, and the rules
for optimistic updates.

## Leptos traps that keep coming back

Each of these has shipped as a bug here more than once.

- **`window_event_listener` does not clean up after itself.** Keep the handle
  and call `on_cleanup(move || handle.remove())`.
- **After an `await`, a timer, or an animation frame, the view may be gone.**
  A plain read of a disposed signal panics. Use `try_get_untracked`, `try_set`,
  `try_update`, and `Callback::try_run`.
- **A `Callback` made inside an event handler dies with that view.** Pass a
  completion as `Box<dyn FnOnce(..)>` when it must outlive the picker or menu
  that started the work.
- **A field that commits on Enter and on blur commits twice.** Removing a
  focused input fires `blur`. Guard the blur path on "still open", read
  untracked.
- **Never key a row by layer id.** Replacing a layer mints a new id, so the row
  remounts under the user's pointer.
- **Memoize a control panel by definitions, not values.** A memo that reads
  values rebuilds every widget on each slider tick.
- **`leptos_icons::Icon`'s `style` prop takes a string, not a closure.** Vary an
  icon with conditional rendering.
- **To forward an `Option`, declare the prop `#[prop(optional_no_strip)]`.**
  Plain `optional` strips the `Option`, so the caller cannot pass one through.
  rust-analyzer reports a false type error on these; trust `cargo check`.

## Looking like Hypercolor

The design language is **Luminary**. SilkCircuit is the palette inside it.

- **Electric purple (`--accent`) is the only accent in chrome.** Cyan, coral,
  green, and yellow are category, status, or data colors. A cyan button is a
  bug.
- **Category color is identity only**, and `category_style()` in
  `src/style_utils.rs` is its one source.
- **Style with semantic tokens** through their utilities: `bg-surface-*`,
  `text-fg-*`, `border-edge-*`, `*-accent`, `*-status-*`. A utility outside
  those families may compile to nothing, with no warning.
- **Colored glows read `--glow-rgb`**, set by an `.accent-*` class or inline
  from `category_style()`. Do not write raw `rgba()`, hex, or `oklch()`.
- **Depth is a brighter surface and a hairline**, not a drop shadow. Corners
  stop at 8px.
- **Anything that opens from a card must portal.** Cards are `overflow-hidden`
  and clip it. Use `SilkSelect`, and give it an `aria-label`.
- **Reuse before you build**: `PageHeader`, `Modal`, `BottomSheet`,
  `SilkSelect`, `ValueSlider`, `EmptyState`, `StatusBanner`, `EffectCard`, all
  in `src/components/`. New toasts go through `src/toasts.rs`.
- **Phone layout starts below 768px.** Use `max-md:` for styling, and
  `viewport::is_phone_layout()` when the wrong side must not mount at all.

Copy speaks to the person using it. Say "Hypercolor" or "this installation",
never "daemon", and keep revisions, IDs, and capability names out of the page.

## Links and assets

The app can be mounted under a path prefix. Build an `href` with
`route_ui::route_href` and an asset URL with `route_ui::asset_href`. Pass the
plain path to `use_navigate`, which applies the prefix itself.

Downstream apps add routes, nav items, settings sections, and sidebar widgets
through `UiExtensions` (`src/extensions.rs`). Keep the open source app free of
anything that names what they add.
