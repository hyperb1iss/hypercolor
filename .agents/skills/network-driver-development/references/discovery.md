# Discovery

Sources of truth: `crates/hypercolor-driver-api/src/driver_discovery.rs`,
`crates/hypercolor-driver-support/src/{discovery,mdns,network}.rs`. Read `wiz/src/scanner.rs` for a
broadcast scan, `nanoleaf` for mDNS, and `wled/src/scanner.rs` for mDNS with HTTP enrichment.

## What the host does with a scan

Observations always apply. Coverage decides whether silent devices retire.

| Situation | Report |
|---|---|
| Device answered and was described | `DiscoveryObservation::Device` |
| Tracked device answered, description failed | `Present(fingerprint)` |
| Tracked device gave an answer you could not verify | `CoverageGap::DeviceUnverified`, which holds that device only |
| Send, receive, probe, or source failure that could hide any device | `SendFailed`, `ReceiveFailed`, `ProbeFailed`, `SourceFailed`; holds the whole target |
| Probe deadline cut candidates off, or admission was full | `ProbesCancelled`, `AdmissionFull`; the helpers report these for you |
| Known address stayed silent for the whole window | Nothing. Silence is absence |
| Nothing could start at all | `Err` |

- One failed source does not discard what the others found.
- `Present` is only for a device the host tracks in this run. A fingerprint from the runtime cache is
  not evidence. Surface it as `DiscoveryConnectBehavior::Deferred` instead.
- An HTTP 5xx or an unreadable body from a known address means a device is there. A 4xx usually means
  the address now belongs to something else.
- `CoverageGap::from_receive_error` returns `None` for errors that mean nothing, such as the ICMP
  resets Windows reports on UDP sockets. Continue on `None`.
- `Probed::silent` and `Probed::failed` turn a probe result into the right observation or gap.

## Bounds

Anyone on the LAN can forge replies.

1. Parse and check the reply completely, before touching any collection: success flag, ID format,
   lengths, and that an address inside the payload equals the packet's source.
2. Offer it to `CandidateAdmission::new(limit, known)`. `known` reserves room for configured and
   tracked devices as `KnownTarget::Identity` or `KnownTarget::Address`. `offer` keeps the first
   reply for a key, `offer_latest` the newest. Do not keep a second set beside it.
3. Probe with `probe_candidates` and a `ProbeBudget { deadline, in_flight }`.
   `DEFAULT_PROBE_CONCURRENCY` fits most drivers. A probe reply must come from the probed address
   and port.
4. Finish with `ScanOutcome::into_batch(|profile| discovered_device(..))`, which carries the gaps.

Use saturating or checked arithmetic on timeouts. Public options reach the scanner with any value.

## Sending the search

- Broadcast to `255.255.255.255` and to each interface's broadcast address (`if_addrs`). One bad
  interface is not a failed scan; every interface failing is.
- Also unicast to configured addresses and to the last address of every tracked device, so lights
  stay reachable where broadcast is filtered.
- Honor `request.timeout` as the whole budget: collection plus probes.
- mDNS: `MdnsBrowser::scan(scope, service_type, timeout, known_hosts)`. It runs its own socket on
  5353 and does not use the system resolver. Skip it when `request.mdns_enabled` is false. TXT
  records are hints, never identity.
- Discovery must not disturb a running session. If the device honors one login, or a query resets
  its stream, use only the calls that need neither.

## Identity

- `DeviceFingerprint::mint(FingerprintNamespace::Net, DESCRIPTOR.id, key)`, with a normalized key
  the hardware owns: MAC, serial, bridge ID. `FingerprintNamespace::Cloud` for IDs only a cloud
  service knows. Never the IP, and never an empty key, which panics.
- `PortableIdentityClaim::mac_address(mac, NetworkAttachment::Peer(ip))` lets the host match the
  same hardware across drivers. Claim only what the device itself proved.
- `connect_behavior` is `AutoConnect` for a verified device and `Deferred` for placeholders and
  cloud-only entries. The host decides when an `AutoConnect` device connects. One with LEDs a layout
  can place waits until the active layout uses it. One without any (no segments yet, or only a
  screen) connects as soon as it is found, because nothing could target it before. A device the user
  turned off never connects.
- Do not repoint a tracked device at a new address until the device there proved its identity.
- Metadata is strings for the backend and control surface. Never put a secret in it.

## Runtime cache

Implement `DriverRuntimeCacheProvider` only if a fresh search cannot find a device again.
`forget_device` must drop that device and preserve unknown fields. Without it, a forgotten device
returns on the next start.

## Configured devices

For hardware that never answers a search, keep `DriverContext::config` in a `ConfiguredDevices`.
Call `current(id)` right before acting, and `confirm(id, &device)` right before publishing the
session with no await between. Discovery then lists what config says, sends nothing, and never
authorizes a target from metadata.
