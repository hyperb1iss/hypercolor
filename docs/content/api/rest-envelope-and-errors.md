+++
title = "Envelope & errors"
description = "The shared REST envelope: meta fields, success and error shapes, and the full error-code-to-HTTP-status table."
weight = 20
+++

JSON responses under `/api/v1` are wrapped in one of two envelopes. Success
bodies carry their payload under `data`; error bodies carry an error detail under
`error`. Both always include a `meta` block with the API version, a correlation
ID, and a generation timestamp.

These answers are not wrapped:

- **Files and pictures** (asset contents, effect covers, canvas and display frames,
  a backup) are the bytes themselves. Their errors use the envelope.
- **`GET /api/v1/openapi.json`** is the bare OpenAPI document, and `/api/v1/docs` is
  a web page.
- **`GET /health`** is a plain JSON object that simple health checks can read, with
  `200` when the daemon is healthy and with `503` when it is not. While the daemon is
  starting, a request from another machine gets a `503` error envelope instead.

## Success envelope

A successful response is `{ data, meta }`. The `data` field holds the
endpoint-specific payload; the `meta` block is identical in shape across every
response.

```json
{
  "data": { "...": "endpoint-specific payload" },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_0190d4c8-7e21-7c3a-9f0b-3a2e8c1d4f56",
    "timestamp": "2026-06-24T18:03:11.482Z"
  }
}
```

The success status depends on the operation:

| Status | When |
| --- | --- |
| `200 OK` | A read succeeded, or a change is done. |
| `201 Created` | A new resource was created, such as a scene, layout, or preset. |
| `202 Accepted` | The request was accepted and the work finishes afterwards, as with device discovery. |

They all carry the same `{ data, meta }` body. The status line is the only
difference, so a client that only inspects the body sees a uniform shape.

## List responses

Collection routes put one shape under `data`: `items`, a `total` count of
everything that matched, and an optional `page` block.

```json
{
  "data": {
    "items": [],
    "total": 0,
    "page": {
      "offset": 0,
      "limit": 50,
      "has_more": false
    }
  }
}
```

`page` is present only where the route genuinely pages, so its absence means
the response is complete rather than implying a page size nobody enforces.
The routes that page are `GET /api/v1/devices`, `GET /api/v1/layouts`, and
`GET /api/v1/attachments/templates`. Each defaults `limit` to 50 and rejects a
`limit` above 200 with `validation_error`. Read every item by following
`page.has_more`, advancing `offset` by the number of items the last page
returned.

`GET /api/v1/effects/console` is a window over a log rather than a collection. It
answers with `entries`, `next_seq`, and `truncated`; pass `next_seq` back to read
what came after.

## Error envelope

A failed response is `{ error, meta }`. The top-level key is `error`, not `data`,
so the presence of `data` versus `error` is the cleanest discriminator a client
can branch on.

```json
{
  "error": {
    "code": "validation_error",
    "message": "speed must be between 0.0 and 2.0",
    "details": {
      "field": "speed",
      "min": 0.0,
      "max": 2.0
    }
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_0190d4c8-9a13-7b88-a0f2-5e6d7c8b9a01",
    "timestamp": "2026-06-24T18:03:12.118Z"
  }
}
```

The `error` object has these fields:

| Field | Type | Notes |
| --- | --- | --- |
| `code` | string | A stable machine-readable code in `snake_case`. See the table below. |
| `message` | string | A human-readable description. Safe to surface in a UI, not meant for branching logic. |
| `details` | object | Optional structured context: the offending field, conflicting IDs, validation bounds, retry timing. The key is **omitted entirely** when the error carries no context, so treat an absent `details` and an empty one the same way. |

Branch on `code`, render `message`, and read `details` when you need the
specifics. Never parse `message` to decide control flow; it is prose and can
change.

{% <callout type="tip"> %}
The discriminator is the top-level key. If the body has a `data` field you have a
success; if it has an `error` field you have a failure. You do not need to inspect
the HTTP status first, though the status will always agree with the `code`.
{% </callout> %}

## The meta block

The `meta` block is attached to every envelope, success or error, and never
varies in shape.

| Field | Example | Meaning |
| --- | --- | --- |
| `api_version` | `"1.0"` | The contract version of the response body. This is a fixed string and is **not** the same as the `v1` URL segment. The URL path versions the routes; `api_version` versions the envelope. |
| `request_id` | `"req_0190d4c8-7e21-7c3a-9f0b-3a2e8c1d4f56"` | A per-request correlation ID, always prefixed `req_` followed by a UUID v7. It is not a bare UUID. UUID v7 is time-ordered, so request IDs sort chronologically. Log it and quote it in bug reports to trace a single request through the daemon. |
| `timestamp` | `"2026-06-24T18:03:11.482Z"` | ISO 8601 UTC with millisecond precision and a trailing `Z`. This is the response generation time, not the request arrival time. |

{% <callout type="warning"> %}
`api_version` is the literal string `"1.0"`. It is not `"v1"`, not `"1"`, and not
the URL segment. Do not assert equality against the path version. The two evolve
independently.
{% </callout> %}

## Error codes and HTTP status

Every error maps to exactly one HTTP status. The `code` string in the body and
the HTTP status line always agree, so a client can switch on either. This is the
complete mapping.

| `code` | HTTP status | Meaning |
| --- | --- | --- |
| `malformed_request` | `400 Bad Request` | The request could not be parsed: bad JSON, an unreadable header value, a path segment that is not a valid identifier. |
| `unauthorized` | `401 Unauthorized` | Missing or invalid credentials. See [auth & security](@/api/auth-and-security.md). |
| `forbidden` | `403 Forbidden` | Credentials are valid but lack the permission for this operation (for example, a read-only key attempting a write). |
| `{resource}_not_found` | `404 Not Found` | The resource does not exist. The prefix names the kind that missed: `scene_not_found`, `layer_not_found`, `device_not_found`, `route_not_found` for an unmatched path, and so on. |
| `conflict` | `409 Conflict` | A state conflict: a duplicate name, an ambiguous lookup, a mutation the current state refuses. A scene write that lost its commit race carries `details.kind` `scene_commit_superseded` with `expected_revision` and `current_revision`, plus `expected_epoch` and `current_epoch` naming the daemon run both revisions count in. Read the scene again and retry. |
| `control_bound` | `409 Conflict` | A control write named keys that an input binding drives. `details.bound` lists them; drop those keys, or clear their bindings in the same request. |
| `precondition_failed` | `412 Precondition Failed` | An `If-Match` version precondition failed. `details` carries `expected` and `current`, and the response repeats the current version in its `ETag`. For a scene fence `details` also carries `current_epoch` (and `expected_epoch` when the fence named a run; a fence naming another run is always stale), and the `ETag` is the epoch-qualified current fence, `"<run_epoch>:<revision>"`. |
| `payload_too_large` | `413 Payload Too Large` | The request body exceeds the size limit. `details.limit_bytes` names the limit when the refusing route knows it (asset and effect uploads) and is omitted otherwise. |
| `unsupported_media_type` | `415 Unsupported Media Type` | The `Content-Type` is not accepted for this endpoint. |
| `validation_error` | `422 Unprocessable Entity` | The request was well-formed but semantically invalid: a value out of range, an incompatible combination of fields. |
| `idempotency_key_mismatch` | `422 Unprocessable Entity` | An `Idempotency-Key` was reused on a request whose method, path, `If-Match`, `Content-Type`, or body differs from the request it first named. See [retrying a write](@/studio/zone-api-and-concurrency.md#retrying-a-write-whose-reply-was-lost). |
| `rate_limited` | `429 Too Many Requests` | The request was throttled by the rate limiter. See below for retry headers. |
| `internal_error` | `500 Internal Server Error` | An unexpected daemon-side failure. The `message` is intentionally generic; the `request_id` is your key to the daemon logs. |
| `device_unavailable` | `503 Service Unavailable` | The device exists but cannot serve the request right now. |
| `service_unavailable` | `503 Service Unavailable` | A daemon capability cannot serve the request right now. A keyed scene write answers this while too many keyed scene writes are already in flight; nothing is recorded, so retry with the same `Idempotency-Key`. |

{% <callout type="danger"> %}
`validation_error` maps to **422**, not 400. A well-formed request that fails a
semantic check (a speed outside its bounds, a zone that cannot accept an output)
is a 422. 400 (`malformed_request`) is reserved for requests the daemon could not
parse at all. Clients that treat every client-side error as 400 will mis-handle
validation failures.
{% </callout> %}

### Requests rejected before a handler runs

A request the daemon cannot decode never reaches a route handler, and it still
answers with the error envelope. The `message` carries the decoder's full
diagnostic, and `details.field` names the offending field path whenever the
decoder reports one (`zones[0].brightness`, `limit`).

| Rejection | `code` | HTTP status |
| --- | --- | --- |
| Body is not valid JSON, or a path segment will not parse | `malformed_request` | `400 Bad Request` |
| JSON body misses a required field, has a wrong type, or has an unknown field on a route that [refuses them](#unknown-fields) | `validation_error` | `422 Unprocessable Entity` |
| Query parameter has an unknown value or the wrong type | `validation_error` | `422 Unprocessable Entity` |
| Body sent with a `Content-Type` other than `application/json`, or with none where the body is required | `unsupported_media_type` | `415 Unsupported Media Type` |
| Body larger than the route accepts (2 MiB unless the route documents its own limit; `details.limit_bytes` is omitted here) | `payload_too_large` | `413 Payload Too Large` |

For example, a scene replacement carrying a field the contract does not define
returns:

```json
{
  "error": {
    "code": "validation_error",
    "message": "Failed to deserialize the JSON body into the target type: frobnicate: unknown field `frobnicate`, expected one of `id`, `name`, ...",
    "details": { "field": "frobnicate" }
  },
  "meta": { "api_version": "1.0", "request_id": "req_...", "timestamp": "..." }
}
```

### Always send the content type

Send `Content-Type: application/json` with every JSON body. On a route whose body is
optional, a request without the header counts as having no body, and the route does
what it does by default. `POST /scene/clear` meant for one zone then clears every
zone, `POST /scenes/{id}/activate` puts the scene on everywhere it covers, and an
effect or preset apply goes to the primary zone with the default controls.

`curl -d` and `fetch` send another type unless you set the header, which is a `415`.
Python's `requests` sends none for `data=` with a string; pass `json=` instead.

### Unknown fields

A route refuses a field it doesn't know when its request schema in the
[OpenAPI document](@/api/openapi.md) has `"additionalProperties": false`. The writes
to the live scene, its zones and layers, the output, and effect applies all do. The
other routes ignore the field, so a misspelled optional one acts as if you had left
it out. Read the answer back where leaving a field out means something:

- `items` on a playlist update: the playlist ends up empty.
- `controls`, `tags`, or `description` on a preset update: they are cleared.
- `zones` when you create or activate a scene: the scene takes every zone.

### While the daemon starts

The daemon answers before it has finished starting. Until then every route returns
`503`, with the code `service_unavailable`. From the same machine, `details` says
how far startup has got, and `/health` answers with its plain object, whose `status`
is `starting`. Wait a moment and retry.

## The run epoch header

Once startup is done, every response, errors included, carries a
`hypercolor-run-epoch` header. It names this run of the daemon and changes when
the daemon restarts. Scene revisions only count within one run, so when the value
changes, read the scene again before you send another `If-Match`. See
[Revisions across daemon restarts](@/studio/zone-api-and-concurrency.md#revisions-across-daemon-restarts).

## Rate-limit responses

A `rate_limited` error (HTTP 429) carries extra signal beyond the envelope. The
`details` object reports the `limit` for the operation class, the
`window_seconds` of the rolling window, and `retry_after` (seconds until the
window resets), and a set of response headers lets a client back off precisely
instead of guessing.

```json
{
  "error": {
    "code": "rate_limited",
    "message": "Discovery operation rate limit exceeded. Retry in 12 seconds.",
    "details": {
      "limit": 2,
      "window_seconds": 60,
      "retry_after": 12
    }
  },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_0190d4c8-c0de-7a44-8b91-77aa55ee33cc",
    "timestamp": "2026-06-24T18:03:14.902Z"
  }
}
```

The accompanying headers:

| Header | Meaning |
| --- | --- |
| `Retry-After` | Seconds to wait before retrying. Mirrors `details.retry_after`. Present only when a wait is required. |
| `X-RateLimit-Limit` | The request budget for the current window. |
| `X-RateLimit-Remaining` | Requests left in the current window. |
| `X-RateLimit-Reset` | Unix epoch seconds at which the window resets. |

Prefer `Retry-After` (or the equal `details.retry_after`) for backoff timing.
Throttling is a property of specific operation classes, so a 429 on one endpoint
does not mean every endpoint is throttled.

{% <callout type="info"> %}
Requests from the same machine are not rate limited, so a local CLI, TUI, or web
UI never sees a 429 from the daemon's own routes. The limits themselves are in
[Auth & security](@/api/auth-and-security.md#rate-limiting).
{% </callout> %}

## Handling errors in a client

A client in any language follows the same three steps.

1. Check for the `error` key (or equivalently, a non-2xx status). If present, you
   have a failure envelope.
2. Switch on `error.code`. The string is stable; the HTTP status is its mirror.
3. Read `error.details` for structured context, and on a 429 honor `Retry-After`.
   Always capture `meta.request_id` so a failure can be correlated with the daemon
   logs.

```bash
# Inspect the envelope of any endpoint with curl + jq.
curl -s http://localhost:9420/api/v1/effects/does-not-exist \
  | jq '{code: .error.code, message: .error.message, request_id: .meta.request_id}'
# => { "code": "effect_not_found", "message": "...", "request_id": "req_..." }
```

For the routes that return these envelopes, see the [REST API
reference](@/api/rest.md). For the real-time channel and its own framing, see the
[WebSocket protocol](@/api/websocket.md).
