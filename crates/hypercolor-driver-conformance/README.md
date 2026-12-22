# hypercolor-driver-conformance

*The contract tests every device driver has to pass.*

A driver that keeps a socket open after disconnect, or lets an old frame sink write to
a device somebody else now owns, looks fine until two things happen at once. This crate
writes that contract down once, as a test that runs against the driver's own emulator,
so every driver proves the same behavior instead of each suite inventing its own.

It is a `dev-dependency` and ships in nothing.

## Using It

Implement `SessionRig` over the fake device your driver's tests already run on
loopback, then call `assert_session_contract(&mut rig).await`. The rig answers a few
questions: which backend and device, a frame that differs from the last one, whether the
emulator saw traffic, and proof that the session's transport is gone.

`assert_session_contract` covers the session lifecycle that
`hypercolor_driver_support::SessionTable` promises. A session that ends revokes the
sinks retained from it, nothing more reaches the device, its transport is released, and
one generation's cleanup never disturbs the next.

Optional parts of the rig matter when your protocol has them:

- `teardowns` counts goodbyes that reached the device (a stream stop, a mode restore).
  Set `TEARDOWN_ANSWERED` when the device replies to them.
- `engaged` reports state the device holds outside any connection, such as a streaming
  mode that a late cleanup could switch off under a new session.

Also here: `DeliveryLog`, `OfferToBackend`, and `OfferToSink` for offering one frame and
reading its receipt, `assert_written`, `assert_unchanged`, and `assert_deferred` for the
receipt, and `assert_udp_port_released`.

The shortest real rigs to copy from are in `hypercolor-driver-wiz/tests/` and
`hypercolor-driver-yeelight/tests/`.

## Boundaries

- Depends on `hypercolor-driver-api` and `hypercolor-types` only, so a driver can use it
  without pulling in the host.
- Everything runs on loopback. A rig that scans the LAN or opens a real device is a bug
  in the rig.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
