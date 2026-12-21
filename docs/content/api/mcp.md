+++
title = "MCP server"
description = "Hypercolor's Model Context Protocol server: 27 tools, 6 resources, 4 prompts over Streamable HTTP. Canonical docs live in Agents."
weight = 80
+++

Hypercolor ships a [Model Context Protocol](https://modelcontextprotocol.io/)
server so AI agents can drive your lighting through structured tool calls instead
of raw REST. It runs inside the daemon and speaks the MCP **Streamable HTTP**
transport, mounted at `/mcp` on the same `:9420` port as everything else.

{% <callout type="info"> %}
This page is the compact API-reference entry point for the MCP surface. The
full, worked documentation (client setup, every tool schema, the resource
shapes, and the prompt templates) lives in the **Agents** section. Start there:

- [Agents & MCP overview](@/agents/_index.md): MCP vs CLI and the three primitives
- [MCP setup](@/agents/mcp-setup.md): Claude Code / Desktop / Cursor / Zed config
- [Tools reference](@/agents/tools-reference.md): all 27 tools, full JSON schema
- [Resources reference](@/agents/resources-reference.md): the 6 `hypercolor://` resources
- [Prompt templates](@/agents/prompt-templates.md): the 4 shipped prompts
  {% </callout> %}

## The transport at a glance

The server is built on `rmcp`'s `StreamableHttpService`. One endpoint handles the
whole protocol (tool listing and calls, resource reads, prompt fetches) over
HTTP with optional Server-Sent Events for streaming.

| Property      | Value                                                   |
| ------------- | ------------------------------------------------------- |
| Transport     | Streamable HTTP (`streamable-http`)                     |
| Default URL   | `http://localhost:9420/mcp`                             |
| Tools         | 27                                                      |
| Resources     | 6 (`state`, `zones`, `devices`, `effects`, `audio`, `scenes`) |
| Prompts       | 4 (`mood_lighting`, `troubleshoot`, `setup_automation`, `openrgb_setup`) |
| Default state | **disabled**                                            |

The server advertises tools, resources, and prompts in its capabilities and ships
`instructions` that tell agents to read `hypercolor://state` or call `get_status`
before making changes and to check `capture_canvas` after one.

{% <callout type="warning"> %}
**MCP is off by default.** Until you set `enabled = true` in the `[mcp]` config
block, the daemon never mounts the `/mcp` route and the endpoint returns 404. The
[MCP setup](@/agents/mcp-setup.md) page leads with enabling it, then walks the
per-client config. Enable it there first.
{% </callout> %}

## Enable the server

Add an `[mcp]` block to your Hypercolor config and restart the daemon. The
defaults below match the daemon's `McpConfig`:

```toml
[mcp]
enabled = true            # off by default; this is the switch
base_path = "/mcp"        # endpoint path under :9420
stateful_mode = true      # session-tracked transport
json_response = false     # SSE streaming responses (set true for plain JSON)
sse_keep_alive_secs = 15  # SSE keepalive interval; 0 disables keepalive
```

Only `enabled = true` is required. Everything else has a sane default, so the
shortest working config is a single line plus the header.

## Connect a client

Any MCP client that speaks Streamable HTTP can connect at the endpoint above.
For Claude Code, point a server entry at it:

```json
{
  "mcpServers": {
    "hypercolor": {
      "type": "streamable-http",
      "url": "http://localhost:9420/mcp"
    }
  }
}
```

Claude Desktop reaches the same endpoint through an `mcp-remote` bridge, and
Cursor and Zed each have their own config shape. The copy-paste blocks for all of
them live on the [MCP setup](@/agents/mcp-setup.md) page.

## What the server exposes

The three MCP primitives map cleanly onto Hypercolor's engine.

{% <mermaid> %}
graph TD
A[MCP client] -->|tools| T[27 tools: set_effect, get_status, capture_canvas, ...]
A -->|resources| R[6 resources: hypercolor://state, zones, devices, ...]
A -->|prompts| P[4 prompts: mood_lighting, troubleshoot, setup_automation, openrgb_setup]
T --> E[Daemon engine + event bus]
R --> E
{% </mermaid> %}

**Tools** expose twelve read-only operations and fifteen that can change
state. Check the `idempotent` annotation before retrying. For example, a
second `snapshot_scene` can save another scene. A retry of `deactivate_scene`
leaves other scene IDs alone, but can remove a newer activation of the same
scene. To detect intervening changes, pass the `revision` and `run_epoch`
from `inspect_zone` on the first call and reuse that pair on retries.
If the daemon reports a conflict, inspect the zone again before acting.

**Resources** are live read-only snapshots the agent can pull for context. The
`hypercolor://audio` resource updates at roughly 10 Hz when audio is active (not
per render frame) so it is a summary surface, not a spectrum stream.

**Prompts** are guided workflows: `mood_lighting` (vibe to effect), `troubleshoot`
(diagnostics-driven fixes, the only prompt with a required argument: `issue`), and
`setup_automation` (scenes for external automation), and `openrgb_setup`
(native-first hardware coverage).

### Tool catalog

{% <api_endpoint method="POST" path="/mcp"> %}
Tool calls and all other MCP traffic flow through this single endpoint. The table
below is a map; the [tools reference](@/agents/tools-reference.md) carries the full
input schemas, defaults, enums, and a worked call plus response for each tool.
{% </api_endpoint> %}

| Tool                 | Read-only | Destructive | Idempotent |
| -------------------- | --------- | ----------- | ---------- |
| `set_effect`         | No        | Yes         | No         |
| `add_layer`          | No        | No          | No         |
| `list_effects`       | Yes       | No          | Yes        |
| `set_color`          | No        | Yes         | No         |
| `set_zone_control`   | No        | No          | Yes        |
| `set_output_power`   | No        | No          | Yes        |
| `clear_zone`         | No        | Yes         | Yes        |
| `adjust_controls`    | No        | No          | Yes        |
| `get_devices`        | Yes       | No          | Yes        |
| `set_brightness`     | No        | No          | Yes        |
| `get_status`         | Yes       | No          | Yes        |
| `inspect_zone`       | Yes       | No          | Yes        |
| `compose_scene`      | No        | No          | No         |
| `snapshot_scene`     | No        | No          | No         |
| `deactivate_scene`   | No        | No          | Yes        |
| `activate_scene`     | No        | Yes         | Yes        |
| `list_scenes`        | Yes       | No          | Yes        |
| `create_scene`       | No        | No          | No         |
| `get_audio_state`    | Yes       | No          | Yes        |
| `get_sensor_data`    | Yes       | No          | Yes        |
| `set_display_face`   | No        | Yes         | No         |
| `get_layout`         | Yes       | No          | Yes        |
| `diagnose`           | Yes       | No          | Yes        |
| `openrgb_status`     | Yes       | No          | Yes        |
| `capture_canvas`     | Yes       | No          | No         |
| `install_effect`     | No        | Yes         | No         |
| `get_effect_console` | Yes       | No          | Yes        |

Use exact zone names or IDs. Inspect the membership and power of a zone
with `inspect_zone`. Calls to `set_effect` and `set_color` with a zone
preserve global pause. Without a zone, they target the primary zone and
can resume every enabled zone.

To prepare several zones at once, preview with `compose_scene` and save
with `preview: false` and the preview's `revision` and `run_epoch`.
To save the current look, call `snapshot_scene`. Pass the saved ID as
`name` to `activate_scene` and later to `deactivate_scene`. Both accept a
`zones` list to limit their effect.

### Resources

| URI                    | Updates                           |
| ---------------------- | --------------------------------- |
| `hypercolor://state`   | on every state change             |
| `hypercolor://zones`   | when zones change                 |
| `hypercolor://devices` | on device connect/disconnect      |
| `hypercolor://effects` | when effects are added or removed |
| `hypercolor://scenes`  | when scenes change                |
| `hypercolor://audio`   | ~10 Hz while audio is active      |

## CLI as the scripting alternative

MCP is the structured-agent path. The `hypercolor` CLI is the scripting path for
the same engine, and it carries a few capabilities MCP does not, including effect
rescan and device discovery. The CLI exposes three distinct top-level commands that are
easy to confuse:

- `hypercolor server`: operate against the local daemon process
- `hypercolor servers`: manage multiple known daemon endpoints
- `hypercolor service`: manage the daemon as a system service

Use `install_effect` to install a built HTML page through MCP. Use the CLI
to rescan files copied directly into the effects directory. See
[CLI scripting for agents](@/agents/cli-scripting.md) and the
[CLI reference](@/api/cli.md) for the full command tree.

## Where to go next

- [Agents & MCP overview](@/agents/_index.md): the canonical MCP home
- [MCP setup](@/agents/mcp-setup.md): enable it, then configure your client
- [Tools reference](@/agents/tools-reference.md): every tool's schema and a worked example
- [REST API reference](@/api/rest.md): the surface MCP tools sit on top of
