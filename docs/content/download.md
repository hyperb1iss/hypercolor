+++
title = "Download"
description = "Which Hypercolor file or package to get for Windows, macOS, and Linux, and how to check a download."
weight = 15
template = "page.html"
+++

Find your system, get the file or run the command, then follow the link for the steps that finish the setup. The files are on the [latest release page](https://github.com/hyperb1iss/hypercolor/releases/latest), and [older versions](https://github.com/hyperb1iss/hypercolor/releases) stay available.

| Your system | Get | Then |
|---|---|---|
| Windows, x64 | `Hypercolor_<version>_x64-setup.exe` | [Windows steps](@/guide/installation.md#windows) |
| macOS 15.2 or newer on Apple silicon | `brew install --cask hyperb1iss/tap/hypercolor-app`, or `Hypercolor-<version>-arm64.dmg` | [macOS steps](@/guide/installation.md#macos) |
| Ubuntu 24.04 or newer, Debian 13 or newer | `hypercolor_<version>_amd64.deb`, or `_arm64.deb` on an ARM machine | [`.deb` steps](@/guide/installation.md#debian-and-ubuntu-deb) |
| Arch Linux | `yay -S hypercolor-bin` | [AUR steps](@/guide/installation.md#arch-linux-aur) |
| NixOS, or Nix on another distribution | The flake `github:hyperb1iss/hypercolor` | [Nix steps](@/guide/installation.md#nixos-and-nix) |
| Fedora and other Linux distributions | The release installer, run from a checkout | [Release installer steps](@/guide/installation.md#other-distributions-release-installer) |
| A Linux server or NAS with network lights | `ghcr.io/hyperb1iss/hypercolor` | [Docker](@/guide/docker.md) |

Intel Macs are not supported. The Linux builds need glibc 2.38 or newer, which leaves out Debian 12 and Ubuntu 22.04. On those, use [Docker](@/guide/docker.md) for network lights or [build from source](@/guide/installation.md#build-from-source).

Two paths look possible? [Choose your install](@/guide/choose-your-install.md) compares them.

## Check a download

From 0.11.0 on, every release file has a signature next to it with the same name and `.mldsa65` on the end. Some 0.10.0 files have one too, and older releases have none. Checking it proves the file came from the Hypercolor release you meant to install. [Release verification](https://github.com/hyperb1iss/hypercolor/blob/main/SECURITY.md#release-verification) has the command. It needs a Hypercolor checkout, Python 3, and OpenSSL 3.5 or newer.

The release installer runs this check for you.

Your operating system also looks for its own signature. The macOS app is signed and notarized by Apple. The Windows installer is not code-signed yet, so [expect a SmartScreen warning](@/guide/installation.md#windows).
