# Writing to the Scene

How the UI changes zones, layers, controls, and effects without overwriting
someone else. Paths are relative to `crates/hypercolor-ui/`.

## Contents

- The model
- Which client call to use
- Fences
- Writes with no fence
- Idempotency keys and lost answers
- Optimistic updates
- Locks
- Capabilities
- Errors

## The model

Zones belong to the rig. Several scenes can be on at once, each covering some of
the zones, so a zone knows which scene it shows (`Surface::scene`). The live
scene document has one `revision`, shared by every zone and layer. Any
structural write moves it, and one write can move it by more than one.

Changing a layer as a whole (`update_layer`, a preset, a reset to defaults)
replaces it, and the daemon mints a new layer id. Anything that remembers a layer
by id has to follow the replacement, and a list keyed by layer id remounts its
row in the middle of a drag.

## Which client call to use

Call the typed functions in `src/api/`; do not build URLs in components.

| To change | Use |
| --------- | --- |
| Anything in Studio | `StudioHistory` (see `studio.md`) |
| The effect in the target zone, or a named zone | `EffectsContext::apply_effect`, `apply_effect_to` |
| Which scenes are on | `ScenesContext::switch` with `SceneSwitch::PutOn` or `TakeOff` |
| Controls on a mounted control surface | `use_control_patch_session` in `src/control_session.rs` |
| Zone brightness | `ZoneBrightness` in `src/components/zone_now_playing.rs` |
| Zone fields, membership, or layout elsewhere | `api::zones::*` |
| Layers elsewhere | `api::layers::*` |

Zone calls are not re-exported from `api`, so the `api::zones::` prefix shows at
the call site that a fence is involved.

A new endpoint starts from the helpers in `src/api/client.rs`: `fetch_json` for
reads, `post_json`, `patch_json`, and `put_json` for plain writes,
`fetch_all_pages` for a list, and the `send_json_versioned` family for scene
writes. They go through the installed HTTP transport, which is what lets the
same UI run in the desktop app and over a remote connection. Do not call `fetch`
directly. Request and response types come from `hypercolor-types::api`.

## Fences

A structural write sends `If-Match` with a `Fence`: the scene revision it was
based on and the daemon run that revision belongs to. A revision means nothing
after a daemon restart, which is why the run is part of it.

```rust
let fence = Fence::of(&scene);
match api::zones::update_zone(&zone_id, &request, &fence).await {
    Ok(MutationOutcome::Applied(zone)) => { /* adopt the zone, refresh */ }
    Ok(MutationOutcome::Stale { .. }) => {
        zones.refresh.run(());
        toast_info("The scene changed elsewhere. Try again.");
    }
    Err(error) => toast_error(&error.to_string()),
}
```

- Take the fence from the document the user was looking at when they acted, not
  from one read just before sending. A fresh read defeats the check.
- Never compute the next revision as `revision + 1`. Take it from the write's
  own answer (`send_json_versioned_with_revision`) or refetch.
- `Stale` is an ordinary outcome, not an error. Refetch and either retry once
  against the fresh scene or tell the user.

## Writes with no fence

Live control values, brightness, and picking an effect carry no fence: the newest
one wins, whatever else changed meanwhile. Do not add a precondition to them. A
fenced drag would have most of its writes refused.

- `patch_layer_controls` names a layer id, so a write to a replaced layer fails
  instead of landing on its successor. When an input binding owns a control the
  daemon answers `control_bound`, and the function resends with that binding
  cleared, because moving a slider by hand means taking it over.
- A brightness drag keeps one write on the wire and sends only the newest
  waiting value after it. `src/zones/brightness.rs` holds the rules. The slider
  shows its own value until a scene read at that revision or later comes in, so
  an older read never moves the thumb back.
- Debounce intervals belong to each surface and are product contracts. Do not
  raise one to make traffic look better.

## Idempotency keys and lost answers

A write that must not run twice goes out under a key (`send_json_keyed`). Every
retry of that one write reuses the key, the fence, and the same body, and the
daemon applies it once for as long as it remembers the key. A keyed write with no
answer inside `KEYED_WRITE_DEADLINE` counts as unanswered, not as failed.

The daemon forgets a key when it restarts, after an hour, or sooner when many
newer answers push it out. From then on a resend runs as a new write, and only
the fence stops it from applying twice. So always fence a keyed write, and stop
resending once the outcome is unknown: another run answered, or a retry was
refused for what the scene holds now (`404`, `409`, `412`). Read the scene and
reconcile from that. `classify` and `tells` in
`src/components/layout_builder/keyed.rs` hold the exact rules.

## Optimistic updates

`EffectsContext` in `src/app.rs` and `src/app/effect_state.rs` is the model:

1. Capture the state you are about to change.
2. Show the new state.
3. Send the write.
4. Adopt what the daemon confirmed, or restore the capture on failure.

Rules that have been broken before:

- **Number each attempt.** A late failure from an earlier apply must not roll
  back a later one.
- **A daemon snapshot only updates local state.** Never write saved preferences
  back in response to one. The change may have come from the CLI or another
  browser, and writing back overrules it. Saved controls travel inside the one
  apply request.
- **Name the target.** An `EffectLayerTarget` carries effect, zone, and layer.
  Applying to a zone other than the primary skips the optimism on the singular
  `active_*` signals, which mirror the primary zone only.
- **Do not predict structure.** The zone tabs change only when the refreshed
  scene arrives, so a refused write leaves them as they were.

## Locks

A locked scene refuses edits to its layers and controls in the zones that show
it. Changing the effect, power, brightness, or the zone itself still works.
`src/zones/shown.rs` is the one place that knows which edit is refused:

- `ZonesContext::refusal(edit, zone_id)` returns the words to show, or `None`.
- `ZonesContext::terms(edit, zone_id)` also notices when another scene takes the
  zone over mid-edit.
- `LockedEdits` (`src/components/locked_edits.rs`) makes a block of controls
  inert and shows the reason. Wrap a field's callback in `while_mounted` so its
  last blur cannot write to the scene that replaced the one it was opened on.

Lock state is per zone. Do not ask whether "the scene" is locked.

## Capabilities

Newer daemon features are advertised by name, and the UI hides what is missing.
Read them through `CapabilitiesContext`:

- `zone_crud_ready()` before offering to create, delete, or fill a zone.
- `layer_scope_field()` when replacing a layer. It decides whether the request
  states the layer's scope. An older daemon refuses the field. A newer one keeps
  the old scope when the field is left out, so widening a layer to its whole zone
  takes an explicit `null`.
- `has("...")` for anything else. The daemon declares the names in
  `SCENE_CAPABILITIES` (`crates/hypercolor-daemon/src/api/system.rs`).

## Errors

`ApiError` keeps the failure mode. Branch on `error.code()`, the daemon's stable
machine-readable code, never on the message text. `bound_control_keys()` lists
the controls behind a `control_bound` refusal.
