---
name: protocol-research
version: 1.0.0
description: >-
  This skill should be used when researching a device protocol before writing a
  Hypercolor driver for it, whether the device is on USB, HID, SMBus, serial, or
  the network. Triggers on "reverse engineer protocol", "research device", "find
  protocol docs", "USB capture", "Wireshark", "packet capture", "LAN protocol",
  "how does this light talk to its app", "how does this device work", "document
  wire format", "write a protocol spec", "what protocol does this use", "can we
  support this device", "add support for new device", or any research that
  precedes work in crates/hypercolor-hal/ or a new crates/hypercolor-driver-*/.
---

# Protocol Research

The output is a spec in `docs/specs/` that someone who never saw your sources
can implement from, with the evidence behind each claim and a list of what is
still unknown. This skill covers wired and network devices up to that spec. The
implementation skills start from it.

## Before you start

1. **Is it already here?** Search `data/drivers/vendors/*.toml` for the VID and
   PID, or for the vendor name if the device is on the network. The row may say
   `researched` or `blocked` with a reason. Then search `docs/specs/`,
   `crates/hypercolor-hal/src/drivers/`, and `crates/hypercolor-driver-*/` for
   the vendor and the silicon. A new product often speaks an existing family's
   protocol, and the job becomes a descriptor and a topology.
2. **Which code will use the spec?** That decides which questions below apply and
   which spec outline to fill in.

   | The device | Goes in | Implement with |
   | --- | --- | --- |
   | Has a USB or SMBus identity and needs no settings, pairing, or controls | `hypercolor-hal` | `hal-driver-development` |
   | Is a light on the network | Its own `hypercolor-driver-<name>` crate | `network-driver-development` |
   | Is a serial board the user has to point at, or a wired device that needs settings or credentials | Its own crate, like `hypercolor-driver-adalight` | `network-driver-development` |
   | Accepts sACN, Art-Net, or DDP | `hypercolor-driver-pixel`, by configuration | Nothing. It needs no spec and no code |

3. **Could a mistake hurt?** Ask the question from Spec 89 section 5: if this
   encoder is wrong, can the device or the host end up worse than "the lights
   look wrong"? Look for firmware update commands, EEPROM saves, fan and pump
   duty, shared input interfaces, SMBus writes, and network commands that change
   Wi-Fi settings, the default state after power-up, or anything else stored in
   flash. Write what you find into the spec before anyone implements.

## What to establish

### A wired device

| Topic | The question that bites if skipped |
| --- | --- |
| Identity | VID and PID, product string, `bcdDevice`, whether the serial is unique per unit |
| Interfaces | Which interface and HID collection carries lighting, and is it also a keyboard or mouse? |
| Transport | Interrupt, feature report, bulk, control, CDC, MIDI? Is there a report ID, and how long are the reports? |
| Session | What must be sent before frames, and what returns the device to its own lighting? |
| Replies | What answers, how long it takes, and what the device sends unasked |
| Frames | Byte order, LEDs per packet, chunk index, commit, checksum |
| Color | Does the firmware apply gamma or brightness of its own? |
| Timing | Gaps between packets, highest stable frame rate, what happens when frames stop |
| Topology | LED count, order, and shape. Reported by firmware or fixed per model? |
| Variants | What tells one protocol from another **before the device is opened** |
| Danger | Commands that write flash, change fan duty, or reset the device |

The variants row decides the design. A descriptor can only branch on what the
USB scan sees: VID, PID, the product string (`firmware_predicate`), and
`bcdDevice` (`release_predicate`). A version you have to ask for cannot select a
protocol. It has to be handled inside one protocol, in `parse_response`.

Of those, only `bcdDevice` can keep a revision you have never seen from being
opened. A new product string still gets one of the protocols you registered. So
record `bcdDevice` and the product string for every unit you find evidence of,
and look for a read-only command that names the model.

### A network device

| Topic | The question that bites if skipped |
| --- | --- |
| Prerequisite | Does the user have to turn on local control in the vendor app first? |
| Transport | Which UDP, TCP, or HTTP ports, in which direction? Does the device ever connect back to the host? |
| Discovery | Broadcast, multicast, or mDNS? What is in the reply, and does it come back to the port that asked? |
| Identity | Which ID belongs to the hardware (MAC, serial, bridge ID)? An address is never one |
| Pairing | Button, code, or app key? How long does it last, and does the secret travel in a header, a body, the path, or each datagram? |
| Ownership | How many clients at once? What does the loser see: an error, or silence? |
| Session | What starts live control, what keeps it alive, and what ends it? |
| Frames | Fields, byte order, pixels per packet, sequence numbers, and how a multi-packet frame commits |
| Limits | Commands per second or minute, connections, message size, and what overflow looks like |
| Replies | Shape of success and error, and the largest legitimate size: every read needs a byte cap |
| Color | RGB, HSB, or XY? A separate white channel? A built-in fade that would smear a live frame? |
| Topology | Pixel count, order, and positions. Reported by the device or fixed per model? |
| Silence | What the light shows when frames stop, and how to hand it back to its own app |
| Variants | Which firmware or model changes any row above, and which reply tells them apart |
| Cloud | Does any of this need the vendor's servers, an account, or an API key? |
| Danger | Commands that update firmware, change Wi-Fi settings, or save to flash |

Ownership and Limits decide the design here. They set how the driver behaves next
to the vendor app and how fast it may send, and neither shows up in a capture of
one app changing one color.

## How much to trust a source

1. A capture you made of the vendor software driving the device
2. Vendor SDK source or published documentation. Several network vendors publish
   a LAN API, so look for one before anything else
3. A maintained open-source driver whose issues show people using it. For a
   network light, start at its Home Assistant integration: `requirements` in the
   integration's `manifest.json` names the library that holds the protocol
4. A capture or descriptor dump someone posted
5. A forum write-up, or a decompile summary

Two projects that agree are often one project copied twice. Check the history
before you count them separately. Cite the file and commit for each fact, and
mark each table with where it came from.

Take facts, never code. Many reference projects are GPL and Hypercolor is
Apache-2.0. Read the source, write the wire facts in your own words and tables,
and implement from the spec. Record the project, commit, and license in
References, as specs 90 and 93 do.

Sources disagree about details more often than you expect. When they do, record
both readings and which one the implementation takes.

## If you cannot capture

An agent usually has no device. Do not describe a capture you did not make.
Instead:

- Build the spec from sources ranked above and label it "unverified on
  hardware".
- List every assumption in Open Questions, with the symptom a user would see if
  it is wrong.
- Write a field test plan someone with the device can run, one step at a time.
- Ask the person who requested the device for one or two specific captures. For a
  wired device, also ask for `lsusb -v` and the interface list. For a network
  light, ask for the model, the firmware version, whether local control is on,
  and the reply to one read-only query you wrote out for them.
- For a network light, check whether anyone publishes an emulator. It is a test
  peer, not hardware evidence.

Never send anything to a light, a network, or a USB device unless its owner asked
you to.

## Then

Write the spec from `references/spec-conventions.md`, which has an outline for
wired devices and one for network devices. Then implement with the skill named in
the table above. The device also needs a row in
`data/drivers/vendors/<vendor>.toml`; a device you researched and did not
implement still earns one with `status = "researched"` and a note.

## References

- `references/research-methodology.md`: USB and network capture recipes, reading a
  capture, mapping other projects' code onto Hypercolor types
- `references/spec-conventions.md`: numbering, header, both outlines, templates
