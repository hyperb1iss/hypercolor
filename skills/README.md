# Hypercolor skills

These skills teach an AI agent to run Hypercolor for someone who uses it. They work against a
running daemon through the `hypercolor` CLI, the MCP tools, or the REST API, and never need the
source code. Skills for people who work on Hypercolor itself live in `.agents/skills/`, which
also links to these.

| Skill | Use it for |
|---|---|
| [`hypercolor-control`](hypercolor-control/SKILL.md) | Everyday control: effects, colors, brightness, zones, scenes, screens, schedules, and finding out why something is dark, slow, or wrong. |
| [`effect-livecoding`](effect-livecoding/SKILL.md) | Writing and fixing HTML effects on the live rig: install, read script errors, look at the rendered picture, tune, repeat. |
| [`rig-setup`](rig-setup/SKILL.md) | Turning a PC build into a layout and a scene: the case, what is plugged in where, and a dial-in on the lit hardware. |

## Over MCP

Hypercolor serves these skills itself. An agent that is connected over MCP and supports MCP skills
loads the ones that match the running version, with nothing to install. `resources/list` also
names each `SKILL.md`, for clients that only read resources.

The files are compiled into the daemon from the table in
`crates/hypercolor-daemon/src/mcp/skills.rs`. A test fails when a file here is missing from it.

## Install

The [skills CLI](https://github.com/vercel-labs/skills) puts them where your agent looks. Name
the agents you use after `-a`:

```bash
npx skills add hyperb1iss/hypercolor \
  --skill hypercolor-control effect-livecoding rig-setup \
  -a claude-code -a codex -y
```

Add `-g` to install for every project instead of only this one. `npx skills update` fetches
newer versions later. Name the skills as shown, because the repository also holds the
contributor skills.

You can also copy the folders yourself, whole, since each skill reads files next to its
`SKILL.md`:

| Agent | For every project | For one project |
|---|---|---|
| Claude Code | `~/.claude/skills/` | `.claude/skills/` |
| Codex, Cursor, Gemini CLI, GitHub Copilot, OpenCode | `~/.agents/skills/` | `.agents/skills/` |

The Linux release archive, the `.deb`, the Homebrew formula, and the Nix package carry this
folder as `share/hypercolor/skills`, matching the version you run. The Windows installer, the
macOS app, and the AUR package do not; use the skills CLI there.

The [agent guide](https://hyperb1iss.github.io/hypercolor/agents/) covers the rest: connecting
over MCP, permissions, and worked examples.
