+++
title = "MCP setup"
description = "Turn on Hypercolor's MCP server and connect Claude Code, Codex, Cursor, VS Code, Zed, Gemini CLI, OpenCode, Claude Desktop, or any other MCP client."
weight = 10
template = "page.html"
+++

Hypercolor has a built-in [Model Context Protocol](https://modelcontextprotocol.io/) server. Once it is on, an AI assistant can read what your lights are doing and change them through typed tools, without running commands.

An agent that has a terminal, such as Claude Code or Codex, can use the [command line](@/agents/cli-scripting.md) instead and needs none of this. Both work well together.

## 1. Turn it on

The server is off until you enable it.

**In the web UI:** open **Settings → Network**, then **Advanced**, and turn on **AI assistants**.

{{< img path="img/ui/ui-settings-mcp.webp" alt="The Network settings with Advanced open and the switch that lets AI assistants connect turned on" />}}

**In a terminal:**

```bash
hypercolor config set mcp.enabled true
```

**In the config file**, whose path `hypercolor config path` prints:

```toml
[mcp]
enabled = true
```

Then restart Hypercolor. The setting is read only at startup.

| You run | Restart with |
|---|---|
| The desktop app, on any system | **Quit** in the tray menu, then open the app again |
| The Linux service | `hypercolor service restart` |
| Homebrew's service | `brew services restart hypercolor` |

## 2. Check that it answers

```bash
curl -i http://localhost:9420/mcp
```

`406 Not Acceptable`, with a line about `text/event-stream`, means the server is there: `curl` is not an MCP client, so it is told so. If you get a web page or a `404` instead, the server is still off. Check the setting and restart again.

## 3. Connect your client

The address is always the same, and a client on the same computer needs no key:

```text
http://localhost:9420/mcp
```

Start a new session afterwards, because most clients load their tools at the start.

### Claude Code

```bash
claude mcp add --transport http hypercolor http://localhost:9420/mcp
```

Add `--scope user` to have it in every project. To share it with everyone who works in a project, put this in `.mcp.json` instead:

```json
{
  "mcpServers": {
    "hypercolor": {
      "type": "http",
      "url": "http://localhost:9420/mcp"
    }
  }
}
```

`claude mcp list` shows whether it connected, and so does `/mcp` in a session.

### Codex

```bash
codex mcp add hypercolor --url http://localhost:9420/mcp
```

Or in `~/.codex/config.toml`:

```toml
[mcp_servers.hypercolor]
url = "http://localhost:9420/mcp"
```

### Cursor

In `~/.cursor/mcp.json`, or `.cursor/mcp.json` for one project:

```json
{
  "mcpServers": {
    "hypercolor": {
      "url": "http://localhost:9420/mcp"
    }
  }
}
```

### VS Code

Run **MCP: Add Server** from the Command Palette, choose HTTP, and enter the address. From a terminal:

```bash
code --add-mcp '{"name":"hypercolor","type":"http","url":"http://localhost:9420/mcp"}'
```

### Zed

Open **Settings → AI → MCP Servers**, choose **Add Remote Server**, and enter the address. Zed uses the tools and prompts, but not the resources.

### Gemini CLI

```bash
gemini mcp add --transport http hypercolor http://localhost:9420/mcp
```

### OpenCode

In `opencode.json`:

```json
{
  "mcp": {
    "servers": {
      "hypercolor": {
        "type": "remote",
        "url": "http://localhost:9420/mcp",
        "oauth": false
      }
    }
  }
}
```

### Claude Desktop

Connectors that you add in Claude's settings are called from Anthropic's servers, which cannot reach your computer. Use the config file and the [`mcp-remote`](https://www.npmjs.com/package/mcp-remote) bridge, which needs Node.js:

```json
{
  "mcpServers": {
    "hypercolor": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "http://localhost:9420/mcp"]
    }
  }
}
```

The file is `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS and `%APPDATA%\Claude\claude_desktop_config.json` on Windows. Restart Claude Desktop afterwards.

### Another client

Give it the address and choose **Streamable HTTP** as the transport. Hypercolor has no command for a client to launch, so a client that can only start programs needs `mcp-remote`, as above. If a client cannot read event streams, set `json_response = true` in the `[mcp]` section.

Client settings move often. When a snippet here does not match what you see, trust the client's own documentation, and [tell us](https://github.com/hyperb1iss/hypercolor/issues).

## 4. Try it

> What are my lights doing right now?

The assistant should answer with your own zones and effects. Now read [Agent workflows](@/agents/workflows.md) for what to ask next, and see whether your client loads Hypercolor's [skills](@/agents/skills.md#over-mcp) by itself or needs them installed: the tools say what is possible, and the skills say how to do it well.

## Agent on another computer

An agent on another computer needs your API key. Set it up once on the computer that runs Hypercolor:

1. [Set an API key](@/guide/configuration.md#authentication).
2. Let the network in, under `[network]` in the config file:

   ```toml
   [network]
   access_mode = "lan_protected"
   ```

3. Restart Hypercolor.

Then register its address on the computer with the agent, with the key:

```bash
export HYPERCOLOR_API_KEY=<your-key>

claude mcp add --transport http hypercolor http://192.168.1.50:9420/mcp \
  --header "Authorization: Bearer $HYPERCOLOR_API_KEY"

codex mcp add hypercolor --url http://192.168.1.50:9420/mcp \
  --bearer-token-env-var HYPERCOLOR_API_KEY
```

In Cursor, add `"headers": {"Authorization": "Bearer ${env:HYPERCOLOR_API_KEY}"}` beside the `url`.

MCP asks other computers for the key in every network mode, `lan_trusted` included. Opening your lights to the network does not hand them to every agent on it.

### Through an SSH tunnel

The key crosses your network unencrypted. On a network you share with people you don't trust, use an SSH tunnel instead, which needs neither the key nor a change to the network settings. On the computer with the agent:

```bash
ssh -N -o ExitOnForwardFailure=yes -L 19420:127.0.0.1:9420 you@lighting-pc
```

While it runs, `http://localhost:19420/mcp` on that computer is your Hypercolor, so register that address. The tunnel uses port 19420 because the agent's computer may run a Hypercolor of its own on 9420.

## When Hypercolor wants a key

Requests from the same computer, tunnels included, need no key even when you have set one. Requests from anywhere else need the control key from `HYPERCOLOR_API_KEY`, also when a proxy on the same computer passes them on.

A read-only key does not work with MCP, not even for reading. [Authentication and security](@/api/auth-and-security.md) explains the keys.

## Something is wrong

| You see | Why | What to do |
|---|---|---|
| The client reports `404` or `405`, or `curl` shows a web page | The server is off, or Hypercolor has not restarted since | [Turn it on](#1-turn-it-on), then restart |
| `401` without a key | The agent is on another computer | [Send the control key](#agent-on-another-computer) |
| `Client IP is not allowed`, or no connection at all | Hypercolor is not open to the network | [Let the network in](#agent-on-another-computer) |
| `401` or `403` with a key | A wrong key, or a read-only one | Use the control key |
| Connected, but no tools | The client loaded its tools before Hypercolor was up | Start a new session, or reconnect the server in the client |
| The client asks you to sign in | It was refused without a key, and expects a login page | Hypercolor has no sign-in. [Send the control key](#agent-on-another-computer) |
| The connection stopped after an update | Hypercolor restarted | Reconnect. Nothing is lost |

The remaining `[mcp]` keys are described in the [MCP server reference](@/api/mcp.md#settings).
