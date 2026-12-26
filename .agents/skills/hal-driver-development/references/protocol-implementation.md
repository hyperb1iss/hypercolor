# The Protocol Contract

What `src/protocol.rs` asks of an encoder, and what the backend does with the
answers. Read the trait for exact signatures; this file covers what the
signatures do not say. The runtime half is
`crates/hypercolor-core/src/device/usb_backend/actor.rs`.

## Contents

- [Trait methods](#trait-methods)
- [Lifecycle](#lifecycle)
- [Commands and replies](#commands-and-replies)
- [Response statuses](#response-statuses)
- [Frames: whole, partial, unchanged, held](#frames-whole-partial-unchanged-held)
- [Keepalive or pump](#keepalive-or-pump)
- [Color and brightness](#color-and-brightness)
- [Topology discovered at runtime](#topology-discovered-at-runtime)
- [Displays](#displays)

## Trait methods

`Protocol: Send + Sync` and every method takes `&self`, so state lives behind a
`Mutex` or `RwLock`. Keep the lock for the encode only; nothing async runs
while you hold it.

Required: `name`, `init_sequence`, `shutdown_sequence`, `encode_frame`,
`parse_response`, `zones`, `capabilities`, `total_leds`, `frame_interval`.

Provided, and when to override:

| Method | Override when |
| --- | --- |
| `encode_frame_into` | Always. The default calls `encode_frame` and allocates |
| `connect_timeout` | Init can take longer than the 5 second lifecycle default. Without it the connect is cancelled partway |
| `response_timeout` | One second is wrong for every reply. For a single command, set the timeout on its `ResponsePlan` |
| `connection_diagnostics` | Normal traffic is write-only and you want one read that proves the device is listening. A failure is logged at debug and the connect still succeeds |
| `keepalive`, `keepalive_commands` | The device drops out of host mode without traffic. Override `keepalive_commands` when the bytes depend on state |
| `frame_pump_interval`, `pump_frame_into` | You hold frames for flow control, or must resend the last one |
| `frame_write_finished` | You track what the device is showing and write only changes |
| `session_restart` | Only a fresh connect recovers the device. Return the reason; the actor ends the session and the lifecycle reconnects |
| `clear_on_shutdown` | A black frame at disconnect would light or activate an idle device (`asus/neo.rs`) |
| `encode_display_payload_into` | The device has a pixel display |
| `encode_display_backlight` | The display's backlight has a level command. Set `features.display_backlight` with it |
| `encode_brightness`, `encode_scroll_*` | Leave them alone unless you are also wiring a caller. The daemon has no path that calls them |

## Lifecycle

1. The backend builds the protocol, opens the transport, and runs
   `init_sequence`. Any error fails the connect. The lifecycle retries it, except
   when `parse_response` answered `Unsupported`.
2. `zones()`, `capabilities()`, and `total_leds()` are read after init. They may
   depend on replies parsed during init.
3. `frame_interval()` becomes the device's target FPS. Match the hardware, not
   the render loop.
4. Frames, keepalives, pumps, and display frames run until disconnect.
5. On disconnect the actor writes a black frame (unless `clear_on_shutdown` is
   false) and then `shutdown_sequence`, within about 2 seconds. Hand control
   back to the device here.

## Commands and replies

A `ProtocolCommand` is bytes plus `expects_response`, `response_delay`,
`post_delay`, `transfer_type`, and a `ResponsePlan`.

- `TransferType::Primary` is the transport's normal path. `HidReport` is a HID
  feature report, `Bulk` a bulk endpoint, `Companion` the paired USB function.
  Most transports refuse some of these; see `transports.md`.
- `ResponsePlan` sets how many reports to read (`count`), a per-command
  `timeout`, a `capacity` when one logical reply spans several packets, and
  `ResponseTolerance`. `Optional` treats silence as success. It forgives a
  missing reply and never a failed send.
- `ProtocolCommand::listen(settle, timeout)` writes nothing and reads whatever
  the device volunteers. Silence lets the next command run; a parse error stops
  the batch first. Thermalright firmware 4.07 is why this exists.

`CommandBuffer` recycles slots. Every `push_*` resets the slot's response plan
to the default and returns `&mut ProtocolCommand`, so set the plan on the
returned reference. Call `finish()`: it truncates commands left from a longer
previous frame.

Delays belong in the command, not in the transport. Take the values from
capture timestamps and record them in the spec.

## Response statuses

`parse_response` runs on every report read for a responding command.

| You return | The backend does |
| --- | --- |
| `Ok(Ok)` | Accepts the report |
| `Ok(Busy)` or `Ok(Timeout)` | Waits 100 ms, discards any reports this command was still owed, resends the whole command, up to 3 retries. After the last one the reply is **accepted** and the batch continues |
| `Err(DeviceError { status: Busy or Timeout })` | The same retries, then the batch fails |
| `Ok(Unsolicited)` | Reads the next report without resending. The command fails past 16 of them, counted across all of its reports: an accepted report in between does not reset the count, a resend does |
| `Ok(Unsupported)` | Logs a warning and continues |
| `Ok(Failed)` | Accepts it. A rejection that matters must be `Err(DeviceError { .. })` |
| Any other `Err` | Stops the batch. During init, the connect fails |

On hidapi an input report read that times out arrives as an **empty slice**, not
as a timeout error. Handle `data.is_empty()` explicitly for a required reply
(`nzxt/gen2.rs`), or a silent device looks connected on Windows and macOS while
the same code fails correctly on Linux.

`ProtocolError::UnsafeToReopen { model }` makes the backend remember the unit's
fingerprint until the daemon exits. Use it only when the device has positively
identified itself as a model a second open can damage. A model you do not
support gets `DeviceError { status: Unsupported }`.

Match replies on the echoed command byte before you read fields. A late reply to
the previous command, or a status packet, otherwise parses as valid garbage.

## Frames: whole, partial, unchanged, held

`encode_frame_into` returns a `FrameBatch`, and output metrics depend on it.

- `FrameBatch::WHOLE` or `FrameBatch::from_commands(commands)` suits a stateless
  encoder.
- `Write { pixel_bytes: Some(n), completion }` reports a delta: `n` is three
  bytes per LED covered.
- `Unchanged` means the device already shows this frame.
- `Held` means the frame waits behind output the device has not confirmed. Any
  commands you left in the buffer, such as a probe, are still sent.

Delta writes need a confirmed baseline. Put a `FrameToken` in `completion`,
adopt the frame as the baseline when `frame_write_finished(token, true)`
arrives, and drop the baseline on `false`. Treat a report that never comes as a
failure. `asus/smbus.rs` and `nollie/protocol.rs` do this; the SMBus one also
forces a full write every `ENE_FULL_WRITE_INTERVAL` frames so a controller that
lost state recovers.

A transient write error (timeout, not ready, I/O) drops that frame and keeps the
session. A disconnect, permission error, closed transport, or unsupported
transfer ends it.

## Keepalive or pump

| | `keepalive` | `pump_frame_into` |
| --- | --- | --- |
| Purpose | Stay in host mode | Resend or release frames |
| On a transient error | Session ends | Logged, session continues |
| Runs | Every `interval` | Every `frame_pump_interval`, may produce nothing |

A panel that returns to its logo when frames stop needs the pump. The daemon
refreshes a static face only every 20 seconds. `display::WireKeepalive` answers
"is one due" for either.

A keepalive that replays color must replay the last *confirmed* frame. Replaying
an older one flashes stale color on a device that has since gone black
(`nollie/gen1.rs`).

## Color and brightness

The output stage (`crates/hypercolor-core/src/device/manager/output_color.rs`)
decodes sRGB, applies global, per-zone, and per-device brightness in linear
light, and encodes for the device's declared `DeviceColorSpace`:

| `capabilities().color_space` | Bytes you receive | For |
| --- | --- | --- |
| `Rgb` (default) | Linear light: the byte is PWM duty | Addressable strips, most controllers |
| `Srgb` | sRGB encoded | Firmware that applies its own gamma |
| `CieXy` | Linear light | Hue, which converts to xy itself |

Declaring the wrong one is visible: a device with its own gamma that receives
linear bytes loses its shadows. At 33% brightness a dim purple `(13, 0, 73)`
reached the wire as `(0, 0, 7)`, which a Nanoleaf panel shows as off.
To tell them apart, send a half-scale gray through the vendor software and
through Hypercolor and compare captures, or look at a slow fade to black.

Never apply a transfer curve inside a protocol. Vendor SDKs often do, so porting
one byte for byte double-corrects. `pwm_level` in `wooting/v1.rs` predates this
contract; do not copy it.

A vendor's white or current limit is different and does belong in the encoder. Examples
are `apply_sum_white_limit` and `apply_al_white_limit` in `lianli/common.rs` and
`brightness_scale` in `prismrgb/protocol.rs`.

## Topology discovered at runtime

`parse_response(&self)` writes discovered counts into interior state, and
`zones()` reads them afterwards. `asus/protocol.rs` (`AuraTopology`) and
`nzxt/topology.rs` are the models.

- Let known-board overrides win over reported counts. Firmware misreports.
- If the reply is required, make its absence an error. NZXT once connected with
  zero channels and rendered to nothing.
- Build zones in wire order. Layouts store zone names, so renaming a zone breaks
  saved layouts.

A keyboard whose LED matrix follows its key matrix should set
`features.key_matrix`, so key presses land under the right key in reactive
effects.

## Displays

A display is a `DeviceTopologyHint::Display` segment in `zones()`. The segment
decides geometry, shape, and payload format. The host derives `has_display` and
`display_resolution` from it, so do not maintain them separately. Report 0 LEDs
if the panel has none.

Implement `encode_display_payload_into(&self, DisplayFramePayload, &mut Vec<_>)`.
A JPEG payload carries zero in `width` and `height`, because the image has its
own dimensions. A raw RGB payload carries real ones, so check them.

Use the helpers in `src/display/` for the wire:

- `encode_chunked_display_frame` with a `DisplayChunkLayout`: fixed-size
  packets, sequence numbers, final flag, padding, per-chunk ack policy.
- `encode_prefixed_display_frame`: one header and one write.
- `LineRepack`: RGB888 to packed 16-bit, line filler, XOR mask, quarter turn.
- `*_into` forms take a `CommandBuffer`, for frames wrapped in your own
  commands.

Set `features.max_display_frame_len` when the wire format caps the JPEG. The
encoder steps quality down to fit and drops a frame that cannot, instead of
truncating it.

A panel with a backlight command implements `encode_display_backlight(percent)`
and sets `features.display_backlight`. The daemon then stops dimming that
panel's pixels and sends the user's brightness as the level, after the frame it
belongs to. 0 must turn the light off, and every other percent must leave it
lit; `display::backlight_curve` does both for a panel with its own scale. The
daemon asks for 0 when the screen has nothing to show, which is not the same as
a black picture, and repeats it with each static refresh. The frame counts as
delivered even if the panel refuses its level, and the actor sends the level
again until the panel takes it. If the panel returns to its own picture at
disconnect, put the light back to full in `shutdown_sequence`.

Some panels accept a frame in the wrong orientation silently and keep playing
their idle animation. Declare the surface the firmware decodes, and let the
user's mount rotation turn the content (`lianli/universal_screen.rs`).

LED and display traffic share one actor unless the transport reports
`supports_parallel_transfer_lanes`, so a slow display write delays LEDs.
