+++
title = "Skills"
description = "Install Hypercolor's skills in Claude Code, Codex, Cursor, Gemini CLI, and other agents, so they know how to drive your lights."
weight = 5
template = "page.html"
+++

A skill is a folder with a `SKILL.md` file that an agent reads when your request matches it. Hypercolor's skills hold what an agent cannot guess: how zones and scenes behave, how to try something and undo it, how to read the diagnostics. They need a running Hypercolor and nothing else. You don't need the source code.

| Skill | It helps with |
|---|---|
| [`hypercolor-control`](https://github.com/hyperb1iss/hypercolor/tree/main/skills/hypercolor-control) | Effects, colors, brightness, zones, scenes, screens, schedules, and finding out why something is dark, slow, or the wrong color |
| [`effect-livecoding`](https://github.com/hyperb1iss/hypercolor/tree/main/skills/effect-livecoding) | Writing, fixing, and tuning effects against your running lights |
| [`rig-setup`](https://github.com/hyperb1iss/hypercolor/tree/main/skills/rig-setup) | Mapping a PC build into a layout and a scene. See [Set up your rig with an agent](@/agents/rig-setup.md) |

They work over [MCP](@/agents/mcp-setup.md) or the [command line](@/agents/cli-scripting.md). `rig-setup` runs scripts, so it needs an agent with a terminal, and Python 3.11 or newer.

## Over MCP

An agent connected to [Hypercolor's MCP server](@/agents/mcp-setup.md) gets the skills from it, if the agent supports MCP skills. There is nothing to install, and they always match your version of Hypercolor. Claude Code does from version 2.1.353.

If yours does not, ask it to read the resource `skill://hypercolor-control/SKILL.md`, or install the skills as below.

## Install

The [skills CLI](https://github.com/vercel-labs/skills) copies them to where your agent looks. You need Node.js. Run it in the folder you work in:

```bash
npx skills add hyperb1iss/hypercolor \
  --skill hypercolor-control effect-livecoding rig-setup \
  -a claude-code -a codex -y
```

- After each `-a` goes one agent, such as `claude-code`, `codex`, `cursor`, `gemini-cli`, `github-copilot`, or `opencode`.
- Add `-g` to have the skills in every project.
- Keep the skill names in the command. The repository also holds skills for people who work on Hypercolor itself.
- Later, `npx skills update` fetches the current versions.

Start a new session afterwards.

### Without npx

Copy the three folders, whole, into your agent's skills folder:

| Agent | For every project | For one project |
|---|---|---|
| Claude Code | `~/.claude/skills/` | `.claude/skills/` |
| Codex, Cursor, Gemini CLI, GitHub Copilot, OpenCode, Zed | `~/.agents/skills/` | `.agents/skills/` |

On Windows, `~` is your user folder, such as `C:\Users\you`.

You may already have the folders, in the version that matches your Hypercolor:

| Installed with | Look in |
|---|---|
| `.deb` | `/usr/share/hypercolor/skills` |
| Homebrew formula | `$(brew --prefix)/share/hypercolor/skills` |
| Linux release archive | `share/hypercolor/skills` inside the archive |

The Windows installer, the macOS app, and the AUR package do not include them. Take them from [GitHub](https://github.com/hyperb1iss/hypercolor/tree/main/skills).

## Use them

Just ask. An agent picks a skill by its description, so "dim the desk" or "why is my strip dark" is enough. To name one yourself, type `/hypercolor-control` in Claude Code or `$hypercolor-control` in Codex.

> Use hypercolor-control. Save my lighting as "Evening", then find a slow purple and cyan effect for the desk.

> Use rig-setup to map my PC in Hypercolor. My case is an O11D EVO RGB with three bottom fans, three side fans, and a top radiator.

If your agent does not find a skill, ask it to read the `SKILL.md` in the installed folder.
