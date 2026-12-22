---
name: network-driver-development
description: >-
  This skill should be used when writing, porting, reviewing, or debugging a
  Hypercolor driver for lights reached over the network. Triggers on "network
  driver", "add support for a Wi-Fi light", "LAN protocol", "DeviceBackend",
  "DeviceSession", "SessionTable", "DriverContext", "frame sink", "delivery
  receipt", "discovery scan", "CoverageGap", "mDNS discovery", "pairing",
  "driver credentials", "control surface", "driver conformance",
  "assert_session_contract", "BUILTIN_DRIVERS", or any work in
  crates/hypercolor-driver-*/ or crates/hypercolor-pixel-protocols/. For USB,
  HID, and SMBus hardware use hal-driver-development instead.
---

# Network Driver Development

A network driver is its own crate behind `hypercolor-driver-api`. The host owns pacing, retries,
latest-frame delivery, and device lifecycle. The driver owns its wire protocol, what it believes
about untrusted replies, and one honest answer per frame.

`docs/content/contributing/adding-a-network-driver.md` walks through the traits with sample code.
Read it first if the boundary is new to you. This skill holds the rules that page does not spell
out, and the mistakes review has already caught.

## Pick the right starting point

- The device accepts sACN, Art-Net, or DDP: configure `hypercolor-driver-pixel`. No new crate.
- It is a rebrand of a supported protocol: extend that driver.
- Otherwise copy the closest crate, not the tutorial snippets:

| Your device | Start from |
|---|---|
| One UDP port, one color per light | `hypercolor-driver-wiz` (smallest complete driver) |
| A message budget, multi-datagram frames, a worker that owns the socket | `hypercolor-driver-lifx` |
| HTTP login or token, then UDP frames, or a device that honors one client | `hypercolor-driver-twinkly` |
| JSON lines over TCP, a command quota, a connection back from the device | `hypercolor-driver-yeelight` |
| Button pairing, panel geometry, touch input | `hypercolor-driver-nanoleaf` |
| Pairing plus DTLS and a slow connect | `hypercolor-driver-hue` |
| Devices that exist only because config names them | `hypercolor-driver-pixel`, `hypercolor-driver-adalight` |
| An optional cloud path beside LAN | `hypercolor-driver-govee` |

Check `docs/specs/` for the protocol before writing code. If there is no spec, write one first with
the `protocol-research` skill. It covers network lights: what to find out, how to capture LAN
traffic, which sources to trust, and a spec outline for a driver crate. Come back here to implement
it.

## Dependency rules

- Depend on `hypercolor-driver-api`, `hypercolor-driver-support`, `hypercolor-types`,
  `hypercolor-color`. Never on `hypercolor-core` or the daemon.
- Never add `reqwest`. `deny.toml` bans it outside its wrapper list, and a driver never joins that
  list. Use `hypercolor_driver_support::http`.
- `hypercolor-driver-conformance` is a dev-dependency only.
- DDP, E1.31, Art-Net, and DMX packing live in `hypercolor-pixel-protocols`. Do not write another.

## Rules that decide most reviews

**Sessions** ([sessions-and-delivery](references/sessions-and-delivery.md))

1. Everything that lives and dies with one connection goes in a `DeviceSession` inside a
   `SessionTable`. No closed flags, `Drop` hooks, own sink types, or extra generation counters:
   the table already revokes retained sinks and joins tasks.
2. Re-check identity inside the open. DHCP may have given that address to another device since
   discovery.
3. `retire` is `self.sessions.retire().await`, plus releasing anything the backend shares between
   sessions.

**Frames**

4. Every `Frame` settles exactly once, and the receipt tells the truth. `written` is for bytes that
   went out. Declining a frame is `skip`, never a fake success.
5. Never sleep in `submit` holding a frame. It goes stale while newer ones wait. Skip with
   `SkipReason::Deferred { retry_at }` and the host offers the newest frame then.
6. Once a multi-packet frame has started, finish it or report `superseded`. Half a frame reported as
   written leaves a torn image that duplicate suppression then keeps.
7. After a send whose outcome is unknown, or a device that rejected a command, forget what you think
   it shows, so the next frame is really sent.

**Discovery** ([discovery](references/discovery.md))

8. "Found nothing" and "could not look" are different answers. A swallowed bind or send error
   retires every light the user owns.
9. Bound candidates before any state grows, one identity per source address, and give configured
   and tracked devices reserved room.
10. Never rebuild a device record from cached fields to keep it alive. Report `Present`.

**Untrusted input**

11. Validate counts, lengths, and universes with checked arithmetic before allocating or looping.
    A `u32::MAX` pixel count once built billions of runs before the limit check.
12. Every read has a byte cap and an absolute deadline. Every write to a stream has a deadline, and
    a partial write drops the connection.
13. Slice names and IDs by character. A non-ASCII ID has panicked a scan.
14. A device-initiated connection is accepted only from that device's own IP.

**Secrets and settings** ([config-controls-credentials](references/config-controls-credentials.md))

15. Any config struct with a secret gets a hand-written `Debug`. The derived one prints it.
16. A setting exposed in a control surface must be read by the backend. Trace it from the config key
    to the packet before you ship the field.

**Being a good neighbor**

17. If the device honors one client, the other app wins. Give way on the first sign of it, retry
    with growing pauses, and never take the lights back while disconnecting. See
    `crates/hypercolor-driver-twinkly/src/backend.rs`.
18. Do not take a well-known port with reuse flags. The kernel then splits another application's
    traffic with a socket that never reads it. Bind plainly, fall back, and log once.
19. Mix `DriverContext::installation_id` into any sender identity the protocol wants to be unique.
    A hash of the device ID alone collides between two installations.

## Order of work

1. Spec with sources, and the questions only real hardware can answer.
2. `protocol.rs`: pure encode and decode, tested against documented bytes.
3. A fake device in `tests/support/mod.rs`, written from the documentation, not from your encoder.
4. `scanner.rs`, then the hostile-reply tests.
5. `backend.rs` with its session, then `assert_session_contract`.
6. `config.rs`, controls, pairing.
7. Registration, the e2e fixture, vendor data, docs
   ([testing-and-registration](references/testing-and-registration.md)).

Mark the descriptor `.experimental()` until someone has run it on real hardware, and say in the
docs page what was tested and how.

## Before you call it done

```bash
just test-crate hypercolor-driver-<name>
just test-crate hypercolor-driver-builtin
just test-hermeticity-check
just compat-check
just deny
just verify
```

Then answer these from the code, not from memory:

- What do the lights do after disconnect, driver off, and daemon crash? The host does not send black
  first, so this is the driver's choice. Write it on the hardware page.
- What happens when the address answers but is a different device?
- What does the user see when the vendor app takes over?
- Which gap does each failure in the scan report?
