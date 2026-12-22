+++
title = "Choose your install"
description = "Compare the ways to install Hypercolor: what each one sets up for you, what it leaves to you, and how it updates."
weight = 20
+++

Start with your system. If the first table gives you one answer, take it and go to the steps. The second table is for when you have a choice.

| You have | Use |
|---|---|
| Windows | [The Windows installer](@/guide/installation.md#windows) |
| A Mac with Apple silicon | [The desktop app](@/guide/installation.md#macos), from Homebrew or the DMG |
| Ubuntu 24.04 or newer, or Debian 13 or newer | [The `.deb` package](@/guide/installation.md#debian-and-ubuntu-deb) |
| Arch Linux | [The AUR package](@/guide/installation.md#arch-linux-aur) |
| NixOS | [The NixOS module](@/guide/installation.md#nixos-and-nix) |
| Another Linux distribution | [The release installer](@/guide/installation.md#other-distributions-release-installer) |
| A server or NAS, with lights on the network | [Docker](@/guide/docker.md) |
| A plan to change Hypercolor itself | [A source build](@/guide/installation.md#build-from-source) |

## What each path does for you

| Path | Device permissions | Starts at login | New versions |
|---|---|---|---|
| Windows installer | Sets up motherboard and memory lighting support | Offered on first launch | Run the newer installer |
| macOS app | None needed for USB devices | Offered on first launch | `brew upgrade --cask`, or replace the app from a new DMG |
| `.deb` | Installs the udev rules | After one command | Install the newer `.deb` |
| AUR | Installs the udev rules | After one command | With your AUR helper |
| NixOS module | Installs the udev rules | Yes | Update the flake input and rebuild |
| Release installer | You copy the udev rules with `sudo` | Yes | Run it again |
| Homebrew formula | Does not include the udev rules for Linux | With `brew services` | `brew upgrade` |
| Docker | No USB or motherboard access | With the container | Pull the new image |
| Source build, on Linux | Installs the USB rule | Yes | Pull, then install again |

[Upgrading](@/guide/installation.md#upgrade-hypercolor) has the exact commands, and what to know before moving between versions.

## Where the choice matters

### Release installer {% raw %}{#prebuilt-linux}{% endraw %}

It installs for your user only and never asks for `sudo`, so it works on a machine you do not administer, for network lights at least. It watches a new version before keeping it, and [goes back to the old one](@/guide/linux-release-installs.md) if the daemon fails. In exchange, USB and motherboard lighting need a manual permissions step, and the installer needs OpenSSL 3.5 or newer to check what it downloads. Prefer a package when your distribution has one.

### Homebrew {% raw %}{#homebrew}{% endraw %}

There are two packages:

- **`hyperb1iss/tap/hypercolor-app`** is the desktop app for macOS. Take this one unless you have a reason not to: macOS permissions for keyboard input and screen capture are easiest to grant from the app.
- **`hyperb1iss/tap/hypercolor`** is the daemon and the `hypercolor` command, run by `brew services`. It suits a headless Mac, and also installs on Linux.

### Docker

The container sees the network and nothing else on the host. It drives WLED and other network lights well, but it cannot reach USB devices, motherboard lighting, system audio, or your screen.

### Source build {% raw %}{#build-from-source}{% endraw %}

Every release already includes the full renderer and all the bundled effects, so building it yourself gains you nothing unless you want to change the code or run something newer than the latest release.

## What differs between systems

- **Motherboard and memory lighting** works on Linux and Windows. macOS has no way to reach it.
- **Screen lock and suspend** can dim your lights or turn them off on every system. The idle-dimming and laptop-lid settings are saved, but nothing triggers them yet.
- **Starting at login** is the desktop app's job on Windows and macOS. On Linux a user service runs the daemon, and the desktop app is optional.

Once it is installed, [First launch](@/guide/first-launch.md) walks through the welcome screen and your first device.
