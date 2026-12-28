# hypercolor-skills

*The guides that teach an AI agent to run Hypercolor, compiled into its programs.*

A leaf crate that holds the skills for people who use Hypercolor and hands them out as text. The
daemon serves them over MCP and the CLI prints them, so an agent always reads the guide for the
version it is talking to.

## Position in the Workspace

- Depends on: nothing
- Consumed by: `hypercolor-daemon` (`mcp::skills`) and `hypercolor-cli` (`hypercolor skill`)

## Where Things Live

| Path | Responsibility |
|---|---|
| `guides/<skill>/` | The skills: `SKILL.md`, the references and scripts it names, and unit tests for the scripts |
| `src/lib.rs` | `SKILLS`, the `SKILL_FILES` table, and `Skill::stub`, the short `SKILL.md` that gets installed |
| `skills/` at the top of the repository | The stubs, as `npx skills add` finds them. Written by `just skill-stubs` |

The guides are in this crate because a published crate can only embed files of its own.

## Changing a Guide

- Edit it under `guides/`. `.agents/skills/` links there, so agents in this repository read the
  same text.
- Add a new file to `SKILL_FILES`. A test compares the table with the folder.
- After a change to a `SKILL.md` frontmatter or to the stub text, run `just skill-stubs`. A test
  compares `skills/` with what the crate builds.
- Commands must exist. `crates/hypercolor-cli/tests/skill_command_tests.rs` runs every
  `hypercolor` command the guides mention through the CLI's own parser.
- The scripts of `rig-setup` have tests: `python3 -m unittest discover -s tests` in its folder.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
