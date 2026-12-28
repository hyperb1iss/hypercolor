---
name: hypercolor-control
description: >-
  Control RGB lighting through a running Hypercolor daemon, over its MCP tools, the
  `hypercolor` CLI, or REST. Use it whenever someone wants something done to their lights:
  "turn off the lights", "make my keyboard blue", "dim the case", "something calm for
  tonight", "party mode", "only the desk", "put it back how it was", "save this look", "switch
  to Movie Night", "put a clock on my AIO screen", "turn it red when the build fails", "dim
  at 11pm". Use it too when lights misbehave: a dark or missing device, wrong colors, stutter
  or low fps, no reaction to music, keys, or the screen. Covers effects, colors, brightness,
  power, zones, layers, scenes, screens (LCD faces), presets, devices, diagnosis, and undoing
  a change. For writing a new effect use effect-livecoding; for mapping a PC build use
  rig-setup.
---

# Hypercolor control

The guide for this skill comes with Hypercolor, so it matches the installed version. Load it
before you do anything else:

```bash
hypercolor skill get hypercolor-control
```

Read all of the output, without `head` or `tail`. It says how to open the other files it names.

If that does not work:

- **You are connected to Hypercolor over MCP.** Read the resource `skill://hypercolor-control/SKILL.md`.
- **`hypercolor` is not found.** It can be installed without being on `PATH`. The macOS app keeps
  it at `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`. On Windows, use the newest
  `$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe`.
- **`skill` is an unknown command.** Hypercolor 0.13.0 and older do not have it. Put the version
  that `hypercolor --version` prints in place of 0.13.0 here, and read the files the guide names
  from the same folder:
  <https://raw.githubusercontent.com/hyperb1iss/hypercolor/v0.13.0/skills/hypercolor-control/SKILL.md>

`hypercolor skill install` writes this file and replaces it when it changes, so keep notes of
your own somewhere else.
