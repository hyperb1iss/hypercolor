---
name: protocol-research
version: 1.0.0
description: >-
  This skill should be used when researching a device protocol before writing a
  Hypercolor driver for it. Triggers on "reverse engineer protocol", "research
  device", "find protocol docs", "USB capture", "Wireshark USB", "how does this
  device work", "capture USB traffic", "document wire format", "write a protocol
  spec", "what protocol does this use", "can we support this device", "add
  support for new device", or any research that precedes work in
  crates/hypercolor-hal/.
---

# Protocol Research

The output is a spec in `docs/specs/` that someone who never saw your sources
can implement from, with the evidence behind each claim and a list of what is
still unknown.

## Before you start

1. **Is it already here?** Search `data/drivers/vendors/*.toml` for the VID and
   PID. The row may say `researched` or `blocked` with a reason. Then search
   `docs/specs/` and `crates/hypercolor-hal/src/drivers/` for the vendor and the
   silicon. A new product often speaks an existing family's protocol, and the
   job becomes a descriptor and a topology.
2. **HAL or a driver crate?** A HAL descriptor gives wire encoding on the shared
   USB and SMBus backends. If the device needs an address, pairing, credentials,
   discovery, or control surfaces, it is a standalone driver. Stop here and use
   the `network-driver-development` skill.
3. **Could a mistake hurt?** Ask the question from Spec 89 section 5: if this
   encoder is wrong, can the device or the host end up worse than "the lights
   look wrong"? Look for firmware update commands, EEPROM saves, fan and pump
   duty, shared input interfaces, and SMBus writes. Write what you find into the
   spec before anyone implements.

## What to establish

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

## How much to trust a source

1. A capture you made of the vendor software driving the device
2. Vendor SDK source or published documentation
3. A maintained open-source driver whose issues show people using it
4. A capture or descriptor dump someone posted
5. A forum write-up, or a decompile summary

Two projects that agree are often one project copied twice. Check the history
before you count them separately. Cite the file and commit for each fact, and
mark each table with where it came from.

Take facts, never code. Many reference projects are GPL and Hypercolor is
Apache-2.0. Read the source, write the wire facts in your own words and tables,
and implement from the spec. Record the project, commit, and license in
References, as spec 90 does.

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
- Ask the person who requested the device for `lsusb -v`, the interface list,
  and one or two specific captures.

## Then

Write the spec from `references/spec-conventions.md`. Implementation is the
`hal-driver-development` skill. The device also needs a row in
`data/drivers/vendors/<vendor>.toml`; a device you researched and did not
implement still earns one with `status = "researched"` and a note.

## References

- `references/research-methodology.md`: capture recipes, reading a capture,
  mapping other projects' code onto HAL types
- `references/spec-conventions.md`: numbering, header, sections, templates
