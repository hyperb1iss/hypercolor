+++
title = "The terminal UI (TUI)"
description = "Run Hypercolor from a terminal: launch it, move between screens, browse and tune effects, work with zones and scenes, and look up every key."
weight = 100
+++

Hypercolor has a full-screen terminal interface. It shows a live preview of your lighting, lets you browse and tune effects, and works over SSH.

{{< img path="img/tui/tui-dashboard.png" alt="The terminal dashboard, with the current effect and its details on the left, a live preview on the right, the device table below, and an audio spectrum along the bottom" />}}

## Start it

```bash
hypercolor tui
```

It connects to a daemon that is already running. Quitting it leaves your lights as they are. Press `?` to see the keys, and `q` to quit.

### On another machine

The connection isn't encrypted, and your key travels with it, so do this only on a network you trust.

First [let that machine accept connections](@/guide/configuration.md#network). Then save its address and its API key together as a profile, and use the profile by name:

```bash
unset HYPERCOLOR_HOST HYPERCOLOR_PORT HYPERCOLOR_API_KEY
hypercolor config profile add studio --host 192.168.1.10 --api-key <key-of-that-machine>
hypercolor --profile studio tui
```

Leave out `--api-key` if that machine has none. The first line matters if you have ever set one of those variables. They win over the profile, so you could end up connected to a different machine than the one you meant.

## What's on screen

Every screen shares the same frame:

- **The top line** shows the screen you're on, the current frame rate, and how many devices are connected.
- **The audio strip** near the bottom draws the live spectrum, with bass on the left, and below it the level, the beat, and the tempo when there is one. To draw it, Hypercolor [listens to your audio source](@/guide/input-capture.md#when-capture-runs) for as long as this interface is open, even when no effect uses sound.
- **The bottom line** shows the running effect, the scene, and your device and LED totals. With more than one zone it also names the zone you're working on. The screen names on its right are clickable.

The mouse works everywhere: click to focus or select, scroll lists and controls, and drag the lines between panels to resize them.

## Dashboard

Press `d`. This is where you land, with four panels:

- **Now Playing** describes the running effect. With several zones, it lists each one with its brightness, its effect, and whether it is on.
- **Preview** is the live picture from the daemon.
- **Connected Devices** lists your hardware. Move with `j` and `k`, and press `Enter` to open the Devices screen.
- **Quick Actions** puts your first five favorites on `1` to `5`. Press `f` on an effect in the Effects screen to add one.

## Effects

Press `e`. The screen has three panes: the effect list, the preview with the effect's presets, and its controls. `Tab` and `Shift+Tab` move between them.

{{< img path="img/tui/tui-effects.png" alt="The effects screen, with the effect list on the left, the live preview at the top right, and the controls of the selected effect below it" />}}

**In the list**, effects are grouped by category, and a star marks your favorites.

| Key | What it does |
|---|---|
| `j` / `k` or arrows | Move the selection |
| `g` / `G`, `Home` / `End` | Jump to the first or last effect |
| `PgUp` / `PgDn` | Move ten effects |
| `Enter` | Apply the selected effect |
| `f` | Add or remove a favorite |
| `/` | Search names, categories, and tags as you type |
| `Esc` | Clear the search, then go back |

**In the preview**, `j` and `k` move through the effect's presets and `Enter` applies one. If you have simulated displays, `h` and `l` switch the picture between them and the canvas.

**In the controls**, changes reach your lights as you make them.

| Control | Keys |
|---|---|
| Any | `j` / `k` to choose a control, `r` to reset them all |
| Slider | `←` / `→` or `h` / `l`. Hold to speed up |
| Switch | `Space` or `Enter` |
| Menu | `←` / `→`, or `Enter` for the next choice |
| Color | `Enter` opens the color picker. `↑` / `↓` choose hue, saturation, or lightness, `←` / `→` change it, `Enter` keeps it, `Esc` cancels |

## Devices

Press `v`. Choose a device with `j` and `k` to see its details and the settings its driver offers.

| Key | What it does |
|---|---|
| `Tab` / `Shift+Tab` | Move through the device's settings |
| `←` / `→`, `h` / `l`, or `Space` | Change a setting |
| `Enter` | Run the selected action |
| `PgUp` / `PgDn`, `Home` / `End` | Scroll the details |
| `r` | Reload them |

## Zones

When your rig has more than one [zone](@/studio/zones.md), the terminal interface works on one zone at a time, starting with your main zone. The preview, the controls, and any effect you apply all follow it.

| Key | What it does |
|---|---|
| `[` / `]` | Previous or next zone |
| `{` / `}` | Dim or brighten that zone by 5% |
| `x` | Turn that zone on or off (Dashboard) |

Zone brightness sits on top of the brightness of the whole rig, which has no key here. Set it from the web UI, the tray, or with `hypercolor brightness set`. If the zone is showing a locked scene, your change lasts until that scene goes on again, and the saved scene stays as it was.

`[` and `]` also stop at screens, such as the LCD on a cooler. You can't put a face on a screen from here. Use [the web UI](@/effects/display-faces.md) for that.

## Scenes

Press `c` for the scene list, choose with `j` and `k`, and press `Enter`. **Default** is always first, `[snap]` marks a locked snapshot, and `● active` marks the scene on top. Press `Esc` to leave without changing anything.

This puts a scene on every zone it covers. To put a scene on some zones only, or to take one off, use the web UI or `hypercolor scenes`. See [Scenes and snapshots](@/guide/scenes-and-snapshots.md).

## Fullscreen preview

Press `z` to fill the terminal with the preview, and `z` or `Esc` to come back.

{{< img path="img/tui/tui-fullscreen-cymatics.png" alt="The Cymatics effect filling the whole terminal, with one line of status text below it" />}}

How sharp it looks depends on your terminal. Kitty gives the smoothest full-resolution picture. Other terminals with image support show a full picture at smaller sizes and may switch to colored blocks when it gets large. Terminals without image support always use colored blocks.

## Keys on every screen

| Key | What it does |
|---|---|
| `q` | Quit |
| `?` | Show or hide the key list |
| `d`, `e`, `v` | Dashboard, Effects, Devices |
| `c` | Scenes |
| `z` | Fullscreen preview |
| `t` | Themes |
| `m` | Motion: off, subtle, or full |
| `[` / `]`, `{` / `}` | Choose a zone, change its brightness |
| `$` | Open the project's sponsor page |
| `Esc` | Close what's open, or go back to the previous screen |

Except for `q`, the letters work with or without Shift.

Close the key list, a picker, or a search with `Esc` first, because while one is open it takes the keys you press. In the fullscreen preview, only `q`, `z`, `Esc`, and the zone keys work.

## Themes and motion

Press `t` to browse themes. They preview as you move, you can type to search, `Enter` keeps one, and `Esc` puts the old one back. Your choice is saved in `tui.toml` beside the main [config file](@/guide/configuration.md#config-file-location). To use a theme once without saving it, start with `--theme`:

```bash
hypercolor --theme <name> tui
```

The interface animates screen changes, reacts to lost connections, and pulses with the music. If that's distracting, press `m` to turn it down for this session. To make the setting stick, set `HYPERCOLOR_MOTION` to `off`, `subtle`, or `full` in your shell. Setting `REDUCE_MOTION` keeps it at subtle or below.

## If something goes wrong

- **It can't connect.** Check the daemon with `hypercolor status`. If you're working from a source checkout, `just tui` starts one for you when none is running, and stops it again when you quit.
- **The preview is empty.** Apply an effect. If it stays empty, see [The preview is black](@/troubleshooting/common-issues.md#the-preview-is-black-but-the-lights-work).
- **You need a log.** The interface writes `hypercolor-tui.log` in your system's temporary folder. Add detail with `hypercolor tui --log-level debug`. A debug log can contain your API key, after `token=`, so remove it before you share the file.
