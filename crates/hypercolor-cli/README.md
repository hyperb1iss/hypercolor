# hypercolor

*The `hypercolor` command line, and the library that extends it.*

This crate (package `hypercolor`, in `crates/hypercolor-cli`) builds the `hypercolor`
binary. It never drives hardware itself: every lighting command talks to a running daemon
over REST (`localhost:9420` unless a flag, an environment variable, or a `cli.toml` profile
says otherwise) and prints a styled table, plain text, or JSON.

`hypercolor --help` lists the commands, and `docs/content/api/cli.md` is the full reference.

## Position in the Workspace

- Depends on: `hypercolor-types` and `hypercolor-color` for shared vocabulary,
  `hypercolor-skills` for the guides that `hypercolor skill` prints,
  `hypercolor-core` and `hypercolor-platform-fs` for config paths, `hypercolor-install` for
  the hidden installer commands, `hypercolor-openrgb-host` for `hypercolor openrgb`,
  `hypercolor-tui` behind the `tui` feature, and `hypercolor-macos-owner` on macOS for
  `service choose-owner`
- Consumed by: no other workspace crate. Downstream binaries can depend on the
  `hypercolor_cli` library

## Two Halves

- **The binary** (`src/main.rs`) is three lines that call `hypercolor_cli::run()`.
- **The library** is named `hypercolor_cli`, not `hypercolor`. `run_with_extensions` takes
  `CliExtension` implementations; a command clap does not know is offered to them by name
  before the CLI reports it as unknown.

The same executable also plays roles that never appear in `--help`: the macOS bundle launcher,
`__install-release` and `__uninstall-release` (what the installers run), and the process that
owns an OpenRGB server the CLI started. The first three are matched before the main clap
parser sees the arguments, so keep that order in `run_with_extensions`.

## Where Things Live

| Path | Responsibility |
|---|---|
| `src/lib.rs` | Global flags, the `Commands` enum, extension dispatch |
| `src/commands/` | One module per command: clap arguments plus an `execute` function |
| `src/client.rs` | `DaemonClient`: REST and WebSocket calls, bearer auth |
| `src/config/` | `cli.toml` profiles and connection precedence |
| `src/output/` | Tables, JSON, and theme colors through `opaline` |
| `src/install_command/`, `src/windows_install.rs` | The hidden installer commands |

Request and response types come from `hypercolor_types::api`; do not mirror them here.
`--json` output and exit codes are covered by the stability promise in
`docs/content/api/stability.md`, so change them additively.

## Usage

```bash
hypercolor status --watch
hypercolor effects list
hypercolor effects activate rainbow
hypercolor zones list
hypercolor brightness set 80
hypercolor scenes snapshot "movie night"
hypercolor completions zsh
```

From a checkout, `just cli status` runs the same thing.

## Cargo Features

| Feature | Default | Description |
|---|---|---|
| `tui` | yes | Embeds `hypercolor-tui` as `hypercolor tui` |
| `managed-update` | no | The Windows installer registers the update service. `scripts/build-windows-installer.ps1` turns it on; the release workflow does not |

## Testing

`just test-crate hypercolor`. The installer suites simulate the service manager and keep
everything else real: stores, locks, journals, and release units in temporary directories. The
Linux platform and transaction suites run on any Unix machine; the macOS ones need macOS.
`just linux-guest-proof all` runs the real Linux installer inside a container with systemd.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
