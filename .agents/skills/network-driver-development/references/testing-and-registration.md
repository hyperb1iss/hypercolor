# Testing and registration

## Conformance

Every driver runs the same contract from `hypercolor-driver-conformance`. Implement `SessionRig` over
your fake device and call `assert_session_contract(&mut rig)` in `tests/<driver>_session_tests.rs`.
`crates/hypercolor-driver-lifx/tests/lifx_session_tests.rs` is a short complete one.

The rig answers: the backend, the device ID, a frame for a given shade, whether traffic arrived, and
whether the transport is released. Set `TEARDOWN_ANSWERED` and `teardowns` when the device
acknowledges a goodbye. The suite then checks that reconnects work, retained sinks are refused,
generations never overlap, and no task outlives its session. If it fails, fix the session. Do not
loosen the rig.

Helpers for your own tests: `OfferToBackend::offer`, `OfferToSink::offer_to_sink`, `DeliveryLog`,
`assert_written`, `assert_unchanged`, `assert_deferred`, `assert_udp_port_released`.

## Fakes

- Write replies by hand from the protocol documentation. A fake that calls your encoder repeats your
  misreadings.
- Bind to loopback on port 0 and let options carry the port into the scanner and backend.
- Give it switches for the bad cases: silent, slow, wrong ID, oversized reply, 401, connection
  dropped mid-frame.
- If a third-party emulator exists, add an opt-in test beside the fake. LIFX runs one with
  `just lifx-emulator-test`.

## Hermeticity

- `MdnsScope::Loopback` or `None`. Never `MdnsScope::Network` in a test.
- `hypercolor_driver_support::testing::ClosedPort` (feature `testing`) for "nothing listens here".
  Binding a port and dropping it lets another test take it.
- A test that must bind a protocol's fixed port joins a group in `.config/nextest.toml` that runs one
  at a time, as the Art-Net and Hue stream tests do.
- `just test-hermeticity-check` fails tests that reach the host.

Prefer paused Tokio time to sleeping. For real sockets, wait for an event with a generous limit
(`TRAFFIC_WAIT`) and keep "nothing was sent" checks short (`QUIET_WINDOW`).

Make each regression test fail against the old code first.

## Registration checklist

| Step | Where |
|---|---|
| Workspace dependency | Root `Cargo.toml`, `[workspace.dependencies]` |
| Optional dependency, a feature, and that feature in `network` | `crates/hypercolor-driver-builtin/Cargo.toml` |
| One row in `BUILTIN_DRIVERS` (registration and config seeding both read it) | `crates/hypercolor-driver-builtin/src/lib.rs` |
| `[drivers.<id>]` with `enabled = false` | `e2e/harness/browser-config.toml` |
| Vendor file | `data/drivers/vendors/<vendor>.toml`, then `just compat` |
| Hardware page, linked from the network overview | `docs/content/hardware/` |
| Crate tree and dependency graph | `AGENTS.md` |

The e2e entry is easy to miss. `browser_e2e_config_disables_every_compiled_driver` in
`crates/hypercolor-daemon/tests/startup_tests.rs` fails without it, because browser tests would
otherwise search a real network.

`just compat` regenerates `data/compat/`, the README block, and
`docs/content/hardware/compatibility.md`. Never edit those by hand. `just compat-check` is the CI gate.

## The hardware page

Users need, in this order: what to switch on in the vendor app, how to find or pair the light, every
config key with its default, ports, update rate and segment limits, and what the lights do when
Hypercolor disconnects. Read each value from the code. `docs/content/hardware/wiz.md` is a compact
example.

## On real hardware

Bench work belongs to the person who owns the lights. Leave them a short list: discovery on their
network, a slow gradient for smoothness, a hard strobe for rate, the vendor app opened during
streaming, a power cut on the light, Wi-Fi loss, and a daemon stop. Remove `.experimental()` only
after someone reports results.
