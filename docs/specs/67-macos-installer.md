# 67: macOS Installer Packaging and Signing

> Captures the macOS bundle pipeline, what CI validates, and how Developer ID
> signing and notarization stay apart from the build.

**Status:** Implemented. CI builds the app unsigned, then a separate job signs
and notarizes it for a release.
**Scope:** `scripts/build-mac-installer.sh`, `scripts/generate-mac-icons.sh`,
`crates/hypercolor-app/icons/`, `crates/hypercolor-app/tauri.conf.json`,
`.github/workflows/ci.yml` (mac branches of `build-native-app`, and `sign-macos`)
**Author:** Nova
**Date:** 2026-05-24
**Companion to:** [`docs/design/46-cross-platform-packaging.md`](../design/46-cross-platform-packaging.md),
[`docs/specs/61-packaging-release-hardening.md`](61-packaging-release-hardening.md)

---

## 1. What's Wired Today

### 1.1 Bundle assembly

Local and CI builds produce the `.app` through Tauri 2's bundler. CI hands it
to the signing job as a short-lived unsigned payload, and that job produces the
signed and notarized DMG.

| Surface | File | Status |
|---|---|---|
| Tauri bundle config (icons, identifier, hardened runtime, DMG layout) | `crates/hypercolor-app/tauri.conf.json` | Live |
| macOS entitlements (JIT, USB, network, audio-input) | `crates/hypercolor-app/entitlements.plist` | Live |
| `Info.plist` with microphone, screen-capture, and media Automation purpose strings | `crates/hypercolor-app/Info.plist` | Live |
| Exact seven-key daemon hardened-runtime entitlement profile | `packaging/macos/daemon.entitlements.plist` | Live |
| App-sidecar entitlement profile with media Automation access | `packaging/macos/daemon-sidecar.entitlements.plist` | Live |
| Sidecar staging (daemon + CLI under `target/bundle-stage/binaries/`) | `scripts/stage-app-bundle-assets.sh` | Live |
| Apple silicon CI build (`macos-arm64`; Intel Macs are not a release target) | `.github/workflows/ci.yml` § `build-native-app` | Live; uploads a short-lived unsigned payload and holds no Apple credentials |
| Manifest-driven Developer ID signing and notarization actor | `scripts/sign-macos-artifacts.sh` | Live; invoked by local builds and the `sign-macos` job |
| Homebrew Cask template with the arm64 SHA placeholder and `depends_on arch: :arm64` | `packaging/homebrew/hypercolor-app.rb` | Live |
| Signed DMG and Homebrew Cask publication | `.github/workflows/ci.yml` § `sign-macos`, `attach-macos`, `update-homebrew` | Live |

### 1.2 Local build script

`scripts/build-mac-installer.sh` mirrors `scripts/build-windows-installer.ps1`.

```bash
just mac-installer                                    # unsigned, release profile
just mac-installer --profile preview                  # faster local iteration
just mac-installer --notarize                         # sign + notarize (needs env)
just mac-installer --check-only                       # verify prerequisites
```

Prerequisites it asserts: `cargo`, `rustc`, `bun`, `trunk`, `xcrun`, `cargo-tauri`.
`cargo-tauri` is now installed by both `scripts/setup.sh` and `scripts/setup.ps1`.

### 1.3 Icon ladder

`scripts/generate-mac-icons.sh` delegates to the canonical brand pipeline
(`assets/brand/build.py app-icon`), which renders the app icon set from the
checked-in brand masters with a ~5% safe-margin inset and writes the six
Tauri assets plus `icon.icns` into `crates/hypercolor-app/icons/`. The icon
carries no wordmark because text is illegible below 128px and macOS HIG
recommends against text inside dock icons; the Finder/Dock label already
names the app.

Generated files committed under `crates/hypercolor-app/icons/`:

| File | Size | Consumer |
|---|---|---|
| `32x32.png` | 32×32 | Tauri (small) |
| `128x128.png` | 128×128 | Tauri (medium) |
| `128x128@2x.png` | 256×256 | Tauri (retina medium) |
| `icon.png` | 1024×1024 | Tauri (general/Linux) |
| `icon.icns` | full ladder | macOS bundle |
| `icon.ico` | (Windows) | Windows installer |

Re-run `just mac-icons` after editing the source SVG. Generated artifacts are
committed so contributors without Quick Look tooling can still build.

---

## 2. Signing and Notarization

Distribution outside the Mac App Store still requires an Apple-issued Developer
ID certificate and notarization service. Per [`46-cross-platform-packaging.md`
§11.2](../design/46-cross-platform-packaging.md#112-macos--apple-developer-id--notarization-required)
this requires an Apple Developer Program membership, a Developer ID identity,
an App Store Connect API key, and the repository's manifest-driven signing
actor.

Apple credentials live in local private keychains and in the repository secrets
that [Releasing](../development/RELEASING.md#required-configuration) lists. The
job that builds the app never holds them.

### 2.1 One-time setup

1. Enroll in the Apple Developer Program at <https://developer.apple.com/programs/enroll/>.
2. In Keychain Access, request and download the **Developer ID Application**
   certificate (do **not** use "Mac App Distribution"; that's MAS-specific).
3. Export the cert + private key as a `.p12` with a password. Note the password.
4. Provision an App Store Connect API key at
   <https://appstoreconnect.apple.com/access/api>. Store it only in a
   password manager and the repository secrets.
5. Note the Team ID from <https://developer.apple.com/account>.

Local Apple ID notarization uses a stored `notarytool` profile. Run
`xcrun notarytool store-credentials hypercolor-notary`, then enter the Apple ID,
Team ID, and app-specific password at the secure prompts. Never pass the
password to `notarytool submit`.

### 2.2 Release inputs

The signing job provides the signing identity, team identifier, certificate
material, and a private App Store Connect API-key file to
`scripts/sign-macos-artifacts.sh`. The API key must be a non-symlink regular
file with mode `0400` or `0600`.

The signing actor imports PKCS#12 and ephemeral-keychain passwords through a
bounded stdin frame into Security.framework. Neither password enters a process
argument. Raw Apple ID passwords are rejected. Interactive local signing may
use a stored `notarytool` keychain profile.

### 2.3 CI validation

On tags and full dispatches, `build-native-app` builds the macOS app bundle
with `--no-sign` and uploads it as `unsigned-macos-arm64`, kept for seven days.
`sign-macos` signs and notarizes that payload and verifies every signature
before it uploads the release artifacts. The macOS lane also runs the signing
transport regression test without using real credentials.

---

## 3. Local Signed Build

Once the cert is in your local keychain (System keychain → "My Certificates"):

```bash
export APPLE_SIGNING_IDENTITY="Developer ID Application: <team name> (TEAMID)"
export APPLE_TEAM_ID="TEAMID"
export APPLE_API_KEY_ID="KEYID"
export APPLE_API_ISSUER="issuer-uuid"
export APPLE_API_KEY_PATH="/private/path/AuthKey_KEYID.p8"
just mac-installer --notarize
```

To use the stored local profile instead, set
`APPLE_NOTARY_KEYCHAIN_PROFILE=hypercolor-notary` and omit the three API-key
variables.

The script auto-detects which env vars are present and only invokes notary when
asked. Unsigned local builds remain a one-liner for dev iteration:

```bash
just mac-installer --profile preview --skip-ui --skip-effects
```

---

## 4. Verification

After a signed + notarized build, validate the resulting DMG on a clean Mac
that has never seen the developer keychain:

```bash
# Ticket should be stapled to the DMG itself
xcrun stapler validate Hypercolor-*-arm64.dmg

# Gatekeeper policy assessment
spctl --assess --type install --verbose Hypercolor-*-arm64.dmg

# Inspect the bundle once mounted
codesign --verify --deep --strict --verbose=2 "/Volumes/Hypercolor/Hypercolor.app"
```

A successful run prints `the validate action worked!`, `accepted`, and
`valid on disk` respectively. If `spctl` reports `rejected (rejected source=no
usable signature)` or notary returns `Invalid`, fetch the log with
`xcrun notarytool log <submission-id> --keychain-profile hypercolor-notary`
and read the JSON for the offending file (typically a sidecar binary that needs
hardened-runtime entitlements applied via `codesign --deep`).

---

## 5. Cask Publication

`update-homebrew` renders `packaging/homebrew/hypercolor-app.rb` with the digest
of the notarized DMG and pushes it to the tap once `attach-macos` has added that
DMG to the release. `brew install --cask` reads the published URL, downloads
the notarized DMG, and preserves the stapled ticket through Homebrew's mount-and-copy flow.

---

## 6. Deferred (v1.1+)

These items are explicitly out of scope for the v1 launch per
[`46-cross-platform-packaging.md` §14](../design/46-cross-platform-packaging.md#14-phasing):

- Universal2 binary (single DMG running on both arches). Per-arch is the
  shipped path; universal2 is reachable later via
  `cargo tauri build --target universal-apple-darwin` once it earns the build
  time.
- In-app self-update. The OSS build is intentionally self-update-free.
- DMG background image. Layout positions are already configured in
  `tauri.conf.json`; adding `packaging/icons/dmg-background.png` and wiring it
  through `bundle.macOS.dmg.background` lands as a polish pass.
- Mac App Store companion. Sandboxed `device.usb` access for arbitrary RGB
  hardware is the architectural blocker.

---

## 7. Quick Reference

| Trigger | Command |
|---|---|
| Regenerate icons after editing SVG | `just mac-icons` |
| Build unsigned `.app` for local testing | `just mac-installer --profile preview` |
| Build signed + notarized DMG locally | `just mac-installer --notarize` (env vars required) |
| Check prerequisites only | `just mac-installer --check-only` |
| Validate a notarized DMG | `xcrun stapler validate <dmg>` |
| Read notary failure log | `xcrun notarytool log <id> --keychain-profile hypercolor-notary` |

---

*End of spec.*
