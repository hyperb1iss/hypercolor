# Adding an endpoint, tool, key, event, topic, or store

Each list is complete: skipping a step fails a gate or leaves a client behind. Paths are
relative to `crates/hypercolor-daemon/` unless they name another crate or a top-level
directory. Read the stability policy (`docs/content/api/stability.md`) first when the
change touches something a client already uses.

## An endpoint

A recent example to copy is the zone still image: `git show c14ff3887`.

1. **Wire types.** Add them to the matching module in `hypercolor-types/src/api/`, with
   the `schema` feature's `ToSchema` derive like their neighbors. New response fields on
   an existing type are optional or defaulted. A request type refuses unknown fields
   where its neighbors do.
2. **Service.** Put the behavior in `src/domain/<area>.rs`, returning
   `Result<T, DomainError>`. Domain code never names Axum, `Response`, or `serde_json`;
   `internal_api_surface_tests` scans for it.
3. **Handler.** A thin function in `src/api/<area>.rs`. See `api-patterns.md`.
4. **Registration.** Add it to `src/api/routes/<area>.rs` through
   `openapi::documented_route` with an `OperationDoc`. The builder calls are behavior as
   well as documentation:
   - `get_list::<Item>` for a collection. A bare array fails `openapi_tests`.
   - `.fenced()` or `.requires_fence()` when it honors `If-Match`.
   - `.idempotent()` turns on `Idempotency-Key` handling. Give it to a structural zone or
     layer write. Control patches and `POST /scene/deactivate` go without. No test notices
     when it is missing, and the daemon then ignores the key. `scene_write_contract_tests`
     and `openapi_tests` check only the routes that declare it and pin their total, so
     update both when you add one.
   - `.error_status("503")`, `.status("201")`, `.empty()`, `.binary(..)`, and
     `.not_modified()` when the route does those things.
5. **Pinned inventory.** Add the path and method to
   `tests/fixtures/rest_v1/spec78-target-manifest.json`, then update the pinned totals in
   `tests/openapi_tests.rs`. They exist so a route cannot appear or vanish by accident.
6. **Capability.** If a client must know whether the daemon has this, add a string to
   `SCENE_CAPABILITIES` in `src/api/system.rs`, to the assertion in
   `tests/scenes_zones_api_tests.rs`, and to the capability table in
   `docs/content/api/rest.notes.md`. A client asks for the capability and never compares
   daemon versions.
7. **Generated clients.** Write any prose the schema cannot carry in
   `docs/content/api/rest.notes.md`, then run `just rest-reference` and
   `just python-generate`. Commit what they produce. Never edit `rest.md`,
   `rest-schemas.md`, or `python/src/hypercolor/_generated/` by hand.
8. **Tests.** Drive it through the router in `tests/`: the success body, each refusal
   with its error code, and a fence conflict if it takes one.
9. **Other surfaces.** Decide whether the CLI and an MCP tool need it too. They call the
   same service, so this is an adapter and not a second implementation.

## An MCP tool

`git show ad6de2d62` adds a zone argument across tools, and `git show 3ec1d85ea` adds
tools that share an install path with REST.

1. **Definition and handler.** In the matching file under `src/mcp/tools/`, write
   `build_<tool>` and `handle_<tool>_with_state`. Give the input schema
   `additionalProperties: false` and only parameters the handler reads. A documented
   parameter that does nothing is a bug here, and tests name past offenders.
2. **Register both halves** in `src/mcp/tools/mod.rs`: the definition in
   `build_tool_definitions` and the dispatch arm in `execute_structured_tool`. A tool
   that returns images dispatches in `execute_tool_response_with_state`, as
   `capture_canvas` does.
3. **Result type.** Add it to `src/mcp/results.rs` and publish it with
   `output_schema::<T>()`. Tests validate real results against the declared schema.
4. **Behavior.** Call the same domain service as REST, with `MutationContext::mcp()`.
5. **Zones.** Resolve a `zone` argument through `src/mcp/tools/zones.rs`: an ID or an
   exact name, never part of a name.
6. **Annotations.** Set `read_only`, `destructive`, and `idempotent` honestly. A tool that
   is not `read_only` is written to the audit log. `destructive` means it discards state
   the caller cannot get back.
7. **Tests.** `tests/mcp_tests.rs` sweeps every tool for closed arguments, valid schemas,
   and honest annotations. It pins the tool total, so update that, and add behavior tests.
8. **Docs.** `docs/content/agents/tools-reference.md`, and the shipped skills in
   `skills/` when a workflow should use it. Tool names and arguments are covered by the
   stability policy from the day they ship.

## A config key

1. **Field.** Add it to `hypercolor-types/src/config/<section>.rs` with a serde default
   (functions live in `config/mod.rs` under `defaults`) and cover it in
   `hypercolor-types/tests/config_tests.rs`.
2. **How it applies.** `hypercolor-types/src/config_registry.rs` decides whether a change
   is live, takes effect on the next read or scan, or needs a restart. A new key inherits
   its section's row. Add an `Exact` row when it behaves differently, or clients will be
   told the wrong thing. A new section needs a row of its own.
3. **Live apply.** When the policy is `Live(..)`, handle audio, input, and render keys in
   `src/api/config/live/`. A capture key goes through `apply_capture_config_transaction` in
   `src/domain/input_configuration/capture.rs`, which prepares the new source and saves the
   file before it switches over. When the policy is `LiveOnRead`, read the key from
   `ConfigManager` at each use and do not cache it.
4. **Secrets and consent.** Mark a secret `Redaction::Secret`. A key that starts or
   retargets a capture stream is protected, so writing it needs a credential.
5. **Docs.** `docs/content/guide/configuration.md`. If nothing reads the key yet, do not
   add it.

### Changing a default

Every save writes the whole config, so a user who never touched the key still has the old
default in their file. Changing the constant only changes new installs. `git show 25d105d`
is the full change:

1. Raise `CURRENT_SCHEMA_VERSION` in `hypercolor-types/src/config/root.rs`.
2. Add a `migrate_vN_to_vM` step in `hypercolor-core/src/config/mod.rs` that moves only
   the exact old default and leaves any other value alone.
3. Update the versions in `src/durable_stores.rs` and `packaging/managed/durable-stores.json`.
   `durable_store_tests` holds the two equal.
4. Extend `hypercolor-core/tests/config_tests.rs`: a real old file migrates, a chosen
   value survives, and the oldest supported schema walks through every step.

Raising the schema is one-way. An older daemon refuses the file once a newer one saves it,
so batch default changes instead of raising it for each.

## An event

1. **Variant.** Add it to `HypercolorEvent` in `hypercolor-types/src/event.rs`, with arms
   in `category()` and `priority()`. Carry keys and IDs, not content: a subscriber reads
   the current state itself.
2. **Vocabulary.** Test the wire shape and the entry in `event_vocabulary()` in
   `hypercolor-types/tests/event_tests.rs`.
3. **Publish it** from the authority that owns the commit, after the commit lands. For a
   scene change, queue it on the `SceneMutation`. Never publish from a handler.
4. **Manifest.** Run `just ws-manifest`, then `just python-ws-protocol-generate`.
5. **UI.** If a page should refresh on it, extend the hint handling in
   `hypercolor-ui/src/ws/messages.rs`. The UI never polls.
6. **Docs.** `docs/content/api/websocket.md`.

A variant nobody publishes is worse than none. `event-bus.md` lists the ones that already
exist in that state.

## A WebSocket topic

1. Declare it in the `define_ws_topics!` block in `hypercolor-leptos-ext/src/ws/registry.rs`
   with its config, binary tags, backpressure, and whether it needs control access. Tags
   are never reused, and `reserved` lists the ones in use by shared envelopes.
2. Put any frame layout in `hypercolor-leptos-ext/src/ws/`, never in the daemon or a client.
3. Write the relay in `src/api/ws/relays.rs`. Subscribe to the bus lane only while a client
   is subscribed, because a receiver is what keeps the render loop producing.
4. Extend the golden fixtures that `tests/ws_golden_tests.rs` reads.
5. Run `just ws-manifest` and `just python-ws-protocol-generate`.

## A durable store

1. Add a row to `src/durable_stores.rs` and the matching entry in
   `packaging/managed/durable-stores.json`.
2. User content goes under the data root and machine-local state under the state root.
3. Write through `hypercolor-persistence`, which registers the store to be flushed at
   shutdown. Do not write files directly.
4. Version the format from the first release, and refuse a newer version instead of
   dropping what you cannot read.
5. Never open it from a path outside `ConfigManager`, or a test will write to the
   developer's real files.
