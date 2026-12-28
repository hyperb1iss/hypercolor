# Hypercolor skills

These skills teach an AI agent to run Hypercolor for someone who uses it. Install them with either
command:

```bash
hypercolor skill install
npx skills add hyperb1iss/hypercolor --skill hypercolor-control effect-livecoding rig-setup
```

| Skill | Use it for | Guide |
|---|---|---|
| `hypercolor-control` | Everyday control: effects, colors, brightness, zones, scenes, screens, schedules, and finding out why something is dark, slow, or wrong. | [Read](../crates/hypercolor-skills/guides/hypercolor-control/SKILL.md) |
| `effect-livecoding` | Writing and fixing HTML effects on the live rig: install, read script errors, look at the rendered picture, tune, repeat. | [Read](../crates/hypercolor-skills/guides/effect-livecoding/SKILL.md) |
| `rig-setup` | Turning a PC build into a layout and a scene: the case, what is plugged in where, and a dial-in on the lit hardware. | [Read](../crates/hypercolor-skills/guides/rig-setup/SKILL.md) |

The files in this folder are stubs. Each one tells an agent when the skill applies and sends it to
`hypercolor skill get`, which prints the guide built into the installed Hypercolor. The guide
therefore always describes the version that is running, and an update brings the new one along.

`just skill-stubs` writes these files. Edit the guides in `crates/hypercolor-skills/guides/`
instead.

[Skills](https://hyperb1iss.github.io/hypercolor/agents/skills/) in the documentation covers the
options, MCP, and older versions.
