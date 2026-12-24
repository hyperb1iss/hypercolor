+++
title = "Agents & MCP"
description = "Let Claude Code, Codex, Cursor, or another AI agent see and control your lights: skills, the command line, and the built-in MCP server."
sort_by = "weight"
weight = 0
template = "section.html"
+++

Hypercolor works well with AI agents. Ask for "something calm in purple on the desk, leave the TV alone" and an agent can look at what your lights are doing, pick an effect, apply it to that one zone, check the picture, and put everything back if you don't like it. It can also map a whole PC build, write a new effect while you watch, and find out why a strip is dark.

There are three ways in, and they all reach the same running Hypercolor. A change made through one shows up in all of them, and in the web UI.

| | What it is | Choose it when |
|---|---|---|
| **[Command line](@/agents/cli-scripting.md)** | The `hypercolor` command, with JSON output | Your agent can run commands, as Claude Code and Codex do. Nothing to switch on |
| **[MCP server](@/agents/mcp-setup.md)** | Typed tools an assistant calls directly, over the [Model Context Protocol](https://modelcontextprotocol.io/) | Your assistant is a chat app with no terminal, or you want it to look at the lights without running commands. Off until you turn it on |
| **[REST API](@/api/rest.md)** | Plain HTTP on port 9420 | You are writing a program, or need something the other two leave out, such as creating zones |

[Skills](@/agents/skills.md) go with any of them. A skill is a folder of instructions your agent reads when a request calls for it, so it knows how Hypercolor behaves before it touches anything.

## Get going

You need Hypercolor [installed](@/guide/installation.md) and running, with lights you can control from the web UI.

**1. Give your agent the skills.** In the folder you work in:

```bash
npx skills add hyperb1iss/hypercolor \
  --skill hypercolor-control effect-livecoding rig-setup \
  -a claude-code -a codex -y
```

Name your own agents after `-a`. [Skills](@/agents/skills.md) covers the others, and installing without `npx`. An agent that supports MCP skills gets them with step 2 and can skip this one.

**2. Connect MCP, if you want it.** An agent with a terminal can skip this. Turn on **AI assistants** in the web UI under **Settings → Network → Advanced**, restart Hypercolor, then register it with your agent:

```bash
claude mcp add --transport http hypercolor http://localhost:9420/mcp    # Claude Code
codex mcp add hypercolor --url http://localhost:9420/mcp                # Codex
```

[MCP setup](@/agents/mcp-setup.md) has Cursor, VS Code, Zed, Claude Desktop, and more.

**3. Start a new session and ask.** Begin with something that changes nothing:

> What are my lights doing right now? List the zones and what each one shows.

Then try:

> Find a slow effect in blues and greens and put it on the desk zone only. Save what's there first so I can go back.

> The strip behind the monitor is dark. Find out why before you change anything.

> Write me an effect with slow embers rising from the bottom, and keep tuning it until I say stop.

## What you can hand over

- **Everyday control.** Effects, colors, brightness, power, and scenes, for the whole rig or one zone. [Workflows](@/agents/workflows.md) shows complete exchanges, including how an agent undoes its own changes.
- **Setting up a PC.** The agent works out your case, asks what is plugged in where, and builds the layout with you: [Set up your rig with an agent](@/agents/rig-setup.md).
- **Writing effects.** It installs a page, reads its errors, looks at the picture, and swaps in the next version while your lights run it: [Write an effect live](@/agents/workflows.md#workflow-c-write-an-effect-live).
- **Troubleshooting.** It reads the same diagnostics you would, and faster.
- **Schedules.** Hypercolor has no scheduler, but an agent can save a scene and write the cron job, systemd timer, scheduled task, or Home Assistant automation that puts it on: [Lights on a schedule](@/agents/cli-scripting.md#lights-on-a-schedule).

## What an agent may do

An agent on the same computer as Hypercolor needs no key, over any of the three. It can change what your lights show, and scenes you saved. Most agents ask you before they use a tool that changes something, and Hypercolor marks which tools those are.

It cannot listen or watch on its own. Turning on the microphone, the keyboard and mouse, or screen capture, or pointing them somewhere else, needs you: the desktop app, the config file, or an API key.

From another computer, you decide whether Hypercolor answers at all, and with which key. [Agent on another computer](@/agents/mcp-setup.md#agent-on-another-computer) shows the setup, and [Authentication and security](@/api/auth-and-security.md) has the whole model.

If your lights change and you don't know why, the daemon keeps a record of [what changed them](@/troubleshooting/common-issues.md#find-out-what-changed-it), agents included.

## Reference

- [Tools](@/agents/tools-reference.md): every MCP tool, its arguments, and what it returns
- [Resources](@/agents/resources-reference.md): the state an agent can read without a tool call
- [Prompts](@/agents/prompt-templates.md): ready-made requests that show up as slash commands
- [MCP server](@/api/mcp.md): the endpoint, transport, and errors, for people writing a client
