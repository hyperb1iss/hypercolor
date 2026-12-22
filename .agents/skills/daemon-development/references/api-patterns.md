# Handlers, errors, and fences

Paths are relative to `crates/hypercolor-daemon/` unless they name another crate.
`adding-things.md` has the checklist for a new endpoint; this is the reference behind it.

## Handler shape

```rust
// src/api/output.rs
pub async fn patch_output(
    State(state): State<Arc<AppState>>,
    ApiJson(request): ApiJson<OutputPatchRequest>,
) -> Response {
    match domain::output::patch_output(&state.domains.output, request).await {
        Ok(outcome) => envelope::ok(outcome.output),
        Err(error) => error.into_response(),
    }
}
```

- **Extractors** come from `src/api/extract.rs`: `ApiJson`, `ApiPath`, `ApiQuery`,
  `ApiMultipart`, `ApiRequestExtension`, and `ApiWebSocketUpgrade`. Axum's own reject
  with plain text, so `clippy.toml` bans them. `api_rejection_sweep_tests` sends malformed
  input to every documented operation, which also catches a closure that slips past clippy.
- **Responses** come from `src/api/envelope.rs`: `ok`, `created`, `accepted`. Collections
  use `ListResponse::complete(items)`; `page` is set only on routes that really page.
- **Provenance.** Commands whose events carry a trigger take a `MutationContext` beside
  the command: `MutationContext::api()` here, `MutationContext::mcp()` from MCP.
- **IDs and names.** A path that names a scene, zone, device, layout, preset, playlist, or
  effect takes its ID or its whole name in any case, on deletes too. Effect names also
  ignore spaces and punctuation. Use the area's resolver (`resolve_zone_id`,
  `resolve_scene_id`, and the like). Two paths are UUID only: `{layer}`, and `{preset}` in
  `/effects/{id}/presets/{preset}/apply`. Matching part of a name belongs to the MCP
  adapters.
- **Config routes** do not publish. `ConfigManager` sends `ConfigChanged` when a save lands.

## Errors

`DomainError` (`src/domain/mod.rs`) is the only error type a service returns, and
`src/api/error.rs` is its only REST rendering. MCP and WebSocket commands have their own.

| Variant                  | Code                       | Status |
| ------------------------ | -------------------------- | ------ |
| `Malformed`              | `malformed_request`        | 400    |
| `Unauthorized`           | `unauthorized`             | 401    |
| `Forbidden`              | `forbidden`                | 403    |
| `NotFound`               | `<kind>_not_found`         | 404    |
| `Conflict`               | `conflict`                 | 409    |
| `ControlBound`           | `control_bound`            | 409    |
| `PreconditionFailed`     | `precondition_failed`      | 412    |
| `PayloadTooLarge`        | `payload_too_large`        | 413    |
| `UnsupportedMediaType`   | `unsupported_media_type`   | 415    |
| `Validation`             | `validation_error`         | 422    |
| `IdempotencyKeyMismatch` | `idempotency_key_mismatch` | 422    |
| `RateLimited`            | `rate_limited`             | 429    |
| `Internal`               | `internal_error`           | 500    |
| `DeviceUnavailable`      | `device_unavailable`       | 503    |
| `ServiceUnavailable`     | `service_unavailable`      | 503    |

- **Use the constructors** (`not_found`, `validation_field`, `conflict_details`, and the
  rest) where one exists.
- **`NotFound` takes a `ResourceKind`**, which supplies the code: `scene_not_found`,
  `zone_not_found`. No route answers a bare `not_found`. A new kind of thing needs a new
  `ResourceKind`, and its code is then a stable contract.
- **`details` is the closed enum `DomainErrorDetails`.** Its `Adapter` variant takes raw
  JSON and is for transport code only.
- **`Internal` says "internal error" to the client** and logs the full chain. If the
  caller could act on the message, it is a different variant.
- **`ControlBound`** means an input binding drives that control. The caller can drop the
  key or clear the binding in the same request.

## Fences and retries

- **`If-Match`.** `parse_if_match` in `src/api/scene.rs` reads it, and the service checks
  it with `check_scene_fence` against the copy it is about to commit. Checking it in the
  handler leaves a gap for another commit. A refusal is a 412 with the current fence in
  `ETag`.
- **Control patches take no fence.** A slider sends many small writes, and each names its
  layer. Do not add one.
- **`Idempotency-Key`** is on for every operation documented with `.idempotent()`. The
  middleware replays the stored answer, so a handler does nothing for it. The keyed body
  is held under the API-wide size limit; a route that takes large uploads cannot use it.

## Registration

```rust
// src/api/routes/effects.rs
.routes(openapi::documented_route(
    "/effects/{id}/apply",
    axum::routing::post(effects::apply_effect),
    [
        OperationDoc::post::<hypercolor_types::api::scene::ApplyEffectResponse>(
            "apply_effect",
            "effects",
            "Apply effect",
        )
        .optional_body::<hypercolor_types::api::scene::ApplyEffectRequest>()
        .fenced(),
    ],
))
```

Copy a neighbor in the same file for the current builder calls. The first argument is the
operation id, which becomes a function name in the Python client, so it cannot change later.

`routes::versioned()` merges each area's router under `/api/v1`. `/health` is outside it,
and so is the MCP endpoint, which is mounted only when `mcp.enabled` is on.

## Security

`src/api/security.rs` applies one middleware layer to the whole router. When adding a
surface:

- **The method decides the tier.** `GET`, `HEAD`, and `OPTIONS` need read access, and
  everything else needs control. A `POST` that only reads is still refused to a read key.
- **Protected control is the handler's job.** A route that starts a capture stream, or a
  read that exposes what the user types or has on screen, extracts
  `ApiRequestExtension(auth): ApiRequestExtension<RequestAuthContext>` and refuses unless
  `auth.can_protected_control()`. `src/api/media.rs` has the shape.
- **Writes from another website are refused** before the handler runs, so do not loosen
  CORS to make a browser client work.
- **State-changing calls land in the audit log**, for REST and for MCP tools not marked
  read-only.
- `docs/content/api/auth-and-security.md` has the rules clients see.
