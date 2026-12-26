# What Hardware Taught Us

Failures that reached a real device or a reviewer, and the wire quirks that
cannot be read off a trait signature. Commit hashes are for `git show`; the
bodies carry the evidence.

## Contents

- [By symptom](#by-symptom)
- [Sessions and recovery](#sessions-and-recovery)
- [Identity](#identity)
- [Firmware traps](#firmware-traps)
- [Family quirks](#family-quirks)
- [Channel order](#channel-order)

## By symptom

| Symptom | Likely cause |
| --- | --- |
| Mouse or keyboard stops while lighting runs | The transport claimed an input interface (`a46dc8743`, `becb7c451`). Move to `UsbHidApi` |
| Connected, nothing lights | Topology reply missing and accepted (`298ef1431`), no software-control command, hardware brightness left low, or stock firmware without a live path |
| Dark scenes turn black, bright ones look right | The device runs its own gamma. Declare `DeviceColorSpace::Srgb` (`13804882f`) |
| Two colors swapped | Wire order. Encode `[10, 20, 30]` and compare with the capture |
| Works on Linux, fails on Windows or macOS | Empty read on timeout, a leading report ID, or collections split into separate HID paths |
| Works for minutes, then the device goes deaf | Replies nobody reads fill its queue, or output is unpaced |
| Lights return to the vendor animation when the scene is still | No keepalive or pump. A static scene sends no frames |
| Flashes stale color after going black | A keepalive replayed a frame older than the last confirmed one |
| Second identical device never appears, or both show one name | Placeholder serial |
| Static scene never recovers after a glitch | The write error was classed as transient, so nothing reconnected (`620a64eb1`) |
| Every device slow at once | Not the driver. A blocking call on an async worker, or the render loop |

## Sessions and recovery

**Read past reports you did not ask for.** NZXT controllers stream fan and pump
status continuously, so the reply to a topology query sits behind a queue of
them. Answering `Busy` resends the query and never catches up. Answer
`Unsolicited`. When a retry does resend a command that expects several reports,
the backend first discards the ones it had not read yet, so a leftover is not
taken for the new reply (`7b3a3f323`). It does not empty the whole queue.

**Never block an async worker.** Serial once called `flush`, and one stalled
port froze unrelated devices (`e7f5ca166`). Closing a port had the same problem
(`77c8e38fa`).

**Bound writes, and choose the error on purpose.** `Timeout` and `IoError` drop a
frame and keep the session. If the device cannot recover without a reconnect,
return `Disconnected`: a static scene sends nothing later that would fail again.

**Drain what the device volunteers.** The Lian Li wireless controller answers
every command with a status packet. Left unread, a session queued hundreds a
second (`172c88a5f`). The transport now drains on the vendor's cadence.

**Resetting is not recovery.** The same controller was reset 69 times in a few
hours for stalls it did not cause, and each reset showed the fans' onboard
rainbow (`1f712a0ac`). Reset only on a refused write, the way vendor software
does. For everything else ask for a reconnect with `session_restart`, on a
budget that backs off.

**Pace to the device's acknowledgements.** Push 2 and the wireless controller
both accept data faster than they act on it. Keep a window of unconfirmed
frames, send the newest held frame when room frees up, and drop stale ones. Match
an echo to its own send: a counter that only counts echoes drifts after one loss.

**A forced full write belongs in every delta encoder.** A controller that browned
out does not know it missed anything (`2a395c84f`).

## Identity

- Some firmware ships the same serial on every unit (`TL_LCDV0.1`). List the
  value in `SerialQuirk::PlaceholderValues` and identity falls back to the USB
  path (`f3af71a32`).
- With several matching panels and no way to tell them apart, refuse instead of
  driving the first one. Count distinct HID paths; one panel can enumerate
  several collections (`e47a9db16`).
- One USB ID can cover hardware with different protocols. Product string and
  `bcdDevice` are all a descriptor can see. Everything else has to be settled in
  `parse_response` during init. An unknown product string still gets a protocol;
  only `release_predicate` keeps a unit unclaimed (SKILL.md, "Unknown firmware").
- Several IDs can be one board. When you add an ID, search the family for the
  model name: the K70 Core RGB shipped its third ID without a key grid
  (`0250255ce`).

## Firmware traps

- **Thermalright 4.07 reboots on the usual handshake**, or is a harmless quiet
  LCD with the same version. Listen before writing, refuse the streaming variant
  with `UnsafeToReopen`, and remember that across scans (`3a34124ac`).
- **Dygma Defy stock firmware drops live frames.** The family is off by default
  through `DEFAULT_DISABLED_FAMILIES` in `src/database.rs`. Use that list for a
  family that connects and cannot light yet (`7ef4b4298`).
- **Corsair NXP firmware moved the command interface.** Older units answer
  through feature reports and expose a keyboard where newer ones take commands.
  The driver only writes (`7f2d2def5`).
- **Some displays reject bad frames silently** and keep their idle animation:
  wrong orientation, wrong size, or a chunk count off by one all look like
  "nothing happened".
- **Closing is an action.** Writing black on disconnect woke an idle ASUS logo
  that had never been set up. `clear_on_shutdown` is true there only once setup
  has finished, and setup goes out with the first frame (`ee69c66ef`).

## Family quirks

**Razer.** Reports are 90 bytes with an XOR over bytes 2 to 87 at byte 88. The
transaction ID depends on the protocol generation
(`RazerProtocolVersion::transaction_id`), and a wrong one is answered with
silence or `Unsupported`. The device echoes the ID, which the hidapi transport
relies on when it reads the reply. Custom-frame activation differs per model
(`razer/activation.rs`).

**Lian Li ENE.** A frame is activate, color, commit per group, then one frame
commit. The pauses between them are part of the protocol. SL and SL Redragon
color packets vary in length; the V2 and Infinity hubs always send the full
packet. Keep the white limiters in `lianli/common.rs` on the variants that use
them.

**Lian Li TL.** A different protocol under the same product name: framed 64-byte
packets with a counter, RGB order, and one averaged color per fan command. Do not
reuse ENE code for it.

**Lian Li wireless.** A receiver can latch bytes of another receiver's frame as
its own address. Keep the air gap (10 ms after RGB, 5 ms otherwise) and keep
frame tags out of the range that reads as a valid slot (`92f6fb445`,
`3fda9d037`).

**ASUS Aura.** SMBus register addresses are byte swapped, and ENE DRAM takes RBG.
Motherboard firmware can misreport its topology, so per-board overrides win.
External headers whose length nobody reported stay unclaimed.

**Corsair peripherals.** Lighting planes are per component and in hardware LED
order, not key order. A key grid needs a test that pins every key. Sampling a
few let a swap through. The K95 light bar sits past the key slots and out of
order (`04087e70f`).

**Nollie and PrismRGB.** Many channels at a low USB rate. Skip black packets
once a black write is confirmed, and keep refreshing idle controllers. Name an
open header like the ones in `HEADER_NAMES` (`src/attachment_profile.rs`), or
fan templates are refused on it (`26a4cb030`).

**Push 2.** Colors go through an on-device palette. Bound palette writes per
frame and map the rest to the nearest entry (`364b66330`). Touch strip LEDs pack
two 3-bit indices into each byte, and setting the reserved bits can compromise
the device, so the tests pin the manual's own example (`712f1991e`).

## Channel order

`DeviceColorFormat` says what a segment reports; the encoder does the work. ENE
hubs are RBG while the TL hub is RGB. Nollie and most NZXT channels are GRB.
NZXT motherboards vary per board. PrismRGB takes RGB. An assumption
copied from a neighboring model in the same family is the most common way to get
this wrong, so take the order from a single-color capture of the device itself.
