# hypercolor-windows-telemetry

*What a Windows machine can tell Hypercolor about itself.*

## The Probes

| Function | Answers |
|---|---|
| `motherboard_info()` | Board vendor and model, from WMI. Picks the right SMBus RGB support |
| `running_software()` | Processes and services, so diagnostics can name another RGB program |
| `hardware_broker_report()` | Whether the `HypercolorSmBus` service is installed and healthy |
| `SensorExtras` | Temperatures that the portable sensor library cannot read on Windows |

`SensorExtras` folds its sources into a `SystemSnapshot` in order. A PawnIO reading is
authoritative for the CPU package temperature. LibreHardwareMonitor or OpenHardwareMonitor,
when the user runs one, and then ACPI thermal zones fill what is still missing. None of them
overrides a GPU reading that is already there.

## Boundaries

- Probes report. Deciding that another program is a conflict, or that a broker state is a
  failure, happens in the daemon's diagnostics.
- Every result uses a neutral `hypercolor_types` type. Off Windows the probes return nothing,
  so callers never branch on the platform.

## Position in the Workspace

- Depends on: `hypercolor-types`, and on Windows `hypercolor-windows-pawnio`
- Consumed by: `hypercolor-core` (`input/sensor.rs`, `system/mod.rs`)

## Testing

`just test-crate hypercolor-windows-telemetry` runs the stub contract anywhere. Real readings
need Windows, and CPU temperature through PawnIO also needs the driver installed.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
