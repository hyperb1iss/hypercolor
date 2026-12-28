---
name: effect-livecoding
description: >-
  Write, debug, and tune a Hypercolor lighting effect against a running daemon in a tight
  loop: install an HTML page, apply it once, read its script errors with line numbers in
  your own file, look at the rendered canvas, patch controls live, and hot swap new
  versions without re-applying. Use this whenever someone asks you to create, write,
  design, port, fix, or iterate on a Hypercolor effect, an RGB or LED animation, or a
  lighting visual; when an effect "looks wrong", "is black", "froze", "only fills part of
  the strip", or "ignores its slider"; or when you need to see what Hypercolor is
  rendering right now. Works through the MCP tools (install_effect, capture_canvas,
  get_effect_console, adjust_controls) or the `hypercolor` CLI (effects install,
  capture, console, patch); it never needs the source tree.
---

# Effect Livecoding

The guide for this skill comes with Hypercolor, so it matches the installed version. Load it
before you do anything else:

```bash
hypercolor skill get effect-livecoding
```

Read all of the output, without `head` or `tail`. It says how to open the other files it names.

If that does not work:

- **You are connected to Hypercolor over MCP.** Read the resource `skill://effect-livecoding/SKILL.md`.
- **`hypercolor` is not found.** It can be installed without being on `PATH`. The macOS app keeps
  it at `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`. On Windows, use the newest
  `$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe`.
- **`skill` is an unknown command.** Hypercolor 0.13.0 and older do not have it. Put the version
  that `hypercolor --version` prints in place of 0.13.0 here, and read the files the guide names
  from the same folder:
  <https://raw.githubusercontent.com/hyperb1iss/hypercolor/v0.13.0/skills/effect-livecoding/SKILL.md>

`hypercolor skill install` writes this file and replaces it when it changes, so keep notes of
your own somewhere else.
