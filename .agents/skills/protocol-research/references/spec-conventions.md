# Driver Spec Conventions

Specs live in `docs/specs/NN-short-name.md`. Pick the next free number from
`ls docs/specs`, and check open pull requests and branches for one in flight.

## Header

```markdown
# NN -- Vendor Family Driver

> What the device is, its USB IDs or ports, and the shape of the protocol in a few
> sentences. Link the issue that asked for it.

**Status:** Draft
**Crate:** `hypercolor-hal`
**Module path:** `hypercolor_hal::drivers::<family>`
**Author:** Nova
**Date:** YYYY-MM-DD

---

## Table of Contents
```

A driver with its own crate changes two lines and adds one:

```markdown
**Crate:** `hypercolor-driver-<name>`
**Module path:** `hypercolor_driver_<name>`
**Feature flag:** `hypercolor-driver-builtin/<name>`, part of the default `network` bundle
```

A serial driver's flag belongs to the `serial` bundle instead.

Status tells the truth about hardware:

| Status | Meaning |
| --- | --- |
| `Draft` | Research only |
| `Implemented, awaiting hardware confirmation` | Code merged, nobody has reported a result |
| `Implemented` | Someone ran it. Say who, on what, in the validation section |

Add a `**Revised:**` line when facts change, and say what changed.

## Sections for a wired device

Number them. The set depends on the device, and these recur:

1. **Overview.** Products covered and not covered, and a source table: project,
   commit, license, what was taken from it, and how much it proves.
2. **Device Registry.** VID, PID, product string, release, interface, usage,
   report lengths. Say which rows come from a dump.
3. **Protocol generations or families**, when more than one wire format exists,
   and what selects between them.
4. **Wire format**, one section per protocol, one row per field:

   ```markdown
   | Offset | Size | Field | Value | Notes |
   | --- | --- | --- | --- | --- |
   | 0 | 1 | Report ID | `0xE0` | |
   | 1 | 1 | Command | `0x10` | Activate |
   | 2 | 1 | Port | 0 to 7 | |
   | 3 | 62 | Padding | `0x00` | |
   ```

5. **Session model.** Connect, settle times, replies and their timeouts,
   volunteered reports, keepalive, shutdown.
6. **Topology.** LED order and count per model, and which of it is reported.
7. **HAL Integration.** Descriptors, transport, predicates, what a revision you
   have never seen will get and why that is safe, udev grant, stability label,
   commands deliberately left out.
8. **Open Questions and Risks.** Numbered. Each names the symptom if the guess is
   wrong.
9. **Testing Strategy.** What is asserted without hardware.
10. **Field Test Plan.** Copy-paste steps for the person with the device: identity
    check, competing software closed, a debug log, then what to look at and what
    each wrong result would mean.

End with an unnumbered `## References`: repository, commit, files read, license,
and "Read as a reference; nothing copied" where true.

## Sections for a network device

1. **Overview.** Products covered and not covered, one light or many pixels per
   device, and the sources with their licenses.
2. **Prerequisites.** What the user switches on in the vendor app, and which
   models or firmware lost the option.
3. **Discovery.** The exact search bytes, the address and port, the reply, how
   many replies to accept, and what a unicast probe to a known address looks like.
4. **Identity.** The hardware ID every message is checked against.
5. **Pairing and credentials**, if any. The steps, the lifetime, where the secret
   travels, and what a rejected one looks like.
6. **Wire format.** One table per message, as above. For JSON or HTTP, one row per
   method or path with the exact bytes the driver sends.
7. **Session.** Connect, start of live control, upkeep, another client taking
   over, disconnect, and what the light shows afterwards.
8. **Timing.** The documented limit or "undocumented", the rate the driver uses
   and why, message budget per frame, and how often to refresh a still picture.
9. **Topology and color.** Pixel order and positions, conversion, white channels.
10. **Driver Integration.** Config keys with defaults, driver ID, controls, the
    stability label, commands deliberately left out.
11. **Testing Strategy.** The fake device, and which documented bytes it was
    written from.
12. **Risks and Open Questions**, and **Field Test Plan**, as for a wired device.
    Always include: discovery on the owner's network, a hard strobe for rate, the
    vendor app opened during streaming, a power cut, and a daemon stop.

End with the same `## References`.

## Templates

For a wired device:

| Spec | Read it for |
| --- | --- |
| `96-thermalright-hid-lcd-driver.md` | Session model, a dangerous firmware variant, open questions, field test plan |
| `90-wooting-protocol-driver.md` | Input safety, udev, several generations, source licensing, known gaps |
| `84-lian-li-universal-screen-driver.md` | A bulk LCD and its hardware validation plan |
| `83-razer-kraken-protocol-driver.md` | A second protocol inside an existing family |
| `39-nzxt-protocol-driver.md` | A large vendor shipped in phases, with a gap register |
| `53-corsair-peripheral-protocol-driver.md` | Many products, input interfaces, topology tables |
| `24-asus-aura-protocol-driver.md` | Topology discovery and SMBus |
| `19-lian-li-uni-hub-driver.md` | One USB ID with several protocols |

`16-hardware-abstraction-layer.md` covers the layer itself and
`62-zerocopy-protocol-structs.md` the packet structs.

For a network device:

| Spec | Read it for |
| --- | --- |
| `93-wiz-driver.md` | The smallest complete one. No vendor documentation, so every fact names its source and license |
| `94-yeelight-driver.md` | A prerequisite in the app, a command quota, and a light that connects back to the host |
| `92-twinkly-driver.md` | Login, a token only one client can hold, giving way to the vendor app, LED positions |
| `88-lifx-lan-driver.md` | A binary protocol with vendor documentation, a message budget, matrix topology, an emulator run |
| `87-pixel-protocols-driver.md` | Open standards, universe math, and a list for the first hardware run |
| `91-adalight-serial-driver.md` | A serial board that gets its own crate |

None of these has a full field test plan. Take that from spec 96.

Older specs in both lists predate the current traits, so take structure from them
and signatures from the source.

## Done when

Someone can implement the driver from the spec alone, can tell a measured fact
from a borrowed one, and knows which commands never to send.
