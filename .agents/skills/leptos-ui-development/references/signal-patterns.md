# Reactivity Patterns in the Hypercolor UI

Leptos 0.8 rules that this codebase learned from its own bugs. Paths are
relative to `crates/hypercolor-ui/`.

## Contents

- Lifetimes: what outlives the view, and what does not
- Fields that commit on Enter and on blur
- Resource, memo, effect
- Counters over latest-value events
- Bookkeeping without reactivity
- Component props
- Async helpers

## Lifetimes

A component's signals and callbacks belong to the reactive owner that created
them. When the view goes, they are disposed, and a plain `.get()`, `.set()`, or
`.run()` on one panics.

**After an `await`, a timer, or an animation frame**, assume the view is gone.
Use the `try_` forms and return early:

```rust
leptos::task::spawn_local(async move {
    let result = api::fetch_devices().await;
    // None means the page closed while the request was out.
    let Some(selected) = selected_device.try_get_untracked() else {
        return;
    };
    let _ = set_devices.try_set(result.ok());
});
```

Check again after every further `await`. One check at the top covers only the
first one.

**A `Callback` made inside an event handler belongs to that handler's view.** If
the click also closes the picker, the callback is disposed before the write it
was meant to report on lands, and nothing runs. Pass a completion as
`Box<dyn FnOnce(..)>`, which is owned by whoever holds it. `LayerAddDone` in
`src/components/layer_panel/mod.rs` and `EditDone` in
`src/pages/studio/history.rs` are that shape.

**`window_event_listener` does not remove itself**, on drop or on cleanup. Keep
the handle:

```rust
let handle = window_event_listener(ev::keydown, move |event| { /* ... */ });
on_cleanup(move || handle.remove());
```

A shortcut that should work anywhere listens on the window. A `keydown` handler
on an element hears nothing until focus is inside it. The
`leptos-use-event-listener` crate does clean up after itself;
`use_event_listener_with_options` takes the target first, then the event, the
handler, and the options.

## Fields that commit on Enter and on blur

Enter commits and closes the field. Closing it unmounts a focused input, and
Chromium fires `blur` on the way out, so the blur handler commits the same value
again. The second write carries the old scene revision and the user sees
"Scene changed elsewhere". Escape leaks the same way and saves what the user
meant to discard.

Guard the blur path on the field still being open, read untracked:

```rust
on:blur=move |_| {
    if editing.get_untracked() {
        commit();
    }
}
```

## Resource, memo, effect

Live data has one shape: a resource fetches, a memo derives the view, and an
effect refetches on a hint. Devices, in `src/app.rs`, work this way.

```rust
let devices = api::daemon_resource(api::fetch_devices);

Effect::new(move |_| {
    let Some(event) = ws.last_device_event.get() else { return };
    let current: Vec<(String, String)> = devices
        .get_untracked()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .map(|device| (device.id, device.status))
        .collect();
    if should_refetch_devices_for_event(
        &event.event_type,
        event.device_id.as_deref(),
        event.found_count,
        &current,
    ) {
        devices.refetch();
    }
});
```

Read the resource untracked inside the effect. A tracked read makes the effect
depend on what it refetches, and it loops.

Keep a memo's output narrow. `HashMap` iteration order is not stable, so sort
before collecting to a `Vec`, or an unchanged value compares unequal and
everything below it rebuilds.

## Counters over latest-value events

A hint signal holds one event. When two arrive before effects run, only the
second is seen. `SceneEventHint` therefore carries counters, and a consumer
memoizes the one it cares about:

```rust
let scene_generation = Memo::new(move |_| {
    ws.last_scene_event
        .get()
        .map_or(0, |hint| hint.scene_generation)
});
```

| Counter | Moves when |
| ------- | ---------- |
| `generation` | Any scene event lands |
| `scene_generation` | Any scene event except `effect_control_changed` lands |
| `structural_generation` | A scene event other than a control change lands |
| `active_effect_generation` | The playing effect may have changed |
| `control_generations` | A zone's controls were patched, counted per zone |

React to a changed value, not a larger one: `control_generations` starts over
when the active scene changes. The counters count events, and one commit can send
several, so never use one as a commit count or a scene revision.

`metrics` compares for equality, so a steady rig stops notifying. Code that
smooths over time tracks `WsContext::metrics_tick` instead, which moves on every
message.

Stamp an arrival time in an `Effect`, not a `Memo`. A memo runs when it is first
read, which can be hours after the value arrived.

## Bookkeeping without reactivity

Use `StoredValue` for state that no view renders: accumulators, request
counters, whether a topic was requested. `get_untracked` is for one-time reads
in handlers, where tracking would subscribe the wrong thing.

An async refresh that can overlap itself needs a request number. Take the next
one when it starts, and drop the answer if a later one has started since.

## Component props

- `Signal<T>` with `#[prop(into)]` for anything that changes; a plain value for
  what is fixed for the life of the component. Collections that change are
  `Signal<Vec<T>>`, never `Vec<Signal<T>>`.
- `#[prop(optional)]` strips the `Option` from the type a caller passes.
  `#[prop(optional_no_strip)]` keeps it, which is what you need to forward an
  `Option` you were given. `ValueSlider` in `src/components/value_slider.rs`
  uses both.
- rust-analyzer reports `E0308` on `optional_no_strip` props that compile. Trust
  `cargo check`.
- `leptos_icons::Icon` takes `style` as `MaybeProp<String>`. A closure does not
  compile; pick between two icons with `Show` or a `move ||` block around the
  whole icon.

## Async helpers

`src/async_helpers.rs` covers the usual fire-and-forget calls. Use them instead
of a fresh `spawn_local` with a hand-written match:

- `spawn_mutation(future, on_ok, on_err)` is the base.
- `toast_on_err("Rename failed")` builds the common error arm.
- `with_rollback(undo, on_err)` undoes an optimistic change first.
- `spawn_api_call` and `spawn_identify` cover the two most common cases whole.
