+++
title = "API overview"
description = "REST, WebSocket, CLI, and MCP: the interfaces for driving the Hypercolor daemon on :9420."
sort_by = "weight"
weight = 0
template = "section.html"
+++

Hypercolor runs as a background service, the daemon, and there are several ways
to talk to it: REST, WebSocket, the `hypercolor` command line, and an MCP server
for AI agents. They all work on the same rig, so a brightness change made from
the command line shows up right away in the web UI and in every connected client.

## Pick your interface

| Interface                       | Transport                 | Reach for it when                                                |
| ------------------------------- | ------------------------- | ---------------------------------------------------------------- |
| [REST API](@/api/rest.md)       | HTTP on `:9420`           | Scripting, automation, one-shot reads and writes                 |
| [WebSocket](@/api/websocket.md) | WS on `:9420`             | Live state, canvas previews, spectrum streaming, low-latency UIs |
| [CLI](@/api/cli.md)             | HTTP client to the daemon | Terminal workflows, shell scripts, agent tooling                 |
| [MCP server](@/api/mcp.md)      | Streamable HTTP at `/mcp` | AI assistants and agents, through tools, resources, and prompts  |

REST and WebSocket share a port. The CLI makes REST calls and prints the answers
as tables, JSON, or plain text. MCP is its own protocol at `/mcp`; the
[Agents & MCP](@/agents/_index.md) section has its full reference.

## Base URL and the surface map

Everything the daemon serves lives in one of these places:

- `/api/v1/...`: the REST and WebSocket surface (the bulk of the contract)
- `/health`: top-level, not under `/api/v1`
- `/mcp`: the MCP server, top-level, mounted only when MCP is enabled

REST routes are grouped by what they work on: assets, attachments, backups, the
canvas, screen capture, configuration, device controls, devices, diagnostics,
displays, drivers, effects, layouts, the library, media, output, scenes, and the
system. What is playing right now lives under `/api/v1/scene`. The
[REST reference](@/api/rest.md) documents every route.

{% <callout type="info"> %}
**Edit zones and layers through the live scene.** Read `/api/v1/scene`, then use
the zone and layer IDs in it under `/api/v1/scene/zones/...`. Zones belong to your
rig and stay put when you switch scenes; what plays on them comes from the scenes
that are on. The [Studio docs](@/studio/_index.md) explain both.
{% </callout> %}

## The response envelope

JSON responses under `/api/v1` share one envelope: the payload in `data`, or the
problem in `error`, and `meta` beside it. Routes that serve pictures or files send
the bytes themselves, `/api/v1/openapi.json` is the bare OpenAPI document, and
`/health` answers with a plain object.

```json
{
  "data": { "...": "endpoint-specific payload" },
  "meta": {
    "api_version": "1.0",
    "request_id": "req_0190f3c2-7a4e-7b21-9c83-2f6e1a4d5b90",
    "timestamp": "2026-06-25T18:03:11.482Z"
  }
}
```

Errors swap the top-level key from `data` to `error` and keep the same `meta`:

```json
{
  "error": {
    "code": "validation_error",
    "message": "canvas_width must be positive"
  },
  "meta": { "api_version": "1.0", "request_id": "req_...", "timestamp": "..." }
}
```

[Envelope & errors](@/api/rest-envelope-and-errors.md) covers the fields, list
paging, and every error code with its HTTP status.

## Authentication and access

Local clients work with zero configuration. Requests from loopback addresses
(`localhost`, `127.0.0.1`, `::1`) are exempt from API-key checks, which is why
the CLI, TUI, and web UI all talk to a local daemon out of the box.

Once you expose the daemon beyond loopback, two-tier bearer auth applies:

- `HYPERCOLOR_API_KEY`: full control (read and write)
- `HYPERCOLOR_READ_API_KEY`: read-only access

Both are sent as `Authorization: Bearer <token>`; the CLI's `--api-key` flag does
that for you. Screen capture, choosing the audio source, turning on keyboard and mouse
input, and a full config reset need the control key even
[from the same machine](@/api/auth-and-security.md#the-loopback-exemption).
[Auth & security](@/api/auth-and-security.md) also covers CORS, rate limits, and
reverse proxies.

## MCP transport

The MCP server speaks **Streamable HTTP** (not stdio, not plain SSE), mounted at
`/mcp` by default and configurable through `McpConfig::base_path`. It is **off by
default**, so enable it before any agent can connect.

{% <callout type="warning"> %}
MCP must be turned on. Set `mcp.enabled = true` in your config (or use the
config endpoints), then restart the daemon. The [MCP setup
guide](@/agents/mcp-setup.md) leads with enabling it and provides copy-paste
client config for Claude Code, Claude Desktop, Cursor, and Zed.
{% </callout> %}

## Where to go next

- [REST API reference](@/api/rest.md): every `/api/v1` endpoint, grouped by domain and generated from the OpenAPI document, with [every request and response type](@/api/rest-schemas.md) beside it.
- [WebSocket protocol](@/api/websocket.md): live topics, every event, and how to subscribe, with the [binary frame format](@/api/websocket-binary-frames.md) beside it.
- [CLI reference](@/api/cli.md): the command tree, global flags, and environment variables. Note that `server`, `servers`, and `service` are distinct commands: `server` targets this daemon, `servers` is the multi-daemon registry, and `service` manages the system service.
- [MCP server](@/api/mcp.md): the pointer into the canonical [Agents & MCP](@/agents/_index.md) reference for tools, resources, and prompts.
- [Stability & versioning](@/api/stability.md): which of these interfaces semantic versioning freezes from 1.0 on, what stays internal, and how deprecation works.
