# Contributing to Hypercolor

Thank you for your interest in Hypercolor! We welcome contributions of all kinds: new device
drivers, effects, UI improvements, documentation, bug reports, and ideas.

## Getting Started

```bash
# Clone and build
git clone https://github.com/hyperb1iss/hypercolor.git
cd hypercolor
just verify        # every gate for the Rust workspace: run this after every change
```

**Requirements:**

- Rust 1.95+ (edition 2024; `rust-toolchain.toml` pins 1.99.1 via rustup, and
  1.95 is the minimum supported version)
- [just](https://github.com/casey/just) command runner
- [Bun](https://bun.sh/) for the effect SDK
- Linux, Windows, and macOS are all supported; Linux additionally integrates
  udev rules and systemd user services

Platform-specific setup (system libraries, udev rules, the macOS dev
signing certificate, Windows hardware support) lives in
[docs/development/DEV_SETUP.md](docs/development/DEV_SETUP.md).

## What to Work On

**Effects** are the easiest way to contribute. The SDK makes it straightforward to create something
beautiful without touching Rust. See the [effects documentation](docs/content/effects/_index.md) for
the authoring paths, setup, dev workflow, and API references.

**Device drivers** are where we need the most help. If you own RGB hardware that Hypercolor
doesn't support yet, you're in a unique position to contribute. Start with
[adding a driver](docs/content/contributing/adding-a-driver.md) for USB, HID, SMBus and serial
hardware, or [adding a network driver](docs/content/contributing/adding-a-network-driver.md) for
lights on your network.

**Bug fixes and improvements** are always welcome. Check the issue tracker for things tagged
`good first issue`.

**Working with a coding agent?** The repository carries what it needs. [AGENTS.md](AGENTS.md) holds
the project rules, and `.agents/skills/` teaches the parts an agent cannot guess: researching a
protocol, writing USB and network drivers, designing effects for LEDs, working on the daemon and
the web UI, and running and checking Hypercolor locally. You are responsible for what it writes,
so review the diff and say in the PR what you tested on real hardware.

## Development Workflow

```bash
just verify          # Every gate for the Rust workspace
just check           # Quick type-check
just test            # Run tests only
just test-crate hypercolor-hal   # Test a specific crate
just daemon          # Run the daemon locally
just ui-dev          # Leptos UI dev server
just sdk-dev         # SDK dev server with HMR
```

### Verification Gates

`just verify` is the baseline for Rust changes. It formats, lints and tests the workspace, and
runs the project's own checks. The `verify` line in the `justfile` lists them in order. The ones
whose names do not explain themselves:

- `oss-boundary-check-strict` keeps commercial-only markers out of the open-source tree.
- `api-doc-route-check` fails when current documentation advertises a retired API route.
- `macos-gpu-only-check` keeps macOS screen capture on the native GPU path.
- `platform-cfg-budget-check` counts files in `core` and the daemon that branch on the operating
  system. New platform code belongs in a platform crate, so the budget only goes down.
- `test-hermeticity-check` fails a test that could reach the machine it runs on.
- `build-wrapper-test` and `cargo-gc-test` cover the build wrapper and the target cleaner.
- `alloc-contracts` runs the allocation-counter tests on one thread.

Some areas live outside that workspace or generate checked-in artifacts, so run
the matching gate before you open a PR:

- **Rust crates:** `just verify`; add `just deny` when dependencies change.
- **Web UI:** `just ui-test` and `just ui-build`.
- **SDK and built-in effects:** `just sdk-lint`, `just sdk-check`, `just sdk-build`;
  add `just effects-build` when bundled effects change.
- **Python client:** `just python-verify`; add `just python-generate-check` when the
  OpenAPI schema or generated client changes.
- **Hardware compatibility data:** `just compat-check`. Run `just compat` first if
  you touched `data/drivers/vendors/*.toml`.
- **REST API:** `just rest-reference` regenerates the reference pages, and
  `just rest-reference-check` fails when they no longer match the daemon.
- **Docs:** `just docs-build`; add `cd docs && zola check` for link/content changes,
  and `just prettier-check` for prose-heavy changes. Don't write down how many effects,
  drivers or tools there are. The number is wrong by the next release, so link the list.
- **Packaging and release scripts:** syntax-check the launch scripts with
  `bash -n scripts/setup.sh scripts/install.sh scripts/dist.sh scripts/install-release.sh scripts/get-hypercolor.sh scripts/uninstall.sh`;
  run the relevant `--help` command for any script you touched.
- **End-to-end stack:** `just e2e-build` verifies the normal Servo stack without
  starting browsers. `just e2e-build-cpu` is only a CPU smoke-stack build.
  `just e2e` starts the local daemon and browser harness; call that out in the
  PR notes and treat the Servo path as the integration gate.

## Code Standards

- **No routine `unsafe` code.** It is forbidden by default. Platform interop crates
  that opt out must document the boundary and keep it reviewed.
- **No `unwrap()`.** Use `?`, `.ok()`, or `expect("reason")`.
- **Clippy pedantic** is enforced at deny level. Run `just lint` before submitting.
- **Tests:** integration and public-API coverage lives in `tests/` directories,
  named `{feature}_tests.rs`. Small private-internals unit tests may use
  `#[cfg(test)]` modules; avoid large inline test bodies.
- **Conventional commits**: `feat(scope):`, `fix(scope):`, `refactor(scope):`, etc.
- **Emoji in docs/UI**: expressive, not excessive. Prefer 💜 🔮 ⚡ 💎 🌈 🌊 🎯.
  Avoid 🚀 ✨ 💯. One per heading max, never in body text.

## Submitting Changes

1. Fork the repository and create your branch from `main`.
2. Write your code, add tests, and run the verification gates for the files you
   touched.
3. Write a clear PR description explaining what changed and why.
4. If you're adding a new device driver, note whether you tested on real hardware.

## Driver Contributions

Writing a driver usually means:

1. Researching the device's protocol and writing down what each byte means
2. Implementing it: the `Protocol` trait in `hypercolor-hal` for wired hardware, or a
   `hypercolor-driver-*` crate on the driver API for network lights
3. Registering the device so Hypercolor can detect it, with a vendor entry in
   `data/drivers/vendors/` and, for USB on Linux, a udev rule for its lighting interface
4. Writing encoding tests, plus an emulator and the shared conformance suite for network drivers

If you have the hardware but aren't sure where to start, open an issue and we'll help you
figure out the protocol.

**Testing on real hardware matters.** We mark PRs with whether they've been validated on actual
devices. If you can test, please do. If you can't, say so, and someone else may be able to help.

## Reporting Issues

- **Bugs:** Include your OS, Rust version, device model, and steps to reproduce.
- **Feature requests:** Describe the use case, not just the feature.
- **Security vulnerabilities:** See [`SECURITY.md`](SECURITY.md) for responsible disclosure.

## Code of Conduct

This project follows our [Code of Conduct](CODE_OF_CONDUCT.md). Be kind, be respectful, build
cool stuff together.

## License

By contributing, you agree that your contributions will be licensed under Apache-2.0, the same
license as the project. Inbound = outbound: there is **no Contributor License Agreement** and you
keep your copyright. By submitting a pull request you represent that you have the right to submit
the contribution under these terms, consistent with the
[Developer Certificate of Origin](https://developercertificate.org/).
