# hypercolor-windows-pawnio

*SMBus access on Windows via the PawnIO kernel driver.*

Linux exposes SMBus controllers through `/dev/i2c-*` (the `i2cdev` crate).
Windows has no equivalent user-space API: reaching SMBus registers takes a
kernel driver. This crate wraps
[namazso/PawnIO](https://github.com/namazso/PawnIO), a third-party kernel
driver and user-space runtime that exposes SMBus through loadable `.bin`
module blobs (one per controller family: `SmbusI801`, `SmbusPIIX4`,
`SmbusNCT6793`). The crate handles runtime DLL loading (`PawnIOLib.dll`),
module blob loading and IOCTL dispatch, bus enumeration, and a global
cross-process SMBus mutex (`Global\Access_SMBUS.HTP.Method`).

Because direct PawnIO access requires elevated privileges or specific device
ACLs, the crate also ships a Windows Service binary
(`hypercolor-smbus-service`) that acts as a local broker. Non-elevated
Hypercolor processes connect via a named pipe rather than calling PawnIO
directly. The `HYPERCOLOR_PAWNIO_DIRECT=1` environment variable forces direct
mode when needed.

**Platform scope.** This crate compiles on all platforms. On non-Windows
targets, stub types and functions are defined inline in `lib.rs`, each
returning `PawnIoError::UnsupportedPlatform`. This keeps `hypercolor-hal`'s
build clean on Linux without requiring feature flags.

**Safety.** `unsafe_code = "allow"` is set for this crate due to raw DLL and
IOCTL FFI. `undocumented_unsafe_blocks = "deny"` and `unwrap_used = "deny"`
are both set as compensating controls.

## Workspace position

**Depends on:** `libloading`, `thiserror`, `tracing`; Windows-only:
`hypercolor-platform-fs`, `anyhow`, `serde`, `serde_json`, `tokio`, `tracing-subscriber`, `windows-registry`,
`windows-service`, `windows-sys`.

**Depended on by:** `hypercolor-hal`, `hypercolor-windows-telemetry`, and
`hypercolor-install` (all Windows only, via
`[target.'cfg(target_os = "windows")'.dependencies]`).

**Ships:** `hypercolor-smbus-service`, the Windows Service broker binary.

## Key types and entry points

**Bus enumeration and access**

- `enumerate_smbus_buses() -> PawnIoResult<Vec<WindowsSmBusBusInfo>>`:
  discovers all available PawnIO SMBus buses. Tries the broker first, falls
  back to direct PawnIO.
- `open_smbus_bus(path: &str) -> PawnIoResult<WindowsSmBusBus>`: opens one
  bus by path (`pawnio:{module}` or `pawnio:{module}:{port}`).
- `WindowsSmBusBus`: open bus handle. Methods: `info()`, `smbus_xfer()`,
  `smbus_xfer_batch()`, `probe_quick_write()`, `probe_presence()`. Implements
  `Send + Sync`.
- `WindowsSmBusBusInfo`: bus metadata: path string, module name, optional
  PIIX4 port, PCI identity fields, resolved module path.

**Transfer types**

- `SmBusTransaction`: `Quick`, `Byte`, `ByteData`, `WordData`, `BlockData`.
- `SmBusBatchOperation`: `Transfer { direction, command, transaction }` or
  `Delay { duration }` for batched bus operations.
- `SmBusBlockData`: 32-byte-max block payload wrapper.
- `SmBusDirection`: `Read` / `Write`.

**Service entry point**

- `run_smbus_service() -> anyhow::Result<()>`: Windows Service entry point
  called by the `hypercolor-smbus-service` binary. The broker's IPC protocol
  is internal. As a service it logs to `smbus-broker.log` in
  `%ProgramData%\Hypercolor\logs` (`broker_log_path`), outside the
  immutable release it runs from: the PawnIO runtime and modules it found,
  every state it reports, why it stopped, panics, and the first request
  failure of each kind. It opens that directory through handles that
  refuse links and any component a standard user could change, creating
  what is missing owned by Administrators with a protected DACL.
  `--prepare-log-directory` does only that, for the elevated hardware setup
  to keep its transcript there, and `--remove-machine-directory` removes
  `%ProgramData%\Hypercolor` under the same checks, for the uninstaller.
- `machine_log_directory() -> Option<PathBuf>`: that directory, where the
  broker and the hardware setup keep their logs.
- `prepare_machine_update_directory() -> io::Result<PathBuf>`: the same
  judged open for `%ProgramData%\Hypercolor\update`, where the installer
  keeps the release records.
- `broker_service_status() -> PawnIoResult<BrokerServiceStatus>`: what the
  Service Control Manager reports for `HypercolorSmBus` (state, Win32 and
  service-specific exit codes, start type, executable, log path) plus a
  liveness ping when it runs. `describe_broker_exit` turns the exit codes
  into words; `hypercolor-windows-telemetry` maps the result into the
  neutral report behind the daemon's `devices.smbus_broker` diagnose check.

**Errors**

- `PawnIoError`: covers: installation not found, module not found, load
  failures, HRESULT-mapped call failures, bus I/O errors, invalid input,
  broker unavailable/failure, unsupported platform.

## Feature flags

None.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source
RGB lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
