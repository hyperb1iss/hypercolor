+++
title = "Contributing"
description = "Set up a checkout, run the right checks for what you changed, and find the rules this repository holds code to."
weight = 90
sort_by = "weight"
template = "section.html"
+++

Hypercolor is open source under Apache-2.0. Bug fixes, device drivers, effects, and documentation are all welcome. This page gets a checkout running, tells you what to run before you open a pull request, and lists the rules reviewers hold code to.

## In this section

- [Adding an effect](@/contributing/adding-an-effect.md): the easiest way in, and no Rust required
- [Adding a HAL driver](@/contributing/adding-a-driver.md): USB, HID, SMBus, and serial devices
- [Adding a network driver](@/contributing/adding-a-network-driver.md): lights that Hypercolor reaches over your network
- [Debugging](@/contributing/debugging.md): logs, frame timing, and what to look at when your build misbehaves

## Development setup

```bash
git clone https://github.com/hyperb1iss/hypercolor.git
cd hypercolor

# System libraries, the Rust toolchain, Bun, and the web UI's packages
just setup

# Every check for the Rust workspace
just verify
```

You need [just](https://github.com/casey/just) first. The [setup guide](https://github.com/hyperb1iss/hypercolor/blob/main/docs/development/DEV_SETUP.md) covers what each operating system needs, macOS signing, and installing things by hand. The first build compiles Servo, a browser engine, so it takes a while.

`just` with no arguments lists every recipe.

### Run it

| Command | What it starts |
|---|---|
| `just daemon` | The daemon on `:9420`, with debug logging |
| `just dev` | The daemon and the web UI's dev server together |
| `just ui-dev` | The web UI's dev server on `:9430`, using the daemon on `:9420` |
| `just tui` | The terminal UI. Starts a daemon if none is running |
| `just app` | The desktop app. On Windows, start `just daemon` first |
| `just cli` | The `hypercolor` command |
| `just sdk-dev` | A rebuild of the SDK packages whenever you save |

The daemon drives real lights as soon as it starts, and only one runs at a time. If Hypercolor is already installed on this machine, stop it first.

A fresh checkout has no effects and no built web UI. `just dev` builds the effects for you. With `just daemon`, run `just effects-build` first, and `just ui-build` if you want the web UI on `:9420` instead of the dev server.

The daemon recipes use the `preview` build profile, which is close to release speed and much faster to compile. `just build` makes a debug build and `just release` a full one.

`just dev` prints a `[dev] protected controls:` link. Audio, input, and screen capture settings only change for a session that holds a control credential, and the link carries one. The page forgets it when you reload, so open the link again. To keep the same link across restarts, set `HYPERCOLOR_PROTECTED_CONTROL_CREDENTIAL` to `hc_pc_` followed by 64 hex digits. [Auth and security](@/api/auth-and-security.md) explains the credential.

[See what your build draws](https://github.com/hyperb1iss/hypercolor/blob/main/docs/development/LIVE_PREVIEW.md) covers looking at the UI, an effect, or a display face as you work.

## Which checks to run

`just verify` is the check for Rust changes, and it has to pass before you commit. It runs formatting, Clippy, the tests, and several project rules: no private product or company details, no advertised API routes that were removed, no new platform code in shared crates, and no test that reaches the machine it runs on. The `verify` line in the `justfile` is the exact list.

It does not cover everything. Run what matches your change as well:

| You changed | Run | Why `just verify` is not enough |
|---|---|---|
| The web UI (`crates/hypercolor-ui`) | `just ui-test` and `just ui-build` | The crate is outside the Cargo workspace. Only its formatting is checked |
| The SDK or a bundled effect | `just sdk-lint`, `just sdk-check`, `just sdk-build`, and `just effects-build` | It runs no TypeScript, and the effect build does not check types |
| The Python client | `just python-verify` | It runs no Python |
| A REST type or route | `just rest-reference-check` and `just python-generate-check` | Both the reference pages and the Python client are generated |
| The WebSocket protocol | `just ws-manifest-check` and `just python-ws-protocol-check` | The manifest and its Python copy are generated |
| `data/drivers/vendors/` | `just compat-check` | The compatibility matrix is generated |
| Documentation | `just docs-build` | It only looks for removed routes |
| Dependencies | `just deny` | It does not check licenses or advisories |
| Several of these at once | `just e2e-build` then `just e2e` | Nothing else runs the daemon, the CLI, and the web UI together |

When a generated file is out of date, regenerate it instead of editing it: `just rest-reference`, `just python-generate`, `just ws-manifest`, `just python-ws-protocol-generate`, or `just compat`. Never edit `effects/hypercolor/`, which is build output.

While you iterate, `just check` type-checks the workspace, `just test-crate NAME` tests one crate, and `just test-one PATTERN` runs tests whose function name matches. A pattern that matches nothing also passes, so check that something ran.

## Code conventions

### Rust

- **Edition 2024**, Rust 1.95 or later.
- **Clippy pedantic** enforced at deny level. See `Cargo.toml` for the explicit allow-list.
- **`unsafe` is forbidden** across the workspace. The exceptions are the crates that make operating system, GPU, or codec calls. Each has been audited, and has to explain every `unsafe` block in a safety comment. `rg -l 'unsafe_code' crates/*/Cargo.toml` lists them. If your change needs `unsafe`, it belongs in one of those.
- **`unwrap()` is forbidden.** Use `?`, `.ok()`, `expect("clear reason")`, or handle the error explicitly.
- **`thiserror`** for library error types; **`anyhow`** for application (binary) errors.
- **`tracing`** for all logging. Never `println!` in library code.
- **Serde** defaults: `#[serde(rename_all = "snake_case")]` on enums, `#[serde(default)]` for backwards-compatible deserialization.

### Tests

Integration tests and anything that covers a public API go in the crate's `tests/` directory, in a file named `{feature}_tests.rs`. A small test of something private may sit beside the code in a `#[cfg(test)]` module.

Every public type and function needs coverage. A new feature comes with a test, and a bug fix comes with one that fails without the fix.

Tests never reach the machine they run on. A daemon under test gets `HostPorts::isolated`, which has no hardware, no audio device, and its own directories. `just test-hermeticity-check` fails a test that asks for the real ones.

### Comments

Comment on the why, when it is not obvious: a hidden constraint, an invariant, a workaround that would surprise someone. Names should carry the what. Leave out the task you are working on and who asked for it, because that belongs in the commit message.

## Commit conventions

Use [Conventional Commits](https://www.conventionalcommits.org/), and give every commit a body:

```
feat(hal): add a driver for the Example RGB hub

The hub takes one report per channel and needs a commit report after
the last one, or it keeps showing the previous frame. The driver sends
the commit only when a color changed, which keeps the idle hub quiet.
```

- The scope is a crate name without `hypercolor-`, so `hypercolor-driver-hue` is `driver-hue`. Use `sdk`, `docs`, or `data` for changes outside a crate.
- The subject is imperative, at most 76 characters, with no period at the end.
- The body is plain text wrapped at 76 characters. Say why, not what.

## Crate boundaries

`AGENTS.md` at the root of the repository describes every crate and draws the dependency graph. These rules keep it from turning into a circle:

- **`hypercolor-color`** and **`hypercolor-types`** sit at the bottom. A type that more than one crate needs goes in `hypercolor-types`.
- **`hypercolor-hal`** never depends on `hypercolor-core`.
- **Network drivers** depend on `hypercolor-driver-api` and `hypercolor-driver-support`, never on `hypercolor-core`.
- **`hypercolor-daemon`** is the top. No other crate builds on it.
- **Operating system calls** go in a platform crate, such as `hypercolor-linux-input`, that compiles everywhere and does nothing on the other systems. Shared crates carry what it reports as plain data.

## Agent skills 🔮

If you work with a coding agent, the repository teaches it what it cannot guess. `AGENTS.md` holds the rules, and `.agents/skills/` holds one guide per subject:

| Skill | What it is for |
|---|---|
| `running-hypercolor` | Running a build safely beside an installed one, choosing checks, screenshots, logs |
| `protocol-research` | Finding or capturing a device's protocol and writing it down |
| `hal-driver-development` | Drivers for USB, HID, SMBus, and serial devices |
| `network-driver-development` | Drivers for lights on your network |
| `rgb-effect-design` | Effects that look good on LEDs, with the SDK |
| `native-effect-authoring` | Effects written in Rust |
| `daemon-development` | The daemon, its APIs, and the render pipeline |
| `leptos-ui-development` | The web UI |

`.agents/agents/` has agents to hand work to. `driver-porter` takes a device from research to tests, and `effect-reviewer` checks an effect against LED hardware.

The skills in `crates/hypercolor-skills/guides/` are for people using Hypercolor, and are built into it. [Agents and MCP](@/agents/_index.md) covers those.

You are responsible for what an agent writes. Read the diff, and say in the pull request what you tested on real hardware.

## Specs and design docs

Before you change a module in any depth, look for its spec in `docs/specs/`. A spec records decisions and edge cases that the code does not explain. Broader designs are in `docs/design/`, and plans that no longer apply are in `docs/archive/`.

A new driver, protocol, or subsystem starts with a spec. Take the next free number, name it `docs/specs/NN-short-name.md`, and cover:

1. **The problem.** What this solves, in a paragraph or two. Reviewers have to agree on it first.
2. **The scope.** What is in, and what is deliberately out.
3. **The design.** Types, traits, and API surface, as real Rust signatures where you can.
4. **The wire format**, for a driver. Every byte, with its offset, size, and order. A mistake here only shows up on hardware.
5. **The plan.** Steps that each compile and pass on their own.
6. **Open questions.** What still needs a decision.

A wire format table looks like this:

```
Offset  Size  Field
0       1     report_id  (always 0x00)
1       1     command    (0x0b = set lighting)
2       1     channel    (0 = head, 1 = logo)
3       3*N   rgb_data   (R G B per LED)
```

`docs/specs/93-wiz-driver.md` is a good example to follow. Get the spec reviewed, then build against it.

## Pull requests

1. Branch from `main`, and keep the change to one thing.
2. Run the checks that cover it.
3. Describe what changed and why, and link the spec if there is one. For a driver, say which device you tested, or that you did not have one.
4. Answer review comments with new commits. Do not squash until a maintainer asks.

[CONTRIBUTING.md](https://github.com/hyperb1iss/hypercolor/blob/main/CONTRIBUTING.md) covers reporting bugs, licensing, and security issues.
