+++
title = "MCP Registry"
description = "Whether Hypercolor is listed in the official MCP Registry, why it cannot be installed from there, and what a listing would look like."
weight = 70
template = "page.html"
+++

The [MCP Registry](https://registry.modelcontextprotocol.io/) is a public list of MCP servers that some clients search. **Hypercolor is not in it.** To connect an assistant, follow [MCP setup](@/agents/mcp-setup.md); it takes one command.

The rest of this page is for maintainers.

## Why there is nothing to install from a listing

A listing tells a client one of two things: a package it can launch, or a public address it can reach. Hypercolor has neither. Its MCP server is part of the daemon on your own computer, and there is no separate program to start. The registry refuses addresses such as `localhost` and private network addresses, so an entry that points at `http://localhost:9420/mcp` is rejected.

What the registry does accept is an entry with only a website, which would help people find the project and send them to the setup page.

## What a listing would contain

A `server.json` without `packages` and without `remotes`, with the version of the release:

```json
{
  "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
  "name": "io.github.hyperb1iss/hypercolor",
  "title": "Hypercolor",
  "description": "See and control RGB lighting through a local Hypercolor daemon",
  "version": "1.2.3",
  "websiteUrl": "https://hyperb1iss.github.io/hypercolor/agents/mcp-setup/",
  "repository": {
    "url": "https://github.com/hyperb1iss/hypercolor",
    "source": "github"
  }
}
```

The `io.github.hyperb1iss/` prefix belongs to the GitHub account, and the registry checks it at login. With the [publisher tool](https://github.com/modelcontextprotocol/registry) installed:

```bash
mcp-publisher login github
mcp-publisher publish
```

Published versions cannot be changed, so each release needs a new entry with its own version. The repository has no `server.json` today.
