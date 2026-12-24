+++
title = "MCP server"
description = "The endpoint, settings, transport, access rules, and errors of Hypercolor's MCP server, for people writing or configuring a client."
weight = 80
+++

Hypercolor's daemon includes a [Model Context Protocol](https://modelcontextprotocol.io/) server, so AI agents can read and change the lighting through typed tools. This page is about the connection itself. To connect an existing assistant, follow [MCP setup](@/agents/mcp-setup.md). What the server offers is documented under Agents: [tools](@/agents/tools-reference.md), [resources](@/agents/resources-reference.md), [prompts](@/agents/prompt-templates.md), and [skills](@/agents/skills.md).

## Endpoint

{% <api_endpoint method="POST" path="/mcp"> %}
Every MCP message: listing and calling tools, reading resources, fetching prompts. The path sits at the top level, not under `/api/v1`, and answers are MCP messages without the REST envelope.
{% </api_endpoint> %}

| | |
|---|---|
| Address | `http://localhost:9420/mcp` |
| Transport | Streamable HTTP. There is no stdio program to launch |
| Capabilities | Tools, resources, and prompts. Resource subscriptions are not offered, so read a resource again to see changes |
| Extensions | `io.modelcontextprotocol/skills`: `skills/list`, `skills/get`, and the files through `resources/read` |
| Default | Off. Until it is enabled, no MCP server answers at this path |

On connect the server also sends instructions for the model: read the state first, look at a capture after a change, and how zones are addressed.

## Settings

All of these are in the `[mcp]` section of the [config file](@/guide/configuration.md#mcp) and take effect after a restart.

```toml
[mcp]
enabled = true
```

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Serve MCP |
| `base_path` | `"/mcp"` | Where it is served. A missing leading slash is added and trailing ones are dropped. An empty value or `"/"` means `/mcp` |
| `stateful_mode` | `true` | Keep a session for clients that speak a protocol version older than `2026-07-28`. Newer clients never have one |
| `json_response` | `false` | Answer with one JSON body instead of an event stream, for clients that cannot read streams |
| `sse_keep_alive_secs` | `15` | Seconds between keep-alive messages on an open stream. `0` sends none |

## Access

- **From the same computer** no key is needed.
- **From anywhere else** the control key is needed, as `Authorization: Bearer <key>`. The rule holds in every `network.access_mode`, `lan_trusted` included, and for requests a proxy on the same computer relays. Without the key the answer is `401`.
- **A read-only key** is refused with `403`, because every MCP message is a `POST`.
- **The key is not accepted** as a `?token=` parameter here.

The daemon must also [accept connections from the network](@/guide/configuration.md#network). [MCP setup](@/agents/mcp-setup.md#agent-on-another-computer) has the steps, and an SSH tunnel for when you would rather not open it.

[Authentication and security](@/api/auth-and-security.md) covers keys, network access, and rate limits, which apply to MCP as they do to REST.

## Errors

A tool call that fails still gets a normal answer: a tool result with `isError` set to `true`, so the model sees what went wrong and can correct itself. Its structured content has a `code`, a `message`, and often `details`:

```json
{
  "code": -32602,
  "message": "invalid parameter 'query': selector 'color' is ambiguous",
  "details": {
    "kind": "ambiguous",
    "parameter": "query",
    "query": "color",
    "candidates": [
      { "id": "08d75535-1bd9-48e1-a970-2ef5406bf561", "name": "Color Wave" },
      { "id": "4c1f0a52-7d3e-4b8a-9e61-2f5d8c7b1a90", "name": "Color Zones" }
    ]
  }
}
```

| `code` | Meaning |
|---|---|
| `-32602` | The arguments are wrong: an unknown one, a missing one, a value out of range, or a name that matches nothing (`"kind": "no_match"`) or several things (`"ambiguous"`) |
| `-32000` | The current state does not allow it, such as an edit in a locked scene |
| `-32601` | There is no tool of that name |
| `-32603` | Something failed inside Hypercolor |

Arguments are checked strictly: a misspelled one is an error and is never ignored. Whole numbers may be written as `40` or `40.0`.

Asking for a resource or a prompt that does not exist is a JSON-RPC error instead.

## Stability

Tool names and the shape of each tool's arguments follow the [1.x stability promise](@/api/stability.md). Texts such as descriptions, instructions, and error messages may change at any time.

## MCP, REST, or the command line

MCP covers what an assistant needs in a conversation. It has no tool to delete a scene, create or rename zones, edit layouts, scan for devices, or pair them. For those use the [CLI](@/api/cli.md) or [REST](@/api/rest.md), which also suit programs that run without a model.
