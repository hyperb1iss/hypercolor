# hypercolor-driver-builtin

*Compile-time driver bundle that wires all built-in drivers into one registry for the daemon.*

This crate is the wiring harness between the daemon and the individual driver
crates. The daemon calls `build_driver_module_registry` to get a fully populated
`DriverModuleRegistry` containing every driver compiled in. Feature flags gate
each driver independently, keeping unused drivers out of the binary. This
indirection means the daemon never imports driver crates directly and stays free
of per-driver branching.

Standalone drivers come from one table, `BUILTIN_DRIVERS` in `src/lib.rs`. Local
hardware comes in twice: `src/transport.rs` registers the USB and SMBus transports
(and ROLI Blocks on Unix), and `src/hal.rs` turns every HAL driver family into a
catalog module.

## Adding a Driver

Add a Cargo feature for the crate, put it in the `network` or `serial` group, and add
one row to `BUILTIN_DRIVERS`. Registration and config seeding both read that table.
The browser suite's `e2e/harness/browser-config.toml` also needs a disabled
`[drivers.<id>]` entry; a daemon startup test fails until it has one.

## Position in the Workspace

- Depends on: `hypercolor-core`, `hypercolor-driver-api`,
  `hypercolor-driver-support`, `hypercolor-network`, `hypercolor-types`,
  `anyhow`, `async-trait`; and, each behind its feature, `hypercolor-hal` and
  every standalone driver crate
- Consumed by: `hypercolor-daemon`
- Defines no driver logic itself; all logic lives in the individual driver crates

## Key Public Surface

- `build_driver_module_registry(config, credential_store, usb_protocol_configs, unclaimed_devices)`:
  constructs and returns the populated registry. The last two parameters exist only
  with the `hal` feature on, which it is by default
- `register_driver_modules(registry, ...)`: the same parameters, registering into an
  existing registry
- `normalize_driver_config_entries(config)`: ensures every compiled-in driver has
  a matching config entry in the daemon's configuration

## Cargo Features

| Feature | Default | What it enables |
|---|---|---|
| `hal` | yes | USB, SMBus, and Blocks transports plus the HAL catalog modules |
| `network` | yes | Every network driver: `govee`, `hue`, `lifx`, `nanoleaf`, `openrgb`, `pixel`, `twinkly`, `wiz`, `wled`, `yeelight` |
| `serial` | yes | Serial drivers: `adalight` |

Each driver name above is also a feature of its own. `openrgb` is compiled in by
default and stays off until the user enables it.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
