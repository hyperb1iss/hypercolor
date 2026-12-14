# Security Policy

## Supported Versions

Hypercolor is pre-1.0. Security fixes land on the latest release line only.

| Version | Supported |
| ------- | --------- |
| 0.3.x   | yes       |
| < 0.3   | no        |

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

Two supported settings lift that requirement, and either one exposes an unauthenticated control
API to whoever can reach the bound address:

- `network.access_mode = "lan_trusted"` drops the API key requirement unconditionally.
- `network.allow_unauthenticated_remote_access = true` drops it under the `local_only` and
  `custom` access modes.

Anyone who reaches the daemon under either setting gets full control of devices, scenes, and
effects, so treat both as a deliberate trust decision about the surrounding network.

The primary attack surface includes:

- **REST API / WebSocket / MCP** on localhost by default (`:9420`)
- **USB/HID communication** with connected devices
- **HTML effects** rendered via embedded Servo

We take all reports seriously, but local-only attack vectors may be prioritized differently
than remotely exploitable ones.

## Release verification

Start with a Hypercolor checkout you have already authenticated, Python 3 and
OpenSSL 3.5 or newer on PATH. The installer and `scripts/release-trust.py`
are part of the trust boundary. An administrator can provision the ML-DSA-65
SubjectPublicKeyInfo public key at `/etc/hypercolor/release-ml-dsa-65.pem`
or point `HYPERCOLOR_RELEASE_PUBLIC_KEY` to a trusted PEM file. The checkout
carries the approved key at `packaging/keys/release-ml-dsa-65.pem`.
Compare its [SHA-256 fingerprint](https://hypercolor.lighting/keys/hypercolor-oss-release-ml-dsa-65.txt)
before use. Keep the trust material outside the download directory.

For a direct Windows installer, Debian package, macOS disk image or binary
archive, download the file and its matching `.mldsa65` from the release.
Verify both against the tag you intended to install before opening the file.

```sh
python3 scripts/release-trust.py verify vX.Y.Z /path/to/downloaded-file
```

A successful check prints the authenticated SHA-256 digest and exits zero.
For raw installs, `bash scripts/install-release.sh --version vX.Y.Z` verifies
both the archive and the tagged verifier before executing either. Supplying a
tag also pins the version. Automatic selection trusts GitHub to identify the
latest tag and cannot detect replay of an older signed release.

Releases through v0.10.0 originally shipped without signatures. The v0.10.0
archives, Windows installer and tagged verifier have frozen digests in this
checkout. A configured key always requires a signature for user installs,
including explicit historical versions. With no public key
configured, the default installer accepts only the newest stable tag already
frozen in `packaging/release-digests.tsv` (v0.10.0). It rejects an older
latest response or an unknown release. An explicit historical version uses
the archive and verifier digests for that tag. These pins come from the published
GitHub release asset records and the verifier in the corresponding Git tag.
The transactional bootstrap supports v0.4.0 and later. Windows upgrade tests
use frozen digests for pre-signature fixture installers. Existing
installations can upgrade through their original package manager.

### Release signing

A release maintainer must provision an approved ML-DSA-65 key pair before
the first signed release. Commit only the authenticated public PEM to
`packaging/keys/release-ml-dsa-65.pem` and publish its SPKI fingerprint
through a separate trusted channel. Store the matching PKCS#8 private PEM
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
