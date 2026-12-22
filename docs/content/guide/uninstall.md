+++
title = "Uninstall & reset"
description = "Remove Hypercolor from Windows, macOS, or Linux, delete your settings if you want to, or start over without uninstalling."
weight = 160
+++

Use the section that matches how you installed. Unless a section says otherwise, your scenes, layouts, and settings stay on the computer, so a later install picks up where you left off. [Delete your data](#delete-your-data) removes those too.

On macOS and Linux, if the desktop app starts when you sign in, first turn that off under **Settings → Behavior → Session & Power → Start at Sign In**. The Windows uninstaller does it for you.

You do not need to uninstall to upgrade. See [Upgrade Hypercolor](@/guide/installation.md#upgrade-hypercolor).

---

## Windows

Open **Settings → Apps → Installed apps** in Windows, find Hypercolor, and choose **Uninstall**.

This removes the app, its background service, its firewall rules, its shortcuts, and its start-at-sign-in entry. Two things stay:

- **Your scenes and settings.** The uninstaller's option to delete app data clears only the window's browser cache. [Delete your data](#delete-your-data) covers the rest.
- **PawnIO**, the driver behind motherboard lighting, because other programs may use it. You can uninstall it from the same Windows list.

If you once registered the daemon as a Windows service with `install-windows-service.ps1`, the uninstaller does not remove that service. Do it in PowerShell opened as administrator, before you uninstall:

```powershell
Stop-Service Hypercolor
sc.exe delete Hypercolor
```

If a `Hypercolor` folder is still in Program Files after you uninstall, you can delete it. It holds only the program.

---

## macOS

For the desktop app, quit Hypercolor from its menu. After that:

- If you installed it with Homebrew, run `brew uninstall --cask hypercolor-app`. Add `--zap` to move your scenes and settings to the Trash at the same time.
- If you installed it from the DMG, move Hypercolor from Applications to the Trash.

If you installed the Homebrew formula:

```bash
brew services stop hypercolor
brew uninstall hypercolor
```

If you ran the release installer, run this from your checkout:

```bash
bash scripts/install-release.sh --uninstall
```

It asks before it starts. Once it says `Hypercolor has been uninstalled.`, you can also delete the folder `~/.local/lib/hypercolor`, where the installer kept its copies of the program. If you answered no, leave that folder alone, because the installed commands run from it.

---

## Linux packages

Stop the service first. Removing the package does not stop it for you.

```bash
systemctl --user disable --now hypercolor.service
```

Then remove the package:

```bash
sudo apt remove hypercolor     # Debian and Ubuntu
yay -R hypercolor-bin          # Arch Linux
brew uninstall hypercolor      # Homebrew; run "brew services stop hypercolor" first
```

The udev rules go with the `.deb` and AUR packages. If you copied rules into `/etc/udev/rules.d/` yourself, [remove those too](#linux-device-permissions).

On NixOS, take `services.hypercolor` out of your configuration and rebuild. If you installed into a Nix profile, remove the package from the profile and delete the service link:

```bash
rm ~/.config/systemd/user/hypercolor.service
systemctl --user daemon-reload
```

For Docker, see [Persistent data and upgrades](@/guide/docker.md#persistent-data-and-upgrades).

---

## Linux release installer

From your checkout:

```bash
bash scripts/install-release.sh --uninstall
```

It asks before it starts, then stops the service and removes the program, its command links, and its menu entry. If you copied the udev rules, it offers to remove them with `sudo`. With `--yes` it asks nothing and removes the rules too.

If it stops because it found something it did not install, it has changed nothing. [How Linux release installs are managed](@/guide/linux-release-installs.md#uninstall) explains what it looks for.

---

## Linux source install

The uninstall script deletes all of `~/.local/share/hypercolor`, and that folder also holds your scenes, layouts, effects, and the saved logins for your network lights. These commands move it out of the way first and put it back afterwards. Run them from your checkout:

```bash
hypercolor service stop &&
  mkdir ~/hypercolor-data &&
  mv ~/.local/share/hypercolor ~/hypercolor-data/ &&
  ./scripts/uninstall.sh --system &&
  mv ~/hypercolor-data/hypercolor ~/.local/share/ &&
  rmdir ~/hypercolor-data
```

Each step runs only if the one before it worked. If it says that `hypercolor-data` already exists, nothing has been removed yet. Rename that folder, then run the commands again. If it stops later than that, your files are safe in `~/hypercolor-data/hypercolor`. Run `./scripts/uninstall.sh --system` again until it finishes, then run the last two lines.

Without systemd, the first line fails. Stop the daemon yourself, and start with the `mkdir` line.

`--system` also removes the udev rules and the `i2c-dev` setting, with `sudo`. Leave it out if another program, such as OpenRGB, needs `i2c-dev`.

---

## Linux device permissions

If you copied the udev rules yourself:

```bash
sudo rm -f /etc/udev/rules.d/70-hypercolor.rules \
  /etc/udev/rules.d/99-hypercolor.rules \
  /etc/udev/rules.d/70-hypercolor-input.rules \
  /etc/modules-load.d/i2c-dev.conf
sudo udevadm control --reload-rules
```

Hypercolor 0.11.0 and older used the `99` name. Leave out the `i2c-dev.conf` line if another program, such as OpenRGB, needs that module.

---

## Delete your data

These folders hold everything Hypercolor saved. Uninstall first, then delete them. There is no way to get them back.

| System | Folder | What is in it |
|---|---|---|
| Windows | `%APPDATA%\hypercolor` | Settings |
| Windows | `%LOCALAPPDATA%\hypercolor` | Scenes, layouts, your effects and media, saved logins, logs, cache |
| macOS | `~/Library/Application Support/hypercolor` | Settings, scenes, layouts, your effects and media, saved logins, logs |
| macOS | `~/Library/Logs/hypercolor` | Log of the background service |
| macOS | `~/Library/Caches/hypercolor` | Cache |
| Linux | `~/.config/hypercolor` | Settings |
| Linux | `~/.local/share/hypercolor` | Scenes, layouts, your effects and media, saved logins, app logs |
| Linux | `~/.local/state/hypercolor` | What was running last, and which device is which |
| Linux | `~/.cache/hypercolor` | Cache |

Windows, in PowerShell:

```powershell
Remove-Item -Recurse -Force "$env:APPDATA\hypercolor", "$env:LOCALAPPDATA\hypercolor"
```

macOS:

```bash
rm -rf ~/Library/Application\ Support/hypercolor \
  ~/Library/Logs/hypercolor ~/Library/Caches/hypercolor
```

Linux:

```bash
rm -rf ~/.config/hypercolor ~/.local/share/hypercolor \
  ~/.local/state/hypercolor ~/.cache/hypercolor
```

**If you ever set an API key,** it can be in two more places:

- **A browser you typed it into** remembers it. Clear the site data for the address where you opened Hypercolor.
- **On Linux, the service override** you made with `systemctl --user edit` is still there. Delete it with `rm -r ~/.config/systemd/user/hypercolor.service.d`, which also deletes any other changes you made to the service that way.

---

## Start over without uninstalling

Stop Hypercolor before you delete anything here.

**Settings only.** Delete `hypercolor.toml` from the settings folder in the table above. Hypercolor then starts with the defaults, and writes a new file the next time you change a setting. Your scenes and layouts stay.

**The welcome screen.** Delete the file `first-run-complete`, and the desktop app shows the welcome screen again on its next start.

| System | File |
|---|---|
| Windows | `%LOCALAPPDATA%\hypercolor\first-run-complete` |
| macOS | `~/Library/Application Support/hypercolor/first-run-complete` |
| Linux | `~/.local/share/hypercolor/first-run-complete` |

{% <callout type="warning"> %}
**On Linux, do not delete the whole data or state folder of a release-installer setup to reset it.** The program itself and its upgrade records live inside them. Uninstall first, or delete single files.
{% </callout> %}
