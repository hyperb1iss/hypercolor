# Scenes, zones, and commits

Paths are relative to `crates/hypercolor-daemon/` unless they name another crate.

## Who owns what

- **The rig owns zones.** `SceneManager` (`hypercolor-core/src/scene/`) keeps one
  `ZoneRecord` per LED zone: id, name, color, audio routing, layout. The same zone
  exists under every scene.
- **A scene owns looks.** For each zone it covers, a scene stores a `ZoneLook`: layers,
  brightness, power. A scene may cover only some zones.
- **`Scene.zones` is a read model.** It joins the looks with a copy of each record.
  `join_zones` in `scene/rig.rs` is the only writer of the copy and runs after every
  record edit. Writing the copy directly appears to work until the next edit reverts it.
- **Several scenes can be on.** Each zone shows the highest `PriorityStack` entry that
  covers it, and that entry's scene owns the zone. So "the active scene" does not answer
  "what is this zone showing". `scene/live.rs` resolves it.
- **A layer can be scoped** to some of its zone's outputs. `scene/layer_scope.rs` holds
  the rules: a scope never widens by itself, follows its outputs when they move zones
  together, and may keep an output that has left as dormant.
- **A screen's face is a layer** of the zone that places the screen, scoped to that
  screen. Clearing a zone's lighting keeps it.

When a request could mean either the zone or what a scene shows in it, ask which record
the field lives on. Name, color, layout, and audio routing are the zone's. Layers,
brightness, and power belong to the owning scene.

## Writing

All scene writes go through `SceneContext` in `src/domain/context.rs`:

```rust
let mut mutation = ctx.scene.begin_mutation().await;   // private copy, no lock held
check_scene_fence(&mutation, fence.as_ref())?;         // If-Match, against this copy
// edit through SceneMutation methods, which also queue the right events
let commit = ctx.scene.commit(mutation).await?;
ctx.scene.save_runtime_session().await;                // what a restart brings back
```

- **`commit` does not save the runtime session**: what the Default scene shows, which
  scenes are on, and the zones each one claims. Call `save_runtime_session` after it, or a
  restart brings back the state from before the change.
- **An `Err` from `commit` means nothing changed.** The usual one is
  `SceneCommitSuperseded`: somebody committed first. Return it for a user's request, so
  the caller can rebase.
- **`Ok` means the change is live**, even when the disk write failed. Look at
  `CommitDurability`: only `Written` publishes the queued events.
- **Edit through `SceneMutation` methods**, not the `SceneManager` inside it. The methods
  queue events and mark whether named scenes need saving.
- **Background reconciliation uses `commit_retrying`**, which rebuilds the change on a
  conflict. The closure may run several times, so keep side effects out of it. Return
  `Ok(None)` when there is nothing to do. An empty commit still takes a revision, which
  fails every client that holds a fence.
- **Do not hold a mutation across slow work.** Resolve effects and read files first, then
  begin, edit, and commit.

The revision and the run epoch form the ETag, `"<run_epoch>:<revision>"`. The epoch
changes with each daemon run, so a full fence from before a restart is always stale. A
bare revision is still accepted and has no such protection.

To answer a read with contents and a fence that belong together, use
`read_with_revision`. Two calls can straddle a commit.

## Reaching the render thread

Each commit stores a `ScenePlanSnapshot`, and the frame loop reads the newest at the top
of a frame. There is no command channel and most changes need nothing more.

`SceneTransactionQueue` (`src/scene_transactions.rs`) is only for changes that need
resources prepared before they can apply: a layout activation, a portable restore, or
screen capture being configured. The loop prepares between frames and then commits or
refuses. A layout save therefore waits for the renderer, and can fail with
`LayoutTransactionRejection` after the request looked valid.

## Global power and brightness

`OutputPower` (`src/output_power.rs`) is the only writer. Go through
`state.domains.output`. `output_power_architecture_tests` fails when code writes these
values another way.

## Persistence

- `src/durable_stores.rs` lists every store. User content is in the data root and
  machine-local state in the state root.
- Write through `hypercolor-persistence`. It replaces files atomically and is flushed at
  shutdown.
- `src/state_history.rs` keeps earlier generations of every single-file store
  automatically. A store that must not be rolled back needs a row in `HISTORY_EXCLUSIONS`
  with the reason.
- A failed config write still takes effect and is retried. The response says so in
  `persisted`; do not turn it into an error. A live change to the `capture` section, or a
  whole-config reset, is a transaction instead: when the file cannot be staged, the
  request fails and the running value stays.
