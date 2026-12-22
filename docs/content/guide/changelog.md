+++
title = "Changelog & versions"
description = "Find release notes, check which version you have, learn what a version bump can change, and see where each release is published and how it is signed."
weight = 170
+++

Release notes live with the releases, not on this page:

- [GitHub Releases](https://github.com/hyperb1iss/hypercolor/releases) has the notes for every version, next to its downloads.
- [`CHANGELOG.md`](https://github.com/hyperb1iss/hypercolor/blob/main/CHANGELOG.md) has the full history in one file.

Read the **Breaking Changes** part before you upgrade across a minor version. It says what changes on disk, and what to keep if you want a way back.

## Check your version

```bash
hypercolor --version      # the command line tool
hypercolor server info    # the daemon it is talking to
```

The two can differ, for example when the CLI on one machine talks to a daemon on another. When they do, upgrade the older one.

For scripts, `GET /health` reports the daemon's version as `version`, and `GET /api/v1/system` as `data.identity.version`. The `meta.api_version` field in REST responses is the version of the API contract and does not follow the release number.

## What a version number means

Hypercolor uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html): `MAJOR.MINOR.PATCH`. It has not reached 1.0 yet, so:

- **A minor release** (`0.10` to `0.11`) can change the REST API, the files the daemon stores, or the effect SDK. The notes list every breaking change.
- **A patch release** (`0.11.0` to `0.11.1`) only fixes bugs and security problems.

From 1.0.0 on, breaking changes wait for a major release. [Stability & versioning](@/api/stability.md) lists the interfaces that promise covers, and how long old config files and backups keep loading.

## Where releases are published

| Channel | What ships there |
|---|---|
| [GitHub Releases](https://github.com/hyperb1iss/hypercolor/releases) | Linux tarballs and `.deb` packages, the Windows installer, macOS disk images and tarballs for Apple silicon, checksums, and signatures |
| Homebrew | `hyperb1iss/tap/hypercolor` (CLI and daemon) and the `hyperb1iss/tap/hypercolor-app` cask (desktop app) |
| AUR | `hypercolor-bin` |
| Nix | A flake in the repository, with a NixOS module |
| [Container registry](https://github.com/hyperb1iss/hypercolor/pkgs/container/hypercolor) | The Docker image, `ghcr.io/hyperb1iss/hypercolor` |
| npm | The [`hypercolor`](https://www.npmjs.com/package/hypercolor) effect SDK and [`create-hypercolor`](https://www.npmjs.com/package/create-hypercolor) |
| PyPI | The [`hypercolor`](https://pypi.org/project/hypercolor/) Python client |

Prereleases have a suffix such as `-rc.1`. They go to GitHub Releases, npm, and the container registry, never to Homebrew, the AUR, Nix, or PyPI. There is no nightly channel; [build from source](@/guide/installation.md) if you want unreleased work.

## How releases are signed

From 0.11.0 on, every release file has a `.mldsa65` file beside it. That is an ML-DSA-65 signature, which ties the file to its version, name, and contents. The [release verification steps](https://github.com/hyperb1iss/hypercolor/blob/main/SECURITY.md#release-verification) show how to check one before you install.

Your operating system looks for its own kind of signature:

- **macOS** downloads are signed with an Apple Developer ID and notarized.
- **The Windows installer has no Authenticode signature** in 0.11.0, so Windows cannot name its publisher and may warn you when you run it. Check its `.mldsa65` signature to confirm the download is genuine.
