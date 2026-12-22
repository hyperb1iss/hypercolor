# Working in Studio

Studio (`src/pages/studio/`) is where people compose zones, layers, and layouts.
It is the most stateful page in the UI. Paths are relative to
`crates/hypercolor-ui/`.

## Contents

- How the page is put together
- Every write goes through history
- State that survives a rebuild
- Drags
- Layout editing
- Layers and their targets
- Screens
- Phones

## How the page is put together

The header holds the zone tab strip (`zone_strip.rs`), one tab per zone. Below
it, the device pane (`device_pane.rs`) and the Stage (`stage.rs`) are both about
the active tab. The Stage is the layout editor with the live effect drawn under
the device boxes. The composition panel (`composition_panel.rs`) docks beside or
below it.

Files ending in `_model`, plus `device_assignment.rs` and the pure functions in
`history/`, hold the rules without Leptos. Add new rules there and test them from
`tests/studio_*_tests.rs`. A rule inside a component is hard to test.

## Every write goes through history

`StudioHistory` (`history.rs` and `history/`) is one undo journal for the rig. It
runs one operation at a time against the current scene revision and queues the
rest in order, so a fast second click waits its turn instead of failing.

| To | Call |
| -- | ---- |
| Create or delete a zone | `create_zone`, `create_zone_filled`, `delete_zone` |
| Rename, recolor, reorder, or switch off a zone | `patch_zone` |
| Move outputs between zones | `edit_members`, `assign_device`, `assign_device_at`, `remove_outputs` |
| Add, remove, or reorder layers | `add_layers`, `remove_layer`, `reorder_layer` |
| Choose what a layer applies to | `set_layer_scope` |
| Set what unassigned devices do | `set_unassigned_behavior` |

Calling `api::zones` or `api::layers` from Studio skips undo and races that
queue. If the operation you need is missing, add it to history.

- The journal belongs to the rig and survives a scene change. Each step remembers
  the scenes it was made in, and a replay checks before it writes.
- A layer that is replaced gets a new id. Report it through `layer_replaced` so
  earlier steps still find the layer.
- Work that finishes after Studio closes must read its signals with `try_`.
  `current_scene()` already returns `None` once the page is gone.
- Announce the result of a move or an undo (`history/announce.rs`). Focus goes
  back to whatever opened the move.

The layer panel is shared with other pages. Studio lends it a `LayerHistoryHost`
so its adds, removals, and reorders become history steps; without one, the panel
writes directly.

## State that survives a rebuild

Scene events rebuild the pane and the tab strip, often while a person is using
them. Anything they would notice losing belongs in `StudioContext`, not in a
component signal: the open menu, a half-typed zone name, expanded rows, the
selection. `keyed_disclosure` gives a component an open/closed signal backed by
the shared slot.

## Drags

`drag.rs` runs every drag between the pane, the tabs, and the canvas. Drop
targets register through data attributes: `data-zone-tab`, `data-drop-new-zone`,
`data-pane-zone`, `data-pane-unassigned`, and `data-studio-canvas`. A new target
needs its attribute and a rule in `drag_model.rs`.

Every drag has an equal in the "Move to" menu (`move_menu.rs`), for keyboards and
for anyone who cannot drag. Both end in `moves.rs`. If you add a drop target, add
its menu entry.

## Layout editing

Layout edits commit as each gesture ends; there is no save button. The Studio
canvas can be ahead of the daemon, and `src/components/layout_builder/` keeps
the two in step:

- `ledger.rs` holds what the daemon confirmed and the edits still waiting, per
  field. The canvas shows the first with the second applied.
- `writer.rs` sends the edits under idempotency keys. It lives for the page, so
  an edit made just before Studio closes still lands.
- `gesture.rs`, `editor_session.rs`, and `src/components/layout_canvas/` turn
  pointer events into edits.

Read the module docs in `ledger.rs` before touching any of these. A shortcut
such as writing the whole layout back overwrites another client's edit.

Positions are normalized to `0.0..=1.0`. The render canvas size is a setting, so
take it from `use_render_canvas_size()` (`src/render_canvas.rs`), never a
constant.

## Layers and their targets

A layer applies to its whole zone or to chosen outputs. `layer_target.rs` owns
that choice for every entry point; adding a layer to some outputs goes through
`LayerTargets::add_layer_to`.

"What is playing in this zone" means the topmost layer that covers the whole
zone (`zone_featured_layer` in `src/zones/surface.rs`). A layer limited to one
strip names the zone only when nothing covers all of it.

## Screens

A screen is an output its zone places, like any other device: a box on the canvas
and a card in the pane. It has no page and no tab. Its face is a layer. The rules
are in `screen_model.rs`, and `screens.rs` connects them to the page.

## Phones

Below 768px Studio opens on a summary (`phone_summary.rs`), and the editor is at
`?view=editor`. The summary has to be complete on its own: switching a zone's
effect must not need the canvas.
