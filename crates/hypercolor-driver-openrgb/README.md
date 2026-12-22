# hypercolor-driver-openrgb

*OpenRGB bridge driver for Hypercolor: a fallback for hardware the native drivers do not cover.*

This driver connects to an OpenRGB SDK server over TCP and presents its controllers as
Hypercolor devices. It is opt-in: `ownership.mode` starts as `disabled`, and until the
user changes it nothing is exposed. The driver never installs, launches, or bundles
OpenRGB. Finding the binary, running a headless server, and splitting detectors between
the two programs belong to `hypercolor-openrgb-host`.

## Position in the Workspace

- Depends on: `hypercolor-driver-api`, `hypercolor-driver-support`,
  `hypercolor-openrgb-sdk`, `hypercolor-types`, `anyhow`, `async-trait`, `serde`,
  `serde_json`, `tokio`, `tracing`
- Consumed by: `hypercolor-driver-builtin` (via the `openrgb` feature)

## Rules This Driver Enforces

- **Two programs must not write one device.** In `detector_partitioned` mode only the
  configured detector classes are exposed, and the user has to confirm the split with
  `detector_partition_confirmed`.
- **Loopback only by default.** The SDK has no authentication, so an endpoint that is not
  loopback is refused unless `allow_insecure_remote` is set.
- **Identity has a confidence.** OpenRGB often reports no serial or location.
  `identity_confidence` grades each controller, and low-confidence ones stay hidden
  unless the user allows them.
- **Nothing is saved to the device.** `SAVEMODE` is never sent, and zones are resized only
  to sizes the user approved in `zone_sizes`.
- **Leaving is a choice.** `OpenRgbTeardownPolicy` decides whether a disconnect restores
  the previous mode, writes black, or leaves the last frame.

The design is in `docs/specs/68-openrgb-fallback-bridge.md` and
`docs/specs/81-openrgb-fallback-productization.md`.

## Testing

`just test-crate hypercolor-driver-openrgb` runs against a fake SDK server on loopback. No
OpenRGB install is needed.

## Cargo Features

None.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
