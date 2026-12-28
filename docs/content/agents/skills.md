+++
title = "Skills"
description = "Install Hypercolor's skills in Claude Code, Codex, Cursor, Gemini CLI, and other agents, so they know how to drive your lights."
weight = 5
template = "page.html"
+++

A skill is a folder with a `SKILL.md` file that an agent reads when your request matches it. Hypercolor's skills hold what an agent cannot guess: how zones and scenes behave, how to try something and undo it, how to read the diagnostics. They need a running Hypercolor and nothing else. You don't need the source code.

| Skill | It helps with |
|---|---|
| [`hypercolor-control`](https://github.com/hyperb1iss/hypercolor/tree/main/crates/hypercolor-skills/guides/hypercolor-control) | Effects, colors, brightness, zones, scenes, screens, schedules, and finding out why something is dark, slow, or the wrong color |
| [`effect-livecoding`](https://github.com/hyperb1iss/hypercolor/tree/main/crates/hypercolor-skills/guides/effect-livecoding) | Writing, fixing, and tuning effects against your running lights |
| [`rig-setup`](https://github.com/hyperb1iss/hypercolor/tree/main/crates/hypercolor-skills/guides/rig-setup) | Mapping a PC build into a layout and a scene. See [Set up your rig with an agent](@/agents/rig-setup.md) |

They work over [MCP](@/agents/mcp-setup.md) or the [command line](@/agents/cli-scripting.md). `rig-setup` runs scripts, so it needs an agent with a terminal, and Python 3.11 or newer.

## Over MCP

An agent connected to [Hypercolor's MCP server](@/agents/mcp-setup.md) gets the skills from it, if the agent supports MCP skills. There is nothing to install, and they always match your version of Hypercolor. Claude Code does from version 2.1.353.

If yours does not, ask it to read the resource `skill://hypercolor-control/SKILL.md`, or install the skills as below.

## Install

```bash
hypercolor skill install
```

This puts a short `SKILL.md` for each skill where your agents look: in `~/.agents/skills` for Codex, Cursor, Gemini CLI, GitHub Copilot, OpenCode, and Zed, and in `~/.claude/skills` if you use Claude Code. Start a new session afterwards.

The file only says when the skill applies and sends the agent to `hypercolor skill get`. That command prints the guide built into your Hypercolor, so the guide changes with every update and you don't have to install anything again.

- For one project, name its skills folder: `hypercolor skill install --dir .claude/skills`, or `--dir .agents/skills`.
- Full copies from an earlier install stay where they are, and the command tells you. Add `--force` to replace them.
- The command needs a Hypercolor newer than 0.13.0. [Older versions](#hypercolor-0-13-0-and-older) work differently.
- The Windows installer and the macOS app keep `hypercolor` [in a folder of their own](@/agents/cli-scripting.md#find-the-command). The installed files tell your agent where that is.

### With npx

The [skills CLI](https://github.com/vercel-labs/skills) installs the same short files. You need Node.js. Run it in the folder you work in:

```bash
npx skills add hyperb1iss/hypercolor \
  --skill hypercolor-control effect-livecoding rig-setup \
  -a claude-code -a codex -y
```

- After each `-a` goes one agent, such as `claude-code`, `codex`, `cursor`, `gemini-cli`, `github-copilot`, or `opencode`.
- Add `-g` to have the skills in every project.
- Keep the skill names in the command. The repository also holds skills for people who work on Hypercolor itself.

### As full folders

To read a guide yourself, or to give it to an agent that cannot run `hypercolor`:

```bash
hypercolor skill list                                # the skills
hypercolor skill get hypercolor-control              # print one
hypercolor skill get rig-setup --output my-skills    # write my-skills/rig-setup with all its files
```

A written folder is a copy and does not follow updates.

### Hypercolor 0.13.0 and older

These versions have no `hypercolor skill` command. Install the skills [with `npx`](#with-npx). The files then send your agent to the guide for your version on GitHub, so your agent needs web access.

If it has none, or you don't have Node.js, copy the full folders into `~/.claude/skills/` for Claude Code, or into `~/.agents/skills/` for the other agents above. On Windows, `~` is your user folder, such as `C:\Users\you`. You may already have the folders:

| Installed with | Look in |
|---|---|
| `.deb` | `/usr/share/hypercolor/skills` |
| Homebrew formula | `$(brew --prefix)/share/hypercolor/skills` |
| Linux release archive | `share/hypercolor/skills` inside the archive |

The Windows installer, the macOS app, and the AUR package do not include them. Take them from [GitHub](https://github.com/hyperb1iss/hypercolor/tree/v0.13.0/skills), and pick the tag of your version there.

## Use them

Just ask. An agent picks a skill by its description, so "dim the desk" or "why is my strip dark" is enough. To name one yourself, type `/hypercolor-control` in Claude Code or `$hypercolor-control` in Codex.

> Use hypercolor-control. Save my lighting as "Evening", then find a slow purple and cyan effect for the desk.

> Use rig-setup to map my PC in Hypercolor. My case is an O11D EVO RGB with three bottom fans, three side fans, and a top radiator.

If your agent does not find a skill, ask it to run `hypercolor skill`, which prints the everyday guide. With 0.13.0 or older, ask it to read the `SKILL.md` in the installed folder.
