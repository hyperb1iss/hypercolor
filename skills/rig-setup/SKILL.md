---
name: rig-setup
description: >-
  Set up a Hypercolor layout and scene for a PC build: research the case's dimensions,
  inventory the controllers, ask the owner what hangs on each port, generate the bindings,
  layout, and scene, then dial it in on the lit hardware until every fan, strip, strimer,
  LCD, and RAM stick animates in the right place and direction. Use it whenever someone
  wants a case, rig, PC, or build "mapped", "laid out", or "set up" in Hypercolor, asks why
  a device animates backwards or upside down, adds a controller or case to a layout, or
  mentions a case model (O11D, Hyte Y70, NZXT H9, Lancool, Torrent), a hub (Nollie, Uni
  Hub, iCUE LINK, L-Connect), or Strimer cables together with positioning. Also use it when
  hardware is missing from Hypercolor: "unsupported device", "not detected", "nothing
  drives my X", "OpenRGB sees it but Hypercolor doesn't", installing or bridging OpenRGB,
  or requesting device support. Needs a shell and Python; never needs the source tree.
---

# Rig setup

The guide for this skill comes with Hypercolor, so it matches the installed version. Load it
before you do anything else:

```bash
hypercolor skill get rig-setup
```

Read all of the output, without `head` or `tail`. It says how to open the other files it names.

If that does not work:

- **You are connected to Hypercolor over MCP.** Read the resource `skill://rig-setup/SKILL.md`.
- **`hypercolor` is not found.** It can be installed without being on `PATH`. The macOS app keeps
  it at `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`. On Windows, use the newest
  `$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe`.
- **`hypercolor` does not know `skill`, or runs only on another computer.** Read the guide on
  GitHub, and the files it names from the same folder. Use the version that is running, which
  `hypercolor --version` prints and `http://<host>:9420/health` returns, in place of the one here:
  - up to 0.13.0:
    <https://raw.githubusercontent.com/hyperb1iss/hypercolor/v0.13.0/skills/rig-setup/SKILL.md>
  - newer:
    `https://raw.githubusercontent.com/hyperb1iss/hypercolor/v<version>/crates/hypercolor-skills/guides/rig-setup/SKILL.md`

`hypercolor skill install` writes this file and replaces it when it changes, so keep notes of
your own somewhere else.
