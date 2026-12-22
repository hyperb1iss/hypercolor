# Development Environment Setup

Per-platform setup for building and running Hypercolor from source. The
common workflow (`just verify`, per-area gates, PR expectations) lives in
[CONTRIBUTING.md](../../CONTRIBUTING.md); this document covers what each
operating system needs before those commands work.

## The one-command path

```bash
just setup
```

`scripts/setup.sh` (and `scripts/setup.ps1` on Windows) is the supported
bootstrap. It is safe to run again, and skips what you already have. It installs:

- System packages, through apt, dnf, pacman, Homebrew, or winget
- rustup, the pinned toolchain, and the `wasm32-unknown-unknown` target
- `just`, `trunk`, `cargo-deny`, `tauri-cli`, and, if you agree, `sccache`
- Bun, and the packages of the web UI and the effect SDK
- The packages of the end-to-end tests if you have npm, and of the Python client
  if you have uv

Flags go straight through to the script. Windows spells them its own way:

| Linux and macOS | Windows | What it does |
| --- | --- | --- |
| `-y` | `-Yes` | Answers yes to every prompt |
| `--no-system` | `-NoSystem` | Skips system packages, so Linux needs no sudo |
| `--minimal` | `-Minimal` | Stops after the Rust toolchain |
| `--with-servo` | | Adds the extra libraries Servo can need |

The rest of this document is for installing things yourself, plus the
platform-specific setup the script leaves alone.

## All platforms

- **Rust** via [rustup](https://rustup.rs). `rust-toolchain.toml` pins the
  toolchain (currently 1.99.1); rustup installs it automatically on first
  build. Edition 2024, minimum supported Rust 1.95.
- **[just](https://github.com/casey/just)**, the command runner every
  workflow goes through.
- **[Bun](https://bun.sh)** for the TypeScript effect SDK and bundled
  effects (`just sdk-install` once, then `just effects-build`).
- **Trunk** and the `wasm32-unknown-unknown` target for the web UI
  (`just ui-dev` prints what it needs if something is missing).

Every `just` build goes through `scripts/cargo-cache-build.sh`, which uses
sccache or ccache when it finds them. The daemon includes Servo by default, and
the first build compiles a browser engine, so expect it to take a while. A warm
cache makes the next clean build much faster; see
[SERVO_BUILD_CACHING.md](SERVO_BUILD_CACHING.md).

## Linux

Install the system libraries the daemon, app shell, and Servo renderer
link against. On Debian/Ubuntu:

```bash
sudo apt install \
  build-essential pkg-config cmake nasm clang lld jq dbus-daemon \
  libudev-dev libusb-1.0-0-dev libhidapi-dev \
  libasound2-dev libpulse-dev libpipewire-0.3-dev libssl-dev \
  libxdo-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev
```

`just setup` installs the same set. The last two lines are for the desktop app
and its tray, so daemon-only work can skip them. The build wrapper links with
`clang` and `lld`. `just verify` needs `jq` for the API route check, and
`dbus-daemon` for a Wayland test that starts a private bus. Installing `ccache`
as well is worth it: `just setup` does not, and the build wrapper uses it for C
and C++.

Servo, which the daemon includes by default, can need a few more. Plain
`just setup` leaves them out, and `just setup --with-servo` installs them:

```bash
sudo apt install \
  gperf libegl1 libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
```

If you skipped the desktop libraries, install `libfontconfig1-dev` too.

USB and HID device access needs the udev rules:

```bash
just udev-install
```

The recipe runs `sudo` on each line itself, so do not prefix it with `sudo`.
Doing so also breaks a `just` installed through cargo or proto, because root's
PATH will not find it.

Screen capture uses the Wayland XDG portal and prompts per session; no
extra setup.

## macOS

- **Xcode Command Line Tools** (`xcode-select --install`). Full Xcode is
  not required.
- Minimum deployment target is macOS 15.2 (Sequoia).

### Code signing for local bundles

`just app-bundle` signs the app with the identity from
`APPLE_SIGNING_IDENTITY`, falling back to a local certificate named
**Hypercolor Dev**, and finally to ad-hoc signing.

The fallback matters because of how macOS permissions work. TCC keys
Screen Recording and Input Monitoring grants to the app's code-signing
identity. An ad-hoc signature has a per-build identity (its designated
requirement is the build's cdhash), so every rebuild is a brand-new app
to macOS: System Settings keeps showing the old build's toggle as
enabled while the new build reads `not_determined` and has to be granted
again. A certificate-anchored signature is stable across builds, so
grants stick.

One-time setup:

1. Open **Keychain Access**, then from the menu bar choose
   **Keychain Access → Certificate Assistant → Create a Certificate**.
2. Name: `Hypercolor Dev`. Identity type: Self-Signed Root.
   Certificate type: **Code Signing**. Create.
3. Trust it for code signing (macOS asks for your password):

   ```bash
   security find-certificate -c "Hypercolor Dev" -p > /tmp/hypercolor-dev.pem
   security add-trusted-cert -p codeSign \
     -k ~/Library/Keychains/login.keychain-db /tmp/hypercolor-dev.pem
   ```

4. Verify: `security find-identity -v -p codesigning` lists
   `"Hypercolor Dev"` as a valid identity.

The first signed build pops a keychain dialog asking whether `codesign`
may use the key; choose **Always Allow**. After granting Screen
Recording or Input Monitoring to a bundle signed this way, the grants
survive rebuilds. Stale rows from earlier ad-hoc builds can be removed
in System Settings with the minus button.

Two more pieces happen automatically during `just app-bundle`, both
mirroring the release lane. The entitlements include
`disable-library-validation` because Servo links Homebrew dylibs signed
by other teams, which hardened-runtime library validation would refuse
once the bundle is certificate-signed. And
`scripts/macos-dev-postsign.sh` re-signs the daemon with the
`tech.hyperbliss.hypercolor.sidecar` identifier after the Tauri build,
because the daemon ownership handshake verifies that identity chain
between the app and its sidecar; Tauri alone would sign it with a
filename-derived identifier the handshake rejects. The sidecar profile also
holds the Apple Events Automation entitlement used by opt-in media adapters;
standalone binaries remain ineligible.

Release DMGs use a real Developer ID plus notarization through
`just mac-installer`; see [RELEASING.md](RELEASING.md). The dev
certificate is for local iteration only and never ships.

### Permission model

The daemon asks for Microphone, Screen Recording, or Input Monitoring
only when the matching feature is enabled. After a grant, macOS
requires a process restart before capture APIs see it; the Settings
page offers that restart when it applies.

## Windows

- **Visual Studio Build Tools** with the C++ workload (MSVC linker), or a
  full Visual Studio install.
- **WebView2 runtime** for the app shell. Preinstalled on Windows 11;
  the packaged installer bootstraps it on Windows 10.
- The build, test, and run recipes have Windows variants that go through
  `scripts/cargo-cache-build.ps1`. Some others exist only on Linux and macOS.
  `just --list` shows the ones you can use.
- `just app-bundle` accepts exactly one version of `tauri-cli`, the one
  `just setup` installs.

Optional hardware support:

- Motherboard and DRAM RGB (SMBus) goes through the PawnIO kernel
  driver and a broker service. `scripts/install-windows-hardware-support.ps1`
  installs both; the individual scripts it wraps live next to it in
  `scripts/`.
- Running the daemon as a Windows service uses
  `scripts/install-windows-service.ps1`. Keyboard and mouse capture
  requires an interactive session, so prefer the foreground app while
  developing input features.

## Check that it works

```bash
just verify     # every check for the Rust workspace
just daemon     # the daemon on :9420
just ui-dev     # the web UI on :9430, using that daemon
```

`just daemon` drives real hardware as soon as it starts. If Hypercolor is
already installed and running on this machine, stop that one first, because only
one daemon runs at a time.

For the desktop app, use `just app` while you work on it and `just app-bundle`
for a native bundle. [LIVE_PREVIEW.md](LIVE_PREVIEW.md) shows how to look at
what your build draws.
