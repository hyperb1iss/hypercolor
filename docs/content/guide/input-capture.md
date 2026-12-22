+++
title = "Input and screen capture"
description = "Let effects react to your keys, your mouse, your touch surfaces, and your screen: what you are agreeing to, what Hypercolor can see, and how to set it up on Linux, Windows, and macOS."
weight = 125
+++

Some effects respond to you: a ripple that spreads from each key you press, a glow that follows the cursor, a rig that matches the colors on your screen. For those to work, Hypercolor needs to see your input or your display. That deserves a clear choice, so this page explains what each switch allows and what it never does.

## Keyboard and mouse

Input capture is off until you turn it on. Before that, Hypercolor doesn't open your keyboard or mouse at all.

Apply an effect that reacts to input, such as **Keystrike** or **Overdrive**, and a banner above the preview offers **Enable input access**. You can also use **Settings**, **Input Access**, where **Keyboard** and **Mouse** are separate switches. Turn the mouse off and Hypercolor never reads your pointer, while key effects keep working.

Even when capture is on, Hypercolor listens only while a running effect asks for input. Switch to an effect that doesn't, and the devices are closed again.

{% <callout type="info" title="The switches are locked?"> %}
These are protected settings: a web page open in an ordinary browser tab can't change them. Use the desktop app, or see [Protected settings](@/guide/configuration.md#protected-settings) for how to change them without it.
{% </callout> %}

### What is captured

Hypercolor sees **which physical key** was pressed, by its position on the board, and not the character it typed. The key next to Caps Lock is always `a`, whether your layout prints A, Q, or something else there. That is what makes an effect behave the same on every keyboard layout.

It sees key presses and releases, mouse buttons, the wheel, pointer movement, and which device each came from. It doesn't see your clipboard, window titles, or which application you are using. It doesn't store any of it, and nothing is sent off your machine unless you open the daemon to your network and give someone a key with full control.

### Keys as touches

On some keyboards with a light under every key, a key press also counts as a touch at that key's place on the board, so a ripple starts under your finger. This works on Razer keyboards with per-key lighting and on the Corsair K70 Core RGB. A press on any other keyboard lands on those boards at the matching key.

## Touch surfaces

Devices with their own pads and buttons feed effects directly: ROLI Blocks, Ableton Push 2, and Nanoleaf Shapes and Canvas panels. They don't need the keyboard and mouse switches, because they are lighting hardware you already connected. **Touch Ripple** is a good first effect to try, and **Echo Loop**, **Stir**, **Fracture**, and **Interference** also respond to touches, keys, and clicks.

Where a touch lands follows your layout, so place the device in [Studio](@/studio/layouts.md) where it really sits.

## Screen capture

**Ambilight** and **Screen Cast** mirror your display onto your lights. The switch is **Settings**, **Screen Capture**, and Hypercolor only reads the screen while an effect or a [screen layer](@/studio/layers.md) uses it.

| System | Default | How you choose what to share |
|---|---|---|
| Windows | On | Pick a monitor in Settings. Windows shows no permission prompt. |
| Linux (Wayland) | Off | Your desktop opens its own screen picker the first time. Hypercolor remembers the answer. |
| Linux (X11) | Not available | Screen capture needs a Wayland session with a desktop portal and PipeWire. |
| macOS | Off | Allow **Screen Recording**, then pick a display, window, or app. A display is remembered. Windows and apps have to be picked again after a restart. |

Screen capture settings are protected in the same way as the input switches. The color, smoothing, and grid options are described in [Configuration](@/guide/configuration.md#capture).

## Linux

Reading keys and mouse movement needs permission to open `/dev/input/event*`. The `.deb`, the AUR package, and the NixOS module set that up for you. The one-line installer never asks for `sudo`, so after using it, [install the permission rules yourself](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access). From a source checkout, run:

```bash
just udev-install
```

Then unplug the device and plug it back in, or log out and in again. A running daemon notices without a restart.

## Windows

Nothing to grant, but the daemon has to run in your own desktop session. A Windows service, or a scheduled task set to "run whether the user is logged on or not", can't see your keyboard or mouse, and Windows doesn't report an error when that happens. Hypercolor detects it and says so in the banner. The desktop app always runs in your session, so this only matters if you set the daemon up yourself.

Two things stay invisible:

- **Programs running as administrator.** Windows hides their input from ordinary programs, so typing in an administrator terminal does nothing to your lights.
- **The lock screen, permission prompts, and Ctrl+Alt+Del.** Effects hold the last cursor position and carry on when you return.

Remote Desktop sessions work normally.

## macOS

The keyboard needs **Input Monitoring** permission, and the mouse doesn't. Hypercolor never asks on its own. Under **Settings**, **Input Access**, turn on **Keyboard and mouse input** and press **Authorize**. Then allow Hypercolor in **System Settings > Privacy & Security > Input Monitoring**. Screen capture works the same way with **Screen Recording**.

Without the app, you can start the same requests from a terminal. They need [protected access](@/guide/configuration.md#protected-settings) to the daemon:

```bash
hypercolor access authorize-input-monitoring
hypercolor access authorize-screen-recording
hypercolor access choose-screen-source
```

When the screen locks or a password field takes over the keyboard, Hypercolor releases every key it thought was held, so an effect never gets stuck.

## Input from a browser preview

You can also play with an interactive effect by clicking and typing on its preview in the web UI. By default, what you do in a preview stays in that preview, and your lights follow the keyboard and mouse of the machine Hypercolor runs on. Change that with **Effects on your devices** and **Interactive previews** under **Input Access**, or in the config file:

```toml
[input]
daemon_route  = "host"      # What drives your lights
preview_route = "browser"   # What drives each preview
```

Each accepts `host` (the machine Hypercolor runs on), `browser` (what you do in the preview), or `merge` (both).

## Checking whether it is working

```bash
hypercolor diagnose --check input
```

This names the problem when input isn't arriving, such as missing permissions on Linux or a daemon running outside your desktop session on Windows. A capture source that is simply switched off, or waiting for an effect that needs it, isn't an error.

## Turning it off

Turn off **Keyboard and mouse input** or **Screen capture** in Settings, or edit the config file and restart the daemon:

```toml
[input]
enabled = false

[capture]
enabled = false
```

Turning a switch off in Settings takes effect immediately. The devices are closed and any key an effect still thought was held is released.
