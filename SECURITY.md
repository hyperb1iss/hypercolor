# Security Policy

## Supported Versions

Hypercolor is pre-1.0. Security fixes land on the
[latest release](https://github.com/hyperb1iss/hypercolor/releases/latest) only, so
upgrading to it is how you receive them. Older release lines get no backports.

## Reporting a Vulnerability

If you discover a security vulnerability, please report it responsibly through
[GitHub private vulnerability reporting](https://github.com/hyperb1iss/hypercolor/security/advisories/new).
Reports filed there reach the maintainers privately without exposing details in
the public issue tracker.

**What to include:**

- Description of the vulnerability
- Steps to reproduce
- Impact assessment (what can an attacker do?)
- Suggested fix, if you have one

**Response timeline:**

- Acknowledgment within 48 hours
- Initial assessment within 7 days
- Fix or mitigation plan within 30 days for confirmed vulnerabilities

Please do not open public issues for security vulnerabilities. We'll coordinate disclosure
with you once a fix is available.

## Scope

Hypercolor runs as a local daemon communicating with USB/HID devices and a web UI. Out of the
box the daemon binds to `127.0.0.1:9420` with `network.access_mode = "local_only"` and
`network.allow_unauthenticated_remote_access = false`. Under those defaults it refuses to bind a
non-loopback address unless `HYPERCOLOR_API_KEY` is set.

Two supported settings let the daemon listen on the network without an API key:

- `network.access_mode = "lan_trusted"`
- `network.allow_unauthenticated_remote_access = true`, under the `local_only` and `custom`
  access modes

A configured key still counts under both. If `HYPERCOLOR_API_KEY` or `HYPERCOLOR_READ_API_KEY`
is set, every API request from the network has to present one. With no key set, anyone who can
reach the address controls devices, scenes, effects, and every setting that is not protected. The
[protected settings](docs/content/guide/configuration.md#protected-settings), which decide when
audio, the screen, and input are captured, always need a control credential. Treat either setting
as a deliberate trust decision about the surrounding network.

The primary attack surface includes:

- **REST API / WebSocket / MCP** on localhost by default (`:9420`)
- **USB/HID communication** with connected devices
- **HTML effects** rendered via embedded Servo

We take all reports seriously, but local-only attack vectors may be prioritized differently
than remotely exploitable ones.

## Release verification

Every release file from v0.11.0 on ships with a detached ML-DSA-65 signature: a
`.mldsa65` file with the same name beside it. The v0.10.0 archives, Windows installer
and verifier script were signed after that release. Checking one needs Python 3,
OpenSSL 3.5 or newer, and a Hypercolor checkout you trust, because
`scripts/release-trust.py` and the public key both come from it. Ubuntu 24.04
ships OpenSSL 3.0, which cannot check these signatures.

The checkout carries the release key at `packaging/keys/release-ml-dsa-65.pem`.
Compare it with the
[published SHA-256 fingerprint](https://hypercolor.lighting/keys/hypercolor-oss-release-ml-dsa-65.txt)
before you rely on it. An administrator can install a key for the whole machine at
`/etc/hypercolor/release-ml-dsa-65.pem`, and `HYPERCOLOR_RELEASE_PUBLIC_KEY` can
name any other PEM file. The variable wins, then the system key, then the one in the
checkout. Keep whichever you use outside the download directory.

To check a Windows installer, Debian package, macOS disk image or archive, download
the file and its `.mldsa65`, then verify both against the tag you meant to install
before opening the file:

```sh
python3 scripts/release-trust.py verify vX.Y.Z /path/to/downloaded-file
```

A successful check prints the file's SHA-256 digest and exits zero.

`bash scripts/install-release.sh` runs the same check on the archive and on the
release's own verifier script before it runs either. With no arguments it installs the
release GitHub reports as latest, so it cannot detect an older signed release being
replayed as the latest. Pass `--version vX.Y.Z` to pin the release you want.

Releases before v0.10.0 have no signatures. While a release key is present, which is
always the case in a current checkout, the installer refuses to install them. Their
digests are frozen in `packaging/release-digests.tsv` for the release pipeline's
upgrade tests. An existing installation can upgrade through the package manager that
installed it.

### Release signing

Release maintainers hold the ML-DSA-65 key pair. Only the public PEM is
committed, at `packaging/keys/release-ml-dsa-65.pem`, and its SPKI fingerprint is
published through a separate trusted channel. The matching PKCS#8 private PEM lives
in the GitHub `release-signing` environment secret
`HYPERCOLOR_RELEASE_SIGNING_KEY`. Restrict that environment to protected
release tags and authorized maintainers. A missing or mismatched key stops
publication. An existing installation needs a trusted path to a replacement
key during rotation.

Each signature covers these exact ASCII lines with an LF after every line,
including the last. The scheme is pure ML-DSA-65 with an empty context.

```text
hypercolor-release-v1
<tag including the leading v>
<exact release asset filename>
<lowercase SHA-256 of the asset bytes>
```

AUR, Homebrew and Nix publication check the signature before recording an
archive digest in the package recipe. Installation through those channels
also trusts the selected recipe repository. Windows Authenticode and Apple
Developer ID signatures keep their platform-specific roles.

The release also publishes detached signatures for the exact npm tarballs,
Python wheel and source distribution. Download the package without installing
it, place the matching signature beside it and use the same verification
command. For containers, verify `hypercolor-X.Y.Z.oci.txt` and its signature,
then pass the verified `ghcr.io/hyperb1iss/hypercolor@sha256:...` reference
to `docker pull`. Standard registry clients do not perform this extra check.
