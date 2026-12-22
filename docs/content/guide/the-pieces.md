+++
title = "The pieces"
description = "How the daemon, desktop app, web UI, terminal interface, and command line fit together, and which one to open for what."
weight = 40
+++

Hypercolor is one engine with several ways to control it. The engine is a background program called the **daemon**, and everything else talks to it. That is why a change you make in one place shows up everywhere else, and why you can close any window without your lights going out.

{% <mermaid> %}
graph LR
    APP[Desktop app and tray] --> D
    WEB[Web UI in a browser] --> D
    TUI[Terminal interface] --> D
    CLI[Command line] --> D
    AGENT[Scripts, Home Assistant,<br>AI assistants] --> D
    D[Daemon<br>port 9420] --> HW[Your lights and screens]
{% </mermaid> %}

## What to open

| You want to | Use |
|---|---|
| Set up your rig, browse effects, place devices | The desktop app, or [localhost:9420](http://localhost:9420) in a browser |
| Change the effect or brightness quickly | The tray menu |
| Control your lights over SSH, or without leaving the terminal | `hypercolor tui` |
| Script something, or put it on a timer | `hypercolor <command>` |
| Let an AI assistant see and control your lights | The [MCP server](@/agents/mcp-setup.md) |
| Connect a smart home or your own program | The [REST and WebSocket API](@/api/_index.md) |

If you aren't sure, open the desktop app. It starts the daemon, sits in your tray, and has the whole web UI in its window.

## The daemon

`hypercolor-daemon` finds your devices, draws the effects, and sends color to your hardware. It also serves the web UI and the API, all on port 9420. By default only programs on the same machine can reach it. [Configuration](@/guide/configuration.md#network) shows how to open it to your phone or another computer.

You rarely start it by hand. The desktop app does it on Windows and macOS. On Linux it usually runs as a service in your user account, and the app connects to that one. Only one daemon runs at a time.

If Homebrew runs your daemon, manage it with `brew services`. On any other Linux install, use these commands:

```bash
hypercolor service status     # is it running?
hypercolor service restart
hypercolor service enable     # start it at every login
hypercolor service logs --follow
```

## The desktop app

`hypercolor-app` puts the web UI in a window of its own and adds a tray icon. The tray menu switches effects and scenes, changes brightness, and pauses your lights without opening the window. Closing the window leaves everything running, and **Quit** in the tray menu stops it. [Desktop app](@/guide/desktop-app.md) goes through the menu.

## The web UI

The web UI is where you do most of the visual work: browsing effects, adjusting their controls, arranging devices in [Studio](@/studio/_index.md), and changing settings. The daemon serves it, so there is nothing more to install. It is the same in the app window and in a browser, with one difference: a few settings about your microphone, screen, keyboard, and mouse [can't be changed from an ordinary browser tab](@/guide/configuration.md#protected-settings).

## The terminal interface

`hypercolor tui` opens a full-screen dashboard in your terminal, with a live preview, the effect list, and controls. It works over SSH, so it suits a machine with no screen of its own. [The TUI](@/guide/tui.md) has the keys.

## The command line

`hypercolor` runs one command and exits, which makes it a good fit for scripts and timers:

```bash
hypercolor status
hypercolor effects activate borealis
hypercolor brightness set 75
hypercolor scenes activate "Evening"
```

It can control a daemon on another machine as well, if that daemon [accepts connections](@/guide/configuration.md#network). Save the machine as a profile, then name the profile in any command:

```bash
hypercolor config profile add studio --host 192.168.1.42 --api-key <key-of-that-machine>
hypercolor --profile studio status
```

These commands have similar names and different jobs:

- `hypercolor server` shows the version and health of the daemon you're connected to.
- `hypercolor servers` finds other Hypercolor daemons on your network.
- `hypercolor service` starts, stops, and restarts the background service on this machine. It is mainly for Linux. On Windows and macOS the desktop app runs the daemon, or `brew services` does.

The [CLI reference](@/api/cli.md) lists every command.
