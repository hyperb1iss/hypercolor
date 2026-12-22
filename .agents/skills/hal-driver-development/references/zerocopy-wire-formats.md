# Packet Structs

House rules for zerocopy 0.8 structs in HAL drivers. The background is
`docs/specs/62-zerocopy-protocol-structs.md`.

## Contents

- [Derives and layout](#derives-and-layout)
- [Struct or push_fill](#struct-or-push_fill)
- [Parsing replies](#parsing-replies)
- [Sizes in use](#sizes-in-use)
- [Corsair LINK framing](#corsair-link-framing)

## Derives and layout

| Packet | Derives |
| --- | --- |
| Written only | `FromZeros, IntoBytes, KnownLayout, Immutable` |
| Read, or read and written | `FromBytes, IntoBytes, KnownLayout, Immutable` |

- `#[repr(C)]`, with every multi-byte field typed as
  `zerocopy::byteorder::U16<LittleEndian>` or the matching type. A native `u16`
  brings padding and host byte order, and `IntoBytes` refuses padded structs.
- Build with `new_zeroed()` and set fields. Unused color slots are then black.
- Wire enums stay plain `u8` fields. Give the Rust enum a `const fn byte()`, as
  `LightingNodePacketId` in `corsair/types.rs` does. A `#[repr(u8)]` enum cannot
  derive `FromBytes`.
- Pin the size next to the struct. A const assertion fails the build; a test
  fails later:

```rust
const _: () = assert!(
    std::mem::size_of::<EnePacket65>() == 65,
    "EnePacket65 must match the 65-byte ENE feature report size"
);
```

Whether the first field is a report ID depends on the transport, and getting it
wrong shifts every byte by one. See "Who owns the report ID byte" in
`transports.md`. `AuraDirectPacket` has no ID field (the transport adds it).
`TlPacket` and `EnePacket65` start with one.

## Struct or push_fill

Use a struct when the layout is fixed. Use `CommandBuffer::push_fill` when the
length follows the data: Lian Li SL color writes are `2 + leds * 3` bytes, so
the packet grows with the fans on the group. `push_slice` suits short literal
commands.

`push_fill` hands you the recycled buffer already cleared. Resize it before you
index into it.

## Parsing replies

Use `read_from_prefix`, not `read_from_bytes`. Transports return padded or
report-sized buffers, and the exact-size form rejects them:

```rust
let (reply, _) = StatusReply::read_from_prefix(data).map_err(|_| {
    ProtocolError::MalformedResponse {
        detail: format!("status reply too short: {} bytes", data.len()),
    }
})?;
```

A prefix read does not remove a leading report ID. Strip it first. Check the
echoed command byte before trusting any other field.

## Sizes in use

For comparison when a capture looks close to a known family:

| Family | Struct or constant | Bytes |
| --- | --- | --- |
| Razer | `RAZER_REPORT_LEN` | 90, plus the report ID the transport adds |
| Lian Li ENE commands | `EnePacket11`, `EnePacket65` | 11 (SL, SL Redragon), 65 |
| Lian Li ENE color | `EneOutputPacket146`, `EneOutputPacket353` | 146 (AL), 353 (V2 and Infinity) |
| Lian Li TL | `TlPacket` | 64, report ID included |
| Corsair Lighting Node | `LnDirectPacket` | 65 |
| Corsair LINK | `LINK_WRITE_BUF_SIZE` | 513 |
| Corsair LCD | `LCD_PACKET_SIZE` | 1024 |
| ASUS USB | `AuraDirectPacket` | 64, plus the report ID the transport adds |
| QMK | `QmkPacket` | 65, report ID included |

## Corsair LINK framing

Two layers that are easy to conflate. `build_link_packet`
(`corsair/framing.rs`) makes the 513-byte buffer: two zero bytes, `0x01`, then
the command from byte 3. It has no length field. The little-endian length
belongs to the inner payload from `build_link_write_buffer`
(`len_le16`, `00 00`, two data-type bytes, payload), which is passed to
`build_link_packet` as data.
