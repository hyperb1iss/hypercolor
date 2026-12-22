# hypercolor-openrgb-sdk

*A client for the OpenRGB SDK network protocol, written from its documentation.*

This leaf crate encodes and decodes the packets an OpenRGB server speaks and offers a small
`tokio` client over them. It knows nothing about Hypercolor devices, config, or policy.

## Provenance

OpenRGB is GPL and this crate is Apache-2.0. Everything here comes from OpenRGB's public
protocol documentation. Do not read OpenRGB's source, or a GPL binding, to fix something in
this crate, and do not copy packet layouts from one.

`CLEANROOM.md` lists the approved and forbidden sources. When you add a wire fact, record
where it came from there.

## Position in the Workspace

- Depends on: `thiserror`, `tokio`
- Consumed by: `hypercolor-driver-openrgb` (the bridge driver),
  `hypercolor-openrgb-host` (the server probe), and `hypercolor-daemon` (diagnostics)

## Key Public Surface

- `OpenRgbClient`, `OpenRgbClientConfig`: connect, negotiate a version, list controllers,
  write colors
- `packet`: `PacketId`, `PacketHeader`, `PacketDecoder`, `encode_client_packet`. Payloads
  are capped at `MAX_PACKET_PAYLOAD_SIZE`
- `ClientPacketPolicy`: `RESIZEZONE` is refused unless the caller opts in, and `SAVEMODE`,
  which writes device NVRAM, is refused always
- `parse_controller_data`, `ControllerData`, and the zone, mode, and matrix types

The client negotiates protocol versions `MIN_PROTOCOL_VERSION` through
`CLIENT_MAX_PROTOCOL_VERSION`.

## Testing

`just test-crate hypercolor-openrgb-sdk` covers packet bytes and runs the client against a
scripted server on loopback.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
