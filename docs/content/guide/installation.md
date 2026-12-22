+++
title = "Installation"
description = "Install Hypercolor on Windows, macOS, or Linux, set up device permissions, upgrade, and go back to an older version."
weight = 30
template = "page.html"
+++

Go to your system and follow the steps. You do not need Rust or a source checkout unless a section says so.

- [Windows](#windows)
- [macOS](#macos)
- [Debian and Ubuntu](#debian-and-ubuntu-deb)
- [Arch Linux](#arch-linux-aur)
- [NixOS and Nix](#nixos-and-nix)
- [Other Linux distributions](#other-distributions-release-installer)
- [Docker, for a server or NAS](@/guide/docker.md)

Already installed? Jump to [upgrading](#upgrade-hypercolor). Not sure which path to take? [Choose your install](@/guide/choose-your-install.md) compares them.

## Windows

1. Download `Hypercolor_<version>_x64-setup.exe` from the [latest release](https://github.com/hyperb1iss/hypercolor/releases/latest).
2. Run it and approve the administrator prompt. If SmartScreen warns you first, choose **More info**, then **Run anyway**.
3. Open Hypercolor from the Start menu.

SmartScreen warns because the installer is not code-signed yet. To be sure the file is genuine, [check its signature](@/download.md#check-a-download) before you run it.

The installer puts Hypercolor in Program Files for every user on the PC, adds the firewall rules that let it find lights on your network, and installs Microsoft's WebView2 if it is missing. It also installs the PawnIO driver and a small background service called `HypercolorSmBus`, which control the lighting on ASUS motherboards and memory. Windows may ask you to restart afterwards.

If the motherboard part did not finish, USB and network lights still work. Run it again from **Settings → Finding devices → Motherboard and memory lighting** in the desktop app.

## macOS

Hypercolor needs Apple silicon and macOS 15.2 or newer. Intel Macs are not supported.

With Homebrew:

```bash
brew install --cask hyperb1iss/tap/hypercolor-app
```

Or without it:

1. Download `Hypercolor-<version>-arm64.dmg` from the [latest release](https://github.com/hyperb1iss/hypercolor/releases/latest).
2. Open it and drag Hypercolor into **Applications**.
3. Open Hypercolor from Applications. Starting it from the disk image works, but it cannot register to start at sign-in from there.

macOS asks for a permission only when you turn on something that needs it:

| Permission | Asked for when you use |
|---|---|
| Input Monitoring | Effects that react to your keyboard |
| Screen Recording | Effects that follow your screen |
| Microphone | An audio input you chose. macOS uses this permission for every input, including virtual ones |

[Input capture](@/guide/input-capture.md#macos) and [Audio setup](@/guide/audio-setup.md#macos-playback-and-virtual-inputs) explain each one.

### Daemon and command line only

For a headless Mac, or if you do not want the desktop app, install the formula and let Homebrew run it:

```bash
brew install hyperb1iss/tap/hypercolor
brew services start hypercolor
```

The app and the formula can both be installed, but only one of them can run the daemon at a time. [Choose which one](#macos-choose-what-runs-the-daemon) if you have both.

## Linux

### Debian and Ubuntu (.deb)

The package needs Ubuntu 24.04 or newer, or Debian 13 or newer. On an older system `apt` accepts it, but Hypercolor will not start.

1. Download the `.deb` for your machine from the [latest release](https://github.com/hyperb1iss/hypercolor/releases/latest): `amd64` for Intel and AMD, `arm64` for ARM.
2. In the folder you saved it to, install it. Replace `X.Y.Z` with the version you downloaded:

   ```bash
   sudo apt install ./hypercolor_X.Y.Z_amd64.deb
   ```

3. Start Hypercolor, now and at every login:

   ```bash
   systemctl --user enable --now hypercolor.service
   ```

4. Replug your USB devices, then [check your access](@/hardware/usb-devices.md#check-your-access).

There is no `apt` repository, so new versions do not arrive with your system updates. [Upgrading](#upgrade-hypercolor) covers how to move to one.

### Arch Linux (AUR)

```bash
yay -S hypercolor-bin
systemctl --user enable --now hypercolor.service
```

Then replug your USB devices and [check your access](@/hardware/usb-devices.md#check-your-access).

### NixOS and Nix

Add the flake to your system configuration and turn the module on. It installs Hypercolor, the udev rules, and a user service that starts with your session:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.hypercolor.url = "github:hyperb1iss/hypercolor";

  outputs = { nixpkgs, hypercolor, ... }: {
    nixosConfigurations.rig = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        hypercolor.nixosModules.default
        { services.hypercolor.enable = true; }
      ];
    };
  };
}
```

Log out and back in after the first rebuild so the device permissions apply.

These options live under `services.hypercolor`:

| Option | Default | What it does |
|---|---|---|
| `autoStart` | `true` | Starts the daemon at login |
| `extraArgs` | `[ ]` | Adds arguments to `hypercolor-daemon` |
| `smbus.enable` | `true` | Loads `i2c-dev`, for motherboard and memory lighting |
| `input.allDevices` | `false` | Lets effects read every keyboard and mouse, not only supported RGB ones. Any program you run could then log your keystrokes, so leave it off unless you accept that |

On another distribution, install the package into your profile, then link its service and copy its udev rules yourself, because systemd and udev do not look inside a Nix profile:

```bash
nix profile install github:hyperb1iss/hypercolor
mkdir -p ~/.config/systemd/user
ln -sf ~/.nix-profile/lib/systemd/user/hypercolor.service ~/.config/systemd/user/
sudo cp ~/.nix-profile/lib/udev/rules.d/*hypercolor*.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
systemctl --user daemon-reload
systemctl --user enable --now hypercolor.service
```

### Other distributions (release installer)

The release installer works on x86_64 and ARM distributions with systemd and glibc 2.38 or newer, such as Fedora. It installs for your user only and never asks for `sudo`.

It needs `git`, `curl`, Python 3, and OpenSSL 3.5 or newer, which it uses to check the signature on what it downloads. See what you have with `openssl version`. A desktop system already has the libraries Hypercolor uses. On a minimal one, install PipeWire, the PulseAudio client library, ALSA, Fontconfig, and FreeType first.

```bash
git clone --depth 1 https://github.com/hyperb1iss/hypercolor.git
cd hypercolor
bash scripts/install-release.sh
```

When it finishes, the daemon is running and starts at every login. Two things are left for you:

1. If the installer says `~/.local/bin` is not in your `PATH`, add it in your shell profile.
2. For USB or motherboard lighting, [install the device permissions](#linux-udev-rules-usb-and-input-device-access).

Keep the checkout. You need it to upgrade and to uninstall.

To install a particular version, add `--version vX.Y.Z`. [How Linux release installs are managed](@/guide/linux-release-installs.md) explains where everything goes, and what to do when the installer refuses to continue.

## Linux: udev rules (USB and input device access)

Linux keeps USB lighting controllers off limits to ordinary programs until a udev rule says otherwise. The `.deb`, the AUR package, and the NixOS module install those rules for you, so skip this section if you used one of them.

After the release installer, copy the rules out of the release you just installed:

```bash
release="$(dirname "$(dirname "$(readlink -f "$HOME/.local/bin/hypercolor")")")"
sudo rm -f /etc/udev/rules.d/99-hypercolor.rules
sudo install -Dm644 -t /etc/udev/rules.d \
  "$release"/lib/udev/rules.d/*-hypercolor.rules
sudo install -Dm644 \
  "$release/lib/udev/rules.d/70-hypercolor-input.rules" \
  /etc/udev/rules.d/70-hypercolor-input.rules
sudo install -Dm644 \
  "$release/etc/modules-load.d/i2c-dev.conf" \
  /etc/modules-load.d/i2c-dev.conf
sudo modprobe i2c-dev
sudo udevadm control --reload-rules
sudo udevadm trigger
```

The first file covers lighting. The second lets effects react to supported keyboards and mice, so leave it out if you do not want that. The `i2c-dev` lines are for motherboard and memory lighting. The `rm` line clears out the lighting file from Hypercolor 0.11.0 or older, which had a different name.

From a source checkout, `just udev-install` copies both rules.

Then replug your devices and [check your access](@/hardware/usb-devices.md#check-your-access). If one still does not show up, see [Devices not found](@/troubleshooting/devices-not-found.md).

Rules you copied yourself do not update with Hypercolor. [Copy them again after each upgrade](@/hardware/usb-devices.md#reinstall-the-rules-after-upgrading).

## Check that it runs

Open [http://localhost:9420](http://localhost:9420). If the web UI loads, Hypercolor is running, and [First launch](@/guide/first-launch.md) walks you through the welcome screen and your first device.

In a terminal, `hypercolor status` tells you the same. Linux installs and the Homebrew formula put that command on your `PATH`. The Windows and macOS desktop apps keep it [inside the app](@/agents/cli-scripting.md#find-the-command), and you can do without it.

## The desktop app and autostart

On Windows and macOS, the desktop app starts the daemon for you and restarts it if it crashes. It asks on first launch whether to start when you sign in, and you can change that later in **Settings → Startup, sleep, and lock → Start at sign in**.

On Linux the daemon normally runs as a user service, and the app connects to it. The menu entry named Hypercolor opens the web UI in your browser. Run `hypercolor-app` if you want the window and tray icon.

The daemon answers only on your own computer unless you change **Settings → Network → Who can connect**. **Anyone on my network** opens it to every device on your network, and asks them for an API key only if you have set one. **My network, with an API key** always asks for the key, and stays closed to other devices until you set it. [Auth and security](@/api/auth-and-security.md#network-access-policy) has the details.

[Desktop app](@/guide/desktop-app.md) covers the tray menu, logs, and diagnostics.

## Linux: systemd user service

Every Linux install except Docker runs Hypercolor as a service of your own user account. Use these commands, or `systemctl --user` with the unit `hypercolor.service`. Do not use `sudo` with either.

```bash
hypercolor service status          # is it running?
hypercolor service start
hypercolor service stop
hypercolor service restart
hypercolor service enable          # start at login
hypercolor service disable
hypercolor service logs --follow   # watch the log
```

A Homebrew install on Linux is the exception. Manage that one with `brew services`.

## macOS: choose what runs the daemon

Three things can run the daemon on a Mac, and only one at a time:

- **The desktop app.** This is the default for the cask and the DMG.
- **Homebrew**, through `brew services`, if you installed the formula.
- **Hypercolor's own LaunchAgent**, if you ran the release installer on your Mac.

Switch between the ones you have installed:

```bash
hypercolor service choose-owner app-sidecar
hypercolor service choose-owner homebrew
hypercolor service choose-owner direct-launchd
```

The change stops the old daemon, starts the new one, and keeps the choice for your next login. If the new one cannot start, the old one comes back. If you started a daemon by hand in a terminal, the command tells you its process ID and asks you to stop it first.

With only the desktop app installed, the command is inside the app: `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`.

On a Mac, the other `hypercolor service` commands manage only the LaunchAgent. For the desktop app or Homebrew, use the app itself or `brew services`.

## Upgrade Hypercolor

The daemon checks GitHub once a day for a new release and shows a banner in the web UI when there is one. Nothing installs by itself. To check now, skip a version, or turn the checks off, open **Settings → About**.

Upgrade the same way you installed. Your scenes, layouts, and settings stay. If you use the desktop app and come from 0.6 or older, [check one network setting first](#from-0-6-or-older).

| Installed with | Upgrade with |
|---|---|
| Windows installer | Run the newer installer. You do not need to uninstall first |
| macOS DMG | Quit Hypercolor, then drag the new app into **Applications** |
| Homebrew cask | `brew upgrade --cask hypercolor-app` |
| Homebrew formula | `brew upgrade hypercolor`, then `brew services restart hypercolor` |
| `.deb` | `sudo apt install ./hypercolor_X.Y.Z_amd64.deb` with the new file, then restart the service |
| AUR | `yay -S hypercolor-bin`, then restart the service |
| NixOS | `nix flake update hypercolor`, then rebuild |
| Release installer | `git pull` in the checkout, then `bash scripts/install-release.sh` |
| Docker | [Pull the new image](@/guide/docker.md#persistent-data-and-upgrades) |

The `.deb` and AUR packages leave the old daemon running until you restart it:

```bash
systemctl --user daemon-reload
systemctl --user restart hypercolor.service
```

If you copied the udev rules by hand, [copy them again](@/hardware/usb-devices.md#reinstall-the-rules-after-upgrading) after every upgrade, then replug your devices. This matters most when you come from 0.11.0 or older, because newer rules work without joining a group, and from 0.9 or older, because 0.10 narrowed which devices the rules open up.

### From 0.6 or older

Before you upgrade the desktop app, open the Network settings and check **Access Mode**. Version 0.6 kept its daemon on your own computer whatever this said. Newer versions do what it says, so with **LAN** selected, every device on your network can control your lights after the upgrade. Choose **Local** unless you want that. After the upgrade, the same setting is **Settings → Network → Who can connect**.

### From 0.10 to 0.11

Zones now belong to your rig instead of to each scene, so the first start of 0.11 rewrites your scenes and the record of what was on. It keeps a copy of both files from before, which [going back](#go-back-to-0-10) needs. The [0.11.0 notes](https://github.com/hyperb1iss/hypercolor/releases/tag/v0.11.0) list everything else that changed.

### Go back to 0.10

Release 0.10 cannot read the files 0.11 wrote. These steps put your scenes back the way they were just before the upgrade, and keep your 0.11 files in a folder of their own.

1. Stop Hypercolor, however you run it. Quit the desktop app from its tray menu. For a Linux service or a macOS LaunchAgent, run `hypercolor service stop`. For the Homebrew formula, run `brew services stop hypercolor`.
2. Swap the files. On Linux and macOS, paste this into a terminal:

   ```bash
   (
     set -eu
     scenes=${XDG_DATA_HOME:-$HOME/.local/share}/hypercolor
     session=${XDG_STATE_HOME:-$HOME/.local/state}/hypercolor
     if [ "$(uname)" = Darwin ]; then
       scenes="$HOME/Library/Application Support/hypercolor"
       session=$scenes
     fi
     keep=$HOME/hypercolor-0.11

     old_scenes=$(find "$scenes" -maxdepth 1 -name 'scenes.json.pre-durable-zones*.bak')
     old_session=$(find "$session" -maxdepth 1 -name 'runtime-state.json.pre-durable-zones*.bak')
     if [ ! -f "$old_scenes" ] || [ ! -f "$old_session" ]; then
       printf 'Need exactly one copy of each file. Nothing has changed. Found:\n%s\n%s\n' \
         "$old_scenes" "$old_session"
       exit 1
     fi

     mkdir "$keep"
     cp "$scenes/scenes.json" "$session/runtime-state.json" "$keep"/
     cp "$old_scenes" "$scenes/scenes.json"
     cp "$old_session" "$session/runtime-state.json"
     echo "Done. Your 0.11 files are in $keep"
   )
   ```

   On Windows, paste this into PowerShell:

   ```powershell
   & {
     $ErrorActionPreference = "Stop"
     $data = "$env:LOCALAPPDATA\hypercolor"
     $keep = "$HOME\hypercolor-0.11"
     $old = foreach ($file in "scenes.json", "runtime-state.json") {
       $found = @(Get-ChildItem "$data\$file.pre-durable-zones*.bak")
       if ($found.Count -ne 1) {
         throw "Need exactly one copy of $file, found $($found.Count). Nothing has changed."
       }
       $found[0].FullName
     }
     New-Item -ItemType Directory $keep | Out-Null
     Copy-Item "$data\scenes.json", "$data\runtime-state.json" $keep
     Copy-Item $old[0] "$data\scenes.json"
     Copy-Item $old[1] "$data\runtime-state.json"
     "Done. Your 0.11 files are in $keep"
   }
   ```

   The commands end with `Done`. If they stop earlier:

   - **It needs exactly one copy.** With none, there is nothing to go back to. With several, you upgraded more than once, and Hypercolor does not record which copies belong together. Move the ones you don't want to another folder, then paste the commands again.
   - **`hypercolor-0.11` already exists.** Nothing has changed. Rename that folder, then paste the commands again.
   - **Anything else.** Copy the two files in `hypercolor-0.11` back to where they came from before you start Hypercolor.
3. Install 0.10 from its [release page](https://github.com/hyperb1iss/hypercolor/releases/tag/v0.10.0). With the release installer, run `bash scripts/install-release.sh --version v0.10.0` in your checkout. With the `.deb`, add `--allow-downgrades` to the `apt install` command. On Windows, let the installer remove the newer version first when it offers to.
4. Start Hypercolor again. On Linux, that is `hypercolor service start`.

## Build from source

This is for changing Hypercolor, or for running something newer than the latest release.

```bash
git clone https://github.com/hyperb1iss/hypercolor.git
cd hypercolor
./scripts/setup.sh --with-servo
```

The script works on Debian, Ubuntu, Fedora, Arch, and macOS, and it is safe to run again. It asks before it installs Rust, Homebrew, or your Linux distribution's packages. The rest it installs without asking: libraries from Homebrew on a Mac, `just`, Bun, Trunk, and other development tools, the WebAssembly target for your Rust toolchains, and the project's own dependencies. `--with-servo` includes the libraries for the renderer that draws effects.

On Windows, run `scripts\setup.ps1` in PowerShell instead.

| Linux and macOS | Windows | What it does |
|---|---|---|
| `-y` | `-Yes` | Answers yes to every question. `sudo` can still ask for your password |
| `--no-system` | `-NoSystem` | Skips the system libraries |
| `--minimal` | `-Minimal` | Installs only Rust and its WebAssembly target |

Open a new terminal afterwards so the tools are on your `PATH`.

**To try it from the checkout,** build the web UI and the effects, then start the daemon and open [http://localhost:9420](http://localhost:9420):

```bash
just app-assets
just daemon
```

The first build takes a while, because it compiles the browser engine that renders effects. For the desktop app window, leave the daemon running and run `just app` in a second terminal.

**To install it on Linux,** run:

```bash
just install
```

`just install` builds a release version, installs it under `~/.local`, and starts it as a user service. It also uses `sudo` to install the USB rule and turn on `i2c-dev`. Use `just install --skip-system-hooks` to leave those out, or run `just udev-install` afterwards to add the input rule too.

**To package it on macOS or Windows,** run `just mac-installer` for an app and DMG, or `just windows-installer` for an installer.

[Contributing](@/contributing/_index.md) has the development workflow.

### System libraries by hand

If the setup script does not know your distribution, or you would rather install the libraries yourself, these are the packages it uses.

**Debian and Ubuntu:**

```bash
sudo apt install build-essential pkg-config cmake nasm clang lld jq \
  libudev-dev libusb-1.0-0-dev libhidapi-dev \
  libasound2-dev libpulse-dev libpipewire-0.3-dev \
  libxdo-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libssl-dev \
  gperf libegl1 libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
```

**Fedora:**

```bash
sudo dnf install gcc gcc-c++ pkg-config cmake nasm clang lld jq \
  systemd-devel libusb1-devel hidapi-devel \
  alsa-lib-devel pulseaudio-libs-devel pipewire-devel \
  libxdo-devel gtk3-devel webkit2gtk4.1-devel \
  libappindicator-gtk3-devel librsvg2-devel openssl-devel \
  gperf libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel
```

**Arch Linux:**

```bash
sudo pacman -S --needed base-devel pkgconf cmake nasm clang lld jq \
  libusb hidapi alsa-lib libpulse pipewire \
  xdotool gtk3 webkit2gtk-4.1 appmenu-gtk-module \
  libappindicator-gtk3 librsvg openssl \
  gperf libxcb libxkbcommon libxkbcommon-x11
```

**macOS:**

```bash
xcode-select --install
brew install hidapi pkg-config cmake nasm jq gperf
```

**Windows:** [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) with the "Desktop development with C++" workload.

Then run `./scripts/setup.sh --no-system` for everything else.
